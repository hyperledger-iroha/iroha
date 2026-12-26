//! Kaigi membership from certified, exact Global State rows.
//!
//! The application supplies the latest independently verified block and a trusted
//! selected schema. Each read authenticates that cut only. Track current finality
//! externally and revoke all sessions on loss of fresh evidence, including any
//! failed or cancelled refresh. A signed request alone does not authenticate State.
//!
//! For the host and for members, a read is one request for the call's header while nobody comes or
//! goes. Within one instance an epoch names one exact roster (`specs/kaigi_sessions.md`), so a
//! verified header with the epoch of the roster in force proves that roster for the new block. The
//! right to read the pages ends with the seat, which is a change of the roster as well.
//!
//! Any other reader has a grant, which can end while the roster stays the same. So it asks for the
//! pages in every read. That covers auditors, and members whose account got another ID since they
//! joined.
//!
//! A read that needs pages asks for the header, and for the pages that the latest header counted,
//! in one request. The very first read asks for the first page. Another request at the same block
//! follows only if the header turns out to count other pages, or if the reader first learns from
//! it that the roster changed. A page that is missing, cut short or from another block fails the
//! read.
//!
//! No read grant is needed. The node opens the rows of a call to the people they are about: the
//! host reads everything, a member reads the header, the roster and its own seat and deposit, and
//! somebody who may join reads the header. That ends when the host evicts the member. Both
//! privacy modes work, and members may have been rekeyed or be multisig accounts. The reader's
//! own account needs a single key, because one key signs the request.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use super::{KaigiMediaError, KaigiMediaRoster, KaigiMediaView};
use crate::client::AccountClient;
use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountId,
    kaigi::{
        KaigiId,
        session::{
            KAIGI_ROSTER_MAX_PAGES_V1, KaigiCallV1, KaigiDepositV1, KaigiRosterPageKeyV1,
            KaigiRosterPageV1, KaigiSeatKeyV1, KaigiSeatV1,
        },
    },
    sumeragi_finality::{
        MAX_STATE_PROOF_ROWS_V1, SelectedStateSchemaV1, VerifiedSumeragiBlock,
        keyed_schema::TableDescriptor, keyed_state::StateKeyV1,
    },
};
use norito::{
    NoritoSchema,
    codec::{Decode, Encode},
};
// The runtime's clock, which tests can pause.
use tokio::time::Instant;

const CALLS: &str = "world.kaigi_calls";
const PAGES: &str = "world.kaigi_roster_pages";
const SEATS: &str = "world.kaigi_seats";
const DEPOSITS: &str = "world.kaigi_deposits";
/// How long the previous view serves while the next read is under way. An evicted member stays
/// among the listeners for no longer than this after the first read that could have shown it.
pub(super) const READ_TIME: Duration = Duration::from_secs(10);
// The header and all pages of the largest room fit one request.
const _: () = assert!(KAIGI_ROSTER_MAX_PAGES_V1 < MAX_STATE_PROOF_ROWS_V1);

