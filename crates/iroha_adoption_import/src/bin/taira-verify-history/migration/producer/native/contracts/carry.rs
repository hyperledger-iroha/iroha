//! Carry every stored program into the successor under the validators' decision.
//!
//! No program is converted. A retained program keeps its exact bytes. An image that the
//! original author supplied takes the place of its original at the same addresses. Owners,
//! revisions, state and triggers stay the source's. In a lifecycle or trigger row only the
//! program hash can change, and only to name a supplied image.
//!
//! A program without a manifest stays in the archive, see [`without_manifest`].
use super::super::{hash, triggers};
use super::{
    Addresses, Checked, Image as Side, LIMIT, TAIRA_DISCRIMINANT, canonical, fields, manifest,
    member, storage, write_image,
};
use iroha_crypto::{Hash, PublicKey};
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    smart_contract::{
        ContractAddress, ContractArtifactId, ContractLifecycleControlV1, contract_code_hash,
        manifest::ContractManifest,
    },
};
use norito::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::Range,
};

/// One refusal. Stored programs and triggers are public, so the refusal names the one that it
/// concerns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::migration) struct Refusal {
    /// Stable diagnostic code.
    pub(in crate::migration) code: u32,
    /// The program that caused the refusal, if it concerns a single one.
    pub(in crate::migration) program: Option<ContractArtifactId>,
    /// The trigger that caused the refusal, with its owner, if it concerns a single one.
    pub(in crate::migration) trigger: Option<String>,
}

impl From<u32> for Refusal {
    fn from(code: u32) -> Self {
        Self {
            code,
            program: None,
            trigger: None,
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code)?;
        if let Some(program) = self.program {
            write!(f, " program={}", hex::encode(program.code_hash.as_ref()))?;
        }
        if let Some(trigger) = &self.trigger {
            write!(f, " {trigger}")?;
        }
        Ok(())
    }
}

fn about(program: ContractArtifactId) -> impl Fn(u32) -> Refusal {
    move |code| Refusal {
        code,
        program: Some(program),
        trigger: None,
    }
}

#[path = "carry/sponsors.rs"]
mod sponsors;
pub(in crate::migration) use sponsors::{StoppedSponsorship, stopped_sponsorships};

type Refusable<T> = Result<T, Refusal>;

/// A complete image from the original author, admitted by this release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::migration) struct Supplied {
    id: ContractArtifactId,
    code: Vec<u8>,
    manifest: ContractManifest,
    signer: PublicKey,
}

impl Supplied {
    /// Admit an image under the ordinary contract rules of this release.
    ///
    /// The manifest must be exactly the one that admission derives, with a valid signature.
    /// The caller has already verified the author's consent to this image. [`carry`] requires
    /// the same author again.
    pub(in crate::migration) fn admit(
        original: ContractArtifactId,
        code: Vec<u8>,
        manifest: ContractManifest,
    ) -> Refusable<Self> {
        let refuse = about(original);
        let admitted =
            ivm_artifact_admission::verify_contract_artifact(&code).map_err(|_| refuse(1634))?;
        if admitted.code_hash != contract_code_hash(&code) {
            return Err(refuse(1634));
        }
        let mut derived = admitted.manifest;
        if derived.provenance.is_some() {
            return Err(refuse(1634));
        }
        let proof = manifest.provenance.clone().ok_or_else(|| refuse(1635))?;
        derived.provenance = Some(proof.clone());
        if derived != manifest {
            return Err(refuse(1635));
        }
        let body =
            norito::encode_canonical(&manifest.signature_payload()).map_err(|_| refuse(1635))?;
        proof
            .signature
            .verify(&proof.signer, &body)
            .map_err(|_| refuse(1635))?;
        Ok(Self {
            id: ContractArtifactId::new(original.dataspace_id, admitted.code_hash),
            code,
            manifest,
            signer: proof.signer,
        })
    }
}

