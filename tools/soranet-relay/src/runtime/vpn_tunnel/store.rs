//! Durable state of paid sessions: spent helper tickets, live session records and artifacts.
//!
//! A ticket is admitted once. Its session record is created first and the ticket is marked spent
//! second, so a crash in between leaves a session that the client can resume, never a spent ticket
//! without a session.

use std::{
    path::Path,
    sync::{Mutex as StdMutex, MutexGuard},
    time::Duration,
};

use iroha_crypto::{
    PublicKey,
    soranet::replay::{PersistentReplayLedger, ReplayInsertStatus, ReplayLedgerLimits},
};
use iroha_data_model::soranet::vpn::{VpnHelperTicketError, VpnHelperTicketV1, VpnUsageVoucherV1};
use norito::{
    codec::Encode as _,
    derive::{JsonDeserialize, JsonSerialize},
};
use zeroize::Zeroizing;

use super::{
    VpnOpenError,
    ledger::{LedgerSnapshot, Usage},
    spool::SettlementSpool,
};
use crate::{
    store_clock,
    vpn_settlement::{VpnSettlementArtifact, decode_hex, decode_record, encode_record},
};

const RECORD_PREFIX: &str = ".vpn-settlement-live-";
const RECORD_SUFFIX: &str = ".wal";
/// Name of the ledger of spent tickets for the operator.
const REPLAY_STORE: &str = "VPN helper-ticket replay ledger (vpn.helper_ticket_replay_store_path)";
const REPLAY_NAMESPACE: &[u8] = b"iroha.soranet.vpn.helper-ticket.consumptions.v1";
const REPLAY_ID_DOMAIN: &[u8] = b"iroha.soranet.vpn.helper-ticket.replay-id.v1";

/// Everything needed to resume or settle one session after a restart.
#[derive(Clone)]
pub(super) struct StoredSession {
    pub(super) ticket_frame: Zeroizing<Vec<u8>>,
    /// Key that signed the ticket. A later change of the configured issuer must not strand it.
    pub(super) ticket_issuer: PublicKey,
    pub(super) ticket: VpnHelperTicketV1,
    /// Newest admitted attempt of the client.
    pub(super) attempt: u64,
    pub(super) ledger: LedgerSnapshot,
    /// Relay clock at which the session was closed for good.
    pub(super) closed_at_ms: Option<u64>,
}

#[derive(JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct SessionRecord {
    version: u8,
    helper_ticket_hex: String,
    ticket_issuer_public_key: String,
    attempt: u64,
    newest_voucher_hex: Option<String>,
    ingress_bytes: u64,
    egress_bytes: u64,
    active_ms: u64,
    service_ended_at_ms: u64,
    closed_at_ms: Option<u64>,
}

impl StoredSession {
    fn file_name(&self) -> String {
        format!(
            "{RECORD_PREFIX}{}{RECORD_SUFFIX}",
            hex::encode(self.ticket.lease_id)
        )
    }

    fn encode(&self) -> Result<Vec<u8>, String> {
        encode_record(&SessionRecord {
            version: 1,
            helper_ticket_hex: hex::encode(self.ticket_frame.as_slice()),
            ticket_issuer_public_key: self.ticket_issuer.to_string(),
            attempt: self.attempt,
            newest_voucher_hex: self
                .ledger
                .voucher
                .as_ref()
                .map(|voucher| hex::encode(voucher.encode())),
            ingress_bytes: self.ledger.usage.ingress_bytes,
            egress_bytes: self.ledger.usage.egress_bytes,
            active_ms: self.ledger.usage.active_ms,
            service_ended_at_ms: self.ledger.service_ended_at_ms,
            closed_at_ms: self.closed_at_ms,
        })
        .map_err(|error| error.to_string())
    }