/// Why a certified membership snapshot is unavailable.
#[derive(Debug, thiserror::Error)]
pub enum CertifiedRosterError {
    /// The exact signed row request failed, including a permission or current-tip refusal.
    #[error("Kaigi State read failed")]
    Read(#[source] Box<crate::Error>),
    /// The certified block belongs to another scope, network or chain.
    #[error("Kaigi finality scope mismatch")]
    Scope,
    /// The supplied decision rolls back the reader's trusted cut or conflicts with it.
    #[error("stale or conflicting Kaigi finality")]
    Stale,
    /// The selected tables do not have the required canonical storage layouts.
    #[error("unsupported Kaigi State schema")]
    Schema,
    /// A row did not verify against the exact requested position and certified root.
    #[error("invalid Kaigi State proof")]
    Proof(#[from] iroha_data_model::sumeragi_finality::FinalityError),
    /// The call or one of its rows was missing, malformed, or inconsistent with the others.
    #[error("invalid Kaigi call record")]
    Record,
    /// No successful refresh is available.
    #[error("Kaigi membership requires a fresh certified read")]
    Unavailable,
    /// The authenticated record is inactive or unsuitable for this media session.
    #[error(transparent)]
    Media(#[from] KaigiMediaError),
}

type Result<T> = std::result::Result<T, CertifiedRosterError>;

struct Cut {
    height: u64,
    context: Hash,
    ledger_ms: u64,
}

/// The verified rows of one cut.
pub(super) struct Snapshot {
    call: KaigiCallV1,
    /// Shared with the earlier snapshots that proved the same epoch.
    roster: Arc<KaigiMediaRoster>,
}

/// Holds the previous view open while a read is under way. Dropping it ends the view.
pub(super) struct ReadGuard(Arc<()>);

#[derive(Clone)]
struct Reading {
    guard: Weak<()>,
    until: Instant,
}

/// What the reader stands on now.
#[derive(Clone, Default)]
struct Standing {
    current: Option<Arc<Snapshot>>,
    ledger_ms: u64,
    reading: Option<Reading>,
}

impl Standing {
    /// Whether the read that would replace the current snapshot was given up.
    fn abandoned(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.guard.strong_count() == 0)
    }

    fn snapshot(&self) -> Result<&Snapshot> {
        let late = self
            .reading
            .as_ref()
            .is_some_and(|reading| Instant::now() >= reading.until);
        self.current
            .as_deref()
            .filter(|_| !late && !self.abandoned())
            .ok_or(CertifiedRosterError::Unavailable)
    }

    fn view(&self) -> Result<KaigiMediaView<'_>> {
        Ok(self.snapshot()?.roster.at(self.ledger_ms))
    }
}

/// The view of a [`CertifiedKaigiMediaRoster`] for other tasks, such as one that asks for
/// transport tickets. It always shows what the reader shows, and nothing once the reader is gone.
#[derive(Clone)]
pub struct KaigiMembership(Arc<Mutex<Standing>>);

impl KaigiMembership {
    /// Use the reader's present view.
    ///
    /// # Errors
    /// As [`CertifiedKaigiMediaRoster::view`].
    pub fn with<R>(&self, read: impl FnOnce(KaigiMediaView<'_>) -> R) -> Result<R> {
        let standing = self.lock().clone();
        standing.view().map(read)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Standing> {
        // Every write replaces the whole value.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A reader bound to one account client, network and call.
///
/// Use a single reader per local endpoint and call. Offers, sessions and group links are bound to
/// that reader. A failed or cancelled read and a different reader end them all, even if the same
/// members return. A change of membership ends offers, sessions and group keys, and
/// [`super::group::KaigiGroupPublisher::rekey`] continues the links that still hold.
/// Restore the trusted finality checkpoint independently after process restart.
pub struct CertifiedKaigiMediaRoster {
    rows: CallRows,
    latest: Option<Cut>,
    standing: Standing,
    shared: KaigiMembership,
}

impl Drop for CertifiedKaigiMediaRoster {
    fn drop(&mut self) {
        *self.shared.lock() = Standing::default();
    }
}

impl CertifiedKaigiMediaRoster {
    /// Bind the reader to the client's network and chain without performing I/O.
    #[must_use]
    pub fn new(client: &AccountClient, call: KaigiId) -> Self {
        Self {
            rows: CallRows {
                client: client.clone(),
                call,
                outline: Arc::default(),
            },
            latest: None,
            standing: Standing::default(),
            shared: KaigiMembership(Arc::default()),
        }
    }

    /// Authenticate the call and its complete roster at one certified cut.
    ///
    /// Supply an independently authenticated current Global block and the pinned
    /// keyed State schema for that block. Torii must serve every batch at this
    /// height. On a tip change, refresh against the new verified block.
    /// [`super::live::KaigiLive`] does both without stopping the media.
    ///
    /// # Errors
    /// Fails on rollback, scope, schema or proof mismatch, unavailable rows, an
    /// inconsistent roster, or a call outside its active interval. A failed or
    /// dropped read ends the previous view.
    pub async fn refresh(
        &mut self,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
    ) -> Result<KaigiMediaView<'_>> {
        // Returning early or dropping the future drops the guard, and with it the previous view.
        let guard = self.begin(Instant::now());
        self.advance(block)?;
        let read = self.next_read().snapshot(block, schema).await;
        self.finish(&guard, read)
    }

    /// Announce a read of a block that arrived at `since`. The previous view serves for
    /// [`READ_TIME`] at most from then on. Announcing a read again does not extend that.
    pub(super) fn begin(&mut self, since: Instant) -> ReadGuard {
        let guard = ReadGuard(Arc::new(()));
        if self.standing.abandoned() {
            self.standing.current = None;
            self.standing.reading = None;
        }
        let until = self
            .standing
            .reading
            .as_ref()
            .map_or(since + READ_TIME, |reading| reading.until);
        self.standing.reading = Some(Reading {
            guard: Arc::downgrade(&guard.0),
            until,
        });
        self.publish();
        guard
    }

    /// Whether the previous view still serves the read under way.
    pub(super) fn in_time(&self) -> bool {
        self.standing.snapshot().is_ok()
    }

    /// Accept a newer block as the clock and as the lower bound for every later read.
    ///
    /// Finality advances even if the row read fails or gets cancelled.
    pub(super) fn advance(&mut self, block: &VerifiedSumeragiBlock) -> Result<()> {
        self.rows.scope(block)?;
        let cut = Cut {
            height: block.height(),
            context: block.context_id(),
            ledger_ms: block.header().creation_time_ms,
        };
        if self.latest.as_ref().is_some_and(|prior| {
            cut.height < prior.height
                || cut.ledger_ms < prior.ledger_ms
                || (cut.height == prior.height && cut.context != prior.context)
        }) {
            return Err(CertifiedRosterError::Stale);
        }
        self.standing.ledger_ms = cut.ledger_ms;
        self.latest = Some(cut);
        self.publish();
        Ok(())
    }

    /// Replace the view by the outcome of the announced read. A failure ends it.
    ///
    /// Only a verified read whose guard lived throughout, and that came before the view ran out,
    /// carries the series forward.
    pub(super) fn finish(
        &mut self,
        guard: &ReadGuard,
        read: Result<Snapshot>,
    ) -> Result<KaigiMediaView<'_>> {
        // A view that has ended ends its keys with it, even if this read succeeds in the end.
        let served = self.in_time();
        let previous = self.standing.current.take().filter(|_| served);
        let announced = self
            .standing
            .reading
            .take()
            .is_some_and(|reading| std::ptr::eq(reading.guard.as_ptr(), Arc::as_ptr(&guard.0)));
        let read = if announced {
            read
        } else {
            read.and(Err(CertifiedRosterError::Unavailable))
        };
        let result = read.map(|mut snapshot| {
            let series = previous
                .and_then(|previous| previous.roster.continuity.clone())
                .unwrap_or_default();
            let own = snapshot.roster.continuity.as_ref();
            if own.is_none_or(|own| !Arc::ptr_eq(own, &series)) {
                // A roster that outlived its view is copied here, so that its keys end all the same.
                Arc::make_mut(&mut snapshot.roster).continuity = Some(series);
            }
            self.standing.current = Some(Arc::new(snapshot));
        });
        self.publish();
        result.and_then(|()| self.view())
    }

    fn publish(&self) {
        *self.shared.lock() = self.standing.clone();
    }

    /// Borrow a view at the authenticated block time, without overriding the clock.
    ///
    /// # Errors
    /// Fails before the first successful refresh or after a failed refresh.
    pub fn view(&self) -> Result<KaigiMediaView<'_>> {
        self.standing.view()
    }

    /// This reader's view, for use in other tasks.
    #[must_use]
    pub fn membership(&self) -> KaigiMembership {
        self.shared.clone()
    }

    /// The call's header from the latest successful refresh: tariff, limits, title and route.
    ///
    /// # Errors
    /// Fails before the first successful refresh or after a failed refresh.
    pub fn call(&self) -> Result<&KaigiCallV1> {
        self.standing.snapshot().map(|snapshot| &snapshot.call)
    }

    /// The next read of the call and its roster, which can build on the present view.
    pub(super) fn next_read(&self) -> RosterRead {
        let reader = self.rows.client.authority();
        let known = self.standing.current.clone().filter(|current| {
            // Only a seat ties the right to read the pages to the roster itself.
            self.in_time() && current.roster.members.contains_key(reader)
        });
        RosterRead {
            rows: self.rows.clone(),
            known,
        }
    }

    /// Read a member's deposit. Members can read their own, and the host all of them.
    ///
    /// Returns `None` if there is certainly no open deposit. The media view stays as it is.
    ///
    /// # Errors
    /// Fails like [`Self::refresh`]. A closed call is no error here.
    pub async fn deposit(
        &self,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
        payer: &AccountId,
    ) -> Result<Option<KaigiDepositV1>> {
        self.rows.scope(block)?;
        let key = self.rows.seat_key(payer);
        self.rows.row(block, schema, DEPOSITS, &key).await
    }

    /// Read what the ledger retains about one account in the call: its participation sequence and
    /// the host's admission decision. Accounts can read their own, and the host all of them.
    ///
    /// Returns `None` if there is certainly no such row. The media view stays as it is.
    ///
    /// # Errors
    /// Fails like [`Self::refresh`]. A closed call is no error here.
    pub async fn seat(
        &self,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
        owner: &AccountId,
    ) -> Result<Option<KaigiSeatV1>> {
        self.rows.scope(block)?;
        let key = self.rows.seat_key(owner);
        self.rows.row(block, schema, SEATS, &key).await
    }
}

/// What a verified header says about the roster.
#[derive(Clone, PartialEq, Eq)]
struct Outline {
    instance: Hash,
    epoch: u64,
    pages: Vec<u16>,
}

impl Outline {
    fn of(call: &KaigiCallV1) -> Self {
        Self {
            instance: call.instance,
            epoch: call.epoch,
            pages: call.pages.clone(),
        }
    }