/// What the validators decided for one stored program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::migration) enum Outcome {
    /// No address uses the program. Its bytes are kept.
    RetainedUnbound,
    /// Addresses use the program. Everything is kept and every call is refused.
    RetainedBoundRefused,
    /// Addresses use the program, and its author supplied this image.
    AuthorSupplied(Box<Supplied>),
}

/// Exactly one decision for every stored program that has a manifest.
pub(in crate::migration) type Outcomes = BTreeMap<ContractArtifactId, Outcome>;

/// The five tables of one World. In the source, account identifiers inside `bindings` and
/// `triggers` have already moved to the new form.
#[derive(Clone, Copy)]
pub(in crate::migration) struct Tables<'a> {
    /// `contract_code`
    pub(in crate::migration) codes: &'a str,
    /// `contract_manifests`
    pub(in crate::migration) manifests: &'a str,
    /// `contract_instances`
    pub(in crate::migration) instances: &'a str,
    /// `contract_subject_bindings`
    pub(in crate::migration) bindings: &'a str,
    /// `triggers`
    pub(in crate::migration) triggers: &'a str,
}

/// The same five tables for the successor.
pub(in crate::migration) struct Carried {
    pub(in crate::migration) codes: String,
    pub(in crate::migration) manifests: String,
    pub(in crate::migration) instances: String,
    pub(in crate::migration) bindings: String,
    pub(in crate::migration) triggers: String,
    pub(in crate::migration) summary: Summary,
}

/// Counts and commitments of one carry. It holds no account and no program bytes.
#[derive(Clone, Debug, PartialEq, Eq, norito::derive::JsonSerialize)]
pub(in crate::migration) struct Summary {
    /// Stored programs that go on. One without a manifest is not among them.
    pub(in crate::migration) originals: usize,
    /// Programs without an address.
    pub(in crate::migration) unbound: usize,
    /// Programs in use whose calls are refused.
    pub(in crate::migration) refused: usize,
    /// Programs in use that a supplied image replaces.
    pub(in crate::migration) supplied: usize,
    /// Contract addresses, active or suspended.
    pub(in crate::migration) addresses: usize,
    /// Manifest rows whose signature no longer covers the row, because a trigger in the row
    /// held an account identifier in the old form.
    pub(in crate::migration) detached_manifests: usize,
    /// Triggers that call a refused program. A data trigger among them rejects every
    /// transaction that fires it.
    pub(in crate::migration) blocking_triggers: Vec<BlockingTrigger>,
    /// Commitment to every decision and to the five tables.
    pub(in crate::migration) sha256: String,
}

/// One trigger that will reject the transaction that fires it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, norito::derive::JsonSerialize)]
pub(in crate::migration) struct BlockingTrigger {
    /// Trigger identifier.
    pub(in crate::migration) trigger: String,
    /// Store of the trigger. It says what fires the trigger.
    pub(in crate::migration) store: String,
    /// Address of the refused contract.
    pub(in crate::migration) address: String,
    /// Entrypoint that the trigger calls.
    pub(in crate::migration) entrypoint: String,
}

/// One table with its current rows and the rows that restore the previous block.
struct Views<K, V> {
    undo: BTreeMap<K, Option<V>>,
    current: BTreeMap<K, V>,
}

impl<K: Ord + Clone, V: Clone> Views<K, V> {
    /// True if the row existed before the newest block.
    fn had(&self, key: &K) -> bool {
        self.undo
            .get(key)
            .map_or_else(|| self.current.contains_key(key), Option::is_some)
    }

    /// The rows before the newest block.
    fn prior(&self) -> BTreeMap<K, V> {
        let mut view = self.current.clone();
        for (key, row) in &self.undo {
            if let Some(row) = row {
                view.insert(key.clone(), row.clone());
            } else {
                view.remove(key);
            }
        }
        view
    }
}

