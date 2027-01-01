//! Durable admission, expiry and evidence accounting for retained application DA sources.
//!
//! One small file per ticket is the ledger, grouped by deadline. An admission writes the
//! totals and one row, whatever the spool already holds, and expiry starts from the oldest
//! deadline. The totals name the step in progress, so an interrupted change is completed or
//! undone from that one row, without a scan of the spool.

use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{File, TryLockError},
    io,
    path::Path,
};

use iroha_data_model::da::{manifest::DaManifestV1, types::BlobClass};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};

const BLOCK: u64 = 4096;
const LOCK: &str = "lock";
const TOTALS: &str = "totals.norito";
const LIVE: &str = "live";
const EVIDENCE: &str = "evidence";
const STREAMS: &str = "streams";
const PRODUCERS: &str = "producers";
/// After its first ticket an ordinary producer may hold three times what it leaves free.
const SHARE_OF_FREE: u64 = 3;
const ROOT_LOCK: &str = "source-quota.lock";
const QUOTA: &str = "source-quota";
const ROW_BYTES: usize = 1024;
/// Rows whose evidence is released together share one update of the totals.
pub(in crate::da) const FORGET_BATCH: usize = 64;
const TOTALS_BYTES: usize = ROW_BYTES * (FORGET_BATCH + 1);
/// Rows with deadlines in the same span share a directory.
const SPAN_SECS: u64 = 256;
/// Paid streams are open to anyone, so they stop while the file system still has room for
/// the blocks and state of the node.
const FREE_SPACE: u64 = 2 << 30;
/// Refuse a damaged ledger instead of listing it without a limit. The byte budget is the
/// operating bound, since every row charges several blocks.
const MAX_ENTRIES: usize = 1 << 20;

/// The paid stream and DA sequence whose evidence outlives the source shards.
#[derive(
    Clone,
    Copy,
    Debug,
    Eq,
    PartialEq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_torii::da::source::Fragment")]
pub(in crate::da) struct Fragment {
    /// Hash of the signed transaction that opened the stream.
    pub(in crate::da) transaction: [u8; 32],
    pub(in crate::da) sequence: u64,
}

#[derive(
    Clone,
    Debug,
    Eq,
    PartialEq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_torii::da::source::Reservation")]
pub(in crate::da) struct Reservation {
    owner: [u8; 32],
    pub(in crate::da) ticket: [u8; 32],
    manifest: [u8; 32],
    pub(in crate::da) lane: u32,
    pub(in crate::da) epoch: u64,
    /// The first finalized second at which the source may be removed.
    pub(in crate::da) expires: u64,
    charge: u64,
    /// The part of the charge that covers signed evidence after the shards are gone.
    evidence: u64,
    chunks: u32,
    pub(in crate::da) fragment: Option<Fragment>,
}

/// A ledger change whose totals are durable but whose other files may not be.
/// Stream and producer charges are absolute, so completing or undoing a step twice is exact.
#[derive(
    Clone,
    Debug,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_torii::da::source::Step")]
enum Step {
    /// The row and its charge before this admission.
    Admit(Reservation, u64),
    /// The row and its charge without its shards.
    Retire(Reservation, u64),
    /// Rows of one stream and its charge without their evidence.
    Forget(Vec<Reservation>, u64),
}

#[derive(
    Debug,
    Default,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_torii::da::source::Totals")]
struct Totals {
    /// The greatest deadline whose retirement was authorized by finalized chain time.
    retired_through: u64,
    /// Bytes charged once `step` is complete.
    charge: u64,
    /// The part of `charge` that belongs to paid streams.
    paid: u64,
    step: Option<Step>,
}

impl Totals {
    fn add(&mut self, row: &Reservation) -> io::Result<()> {
        let overflow = || invalid("DA quota charge overflow");
        self.charge = self.charge.checked_add(row.charge).ok_or_else(overflow)?;
        if row.fragment.is_some() {
            self.paid = self.paid.checked_add(row.charge).ok_or_else(overflow)?;
        }
        Ok(())
    }

    fn remove(&mut self, bytes: u64, paid: bool) -> io::Result<()> {
        let underflow = || invalid("DA quota charge underflow");
        self.charge = self.charge.checked_sub(bytes).ok_or_else(underflow)?;
        if paid {
            self.paid = self.paid.checked_sub(bytes).ok_or_else(underflow)?;
        }
        Ok(())
    }
}

fn stream_transaction(manifest: &DaManifestV1) -> io::Result<Option<[u8; 32]>> {
    if manifest.blob_class != BlobClass::TaikaiSegment {
        return Ok(None);
    }
    let mut entries = manifest
        .metadata
        .items
        .iter()
        .filter(|item| item.key == "taikai.stream_transaction");
    let (Some(entry), None) = (entries.next(), entries.next()) else {
        return Err(invalid("Taikai source names no single stream transaction"));
    };
    let mut hash = [0; 32];
    hex::decode_to_slice(&entry.value, &mut hash)
        .map_err(|_| invalid("Taikai source has an invalid stream transaction"))?;
    Ok(Some(hash))
}

/// One authenticated source and the facts that fix its charge and deadline.
pub(super) struct Source<'a> {
    pub(super) manifest: &'a DaManifestV1,
    pub(super) digest: [u8; 32],
    pub(super) owner: [u8; 32],
    /// The frozen server assignment time.
    pub(super) assigned: u64,
    pub(super) sequence: u64,
    /// Signed request metadata that paid media keeps beside the shards.
    pub(super) sidecar_bytes: u64,
}