    /// The pages that the header counts.
    fn counted(&self) -> BTreeSet<u16> {
        (0_u16..)
            .zip(&self.pages)
            .filter(|(_, seats)| **seats != 0)
            .map(|(page, _)| page)
            .collect()
    }
}

/// One read of the call and its roster. See the [module documentation](self) for its requests.
pub(super) struct RosterRead {
    rows: CallRows,
    /// The snapshot in force, if it seats the reader. Its roster stays good for as long as headers
    /// name its epoch.
    known: Option<Arc<Snapshot>>,
}

impl RosterRead {
    /// Read and verify the header of an open call and its complete roster.
    pub(super) async fn snapshot(
        &self,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
    ) -> Result<Snapshot> {
        let network = self.rows.scope(block)?;
        let mut asked = self.first_pages();
        let mut refusal = None;
        let mut read = self.rows.open_call(&network, block, schema, &asked).await;
        if !asked.is_empty()
            && let Err(error) = &read
            && is_refusal(error)
        {
            // Fewer accounts may read the pages than the header, and a closed call has no members.
            let pages = std::mem::take(&mut asked);
            let header = self.rows.open_call(&network, block, schema, &asked).await;
            let error = std::mem::replace(&mut read, header).err();
            refusal = error.map(|error| (pages, error));
        }
        let (call, mut pages) = read?;
        let outline = Outline::of(&call);
        if let Some(known) = &self.known
            && Outline::of(&known.call) == outline
        {
            let roster = Arc::clone(&known.roster);
            return Ok(Snapshot { call, roster });
        }
        let counted = outline.counted();
        if !counted.is_subset(&asked) {
            // A refusal stands, unless it can be about a page that the call does not have.
            if let Some((pages, error)) = refusal
                && pages.is_subset(&counted)
            {
                return Err(error);
            }
            // The same block proves the same header, so this answer has every page it counts.
            (_, pages) = self
                .rows
                .open_call(&network, block, schema, &counted)
                .await?;
        }
        let roster = KaigiMediaRoster::from_call(&network, &call, &pages)
            .map_err(|_| CertifiedRosterError::Record)?;
        Ok(Snapshot {
            call,
            roster: Arc::new(roster),
        })
    }