    fn decode(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let invalid = |reason: &str| format!("vpn session record `{name}` is invalid: {reason}");
        let record: SessionRecord =
            decode_record(bytes).map_err(|error| invalid(&error.to_string()))?;
        if record.version != 1 {
            return Err(invalid("unsupported version"));
        }
        let ticket_frame = hex::decode(&record.helper_ticket_hex)
            .map(Zeroizing::new)
            .map_err(|_| invalid("helper ticket encoding"))?;
        let ticket_issuer: PublicKey = record
            .ticket_issuer_public_key
            .parse()
            .map_err(|_| invalid("helper ticket issuer"))?;
        let ticket = VpnHelperTicketV1::parse_at_any_time(&ticket_frame, &ticket_issuer)
            .map_err(|error| invalid(&error.to_string()))?;
        let voucher: Option<VpnUsageVoucherV1> = match &record.newest_voucher_hex {
            Some(text) => Some(decode_hex(text).ok_or_else(|| invalid("voucher encoding"))?),
            None => None,
        };
        let usage = Usage {
            ingress_bytes: record.ingress_bytes,
            egress_bytes: record.egress_bytes,
            active_ms: record.active_ms,
        };
        let authorized = match &voucher {
            None => usage == Usage::default(),
            Some(voucher) => {
                let body = &voucher.body;
                (body.session_id, body.quote_id, body.relay_id)
                    == (ticket.session_id, ticket.quote_id, ticket.relay_id)
                    && voucher.client_public_key == ticket.metering_public_key
                    && voucher.verify().is_ok()
                    && body.authorizes(usage.ingress_bytes, usage.egress_bytes, usage.active_ms)
            }
        };
        if !authorized {
            return Err(invalid("usage is not covered by the client's voucher"));
        }
        let session = Self {
            ticket_frame,
            ticket_issuer,
            ticket,
            attempt: record.attempt,
            ledger: LedgerSnapshot {
                voucher,
                usage,
                service_ended_at_ms: record.service_ended_at_ms,
            },
            closed_at_ms: record.closed_at_ms,
        };
        if session.file_name() != name {
            return Err(invalid("its name does not match its lease"));
        }
        Ok(session)
    }
}

/// Exclusive owner of the settlement spool and of the ledger of spent tickets.
#[derive(Debug)]
pub(super) struct SessionStore {
    spool: SettlementSpool,
    spent: StdMutex<PersistentReplayLedger>,
}

impl SessionStore {
    /// Open both stores and return the sessions that a previous process left behind.
    pub(super) fn open(
        spool_dir: &Path,
        spent: PersistentReplayLedger,
        now_ms: u64,
    ) -> Result<(Self, Vec<StoredSession>), String> {
        let (spool, files) = SettlementSpool::open(spool_dir, RECORD_PREFIX)?;
        let store = Self {
            spool,
            spent: StdMutex::new(spent),
        };
        let mut sessions = Vec::with_capacity(files.len());
        for (name, bytes) in files {
            let session = StoredSession::decode(&name, &bytes)?;
            // A crash may have come between the record and the ledger entry.
            match store.insert_spent(&session.ticket, now_ms)? {
                ReplayInsertStatus::Accepted
                | ReplayInsertStatus::Duplicate
                | ReplayInsertStatus::Expired => {}
                ReplayInsertStatus::TtlExceeded => {
                    return Err(
                        "a recovered VPN session outlives the configured vpn.lease_secs".to_owned(),
                    );
                }
                ReplayInsertStatus::Capacity => {
                    return Err("the VPN helper-ticket replay ledger is full".to_owned());
                }
            }
            sessions.push(session);
        }
        Ok((store, sessions))
    }

