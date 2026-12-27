//! Local, bounded export of present game session rows from the original keyed execution.
//! These files are untrusted until verified against an independently authenticated decision.

use std::{
    io,
    sync::{Arc, Weak, mpsc},
    thread,
    time::Duration,
};

use iroha_allocation::AllocationBudget;
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    game::{
        GameAccessV1, ReplayGameSessionV1,
        stock::{stock_application_id_v1, stock_replay_profile_id_v1},
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};

use super::{
    FundedKeyedStateRows, KeyedCut, KeyedStateRowsV1, KeyedVersions, MAX_STATE_ROWS_FRAME_BYTES_V1,
    NativeExecutionTip, State, StateBlockFields,
};
use crate::{
    runtime,
    state::{StateReadOnly, StorageReadOnly, WorldReadOnly},
};

const TABLE: &str = "world.game_sessions";
const REPLAY_TABLE: &str = "world.replay_game_sessions";
const MANIFEST: &str = "sessions.norito";

/// A local, explicit list of game sessions whose original keyed proofs should be
/// kept for receipts. The directory is for untrusted evidence only, never keys.
pub struct GameSessionProofRetentionV1 {
    directory: PrivateDirectory,
    sessions: Vec<Hash>,
    manifests: Option<PrivateDirectory>,
    public_stock: bool,
}

impl GameSessionProofRetentionV1 {
    /// Maximum explicit subscriptions and maximum automatic selections per
    /// block, counted separately.
    pub const MAX_SESSIONS: usize = 64;

    /// Recover one public Stock session from the current original execution.
    ///
    /// Call immediately after replaying the requested height. This only reads
    /// the matching Global keyed publication. The bounded canonical
    /// `KeyedStateRowsV1` frame still needs independent finality verification.
    ///
    /// # Errors
    /// Refuses unavailable, stale, non-keyed or restored-only execution State,
    /// private or non-Stock sessions, changed rows and oversized proofs.
    pub fn recover_public_stock(
        state: &State,
        height: u64,
        session: Hash,
    ) -> Result<Vec<u8>, String> {
        let view = state.try_view_once().map_err(|error| error.to_string())?;
        let tip = view.native_execution_tip().ok_or("no native execution")?;
        if height < 2
            || tip.height() != height
            || u64::try_from(view.height()).ok() != Some(height)
            || tip.root_scope() != SumeragiRootScope::Global
            || view.latest_block_hash() != Some(tip.iroha_hash())
            || !runtime::keyed_state::selected(view.world().runtime_selection())
            || !runtime::stock_replay::selected(view.world().runtime_selection())
        {
            return Err("expected the current Global keyed execution".into());
        }
        let record = view
            .world()
            .replay_game_sessions()
            .get(&session)
            .filter(|record| {
                is_public_stock(
                    record,
                    *view.network_id(),
                    session,
                    stock_application_id_v1(),
                    stock_replay_profile_id_v1(),
                )
            })
            .ok_or("public Stock session unavailable")?;
        // A historical request must never fall back to the previous cut.
        let cut = state
            .keyed_versions
            .try_lock()
            .ok_or("keyed publication busy")?
            .current
            .as_ref()
            .filter(|cut| cut.tip == tip && cut.replay_sessions)
            .cloned()
            .ok_or("no matching original keyed version")?;
        let budget = AllocationBudget::new(2 * MAX_STATE_ROWS_FRAME_BYTES_V1);
        let proof = capture(&cut, session, &budget)?.ok_or("public Stock row unavailable")?;
        let rows: &KeyedStateRowsV1 = &proof;
        let original = rows
            .rows
            .first()
            .and_then(|row| row.value.as_deref())
            .ok_or("missing original session")?;
        norito::codec::verify_exact_payload(record, original)
            .map_err(|_| "public Stock session differs from the execution")?;
        drop(cut);
        drop(view);
        encode_proof(&proof).map_err(|error| error.to_string())
    }

    /// Retain the exact listed session IDs at each live Global keyed execution.
    ///
    /// # Errors
    /// Refuses an empty, excessive, duplicate or out-of-order session list.
    pub fn new(directory: PrivateDirectory, sessions: Vec<Hash>) -> io::Result<Self> {
        Self::validate(&sessions)?;
        Ok(Self {
            directory,
            sessions,
            manifests: None,
            public_stock: false,
        })
    }

    /// Follow an operator-owned canonical Norito `Vec<Hash>` in `sessions.norito`.
    /// Atomic replacement changes the selection, removal disables future capture.
    /// Malformed live updates cannot replace the last valid list.
    ///
    /// # Errors
    /// Refuses an invalid, oversized or unsafe initial manifest.
    pub fn watch(directory: PrivateDirectory, manifests: PrivateDirectory) -> io::Result<Self> {
        let mut plan = Self {
            directory,
            sessions: Vec::new(),
            manifests: Some(manifests),
            public_stock: false,
        };
        plan.refresh()?;
        Ok(plan)
    }