impl Reservation {
    fn new(source: &Source<'_>) -> io::Result<Self> {
        let &Source {
            manifest,
            digest,
            owner,
            assigned,
            sequence,
            sidecar_bytes,
        } = source;
        if manifest.chunks.is_empty()
            || manifest.chunks.len() > super::super::rs16::MAX_MANIFEST_CHUNK_COMMITMENTS
        {
            return Err(invalid("invalid retained DA inventory"));
        }
        // Cover both the advertised manifest lifetime and the full lifetime from server
        // acceptance for an older caller-issued Taikai manifest. The assigned time is frozen.
        let expires = manifest
            .issued_at_unix
            .max(assigned)
            .checked_add(
                manifest
                    .retention_policy
                    .hot_retention_secs
                    .max(manifest.retention_policy.cold_retention_secs)
                    .max(1),
            )
            .ok_or_else(|| invalid("DA retention deadline overflow"))?;
        let fragment = stream_transaction(manifest)?.map(|transaction| Fragment {
            transaction,
            sequence,
        });
        // A paid fragment keeps about a dozen small signed files. Three of
        // them repeat the manifest, whose size follows the shard count. The
        // signed request metadata is part of those, of two envelopes and of
        // the server assignment.
        let evidence = if fragment.is_some() {
            let copied = sidecar_bytes
                .checked_mul(6)
                .and_then(|bytes| bytes.checked_add(manifest.chunks.len() as u64 * 96 * 3))
                .ok_or_else(|| invalid("DA evidence size overflow"))?;
            (16 + copied.div_ceil(BLOCK)) * BLOCK
        } else {
            0
        };
        let mut charge = 3 * BLOCK + evidence; // directory, completion marker and ledger row
        for (i, chunk) in manifest.chunks.iter().enumerate() {
            if i != chunk.index as usize
                || chunk.length == 0
                || chunk.length > super::super::rs16::MAX_CHUNK_SIZE_BYTES
            {
                return Err(invalid("invalid retained DA shard extent"));
            }
            charge += extent(chunk.length);
        }
        Ok(Self {
            owner,
            ticket: *manifest.storage_ticket.as_bytes(),
            manifest: digest,
            lane: manifest.lane_id.as_u32(),
            epoch: manifest.epoch,
            expires,
            charge,
            evidence,
            chunks: manifest.chunks.len() as u32,
            fragment,
        })
    }

    fn check(&self) -> io::Result<()> {
        if self.charge < 3 * BLOCK
            || self.evidence >= self.charge
            || self.expires == 0
            || self.chunks == 0
            || self.chunks as usize > super::super::rs16::MAX_MANIFEST_CHUNK_COMMITMENTS
            || self.fragment.is_some() != (self.evidence != 0)
        {
            return Err(invalid("invalid DA source reservation"));
        }
        Ok(())
    }

    /// Paid tickets belong to the opening's budget. Ordinary DA uses the producer's budget.
    fn charge_path(&self) -> (&'static str, String) {
        match self.fragment {
            Some(fragment) => (STREAMS, charge_name(&fragment.transaction)),
            None => (PRODUCERS, charge_name(&self.owner)),
        }
    }

    fn span(&self) -> String {
        format!("{:016x}", self.expires / SPAN_SECS)
    }

    fn row_name(&self) -> String {
        format!("{}.norito", hex::encode(self.ticket))
    }
}

/// Rounded length of one shard file and an allowance for its directory entry and inode.
fn extent(length: u32) -> u64 {
    (u64::from(length).div_ceil(BLOCK) + 1) * BLOCK
}

fn invalid(text: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

fn expired() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "DA source retention has expired in finalized chain time",
    )
}

fn elsewhere() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "this signed DA manifest is already stored at another DA sequence or with other signed metadata; send the original request again",
    )
}

fn leaving() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "an expired request at this DA sequence is being removed; retry later",
    )
}

fn lock_error(error: TryLockError) -> io::Error {
    match error {
        TryLockError::WouldBlock => {
            io::Error::new(io::ErrorKind::WouldBlock, "DA source custody is busy")
        }
        TryLockError::Error(error) => error,
    }
}

fn exclusive_stage(
    control: &PrivateDirectory,
    name: &str,
    maximum: usize,
) -> io::Result<(PrivateDirectory, File)> {
    let dir = control.ensure_child(name)?;
    let file = dir.open_lock(LOCK)?;
    file.try_lock().map_err(lock_error)?;
    dir.require_same_lock(LOCK, &file)?;
    dir.reconcile_atomic_staging(&[LOCK], 1, 1, maximum)?;
    Ok((dir, file))
}

/// Storage limits for one admission.
#[derive(Clone, Copy, Debug)]
pub(in crate::da) struct Budget<'a> {
    /// Bytes for all retained sources and evidence on this node.
    pub(in crate::da) total: u64,
    /// Bytes for one paid stream, so a single opening cannot occupy the node.
    pub(in crate::da) stream: u64,
    /// Opening transactions of the other streams that this node knows of the same account.
    pub(in crate::da) account_streams: &'a [[u8; 32]],
}

impl Budget<'static> {
    pub(in crate::da) fn new(config: &iroha_config::parameters::actual::DaIngest) -> Self {
        Self {
            total: config.source_storage_budget_bytes.get(),
            stream: config.stream_storage_budget_bytes.get(),
            account_streams: &[],
        }
    }
}