    /// The pages to ask for together with the header. There are none as long as the latest header
    /// belongs to the roster in force, because most blocks do not change it.
    fn first_pages(&self) -> BTreeSet<u16> {
        let latest = self.rows.latest_outline().clone();
        let known = self.known.as_ref().map(|known| Outline::of(&known.call));
        match latest {
            Some(latest) if known.as_ref() == Some(&latest) => BTreeSet::new(),
            Some(latest) => latest.counted(),
            None => BTreeSet::from([0]),
        }
    }
}

/// Exact, proven rows of one call.
#[derive(Clone)]
struct CallRows {
    client: AccountClient,
    call: KaigiId,
    /// From the latest verified header, also if its pages never came. It chooses what the next read
    /// asks for and proves nothing.
    outline: Arc<Mutex<Option<Outline>>>,
}

impl CallRows {
    fn seat_key(&self, owner: &AccountId) -> KaigiSeatKeyV1 {
        KaigiSeatKeyV1 {
            call: self.call.clone(),
            owner: owner.clone(),
        }
    }

    fn scope(&self, block: &VerifiedSumeragiBlock) -> Result<iroha_data_model::NetworkId> {
        let network = *self.client.network_id();
        block
            .verify_global_scope(network, self.client.chain_id().as_str())
            .map_err(|_| CertifiedRosterError::Scope)?;
        Ok(network)
    }