fn read(raw: &str) -> Checked<Views<ContractArtifactId, String>> {
    let mut undo = BTreeMap::new();
    let mut current = BTreeMap::new();
    storage(raw, |side, key: ContractArtifactId, row| {
        let row = row.map(str::to_owned);
        match (side, &row) {
            (Side::Undo, _) => {
                undo.insert(key, row.clone());
            }
            (Side::Current, Some(text)) => {
                current.insert(key, text.clone());
            }
            (Side::Current, None) => return Err(1630),
        }
        Ok((key, row))
    })?;
    Ok(Views { undo, current })
}

/// A row of `contract_code` that stays in the archive, because its program has no manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::migration) struct Unpublished {
    /// The key and the row exactly as the old text has them.
    pub(in crate::migration) key: String,
    pub(in crate::migration) row: String,
    /// The row that the newest block ended.
    pub(in crate::migration) undo: bool,
}

/// The programs of the old State that have no manifest.
///
/// Any account of the old network could store a program for the fee alone, and only a holder of
/// one permission could remove it. No address can use such a program: the old release looked for
/// the manifest before it bound an address, and it never removed a manifest. So the program does
/// nothing, and nobody but its author could say what it is for. The conversion leaves out exactly
/// these rows, with this function.
///
/// The present image decides for both images. If the newest block brought the manifest, the
/// program goes on, although the image before that block has the program alone.
///
/// # Errors
///
/// Refuses a table in another form.
pub(in crate::migration) fn without_manifest(
    codes: &str,
    manifests: &str,
) -> Refusable<Vec<Unpublished>> {
    let left = leave_out(&mut read(codes)?, &read(manifests)?);
    let row = |(program, undo, row): (ContractArtifactId, bool, String)| Unpublished {
        // The old key is a word and a number in hexadecimal signs. JSON escapes nothing in it.
        key: format!(
            "{}|{}",
            program.dataspace_id.as_u64(),
            hex::encode(program.code_hash.as_ref())
        ),
        row,
        undo,
    };
    Ok(left.into_iter().map(row).collect())
}

/// Take the programs without a manifest out of both images. One entry for each row of the text.
fn leave_out(
    codes: &mut Views<ContractArtifactId, String>,
    manifests: &Views<ContractArtifactId, String>,
) -> Vec<(ContractArtifactId, bool, String)> {
    let mut left = Vec::new();
    codes.undo.retain(|program, row| {
        let stays = manifests.current.contains_key(program);
        if !stays && let Some(row) = row.take() {
            left.push((*program, true, row));
        }
        stays
    });
    codes.current.retain(|program, row| {
        let stays = manifests.current.contains_key(program);
        if !stays {
            left.push((*program, false, std::mem::take(row)));
        }
        stays
    });
    left
}

/// Require a known old format of every program that goes on, in both images. An unknown one
/// refuses the whole cut, because nobody has decided what later upgrades of that program may do.
fn stamps(
    codes: &Views<ContractArtifactId, String>,
) -> Refusable<BTreeMap<ContractArtifactId, Hash>> {
    let before = codes
        .undo
        .iter()
        .filter_map(|(key, row)| row.as_ref().map(|row| (key, row)));
    let mut found = BTreeMap::new();
    for (key, row) in codes.current.iter().chain(before) {
        let code: Vec<u8> = canonical(row, 1271).map_err(about(*key))?;
        found.insert(*key, identity(*key, &code).map_err(about(*key))?);
    }
    Ok(found)
}

/// ABI stamps of the predecessor, each with the only header length that carried it.
/// `iroha_core::runtime::retired_host_profile` names the same three for the owner's rebind.
const STAMPS: [(usize, &str); 3] = [
    (
        49,
        "7531b45dd9d79aabc3a0f64ab30a053af847dfe248078cff839ab2e14e3261a7",
    ),
    (
        49,
        "cd18f9400b814b2b00724f6d3a077ef34a838c4b5be3f5f1c0663f45ec8ebc19",
    ),
    (
        48,
        "bdd5188fba28f664a4c672746934450ef1aa4a2e53fe3f3a5433ea0ff73dd849",
    ),
];