impl Budget<'_> {
    /// Anyone can open streams, so together they leave a quarter to ordinary DA producers.
    pub(in crate::da) const fn paid(self) -> u64 {
        self.total - self.total / 4
    }

    /// One account can open many streams, so together they leave half of that to the others.
    /// A single stream may always use its own budget.
    const fn account(self) -> u64 {
        let half = self.paid() / 2;
        if half > self.stream {
            half
        } else {
            self.stream
        }
    }
}

fn require_free_space(available: u64, needed: u64) -> io::Result<()> {
    if available.saturating_sub(needed) >= FREE_SPACE {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::StorageFull,
        format!(
            "the file system of the DA spool has {available} free bytes; paid media leaves {FREE_SPACE} of them to the node, and this ticket needs {needed}"
        ),
    ))
}

fn full(scope: &str, used: u64, limit: u64, needed: u64, setting: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::StorageFull,
        format!(
            "DA retained source budget is full for {scope}: {used} of {limit} bytes are reserved and this ticket needs {needed}. Wait until retained sources expire in finalized chain time, or raise torii.da_ingest.{setting}"
        ),
    )
}

/// Exclusive use of the quota ledger. No shard file is written or removed while it is held.
struct Ledger {
    root: OwnerDirectory,
    control: PrivateDirectory,
    totals: Totals,
    _lock: File,
}

impl Ledger {
    fn lock(spool: &Path) -> io::Result<Self> {
        let root = OwnerDirectory::open_or_create(spool)?;
        let lock = root.open_lock(ROOT_LOCK)?;
        lock.lock()?;
        root.require_same_lock(ROOT_LOCK, &lock)?;
        let control = initialize(&root)?;
        let totals = read_totals(&control)?;
        let mut ledger = Self {
            root,
            control,
            totals,
            _lock: lock,
        };
        ledger.settle()?;
        Ok(ledger)
    }

    /// Complete the step named by the last durable totals. Every action is idempotent, and
    /// the next totals replace the step only after this succeeds.
    fn settle(&mut self) -> io::Result<()> {
        match self.totals.step.take() {
            None => Ok(()),
            Some(Step::Admit(row, before)) => {
                if self.row(&row)?.is_none() {
                    self.totals.remove(row.charge, row.fragment.is_some())?;
                    self.set_scope_charge(&row, before)?;
                }
                Ok(())
            }
            // The live row and the last evidence row are removed last.
            Some(Step::Retire(row, after)) => match self.row(&row)? {
                Some(_) => self.finish_retire(&row, after),
                None => Ok(()),
            },
            Some(Step::Forget(rows, after)) => match rows.last() {
                Some(last) if self.has_evidence(last)? => self.finish_forget(&rows, after),
                Some(last) => self.remove_empty_evidence(last),
                None => Ok(()),
            },
        }
    }

    fn has_evidence(&self, row: &Reservation) -> io::Result<bool> {
        let (Some(fragment), Some(evidence)) =
            (row.fragment, self.control.open_child_optional(EVIDENCE)?)
        else {
            return Ok(false);
        };
        let Some(stream) = evidence.open_child_optional(hex::encode(fragment.transaction))? else {
            return Ok(false);
        };
        Ok(stream
            .read_optional(evidence_name(fragment.sequence, &row.ticket), ROW_BYTES)?
            .is_some())
    }

    fn save(&mut self, step: Option<Step>) -> io::Result<()> {
        self.totals.step = step;
        write(
            &self.control,
            &self.control,
            TOTALS,
            &self.totals,
            TOTALS_BYTES,
        )
    }

    fn row(&self, wanted: &Reservation) -> io::Result<Option<Reservation>> {
        read_row(&self.control, wanted)
    }

    fn scope_charge(&self, row: &Reservation) -> io::Result<u64> {
        let (directory, name) = row.charge_path();
        let Some(charges) = self.control.open_child_optional(directory)? else {
            return Ok(0);
        };
        charges
            .read_optional(name, ROW_BYTES)?
            .map_or(Ok(0), |bytes| decode(&bytes, ROW_BYTES))
    }

    /// The charge of the stream of `row` together with that of `others`.
    fn account_charge(&self, row: &Reservation, others: &[[u8; 32]]) -> io::Result<u64> {
        let mut charge = self.scope_charge(row)?;
        if others.is_empty() {
            return Ok(charge);
        }
        let Some(streams) = self.control.open_child_optional(STREAMS)? else {
            return Ok(charge);
        };
        // An account can have many openings without media, so read only streams that have some.
        let others: BTreeSet<String> = others.iter().map(charge_name).collect();
        for name in streams.entries(MAX_ENTRIES)? {
            if name.to_str().is_some_and(|name| others.contains(name)) {
                let other: u64 = decode(&streams.read(&name, ROW_BYTES)?, ROW_BYTES)?;
                charge = charge.saturating_add(other);
            }
        }
        Ok(charge)
    }

    fn set_scope_charge(&self, row: &Reservation, charge: u64) -> io::Result<()> {
        let (directory, name) = row.charge_path();
        let charges = self.control.ensure_child(directory)?;
        if charge == 0 {
            return charges.remove_private(name).map(drop);
        }
        write(&self.control, &charges, &name, &charge, ROW_BYTES)
    }

    fn admit(&mut self, row: &Reservation) -> io::Result<()> {
        let before = self.scope_charge(row)?;
        self.totals.add(row)?;
        self.save(Some(Step::Admit(row.clone(), before)))?;
        self.set_scope_charge(row, before.saturating_add(row.charge))?;
        let span = self.control.ensure_child(LIVE)?.ensure_child(row.span())?;
        write(&self.control, &span, &row.row_name(), row, ROW_BYTES)
    }