    fn latest_outline(&self) -> std::sync::MutexGuard<'_, Option<Outline>> {
        // Every write replaces the whole value.
        self.outline.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Read and verify the header of an open call together with these roster pages, in one request.
    /// A page that is certainly absent is left out.
    async fn open_call(
        &self,
        network: &iroha_data_model::NetworkId,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
        pages: &BTreeSet<u16>,
    ) -> Result<(KaigiCallV1, BTreeMap<u16, KaigiRosterPageV1>)> {
        check_table::<KaigiId, KaigiCallV1>(schema, CALLS)?;
        check_table::<KaigiRosterPageKeyV1, KaigiRosterPageV1>(schema, PAGES)?;
        // The proof needs the rows in key order, which is not the order of the page numbers.
        let numbers: BTreeMap<_, _> = pages
            .iter()
            .map(|page| {
                let key = KaigiRosterPageKeyV1 {
                    call: self.call.clone(),
                    page: *page,
                };
                (state_key(PAGES, &key), *page)
            })
            .collect();
        // The table of calls sorts before the table of pages.
        let mut keys = vec![state_key(CALLS, &self.call)];
        keys.extend(numbers.keys().cloned());
        let mut values = self.rows(block, schema, &keys).await?.into_iter();
        let header = values
            .next()
            .flatten()
            .ok_or(CertifiedRosterError::Record)?;
        let call: KaigiCallV1 = decode(&header)?;
        if call.id != self.call {
            return Err(CertifiedRosterError::Record);
        }
        call.check(network)
            .map_err(|_| CertifiedRosterError::Record)?;
        if !call.is_open_at(block.header().creation_time_ms) {
            return Err(KaigiMediaError::Inactive.into());
        }
        *self.latest_outline() = Some(Outline::of(&call));
        let pages = values
            .zip(numbers.into_values())
            .filter_map(|(value, page)| Some((page, value?)))
            .map(|(page, value)| Ok((page, decode(&value)?)))
            .collect::<Result<_>>()?;
        Ok((call, pages))
    }

    async fn row<K, V>(
        &self,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
        table: &'static str,
        key: &K,
    ) -> Result<Option<V>>
    where
        K: NoritoSchema + Encode + Sync,
        V: NoritoSchema + Decode,
    {
        check_table::<K, V>(schema, table)?;
        let mut values = self.rows(block, schema, &[state_key(table, key)]).await?;
        values
            .pop()
            .flatten()
            .map(|value| decode(&value))
            .transpose()
    }

    /// Read exact rows and verify each against the block, absent ones included.
    async fn rows(
        &self,
        block: &VerifiedSumeragiBlock,
        schema: &SelectedStateSchemaV1,
        keys: &[StateKeyV1],
    ) -> Result<Vec<Option<Vec<u8>>>> {
        let rows = self
            .client
            .state_rows(block.height(), keys)
            .await
            .map_err(|error| CertifiedRosterError::Read(Box::new(error)))?;
        rows.verify(block, schema, keys)?;
        Ok(rows.rows.into_iter().map(|row| row.value).collect())
    }
}

/// Whether the node knows the reader and does not let it read one of the rows.
fn is_refusal(error: &CertifiedRosterError) -> bool {
    matches!(error, CertifiedRosterError::Read(error) if error.http_status() == Some(403))
}

fn state_key(table: &'static str, key: &impl Encode) -> StateKeyV1 {
    StateKeyV1 {
        table: table.into(),
        key: key.encode(),
    }
}

fn decode<V: Decode>(value: &[u8]) -> Result<V> {
    norito::codec::decode_adaptive(value).map_err(|_| CertifiedRosterError::Record)
}

fn codec<T: NoritoSchema>() -> String {
    format!(
        "norito:{}@{}.{}.{}",
        norito::schema::identity::nominal_name::<T>(),
        norito::core::VERSION_MAJOR,
        norito::core::VERSION_MINOR,
        norito::core::default_encode_flags(),
    )
}

fn check_table<K: NoritoSchema, V: NoritoSchema>(
    schema: &SelectedStateSchemaV1,
    table: &'static str,
) -> Result<()> {
    let expected = TableDescriptor::table(table, codec::<K>(), codec::<V>());
    if schema
        .table(table)
        .is_none_or(|(_, actual)| actual != &expected)
    {
        return Err(CertifiedRosterError::Schema);
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