// Check the content address, the header and the embedded interface. This cannot register
// an ABI with the VM and admits no execution.
fn identity(key: ContractArtifactId, code: &[u8]) -> Checked<Hash> {
    if code.len() < 58
        || code.get(..6) != Some(b"IVM\0\x01\x01")
        || contract_code_hash(code) != key.code_hash
    {
        return Err(1271);
    }
    for (header, pin) in STAMPS {
        let abi = &code[header - 32..header];
        if hex::encode(abi) != pin {
            continue;
        }
        if code[header - 33] != 1 || &code[header..header + 4] != b"CNTR" {
            return Err(1272);
        }
        let length = code[header + 4..header + 8]
            .try_into()
            .map_err(|_| 1272u32)?;
        let length = u32::from_le_bytes(length) as usize;
        if length <= 40
            || length >= code.len() - (header + 8)
            || &code[header + 8..header + 12] != b"NRT0"
        {
            return Err(1272);
        }
        return Ok(Hash::prehashed(abi.try_into().map_err(|_| 1272u32)?));
    }
    Err(1272)
}

/// A row of one contract address, with the position of each program hash in it.
#[derive(Clone, Copy)]
struct Held {
    active: Option<ContractArtifactId>,
    retained: Option<ContractArtifactId>,
}

type Spans = Vec<(ContractArtifactId, Range<usize>)>;

/// Visit each row of a table that is keyed by contract address.
fn rows(
    raw: &str,
    mut visit: impl FnMut(Side, ContractAddress, Option<Range<usize>>) -> Checked<()>,
) -> Checked<()> {
    if raw.len() > LIMIT {
        return Err(920);
    }
    let top = fields(raw, 0..raw.len())?;
    if top.len() != 2 {
        return Err(1277);
    }
    for (side, name) in [(Side::Undo, "revert"), (Side::Current, "blocks")] {
        for (key, span) in fields(raw, member(&top, name)?)? {
            let address: ContractAddress = key.parse().map_err(|_| 1277u32)?;
            if address.as_ref() != key.as_str() {
                return Err(1277);
            }
            let span = match side {
                Side::Current => Some(span),
                Side::Undo if &raw[span.clone()] == "null" => None,
                Side::Undo => {
                    let wrapper = fields(raw, span)?;
                    if wrapper.len() != 1 {
                        return Err(1277);
                    }
                    Some(member(&wrapper, "value")?)
                }
            };
            visit(side, address, span)?;
        }
    }
    Ok(())
}

fn keep<V>(
    views: &mut Views<ContractAddress, V>,
    side: Side,
    key: ContractAddress,
    row: Option<V>,
) {
    match (side, row) {
        (Side::Undo, row) => {
            views.undo.insert(key, row);
        }
        (Side::Current, Some(row)) => {
            views.current.insert(key, row);
        }
        (Side::Current, None) => {}
    }
}

fn empty<V>() -> Views<ContractAddress, V> {
    Views {
        undo: BTreeMap::new(),
        current: BTreeMap::new(),
    }
}

/// Active programs by address, with the position of each hash.
fn instances(raw: &str) -> Checked<(Views<ContractAddress, ContractArtifactId>, Spans)> {
    let mut views = empty();
    let mut spans = Spans::new();
    rows(raw, |side, address, span| {
        let row = span
            .map(|span| {
                let code: Hash = canonical(&raw[span.clone()], 1277)?;
                let id = ContractArtifactId::for_address(&address, code).map_err(|_| 1277u32)?;
                spans.push((id, span));
                Ok::<_, u32>(id)
            })
            .transpose()?;
        keep(&mut views, side, address, row);
        Ok(())
    })?;
    Ok((views, spans))
}