    /// The caller removed the shards. Keep the charge for evidence of paid fragments.
    fn retire(&mut self, row: &Reservation) -> io::Result<()> {
        if self.row(row)?.as_ref() != Some(row) {
            return Err(invalid("DA reservation changed during expiry"));
        }
        self.totals
            .remove(row.charge - row.evidence, row.fragment.is_some())?;
        let after = self
            .scope_charge(row)?
            .saturating_sub(row.charge - row.evidence);
        self.save(Some(Step::Retire(row.clone(), after)))?;
        self.finish_retire(row, after)
    }

    fn finish_retire(&self, row: &Reservation, after: u64) -> io::Result<()> {
        self.set_scope_charge(row, after)?;
        if let Some(fragment) = row.fragment {
            let stream = self
                .control
                .ensure_child(EVIDENCE)?
                .ensure_child(hex::encode(fragment.transaction))?;
            write(
                &self.control,
                &stream,
                &evidence_name(fragment.sequence, &row.ticket),
                row,
                ROW_BYTES,
            )?;
        }
        let Some(live) = self.control.open_child_optional(LIVE)? else {
            return Ok(());
        };
        if let Some(span) = live.open_child_optional(row.span())? {
            span.remove_private(row.row_name())?;
        }
        Ok(())
    }

    fn forget(&mut self, rows: Vec<Reservation>) -> io::Result<()> {
        let stream = |row: &Reservation| row.fragment.map(|fragment| fragment.transaction);
        if rows
            .windows(2)
            .any(|pair| stream(&pair[0]) != stream(&pair[1]))
        {
            return Err(invalid("one evidence release names two streams"));
        }
        let evidence = rows
            .iter()
            .try_fold(0_u64, |sum, row| sum.checked_add(row.evidence))
            .ok_or_else(|| invalid("DA evidence charge overflow"))?;
        self.totals.remove(evidence, true)?;
        let after = match rows.first() {
            Some(row) => self.scope_charge(row)?.saturating_sub(evidence),
            None => return Ok(()),
        };
        self.save(Some(Step::Forget(rows.clone(), after)))?;
        self.finish_forget(&rows, after)
    }

    fn finish_forget(&self, rows: &[Reservation], after: u64) -> io::Result<()> {
        if let Some(row) = rows.first() {
            self.set_scope_charge(row, after)?;
        }
        let Some(evidence) = self.control.open_child_optional(EVIDENCE)? else {
            return Ok(());
        };
        for row in rows {
            let Some(fragment) = row.fragment else {
                return Err(invalid("DA evidence belongs to no paid stream"));
            };
            if let Some(stream) = evidence.open_child_optional(hex::encode(fragment.transaction))? {
                stream.remove_private(evidence_name(fragment.sequence, &row.ticket))?;
            }
        }
        // All rows belong to one stream, so one listing is enough.
        rows.first()
            .map_or(Ok(()), |row| self.remove_empty_evidence(row))
    }

    fn remove_empty_evidence(&self, row: &Reservation) -> io::Result<()> {
        if let Some(fragment) = row.fragment
            && let Some(evidence) = self.control.open_child_optional(EVIDENCE)?
            && let Some(stream) = evidence.open_child_optional(hex::encode(fragment.transaction))?
            && stream.entries(MAX_ENTRIES)?.is_empty()
        {
            stream.remove_empty()?;
        }
        Ok(())
    }

    /// Refuse a paid ticket or DA sequence that other custody still uses.
    ///
    /// The ticket follows from the signed manifest, which does not name the DA
    /// sequence. Two sequences would share one set of files.
    fn require_unused(&self, row: &Reservation) -> io::Result<()> {
        let Some(fragment) = row.fragment else {
            return Ok(());
        };
        if let Some(evidence) = self.control.open_child_optional(EVIDENCE)?
            && let Some(stream) = evidence.open_child_optional(hex::encode(fragment.transaction))?
        {
            let own = hex::encode(row.ticket);
            let sequence = format!("{:016x}-", fragment.sequence);
            for name in stream.entries(MAX_ENTRIES)? {
                let name = name
                    .to_str()
                    .ok_or_else(|| invalid("invalid DA evidence name"))?;
                // The same request may come again before its expired files are gone.
                if name.starts_with(sequence.as_str()) {
                    return Err(leaving());
                }
                if name.contains(own.as_str()) {
                    return Err(elsewhere());
                }
            }
        }
        Ok(())
    }