    /// Also capture newly touched public Stock rows without per-session enrollment.
    /// The explicit list still selects sessions for later, unchanged executions.
    #[must_use]
    pub fn with_public_stock_retention(mut self) -> Self {
        self.public_stock = true;
        self
    }

    fn validate(sessions: &[Hash]) -> io::Result<()> {
        if !(1..=Self::MAX_SESSIONS).contains(&sessions.len())
            || sessions.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected 1 to 64 strictly ordered session IDs",
            ));
        }
        Ok(())
    }

    fn refresh(&mut self) -> io::Result<bool> {
        let Some(manifests) = &self.manifests else {
            return Ok(false);
        };
        let sessions = if let Some(bytes) = manifests.read_optional(MANIFEST, 8192)? {
            let selected: Vec<Hash> = norito::decode_canonical_with_limits(
                &bytes,
                norito::canonical_decode_limits(bytes.len()),
            )
            .map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid game session manifest")
            })?;
            Self::validate(&selected)?;
            selected
        } else {
            Vec::new()
        };
        let changed = sessions != self.sessions;
        self.sessions = sessions;
        Ok(changed)
    }

    pub(crate) fn start(self, state: &Arc<State>) -> io::Result<RetentionWorker> {
        // The publisher queues only fixed-size identities. A stalled disk cannot
        // pin old execution versions or consume their original allocation credit.
        let (tx, rx) = mpsc::sync_channel(2);
        let sender = Arc::new(Registration {
            tx,
            public_stock: self.public_stock,
        });
        let source = Arc::downgrade(state);
        let mut versions = state.keyed_versions.lock();
        if versions.retention.upgrade().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "game session proof exporter already running",
            ));
        }
        versions.retention = Arc::downgrade(&sender);
        if let Some(cut) = &versions.current
            && cut.execution.is_some()
        {
            versions.notify_session_export(cut.tip);
        }
        drop(versions);
        let worker = thread::Builder::new()
            .name("game-session-proofs".into())
            .spawn(move || self.run(source, rx))?;
        Ok(RetentionWorker { sender, worker })
    }

    fn run(mut self, state: Weak<State>, receiver: mpsc::Receiver<NativeExecutionTip>) {
        let mut retained = None;
        loop {
            let notice = match receiver.recv_timeout(Duration::from_secs(2)) {
                Ok(tip) => Some(tip),
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Err(mpsc::RecvTimeoutError::Timeout) => None,
            };
            // No State handle or allocation credit is held during manifest I/O.
            match self.refresh() {
                Ok(true) => retained = None,
                Ok(false) => {}
                Err(error) => {
                    iroha_logger::warn!(%error, "keeping last valid game session manifest")
                }
            }
            if self.sessions.is_empty() && !self.public_stock {
                continue;
            }
            // Also capture a newly selected session at an idle live execution
            // and retry a failed write while that exact execution is available.
            let Some(tip) = notice.or_else(|| {
                state.upgrade().and_then(|state| {
                    state
                        .keyed_versions
                        .lock()
                        .current
                        .as_ref()
                        .filter(|cut| cut.execution.is_some())
                        .map(|cut| cut.tip)
                })
            }) else {
                continue;
            };
            if retained == Some(tip) {
                continue;
            }
            let height = tip.height();
            let Some(cut) = state
                .upgrade()
                .and_then(|state| state.keyed_versions.lock().published_at(tip).cloned())
            else {
                iroha_logger::warn!(
                    height,
                    "keyed session proof export missed the original execution"
                );
                continue;
            };
            // Detach all originals before any filesystem operation. The shared
            // 64 MiB budget bounds the entire batch, not each selected session.
            let budget = AllocationBudget::new(2 * MAX_STATE_ROWS_FRAME_BYTES_V1);
            let mut batch = Vec::new();
            let mut complete = true;
            let touches = cut.public_stock.as_deref().filter(|_| self.public_stock);
            let public = touches.map_or(&[][..], |t| t.ids.as_slice());
            let subscribed = self.sessions.iter().filter(|id| !public.contains(id));
            for &id in public.iter().chain(subscribed) {
                match capture(&cut, id, &budget) {
                    Ok(Some(proof)) => batch.push((id, proof)),
                    Ok(None) => {}
                    Err(error) => {
                        complete = false;
                        iroha_logger::warn!(height, %error, "could not capture keyed game session proof")
                    }
                }
            }
            let incomplete = touches.is_some_and(|t| t.incomplete);
            drop(cut);
            if incomplete {
                iroha_logger::warn!(
                    height,
                    "public Stock proof export exceeded the local touch limit"
                );
            }
            for (id, proof) in batch {
                if let Err(error) = self.publish(id, &proof) {
                    complete = false;
                    iroha_logger::warn!(height, %error, "could not persist keyed game session proof");
                }
            }
            retained = complete.then_some(tip);
        }
    }

    fn publish(&self, id: Hash, proof: &KeyedStateRowsV1) -> io::Result<()> {
        let name = format!(
            "session-{}-{:020}-{}.norito",
            hex::encode(id.as_ref()),
            proof.height,
            hex::encode(Hash::from(proof.block_hash).as_ref())
        );
        let bytes = encode_proof(proof)?;
        if let Some(existing) = self.directory.read_optional(&name, bytes.len())? {
            if existing.as_slice() != bytes {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "different game session proof already stored",
                ));
            }
            return Ok(());
        }
        self.directory
            .write_atomic(name, &bytes, PublishMode::CreateNew)
    }
}