/// Lifecycle records by address, with the position of each hash.
fn lifecycles(raw: &str) -> Checked<(Views<ContractAddress, Held>, Spans)> {
    let mut views = empty();
    let mut spans = Spans::new();
    rows(raw, |side, address, span| {
        let row = span
            .map(|span| {
                let row = fields(raw, span)?;
                let lifecycle = member(&row, "lifecycle")?;
                let typed: ContractLifecycleControlV1 = canonical(&raw[lifecycle.clone()], 1632)?;
                typed.validate().map_err(|_| 1632u32)?;
                let positions = fields(raw, lifecycle)?;
                let mut held = |name: &str, code: Option<Hash>| {
                    code.map(|code| {
                        let id =
                            ContractArtifactId::for_address(&address, code).map_err(|_| 1632u32)?;
                        spans.push((id, member(&positions, name)?));
                        Ok::<_, u32>(id)
                    })
                    .transpose()
                };
                Ok::<_, u32>(Held {
                    active: held("active_code_hash", typed.active_code_hash)?,
                    retained: held("retained_code_hash", typed.retained_code_hash)?,
                })
            })
            .transpose()?;
        keep(&mut views, side, address, row);
        Ok(())
    })?;
    Ok((views, spans))
}

/// The two address tables must agree, and `check` must accept every program that they name.
fn bound(
    active: &BTreeMap<ContractAddress, ContractArtifactId>,
    held: &BTreeMap<ContractAddress, Held>,
    check: impl Fn(&ContractArtifactId) -> Checked<()>,
) -> Refusable<BTreeSet<ContractArtifactId>> {
    let named: BTreeMap<_, _> = held
        .iter()
        .filter_map(|(address, row)| row.active.map(|id| (address, id)))
        .collect();
    if !named.into_iter().eq(active.iter().map(|(a, id)| (a, *id))) {
        return Err(1278.into());
    }
    let mut used = BTreeSet::new();
    for id in held
        .values()
        .flat_map(|row| [row.active, row.retained])
        .flatten()
    {
        check(&id).map_err(about(id))?;
        used.insert(id);
    }
    Ok(used)
}

struct Source {
    /// The programs that have a manifest.
    codes: Views<ContractArtifactId, String>,
    manifests: Views<ContractArtifactId, String>,
    abis: BTreeMap<ContractArtifactId, Hash>,
    used: BTreeSet<ContractArtifactId>,
    addresses: usize,
    instance_spans: Spans,
    lifecycle_spans: Spans,
}

fn inspect(codes: &str, manifests: &str, active: &str, bindings: &str) -> Refusable<Source> {
    let (mut codes, manifests) = (read(codes)?, read(manifests)?);
    let left: BTreeSet<_> = leave_out(&mut codes, &manifests)
        .into_iter()
        .map(|(program, ..)| program)
        .collect();
    if let Some(program) = manifests
        .current
        .keys()
        .find(|program| !codes.current.contains_key(*program))
    {
        return Err(about(*program)(1273));
    }
    let abis = stamps(&codes)?;
    let (active, instance_spans) = instances(active)?;
    let (held, lifecycle_spans) = lifecycles(bindings)?;
    // 1279: the program is stored, but it has no manifest.
    let known = |id: &ContractArtifactId, stored: bool| {
        if stored {
            Ok(())
        } else if left.contains(id) {
            Err(1279)
        } else {
            Err(1278)
        }
    };
    bound(&active.prior(), &held.prior(), |id| {
        known(id, codes.had(id))
    })?;
    let used = bound(&active.current, &held.current, |id| {
        known(id, codes.current.contains_key(id))
    })?;
    Ok(Source {
        codes,
        manifests,
        abis,
        used,
        addresses: held.current.len(),
        instance_spans,
        lifecycle_spans,
    })
}