    /// Whether this ticket is live with another deadline, which is never a later one.
    ///
    /// An expiry that has begun moved `retired_through` to the older deadline, and `row` ends
    /// after that. An assignment whose shards still exist was made earlier for the same
    /// manifest. So this opens one file name in each span up to the deadline of `row`, and
    /// none in the later spans that weeks of ordinary data can fill.
    fn is_live(&self, row: &Reservation) -> io::Result<bool> {
        let Some(live) = self.control.open_child_optional(LIVE)? else {
            return Ok(false);
        };
        // The listing is sorted, and the names have a fixed width.
        let last = std::ffi::OsString::from(row.span());
        for span in live.entries(MAX_ENTRIES)? {
            if span > last {
                break;
            }
            if live
                .open_child(span)?
                .read_optional(row.row_name(), ROW_BYTES)?
                .is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Up to `limit` expired rows from one pass over the oldest spans, and the number of
    /// expired rows that cannot be read.
    fn expired_rows(
        &self,
        finalized: u64,
        limit: usize,
        skip: &BTreeSet<[u8; 32]>,
    ) -> io::Result<(Vec<Reservation>, usize)> {
        let mut rows = Vec::new();
        let mut unreadable = 0;
        let Some(live) = self.control.open_child_optional(LIVE)? else {
            return Ok((rows, unreadable));
        };
        for name in live.entries(MAX_ENTRIES)? {
            let Some(first) = name
                .to_str()
                .filter(|name| name.len() == 16)
                .and_then(|name| u64::from_str_radix(name, 16).ok())
            else {
                // Admission refuses it. It must not stop the reclamation of what expired.
                iroha_logger::warn!(?name, "unexpected entry in the DA ledger");
                unreadable += 1;
                continue;
            };
            let first = first.saturating_mul(SPAN_SECS);
            if first > finalized || rows.len() == limit {
                break;
            }
            let span = live.open_child(&name)?;
            let entries = span.entries(MAX_ENTRIES)?;
            // Admission refuses every deadline up to `retired_through`, so no
            // later row can enter an empty span that ends there.
            if entries.is_empty() && first + SPAN_SECS <= self.totals.retired_through {
                span.remove_empty()?;
                continue;
            }
            for entry in entries {
                if rows.len() == limit {
                    break;
                }
                match decode_row(&span, &entry) {
                    Ok(row) if row.expires <= finalized && !skip.contains(&row.ticket) => {
                        rows.push(row);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        // Its charge stays. One damaged row must not hold
                        // the custody of every other ticket.
                        iroha_logger::warn!(?entry, %error, "unreadable DA reservation remains charged");
                        unreadable += 1;
                    }
                }
            }
        }
        Ok((rows, unreadable))
    }
}

fn charge_name(key: &[u8; 32]) -> String {
    format!("{}.norito", hex::encode(key))
}

fn evidence_name(sequence: u64, ticket: &[u8; 32]) -> String {
    format!("{sequence:016x}-{}.norito", hex::encode(ticket))
}

fn write<T: norito::NoritoSerialize>(
    control: &PrivateDirectory,
    directory: &PrivateDirectory,
    name: &str,
    value: &T,
    maximum: usize,
) -> io::Result<()> {
    let bytes = norito::encode_canonical(value).map_err(io::Error::other)?;
    if bytes.len() > maximum {
        return Err(invalid("DA custody record exceeds its bound"));
    }
    let (stage, _guard) = exclusive_stage(control, "index-stage", TOTALS_BYTES)?;
    directory.write_atomic_from_staging(&stage, name, &bytes, PublishMode::Replace)
}

fn decode<T>(bytes: &[u8], maximum: usize) -> io::Result<T>
where
    T: for<'a> norito::NoritoDeserialize<'a> + norito::NoritoSerialize,
{
    norito::decode_canonical_with_limits(
        bytes,
        norito::DecodeLimits::new(FORGET_BATCH + 1, maximum, maximum * 4, maximum * 8, 32),
    )
    .map_err(io::Error::other)
}

fn decode_row(directory: &PrivateDirectory, name: &OsStr) -> io::Result<Reservation> {
    let row: Reservation = decode(&directory.read(name, ROW_BYTES)?, ROW_BYTES)?;
    row.check()?;
    Ok(row)
}

fn read_row(control: &PrivateDirectory, wanted: &Reservation) -> io::Result<Option<Reservation>> {
    let Some(live) = control.open_child_optional(LIVE)? else {
        return Ok(None);
    };
    let Some(span) = live.open_child_optional(wanted.span())? else {
        return Ok(None);
    };
    let Some(bytes) = span.read_optional(wanted.row_name(), ROW_BYTES)? else {
        return Ok(None);
    };
    let row: Reservation = decode(&bytes, ROW_BYTES)?;
    row.check()?;
    if row.ticket != wanted.ticket {
        return Err(invalid("DA reservation is filed under another ticket"));
    }
    Ok(Some(row))
}

fn read_totals(control: &PrivateDirectory) -> io::Result<Totals> {
    let totals: Totals = decode(&control.read(TOTALS, TOTALS_BYTES)?, TOTALS_BYTES)?;
    match &totals.step {
        None => {}
        Some(Step::Admit(row, _) | Step::Retire(row, _)) => row.check()?,
        Some(Step::Forget(rows, _)) => {
            for row in rows {
                row.check()?;
            }
        }
    }
    Ok(totals)
}

fn initialize(root: &OwnerDirectory) -> io::Result<PrivateDirectory> {
    let control = match root.open_private_child_optional(QUOTA)? {
        Some(directory) => directory,
        None => root.create_private_child(QUOTA)?,
    };
    match control.open_retained_private(TOTALS) {
        Ok(_) => return Ok(control),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // A missing journal cannot silently reset the budget of a populated spool.
    if let Some(artifacts) = root.open_child_optional("artifacts")? {
        for prefix in artifacts.entries(256)? {
            let bucket = artifacts.open_child(prefix)?;
            for name in bucket.entries(MAX_ENTRIES)? {
                if bucket
                    .open_child(name)?
                    .open_private_child_optional("source")?
                    .is_some()
                {
                    return Err(invalid(
                        "unaccounted DA source exists without its reservation journal",
                    ));
                }
            }
        }
    }
    write(&control, &control, TOTALS, &Totals::default(), TOTALS_BYTES)?;
    root.sync()?;
    Ok(control)
}

fn stripe(ticket: &[u8; 32]) -> String {
    format!("stripe-{:02x}", ticket[0])
}

/// A stable stripe file guards publication, verification and expiry across Torii instances.
#[derive(Debug)]
pub(in crate::da) struct Lease {
    pub(super) staging: PrivateDirectory,
    _guard: File,
    expires: u64,
}

impl Lease {
    pub(crate) fn require_live(&self, finalized: u64) -> io::Result<()> {
        if finalized >= self.expires {
            Err(expired())
        } else {
            Ok(())
        }
    }
}

fn existing_source(
    root: &OwnerDirectory,
    ticket: &[u8; 32],
) -> io::Result<Option<PrivateDirectory>> {
    let name = hex::encode(ticket);
    let Some(artifacts) = root.open_child_optional("artifacts")? else {
        return Ok(None);
    };
    let Some(bucket) = artifacts.open_child_optional(&name[..2])? else {
        return Ok(None);
    };
    let Some(ticket) = bucket.open_child_optional(name)? else {
        return Ok(None);
    };
    ticket.open_private_child_optional("source")
}

fn release(root: &OwnerDirectory, row: &Reservation) -> io::Result<()> {
    if let Some(dir) = existing_source(root, &row.ticket)? {
        let entries = dir.entries(row.chunks as usize + 1)?;
        if let Some(marker) = dir.read_optional("manifest.blake3", 32)?
            && marker.as_slice() != row.manifest
        {
            return Err(invalid("DA source marker disagrees with reservation"));
        }
        for entry in &entries {
            if entry == "manifest.blake3" {
                continue;
            }
            let valid = entry
                .to_str()
                .and_then(|s| s.strip_prefix("chunk_"))
                .and_then(|s| s.strip_suffix(".bin"))
                .and_then(|s| s.parse::<u32>().ok())
                .is_some_and(|i| {
                    i < row.chunks && entry.to_str() == Some(format!("chunk_{i:05}.bin").as_str())
                });
            if !valid {
                return Err(invalid("unexpected retained DA source entry"));
            }
        }
        for entry in entries {
            dir.remove_private(entry)?;
        }
        dir.remove_empty()?;
    }
    if row.fragment.is_some() {
        super::super::taikai::window::release_confirmation(root, &row.ticket)?;
    }
    Ok(())
}

/// Authorization is journaled and synced before the first source shard. Failed writes keep
/// their original charge until an identical retry finishes or committed time permits reclamation.
///
/// # Errors
/// `StorageFull` when the budget cannot hold this ticket and `InvalidInput` once it expired.
pub(super) fn reserve(
    spool: &Path,
    source: &Source<'_>,
    finalized: u64,
    budget: Budget<'_>,
    on_admit: impl FnOnce() -> io::Result<()>,
) -> io::Result<Lease> {
    let wanted = Reservation::new(source)?;
    let mut ledger = Ledger::lock(spool)?;
    if wanted.expires <= finalized.max(ledger.totals.retired_through) {
        return Err(expired());
    }
    let admitted = match ledger.row(&wanted)? {
        Some(row) if row == wanted => true,
        Some(_) => return Err(elsewhere()),
        None => false,
    };
    if !admitted {
        let stored = existing_source(&ledger.root, &wanted.ticket)?.is_some();
        // An interrupted expiry leaves a paid ticket live after its shards are gone. Its
        // next step would remove the shards of a second reservation.
        if (stored || wanted.fragment.is_some()) && ledger.is_live(&wanted)? {
            return Err(elsewhere());
        }
        if stored {
            return Err(invalid("DA source exists without its ticket reservation"));
        }
        ledger.require_unused(&wanted)?;
        let used = ledger.totals.charge;
        // Each shard is written beside its final place first, one at a time.
        let staged = source.manifest.chunks.iter().map(|c| extent(c.length));
        let needed = wanted.charge + staged.max().unwrap_or(0);
        if needed > budget.total.saturating_sub(used) {
            return Err(full(
                "this node",
                used,
                budget.total,
                needed,
                "source_storage_budget_bytes",
            ));
        }
        if wanted.fragment.is_some() {
            require_free_space(ledger.control.available_bytes()?, needed)?;
        }
        let used = ledger.totals.paid;
        if wanted.fragment.is_some() && wanted.charge > budget.paid().saturating_sub(used) {
            return Err(full(
                "all paid streams on this node",
                used,
                budget.paid(),
                wanted.charge,
                "source_storage_budget_bytes",
            ));
        }
        let used = ledger.scope_charge(&wanted)?;
        // The total check above includes temporary staging. Only retained bytes count
        // against the producer, and a first ticket may use whatever space remains.
        let free = budget.total - ledger.totals.charge - wanted.charge;
        if wanted.fragment.is_none()
            && used > 0
            && used.saturating_add(wanted.charge) > free.saturating_mul(SHARE_OF_FREE)
        {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "DA producer holds its share of the retained source budget",
            ));
        }
        if wanted.fragment.is_some() && wanted.charge > budget.stream.saturating_sub(used) {
            return Err(full(
                "this stream",
                used,
                budget.stream,
                wanted.charge,
                "stream_storage_budget_bytes",
            ));
        }
        if wanted.fragment.is_some() {
            let used = ledger.account_charge(&wanted, budget.account_streams)?;
            if wanted.charge > budget.account().saturating_sub(used) {
                return Err(full(
                    "the streams of this account",
                    used,
                    budget.account(),
                    wanted.charge,
                    "source_storage_budget_bytes",
                ));
            }
        }
    }
    let (staging, guard) = exclusive_stage(
        &ledger.control,
        &stripe(&wanted.ticket),
        super::super::rs16::MAX_CHUNK_SIZE_BYTES as usize,
    )?;
    // The ledger lock still protects capacity and the stripe excludes other
    // writers. Freeze the selected assignment before charging a ticket, but
    // never freeze a proposal rejected for lack of space.
    on_admit()?;
    if !admitted {
        ledger.admit(&wanted)?;
    }
    Ok(Lease {
        staging,
        _guard: guard,
        expires: wanted.expires,
    })
}

/// Remove the shards of up to `limit` expired tickets, oldest deadline first.
///
/// Damaged custody stays charged and is reported, without blocking unrelated tickets.
/// Returns how many tickets were retired and how many due ones remain damaged or in use.
pub(in crate::da) fn retire_expired(
    spool: &Path,
    finalized: u64,
    limit: usize,
) -> io::Result<(usize, usize)> {
    if !spool.join(QUOTA).try_exists()? {
        return Ok((0, 0));
    }
    let mut skip = BTreeSet::new();
    let mut retired = 0;
    loop {
        let ledger = Ledger::lock(spool)?;
        let finalized = finalized.max(ledger.totals.retired_through);
        let (rows, unreadable) = ledger.expired_rows(finalized, limit - retired, &skip)?;
        drop(ledger);
        if rows.is_empty() {
            return Ok((retired, skip.len() + unreadable));
        }
        for row in rows {
            if retire_ticket(spool, &row)? {
                retired += 1;
            } else {
                skip.insert(row.ticket);
            }
        }
    }
}

/// Remove the shards of one expired ticket. Returns whether its charge was reduced.
fn retire_ticket(spool: &Path, row: &Reservation) -> io::Result<bool> {
    let mut ledger = Ledger::lock(spool)?;
    if ledger.row(row)?.as_ref() != Some(row) {
        // Another caller was faster.
        return Ok(false);
    }
    let stage = exclusive_stage(
        &ledger.control,
        &stripe(&row.ticket),
        super::super::rs16::MAX_CHUNK_SIZE_BYTES as usize,
    );
    let _stage = match stage {
        Ok(stage) => stage,
        // A reader or writer keeps its own ticket.
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
        Err(error) => return Err(error),
    };
    // Persist authorization before the first unlink. A delayed request with an older
    // chain snapshot cannot reinstate this obligation, even after a restart.
    if row.expires > ledger.totals.retired_through {
        ledger.totals.retired_through = row.expires;
        ledger.save(None)?;
    }
    // The stripe protects this ticket. Other tickets can be admitted
    // while potentially thousands of shard files are removed.
    drop(ledger);
    let root = OwnerDirectory::open(spool)?;
    // Nothing relies on one missing shard, so all removals share one flush of the device.
    if let Err(error) = iroha_fs::durable_commit(|| release(&root, row), |error| error) {
        iroha_logger::warn!(ticket = %hex::encode(row.ticket), %error, "expired DA source remains reserved");
        return Ok(false);
    }
    if let Err(error) = Ledger::lock(spool)?.retire(row) {
        // The next sweep repeats this step. The other tickets do not wait for it.
        iroha_logger::warn!(ticket = %hex::encode(row.ticket), %error, "released DA source remains charged");
        return Ok(false);
    }
    Ok(true)
}

/// Reserved bytes of all retained sources, and the part of them that belongs to paid streams.
///
/// This waits for a ledger change in progress. Call it on a blocking worker.
pub(in crate::da) fn usage(spool: &Path) -> io::Result<(u64, u64)> {
    let Some(control) = existing_control(spool)? else {
        return Ok((0, 0));
    };
    let _lock = shared_lock(spool)?;
    let totals = read_totals(&control)?;
    Ok((totals.charge, totals.paid))
}

/// The bytes that paid media leaves to the node, and the free bytes of the file system.
pub(in crate::da) fn free_space(spool: &Path) -> io::Result<Option<(u64, u64)>> {
    existing_control(spool)?
        .map(|control| Ok((FREE_SPACE, control.available_bytes()?)))
        .transpose()
}

/// Complete a ledger change that a stopped process left behind.
pub(in crate::da) fn settle(spool: &Path) -> io::Result<()> {
    Ledger::lock(spool).map(drop)
}

/// What this node still keeps of a paid request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::da) enum Kept {
    /// Its retention has not ended.
    Live,
    /// Its retention has ended, and its files are still being removed.
    Leaving,
    /// Its retention has ended, and no reservation is left.
    Nothing,
}