    fn spent(&self) -> Result<MutexGuard<'_, PersistentReplayLedger>, String> {
        self.spent
            .lock()
            .map_err(|_| "the VPN helper-ticket replay ledger lock is poisoned".to_owned())
    }

    fn insert_spent(
        &self,
        ticket: &VpnHelperTicketV1,
        now_ms: u64,
    ) -> Result<ReplayInsertStatus, String> {
        self.spent()?
            .insert(replay_id(ticket), ticket.expires_at_ms, now_ms)
            .map_err(|error| format!("the VPN helper-ticket replay ledger failed: {error}"))
    }

    /// Fail when an earlier write left the directory in an unknown state.
    pub(super) fn ensure_healthy(&self) -> Result<(), String> {
        self.spool.ensure_healthy()
    }

    /// Check without a write that a ticket could be admitted now.
    pub(super) fn check_unspent(
        &self,
        ticket: &VpnHelperTicketV1,
        now_ms: u64,
    ) -> Result<(), VpnOpenError> {
        let status = self.spent().map_err(VpnOpenError::Store)?.preflight(
            &replay_id(ticket),
            ticket.expires_at_ms,
            now_ms,
        );
        self.spent_status(status, ticket, now_ms)
    }

    fn spent_status(
        &self,
        status: ReplayInsertStatus,
        ticket: &VpnHelperTicketV1,
        now_ms: u64,
    ) -> Result<(), VpnOpenError> {
        match status {
            ReplayInsertStatus::Accepted => Ok(()),
            ReplayInsertStatus::Duplicate => Err(VpnHelperTicketError::Replayed.into()),
            ReplayInsertStatus::Expired => {
                if ticket.expires_at_ms > now_ms {
                    // The ledger has seen a later time than the clock shows now.
                    self.spent()
                        .and_then(|spent| check_clock(&spent, now_ms))
                        .map_err(VpnOpenError::Store)?;
                }
                Err(VpnHelperTicketError::Expired {
                    expires_at_ms: ticket.expires_at_ms,
                    now_ms,
                }
                .into())
            }
            ReplayInsertStatus::TtlExceeded => Err(VpnOpenError::Lifetime),
            ReplayInsertStatus::Capacity => Err(VpnOpenError::Store(
                "the VPN helper-ticket replay ledger is full".to_owned(),
            )),
        }
    }

    /// Admit a ticket for the first time. On an error the ticket is unspent.
    pub(super) fn admit(&self, session: &StoredSession, now_ms: u64) -> Result<(), VpnOpenError> {
        self.check_unspent(&session.ticket, now_ms)?;
        let name = session.file_name();
        let bytes = session.encode().map_err(VpnOpenError::Store)?;
        self.spool
            .create(&name, &bytes)
            .map_err(VpnOpenError::Store)?;
        let spent = self
            .insert_spent(&session.ticket, now_ms)
            .map_err(VpnOpenError::Store)
            .and_then(|status| self.spent_status(status, &session.ticket, now_ms));
        if let Err(error) = spent {
            self.spool.remove(&name).map_err(VpnOpenError::Store)?;
            return Err(error);
        }
        Ok(())
    }

    /// Replace the record of an admitted session.
    pub(super) fn update(&self, session: &StoredSession) -> Result<(), String> {
        self.spool.replace(&session.file_name(), &session.encode()?)
    }

    /// Close a session and publish the artifact with which the operator settles it.
    pub(super) fn close(
        &self,
        session: &StoredSession,
        artifact: Option<&VpnSettlementArtifact>,
    ) -> Result<(), String> {
        let artifact = artifact
            .map(|artifact| {
                artifact
                    .to_json()
                    .map(|bytes| (artifact.file_name(), bytes))
                    .map_err(|error| error.to_string())
            })
            .transpose()?;
        self.spool.finalize(
            (&session.file_name(), &session.encode()?),
            artifact
                .as_ref()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice())),
        )
    }

    #[cfg(test)]
    pub(super) fn poison_for_test(&self) {
        self.spool.poison_for_test();
    }

    /// Keep the ledger of spent tickets locked, as a slow disk write does.
    #[cfg(test)]
    pub(super) fn occupy_for_test(&self) -> BusyLedger<'_> {
        BusyLedger {
            _guard: self.spent.lock().expect("ledger of spent tickets"),
        }
    }
}

#[cfg(test)]
pub(super) struct BusyLedger<'a> {
    _guard: std::sync::MutexGuard<'a, PersistentReplayLedger>,
}