/// The decision without any supplied image: keep every program and refuse every call. A program
/// without a manifest gets no decision.
pub(in crate::migration) fn retain_all(
    codes: &str,
    manifests: &str,
    instances: &str,
    bindings: &str,
) -> Refusable<Outcomes> {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = inspect(codes, manifests, instances, bindings)?;
    Ok(source
        .codes
        .current
        .keys()
        .map(|id| {
            let outcome = if source.used.contains(id) {
                Outcome::RetainedBoundRefused
            } else {
                Outcome::RetainedUnbound
            };
            (*id, outcome)
        })
        .collect())
}

type Replaced<'a> = BTreeMap<ContractArtifactId, &'a Supplied>;

/// Require one possible decision for every program with a manifest and no other decision.
fn plan<'a>(source: &Source, outcomes: &'a Outcomes) -> Refusable<Replaced<'a>> {
    for id in source.codes.current.keys() {
        if !outcomes.contains_key(id) {
            return Err(about(*id)(1631));
        }
    }
    let mut supplied = Replaced::new();
    for (id, outcome) in outcomes {
        let refuse = about(*id);
        if !source.codes.current.contains_key(id) {
            return Err(refuse(1631));
        }
        match (outcome, source.used.contains(id)) {
            (Outcome::RetainedUnbound, false) | (Outcome::RetainedBoundRefused, true) => {}
            (Outcome::AuthorSupplied(image), true) => {
                if image.id.dataspace_id != id.dataspace_id || source.abis.contains_key(&image.id) {
                    return Err(refuse(1636));
                }
                supplied.insert(*id, image);
            }
            _ => return Err(refuse(1633)),
        }
    }
    Ok(supplied)
}

struct Metadata {
    rows: Views<ContractArtifactId, String>,
    signers: BTreeMap<ContractArtifactId, PublicKey>,
    detached: usize,
}

/// Verify the author's signature over every source manifest, also where an image replaces
/// it, and derive the rows that the current types can read.
fn metadata(source: &Source, addresses: &Addresses) -> Refusable<Metadata> {
    let Views { undo, current } = &source.manifests;
    let view = |key: &ContractArtifactId, row: &str| {
        let abi = source.abis.get(key).ok_or_else(|| about(*key)(1273))?;
        manifest::inspect_metadata(row, *key, *abi, addresses).map_err(about(*key))
    };
    let mut rows = Views {
        undo: BTreeMap::new(),
        current: BTreeMap::new(),
    };
    let mut signers = BTreeMap::new();
    let mut detached = 0;
    for (key, row) in current {
        let (text, changed, _, signer) = view(key, row)?;
        detached += usize::from(changed);
        signers.insert(*key, signer);
        rows.current.insert(*key, text);
    }
    for (key, row) in undo {
        let row = row
            .as_ref()
            .map(|row| view(key, row).map(|(text, ..)| text))
            .transpose()?;
        rows.undo.insert(*key, row);
    }
    Ok(Metadata {
        rows,
        signers,
        detached,
    })
}

/// Put each supplied image in the place of its originals and keep every other row.
/// Originals that share one image leave a single row.
fn install(
    rows: &Views<ContractArtifactId, String>,
    supplied: &Replaced<'_>,
    text: impl Fn(&Supplied) -> Checked<String>,
) -> Refusable<String> {
    let mut current = BTreeMap::new();
    let mut undo = BTreeMap::new();
    for (id, row) in &rows.current {
        if !supplied.contains_key(id) {
            current.insert(*id, Some(row.clone()));
        }
    }
    for (id, row) in &rows.undo {
        if !supplied.contains_key(id) {
            undo.insert(*id, row.clone());
        }
    }
    let mut earlier = BTreeSet::new();
    for (original, image) in supplied {
        let row = Some(text(image).map_err(about(*original))?);
        if let Some(other) = current.insert(image.id, row.clone())
            && other != row
        {
            return Err(about(*original)(1637));
        }
        if rows.had(original) {
            earlier.insert(image.id);
        }
    }
    for image in supplied.values() {
        if !earlier.contains(&image.id) {
            undo.insert(image.id, None);
        }
    }
    let mut out = String::new();
    write_image(&mut out, Side::Undo, undo)?;
    write_image(&mut out, Side::Current, current)?;
    Ok(out)
}