/// Look up the reservation of a request with this frozen assignment time.
pub(in crate::da) fn kept(
    spool: &Path,
    manifest: &DaManifestV1,
    assigned: u64,
    finalized: u64,
) -> io::Result<Kept> {
    let wanted = Reservation::new(&Source {
        manifest,
        digest: [0; 32],
        owner: [0; 32],
        assigned,
        sequence: 0,
        sidecar_bytes: 0,
    })?;
    if finalized < wanted.expires {
        return Ok(Kept::Live);
    }
    let Some(control) = existing_control(spool)? else {
        return Ok(Kept::Nothing);
    };
    let _lock = shared_lock(spool)?;
    if read_row(&control, &wanted)?.is_some() {
        return Ok(Kept::Leaving);
    }
    if let (Some(fragment), Some(evidence)) =
        (wanted.fragment, control.open_child_optional(EVIDENCE)?)
        && let Some(stream) = evidence.open_child_optional(hex::encode(fragment.transaction))?
    {
        let ticket = hex::encode(wanted.ticket);
        let named = |name: &std::ffi::OsString| {
            name.to_str()
                .is_some_and(|name| name.contains(ticket.as_str()))
        };
        if stream.entries(MAX_ENTRIES)?.iter().any(named) {
            return Ok(Kept::Leaving);
        }
    }
    Ok(Kept::Nothing)
}