/// Load the ledger of spent tickets of one relay. No ticket may expire later than
/// `max_remaining_ms` from now, which bounds how long a record is kept.
pub(super) fn load_spent_tickets(
    path: &Path,
    relay_id: &[u8; 32],
    capacity: usize,
    max_remaining_ms: u64,
    now_ms: u64,
) -> Result<PersistentReplayLedger, String> {
    let limits = ReplayLedgerLimits::new(capacity, max_remaining_ms)
        .map_err(|error| format!("invalid VPN helper-ticket replay ledger settings: {error}"))?;
    let namespace = [REPLAY_NAMESPACE, relay_id].concat();
    let spent =
        PersistentReplayLedger::load(path, &namespace, limits, now_ms).map_err(|error| {
            format!(
                "failed to load the VPN helper-ticket replay ledger ({}): {error}",
                path.display()
            )
        })?;
    check_clock(&spent, now_ms)?;
    Ok(spent)
}

/// Fail when the ledger refuses honest tickets because the clock was ahead earlier.
fn check_clock(spent: &PersistentReplayLedger, now_ms: u64) -> Result<(), String> {
    store_clock::check(
        REPLAY_STORE,
        Duration::from_millis(spent.clock_lead_ms(now_ms)),
    )
}

fn replay_id(ticket: &VpnHelperTicketV1) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(REPLAY_ID_DOMAIN);
    hasher.update(&ticket.relay_id);
    hasher.update(&ticket.session_id);
    *hasher.finalize().as_bytes()
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;

    use super::super::test_support::{
        ISSUER_SEED, METERING_SEED, key, now_ms, private_directory, ticket, voucher,
    };
    use super::*;

    fn session() -> StoredSession {
        let ticket = ticket(now_ms());
        StoredSession {
            ticket_frame: Zeroizing::new(ticket.to_bytes(key(ISSUER_SEED).private_key()).to_vec()),
            ticket_issuer: key(ISSUER_SEED).public_key().clone(),
            ticket,
            attempt: 1,
            ledger: LedgerSnapshot::default(),
            closed_at_ms: None,
        }
    }

    fn open(directory: &Path) -> (SessionStore, Vec<StoredSession>) {
        let relay_id = ticket(now_ms()).relay_id;
        let spent = load_spent_tickets(
            &directory.join("spent.norito"),
            &relay_id,
            16,
            600_000,
            now_ms(),
        )
        .expect("load ledger");
        let spool = directory.join("spool");
        if !spool.exists() {
            super::super::test_support::create_private_directory(&spool);
        }
        SessionStore::open(&spool, spent, now_ms()).expect("open store")
    }

    #[test]
    fn records_survive_a_restart_with_usage_and_attempt() {
        let directory = private_directory();
        let mut session = session();
        {
            let (store, found) = open(directory.path());
            assert!(found.is_empty());
            store.admit(&session, now_ms()).expect("admit");
            assert!(matches!(
                store.admit(&session, now_ms()),
                Err(VpnOpenError::Ticket(VpnHelperTicketError::Replayed))
            ));
            session.attempt = 9;
            session.ledger.voucher = Some(voucher(&session.ticket, METERING_SEED, 3, 50, 60, 700));
            session.ledger.usage = Usage {
                ingress_bytes: 5,
                egress_bytes: 6,
                active_ms: 700,
            };
            session.ledger.service_ended_at_ms = now_ms();
            store.update(&session).expect("update");
        }
        let (store, found) = open(directory.path());
        let [found] = found.try_into().ok().expect("one session");
        assert_eq!(found.attempt, 9);
        assert_eq!(found.ledger, session.ledger);
        assert_eq!(found.ticket, session.ticket);
        assert!(store.check_unspent(&session.ticket, now_ms()).is_err());
        store.close(&found, None).expect("close");
        assert!(
            fs::read_dir(directory.path().join("spool"))
                .expect("spool")
                .all(|entry| !entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .starts_with(RECORD_PREFIX))
        );
    }

    #[test]
    fn a_clock_that_was_ahead_is_reported_instead_of_an_expired_ticket() {
        let directory = private_directory();
        let (store, _) = open(directory.path());
        let now_ms = now_ms();
        let tomorrow_ms = now_ms + 86_400_000;
        store
            .insert_spent(&ticket(tomorrow_ms), tomorrow_ms)
            .expect("a ticket while the clock was wrong");
        let honest = ticket(now_ms);
        assert!(honest.expires_at_ms > now_ms);
        let names_the_ledger =
            |reason: &str| reason.contains("(vpn.helper_ticket_replay_store_path)");
        match store.check_unspent(&honest, now_ms) {
            Err(VpnOpenError::Store(reason)) => assert!(names_the_ledger(&reason), "{reason}"),
            other => panic!("{other:?}"),
        }
        drop(store);
        let path = directory.path().join("spent.norito");
        let reason = load_spent_tickets(&path, &honest.relay_id, 16, 600_000, now_ms)
            .expect_err("every honest ticket would be refused");
        assert!(names_the_ledger(&reason), "{reason}");
    }

    #[test]
    fn a_crash_before_the_ledger_entry_keeps_the_session_and_spends_the_ticket() {
        let directory = private_directory();
        let session = session();
        {
            let (store, _) = open(directory.path());
            store
                .spool
                .create(&session.file_name(), &session.encode().expect("record"))
                .expect("record without ledger entry");
        }
        let (store, found) = open(directory.path());
        assert_eq!(found.len(), 1);
        assert!(matches!(
            store.check_unspent(&session.ticket, now_ms()),
            Err(VpnOpenError::Ticket(VpnHelperTicketError::Replayed))
        ));
    }

    #[test]
    fn a_damaged_ledger_of_spent_tickets_prevents_the_start() {
        let directory = private_directory();
        let path = directory.path().join("spent.norito");
        fs::write(&path, b"not a replay ledger").expect("damaged ledger");
        let error = load_spent_tickets(&path, &[0x33; 32], 16, 600_000, now_ms())
            .expect_err("a relay that forgot its spent tickets must not start");
        assert!(error.contains("replay ledger"), "{error}");
    }

    #[test]
    fn a_failed_record_leaves_the_ticket_unspent() {
        let directory = private_directory();
        let session = session();
        let (store, _) = open(directory.path());
        store.poison_for_test();
        assert!(store.admit(&session, now_ms()).is_err());
        store
            .check_unspent(&session.ticket, now_ms())
            .expect("the ticket stays unspent");
    }

    #[test]
    fn a_ticket_that_outlives_the_lease_limit_leaves_no_record() {
        let directory = private_directory();
        let mut session = session();
        session.ticket.expires_at_ms = now_ms() + 3_600_000;
        let (store, _) = open(directory.path());
        assert!(matches!(
            store.admit(&session, now_ms()),
            Err(VpnOpenError::Lifetime)
        ));
        drop(store);
        assert!(open(directory.path()).1.is_empty());
    }

    #[test]
    fn altered_records_are_refused() {
        let mut good = session();
        good.ledger.voucher = Some(voucher(&good.ticket, METERING_SEED, 1, 10, 10, 10));
        let name = good.file_name();
        let bytes = good.encode().expect("record");
        StoredSession::decode(&name, &bytes).expect("unaltered record");
        assert!(StoredSession::decode(".vpn-settlement-live-00.wal", &bytes).is_err());

        let mut unpaid = good.clone();
        unpaid.ledger.usage.egress_bytes = 11;
        assert!(StoredSession::decode(&name, &unpaid.encode().expect("record")).is_err());
        let mut no_voucher = good.clone();
        no_voucher.ledger.voucher = None;
        no_voucher.ledger.usage.active_ms = 1;
        assert!(StoredSession::decode(&name, &no_voucher.encode().expect("record")).is_err());
        let mut other_signer = good.clone();
        other_signer.ledger.voucher = Some(voucher(&good.ticket, METERING_SEED + 1, 1, 10, 10, 10));
        assert!(StoredSession::decode(&name, &other_signer.encode().expect("record")).is_err());
        let mut forged_ticket = good.clone();
        forged_ticket.ticket_frame[100] ^= 1;
        assert!(StoredSession::decode(&name, &forged_ticket.encode().expect("record")).is_err());
        let text = String::from_utf8(bytes).expect("JSON");
        for altered in [
            text.replace("\"version\": 1", "\"version\": 2"),
            text.replacen('{', "{\"extra\": 1,", 1),
        ] {
            assert_ne!(altered, text);
            assert!(StoredSession::decode(&name, altered.as_bytes()).is_err());
        }
    }
}