/// Rename the programs at these positions and keep every other byte of the table.
fn rename(raw: &str, spans: &Spans, supplied: &Replaced<'_>) -> Refusable<String> {
    let mut edits = Vec::new();
    for (id, span) in spans {
        if let Some(image) = supplied.get(id) {
            let name = json::to_json(&image.id.code_hash).map_err(|_| about(*id)(1638))?;
            edits.push((span.clone(), name));
        }
    }
    let out = triggers::splice(raw, edits)?;
    gone(&out, supplied)?;
    Ok(out)
}

/// No address or trigger may still name a program that a supplied image replaced.
fn gone(raw: &str, supplied: &Replaced<'_>) -> Refusable<()> {
    if supplied.is_empty() {
        return Ok(());
    }
    let text = raw.to_ascii_lowercase();
    for id in supplied.keys() {
        if text.contains(&hex::encode(id.code_hash.as_ref())) {
            return Err(about(*id)(1639));
        }
    }
    Ok(())
}

/// List the triggers that call a refused program. A data trigger among them rejects every
/// transaction that fires it, so the validators must see this list with their decision.
///
/// `raw` may be the trigger table of the source or of the successor.
pub(in crate::migration) fn blocking_triggers(
    raw: &str,
    outcomes: &Outcomes,
) -> Refusable<Vec<BlockingTrigger>> {
    // The review of the decision calls this too, on a thread that may have entered no network.
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut blocking = Vec::new();
    for call in triggers::calls(raw)?
        .into_iter()
        .filter(|call| call.current)
    {
        let called = &call.invocation;
        let id =
            ContractArtifactId::for_address(&called.contract_address, called.expected_code_hash)
                .map_err(|_| 1640u32)?;
        if outcomes.get(&id) == Some(&Outcome::RetainedBoundRefused) {
            blocking.push(BlockingTrigger {
                trigger: call.id,
                store: call.store.to_owned(),
                address: called.contract_address.to_string(),
                entrypoint: called.entrypoint.clone(),
            });
        }
    }
    blocking.sort();
    Ok(blocking)
}

/// Carry the triggers. None is added, removed or disabled.
fn callers(raw: &str, supplied: &Replaced<'_>) -> Refusable<String> {
    let mut edits = BTreeMap::new();
    for call in triggers::calls(raw)? {
        let invocation = &call.invocation;
        let old = invocation.expected_code_hash;
        let id = ContractArtifactId::for_address(&invocation.contract_address, old)
            .map_err(|_| 1640u32)?;
        let refuse = about(id);
        let Some(image) = supplied.get(&id) else {
            continue;
        };
        // A call inside a batch is part of an encoded frame. Nobody has reviewed how to
        // rename it, so refuse instead of leaving a dead hash in it.
        let expected = call.expected.ok_or_else(|| refuse(1641))?;
        let callable = image
            .manifest
            .entrypoints
            .iter()
            .flatten()
            .any(|entry| entry.name == invocation.entrypoint);
        if !callable {
            return Err(refuse(1642));
        }
        let new = image.id.code_hash;
        edits.insert(
            expected.start,
            (expected, json::to_json(&new).map_err(|_| refuse(1640))?),
        );
        if let Some(span) = call.recorded {
            let recorded: String = canonical(&raw[span.clone()], 1640).map_err(&refuse)?;
            if recorded != hex::encode(old.as_ref()) {
                return Err(refuse(1640));
            }
            let text = json::to_json(&hex::encode(new.as_ref())).map_err(|_| refuse(1640))?;
            edits.insert(span.start, (span, text));
        }
    }
    let out = triggers::splice(raw, edits.into_values().collect())?;
    gone(&out, supplied)?;
    triggers::readable(&out)?;
    Ok(out)
}