/// Streams with evidence of expired fragments, identified by their opening transaction.
pub(in crate::da) fn streams_with_evidence(spool: &Path) -> io::Result<Vec<[u8; 32]>> {
    let Some(control) = existing_control(spool)? else {
        return Ok(Vec::new());
    };
    let Some(evidence) = control.open_child_optional(EVIDENCE)? else {
        return Ok(Vec::new());
    };
    evidence
        .entries(MAX_ENTRIES)?
        .iter()
        .map(|name| {
            let mut hash = [0; 32];
            name.to_str()
                .filter(|name| hex::decode_to_slice(name, &mut hash).is_ok())
                .ok_or_else(|| invalid("unexpected DA evidence stream"))?;
            Ok(hash)
        })
        .collect()
}

/// The expired fragments of one stream from DA sequence `from`, in DA order.
///
/// The listing is complete. Each row is read only when the caller asks for it.
pub(in crate::da) fn expired_fragments(
    spool: &Path,
    transaction: &[u8; 32],
    from: u64,
) -> io::Result<impl ExactSizeIterator<Item = io::Result<Reservation>> + use<>> {
    let stream = existing_control(spool)?
        .map(|control| control.open_child_optional(EVIDENCE))
        .transpose()?
        .flatten()
        .map(|evidence| evidence.open_child_optional(hex::encode(transaction)))
        .transpose()?
        .flatten();
    let mut names = match &stream {
        Some(stream) => stream.entries(MAX_ENTRIES)?,
        None => Vec::new(),
    };
    // Names start with the sequence in fixed-width hexadecimal digits.
    let first = std::ffi::OsString::from(format!("{from:016x}"));
    names.retain(|name| *name >= first);
    let transaction = *transaction;
    Ok(names.into_iter().map(move |name| {
        let stream = stream
            .as_ref()
            .ok_or_else(|| invalid("missing DA evidence directory"))?;
        let row = decode_row(stream, &name)?;
        if row.fragment.is_none_or(|fragment| {
            fragment.transaction != transaction
                || name.to_str() != Some(evidence_name(fragment.sequence, &row.ticket).as_str())
        }) {
            return Err(invalid("DA evidence is filed under another fragment"));
        }
        Ok(row)
    }))
}