fn encode_proof(proof: &KeyedStateRowsV1) -> io::Result<Vec<u8>> {
    let _flags = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    norito::core::to_bytes_bounded(proof, MAX_STATE_ROWS_FRAME_BYTES_V1)
        .map_err(|_| io::Error::other("could not encode bounded keyed game session proof"))
}

fn capture(
    cut: &KeyedCut,
    id: Hash,
    budget: &AllocationBudget,
) -> Result<Option<FundedKeyedStateRows>, String> {
    if cut.tip.height() < 2 || cut.tip.root_scope() != SumeragiRootScope::Global {
        return Ok(None);
    }
    // The worker can lag behind cutover. Always use this cut's selection, never
    // the current tip or the presence of a staged row in the successor table.
    let table = if cut.replay_sessions {
        REPLAY_TABLE
    } else {
        TABLE
    };
    let keys = [(table.to_owned(), norito::codec::encode_adaptive(&id))];
    let proof = cut.prove_rows(&keys, budget)?;
    let rows: &KeyedStateRowsV1 = &proof;
    let [row] = rows.rows.as_slice() else {
        return Err("expected one keyed game session row".into());
    };
    let Some(value) = row.value.as_deref() else {
        return Ok(None);
    };
    // As for the public-by-ID Torii route, publish presence only when the
    // exact value is also visible after the publication tail.
    if cut.published.get(&row.position) != Some(value) {
        return Err("game session changed after execution".into());
    }
    Ok(Some(proof))
}

impl KeyedVersions {
    pub(in crate::state) fn notify_session_export(&self, tip: NativeExecutionTip) {
        if tip.height() >= 2
            && tip.root_scope() == SumeragiRootScope::Global
            && let Some(sender) = self.retention.upgrade()
            && sender.tx.try_send(tip).is_err()
        {
            iroha_logger::warn!(
                height = tip.height(),
                "game session proof export queue unavailable"
            );
        }
    }
}

pub(super) struct Registration {
    tx: mpsc::SyncSender<NativeExecutionTip>,
    public_stock: bool,
}

/// A bounded list of IDs from the original frozen game journal. No selected
/// record, invite ID, key material or State view is copied into the queue.
pub(super) struct PublicStockTouches {
    ids: Vec<Hash>,
    incomplete: bool,
}

fn is_public_stock(
    session: &ReplayGameSessionV1,
    network: NetworkId,
    id: Hash,
    application: Hash,
    profile: Hash,
) -> bool {
    session.version == 1
        && session.network_id == network
        && session.session_id == id
        && session.profile_id == profile
        && session.manifest.version == 1
        && session.manifest.profile_id == profile
        && session.manifest.application_id == application
        && matches!(session.manifest.access, GameAccessV1::Public)
}

impl StateBlockFields<'_> {
    pub(super) fn public_stock_touches(
        &self,
        tip: NativeExecutionTip,
    ) -> Option<Arc<PublicStockTouches>> {
        const MAX_VISITS: usize = 1024;
        if tip.height() < 2 || tip.root_scope() != SumeragiRootScope::Global {
            return None;
        }
        let touched = self.world.replay_game_sessions.touched_entries();
        if touched.len() == 0
            || !self
                .state_ref
                .keyed_versions
                .lock()
                .retention
                .upgrade()?
                .public_stock
        {
            return None;
        }
        let mut incomplete = touched.len() > MAX_VISITS;
        let mut ids = Vec::new();
        let application = stock_application_id_v1();
        let profile = stock_replay_profile_id_v1();
        for entry in touched.take(MAX_VISITS) {
            let Some(session) = entry.after else { continue };
            if is_public_stock(session, self.network_id, *entry.key, application, profile) {
                if ids.len() == GameSessionProofRetentionV1::MAX_SESSIONS
                    || ids.try_reserve(1).is_err()
                {
                    incomplete = true;
                    break;
                }
                ids.push(*entry.key);
            }
        }
        (incomplete || !ids.is_empty()).then(|| Arc::new(PublicStockTouches { ids, incomplete }))
    }
}

/// Held by the supervised PQ service, never by State.
pub(crate) struct RetentionWorker {
    sender: Arc<Registration>,
    worker: thread::JoinHandle<()>,
}

impl RetentionWorker {
    pub(crate) async fn shutdown(self) {
        drop(self.sender);
        // The supervisor can cancel this drain if a local device stalls.
        while !self.worker.is_finished() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if self.worker.join().is_err() {
            iroha_logger::error!("game session proof worker failed");
        }
    }
}

#[cfg(test)]
mod tests;