/// Build the successor's contract tables from the authenticated source and one decision
/// for every stored program that has a manifest. A decision that cannot be realized exactly is
/// refused.
pub(in crate::migration) fn carry(
    source: Tables<'_>,
    addresses: &Addresses,
    outcomes: &Outcomes,
) -> Refusable<Carried> {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let own = inspect(
        source.codes,
        source.manifests,
        source.instances,
        source.bindings,
    )?;
    let supplied = plan(&own, outcomes)?;
    let metadata = metadata(&own, addresses)?;
    for (original, image) in &supplied {
        if metadata.signers.get(original) != Some(&image.signer) {
            return Err(about(*original)(1643));
        }
    }
    let codes = install(&own.codes, &supplied, |image| {
        json::to_json_bounded(&image.code, LIMIT).map_err(|_| 1638)
    })?;
    let manifests = install(&metadata.rows, &supplied, |image| {
        json::to_json_bounded(&image.manifest, LIMIT).map_err(|_| 1638)
    })?;
    // Read both tables once more under the native keys.
    for table in [&codes, &manifests] {
        read(table)?;
    }
    let instances = rename(source.instances, &own.instance_spans, &supplied)?;
    let bindings = rename(source.bindings, &own.lifecycle_spans, &supplied)?;
    let blocking_triggers = blocking_triggers(source.triggers, outcomes)?;
    let triggers = callers(source.triggers, &supplied)?;
    let mut seal = Sha256::new();
    seal.update(b"iroha:taira:contract-carry:v1\0");
    for (id, outcome) in outcomes {
        let (tag, target) = match outcome {
            Outcome::RetainedUnbound => (0u8, id),
            Outcome::RetainedBoundRefused => (1, id),
            Outcome::AuthorSupplied(image) => (2, &image.id),
        };
        seal.update(id.dataspace_id.as_u64().to_le_bytes());
        seal.update(id.code_hash.as_ref());
        seal.update([tag]);
        seal.update(target.code_hash.as_ref());
    }
    for table in [&codes, &manifests, &instances, &bindings, &triggers] {
        seal.update(hash(table.as_bytes()));
    }
    Ok(Carried {
        summary: Summary {
            originals: outcomes.len(),
            unbound: outcomes.len() - own.used.len(),
            refused: own.used.len() - supplied.len(),
            supplied: supplied.len(),
            addresses: own.addresses,
            detached_manifests: metadata.detached,
            blocking_triggers,
            sha256: hex::encode(seal.finalize()),
        },
        codes,
        manifests,
        instances,
        bindings,
        triggers,
    })
}

/// Require that a World holds exactly the carried rows after its first block.
///
/// That block contains no contract, lifecycle or trigger change, so its undo rows are empty.
pub(in crate::migration) fn verify(carried: &Carried, target: Tables<'_>) -> Checked<()> {
    let same = |own: &str, given: &str| -> Checked<()> {
        let (own_rows, rows) = (fields(own, 0..own.len())?, fields(given, 0..given.len())?);
        if rows.len() != 2
            || given[member(&rows, "blocks")?] != own[member(&own_rows, "blocks")?]
            || &given[member(&rows, "revert")?] != "{}"
        {
            return Err(1644);
        }
        Ok(())
    };
    for (own, given) in [
        (&carried.codes, target.codes),
        (&carried.manifests, target.manifests),
        (&carried.instances, target.instances),
        (&carried.bindings, target.bindings),
    ] {
        same(own, given)?;
    }
    let own = fields(&carried.triggers, 0..carried.triggers.len())?;
    let given = fields(target.triggers, 0..target.triggers.len())?;
    if !own.keys().eq(given.keys()) {
        return Err(1644);
    }
    for (store, span) in own {
        same(
            &carried.triggers[span],
            &target.triggers[member(&given, &store)?],
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "carry/tests.rs"]
mod tests;