/// Return the remaining charge after the caller removed all evidence of these fragments.
pub(in crate::da) fn forget(spool: &Path, rows: Vec<Reservation>) -> io::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    if rows.len() > FORGET_BATCH {
        return Err(invalid("too many DA fragments in one evidence release"));
    }
    Ledger::lock(spool)?.forget(rows)
}

/// Keep the ledger unchanged while it is read.
fn shared_lock(spool: &Path) -> io::Result<File> {
    let root = OwnerDirectory::open(spool)?;
    let lock = root.open_existing_lock(ROOT_LOCK)?;
    lock.lock_shared()?;
    root.require_same_lock(ROOT_LOCK, &lock)?;
    Ok(lock)
}

fn existing_control(spool: &Path) -> io::Result<Option<PrivateDirectory>> {
    match PrivateDirectory::open(spool.join(QUOTA)) {
        Ok(control) => Ok(Some(control)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn verify_lease(
    spool: &Path,
    manifest: &DaManifestV1,
    digest: &[u8; 32],
    assigned: u64,
) -> io::Result<Option<Lease>> {
    let _lock = shared_lock(spool)?;
    let control = OwnerDirectory::open(spool)?.open_private_child(QUOTA)?;
    let mut nominal = Reservation::new(&Source {
        manifest,
        digest: *digest,
        owner: [0; 32],
        assigned,
        sequence: 0,
        sidecar_bytes: 0,
    })?;
    if nominal.expires <= read_totals(&control)?.retired_through {
        // A signed, already committed pin may still need its historical
        // routing evidence. No operation may restore local custody here.
        return Ok(None);
    }
    let row =
        read_row(&control, &nominal)?.ok_or_else(|| invalid("missing DA source reservation"))?;
    // Reading a lease does not charge a producer. The manifest omits the owner.
    nominal.owner = row.owner;
    // The manifest names neither the DA sequence nor the size of the signed
    // metadata. The caller checks both against the signed receipt and scope.
    if let (Some(own), Some(stored)) = (&mut nominal.fragment, row.fragment)
        && own.transaction == stored.transaction
        && row.evidence >= nominal.evidence
    {
        own.sequence = stored.sequence;
        nominal.charge = nominal
            .charge
            .checked_add(row.evidence - nominal.evidence)
            .ok_or_else(|| invalid("DA quota charge overflow"))?;
        nominal.evidence = row.evidence;
    }
    if row != nominal {
        return Err(invalid(
            "retained DA source reservation differs from the manifest",
        ));
    }
    let staging = control.open_child(stripe(&row.ticket))?;
    let guard = staging.open_existing_lock(LOCK)?;
    guard.try_lock_shared().map_err(lock_error)?;
    staging.require_same_lock(LOCK, &guard)?;
    Ok(Some(Lease {
        staging,
        _guard: guard,
        expires: row.expires,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paid_media_leaves_free_space_to_the_node() {
        require_free_space(FREE_SPACE + 10, 10).unwrap();
        for (available, needed) in [(FREE_SPACE + 9, 10), (0, 0), (10, u64::MAX)] {
            let error = require_free_space(available, needed).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        }
    }
}
