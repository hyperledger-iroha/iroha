//! Call views that answer for both stores of a Kaigi call.
//!
//! A call is in domain metadata if it was created before its root selected
//! `iroha.kaigi.sessions.v1`, and in the typed tables otherwise. The routes give one answer for
//! both, and these are the parts that differ.

use iroha_core::{
    smartcontracts::isi::kaigi::{KaigiParticipationViewV1, KaigiSessionView},
    state::WorldReadOnly,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::AccountId,
    kaigi::{
        KaigiId, KaigiPrivacyMode, KaigiRecord, KaigiRelayManifest, KaigiStatus,
        session::KaigiCallV1,
    },
};

use super::*;

/// What a view says about a call, whichever store holds it.
#[derive(Clone, Copy)]
pub(super) struct KaigiCallFacts<'a> {
    pub(super) id: &'a KaigiId,
    pub(super) host: &'a AccountId,
    pub(super) privacy_mode: KaigiPrivacyMode,
    status: KaigiStatus,
    created_at_ms: u64,
    pub(super) expires_at_ms: u64,
    ended_at_ms: Option<u64>,
    /// The root that the next host proof binds.
    pub(super) roster_root: Hash,
    pub(super) segments_recorded: u32,
    /// The run of a typed call.
    pub(super) instance: Option<Hash>,
}

impl<'a> From<&'a KaigiRecord> for KaigiCallFacts<'a> {
    fn from(record: &'a KaigiRecord) -> Self {
        Self {
            id: &record.id,
            host: &record.host,
            privacy_mode: record.privacy_mode,
            status: record.status,
            created_at_ms: record.created_at_ms,
            expires_at_ms: record.expires_at_ms(),
            ended_at_ms: record.ended_at_ms,
            roster_root: record.roster_root,
            segments_recorded: record.segments_recorded,
            instance: None,
        }
    }
}

impl<'a> From<&'a KaigiCallV1> for KaigiCallFacts<'a> {
    fn from(call: &'a KaigiCallV1) -> Self {
        Self {
            id: &call.id,
            host: &call.host,
            privacy_mode: call.privacy_mode,
            status: call.status,
            created_at_ms: call.created_at_ms,
            expires_at_ms: call.expires_at_ms(),
            ended_at_ms: call.ended_at_ms,
            roster_root: call.authorization_root(),
            segments_recorded: call.segments_recorded,
            instance: Some(call.instance),
        }
    }
}

impl KaigiCallFacts<'_> {
    pub(super) fn status_at(&self, ledger_ms: u64) -> &'static str {
        if self.status == KaigiStatus::Active && ledger_ms >= self.expires_at_ms {
            "expired"
        } else {
            kaigi_status_label(self.status)
        }
    }

    /// Whether a block at `carrier_ms` could carry a signal for the call.
    pub(super) fn was_open_at(&self, carrier_ms: u64) -> bool {
        (self.created_at_ms..self.expires_at_ms).contains(&carrier_ms)
            && self.ended_at_ms.is_none_or(|ended| carrier_ms <= ended)
    }
}

/// Whose signals a call shows.
pub(super) trait KaigiSignalRoster {
    fn is_private(&self) -> bool;
    /// The host and the owner of every live seat.
    fn signers(&self) -> Vec<&AccountId>;
    /// Whether `account` is itself the host or the owner of a live seat.
    fn holds(&self, account: &AccountId) -> bool;
    /// How many stored rows [`Self::signers`] looks at, for the read budget.
    fn inspected(&self) -> usize;
}

impl KaigiSignalRoster for KaigiRecord {
    fn is_private(&self) -> bool {
        self.privacy_mode == KaigiPrivacyMode::ZkRosterV1
    }

    fn signers(&self) -> Vec<&AccountId> {
        let private = self.is_private();
        core::iter::once(&self.host)
            .chain(self.participants.iter().filter(|_| !private))
            .chain(
                self.private_participation
                    .entries()
                    .iter()
                    .filter(|entry| private && entry.active_commitment().is_some())
                    .map(|entry| entry.original_account()),
            )
            .collect()
    }

    fn holds(&self, account: &AccountId) -> bool {
        account == &self.host || self.has_participant(account)
    }

    fn inspected(&self) -> usize {
        if self.is_private() {
            // This includes owners who have left.
            self.private_participation.entries().len()
        } else {
            self.participants.len()
        }
    }
}

impl<T: KaigiSignalRoster + ?Sized> KaigiSignalRoster for &T {
    fn is_private(&self) -> bool {
        T::is_private(self)
    }

    fn signers(&self) -> Vec<&AccountId> {
        T::signers(self)
    }

    fn holds(&self, account: &AccountId) -> bool {
        T::holds(self, account)
    }

    fn inspected(&self) -> usize {
        T::inspected(self)
    }
}

/// The signers of a typed call.
struct KaigiSessionRoster<'w> {
    call: &'w KaigiCallV1,
    members: BTreeSet<&'w AccountId>,
}

impl KaigiSignalRoster for KaigiSessionRoster<'_> {
    fn is_private(&self) -> bool {
        self.call.privacy_mode == KaigiPrivacyMode::ZkRosterV1
    }

    fn signers(&self) -> Vec<&AccountId> {
        core::iter::once(&self.call.host)
            .chain(self.members.iter().copied())
            .collect()
    }

    fn holds(&self, account: &AccountId) -> bool {
        account == &self.call.host || self.members.contains(account)
    }

    fn inspected(&self) -> usize {
        self.members.len()
    }
}

/// The stored state behind one call route.
pub(super) enum StoredKaigiCall<'w, W> {
    Record(Box<KaigiRecord>),
    Session(KaigiSessionView<'w, W>),
}

impl<'w, W: WorldReadOnly> StoredKaigiCall<'w, W> {
    pub(super) fn load(world: &'w W, id: &KaigiId) -> Result<Self, Error> {
        match KaigiSessionView::find(world, id) {
            Some(session) => Ok(Self::Session(session)),
            None => {
                load_kaigi_record_from_world(world, id).map(|record| Self::Record(Box::new(record)))
            }
        }
    }

    pub(super) fn facts(&self) -> KaigiCallFacts<'_> {
        match self {
            Self::Record(record) => record.as_ref().into(),
            Self::Session(session) => session.call().into(),
        }
    }

    pub(super) fn call_view(&self, ledger_ms: u64) -> KaigiCallViewDto {
        match self {
            Self::Record(record) => kaigi_call_view_from_record(record, ledger_ms),
            Self::Session(session) => {
                call_view_from_session(session.call(), session.relay_manifest(), ledger_ms)
            }
        }
    }

    pub(super) fn roster(&self) -> Result<Box<dyn KaigiSignalRoster + '_>, Error> {
        Ok(match self {
            Self::Record(record) => Box::new(record.as_ref()),
            Self::Session(session) => Box::new(KaigiSessionRoster {
                call: session.call(),
                members: session.members().map_err(internal)?.into_iter().collect(),
            }),
        })
    }

    /// What `account`, which signed the read, is told about itself.
    pub(super) fn participation(
        &self,
        world: &'w W,
        account: &AccountId,
        ledger_ms: u64,
    ) -> Result<KaigiCallParticipationDto, Error> {
        let (standing, admitted) = self.standing(world, account)?;
        let mut view =
            kaigi_call_participation_from_view(self.facts(), &standing, ledger_ms, admitted);
        if let Self::Session(session) = self {
            view.deposit = session.deposit(&standing.original_account).cloned();
        }
        Ok(view)
    }

    /// The account's standing, and whether the host lets it join.
    fn standing(
        &self,
        world: &'w W,
        account: &AccountId,
    ) -> Result<(KaigiParticipationViewV1, bool), Error> {
        use iroha_core::smartcontracts::isi::kaigi::{
            kaigi_admission_permits_join_v1, kaigi_participation_view_v1,
        };
        match self {
            Self::Record(record) => {
                let view = kaigi_participation_view_v1(world, record, account).map_err(internal)?;
                let admitted = kaigi_admission_permits_join_v1(world, record, account, &view)
                    .map_err(internal)?;
                Ok((view, admitted))
            }
            Self::Session(session) => session.participation(account).map_err(internal),
        }
    }
}

fn internal(error: impl core::fmt::Display) -> Error {
    Error::Query(iroha_data_model::ValidationFail::InternalError(
        error.to_string(),
    ))
}

fn call_view_from_session(
    call: &KaigiCallV1,
    route: Option<KaigiRelayManifest>,
    ledger_ms: u64,
) -> KaigiCallViewDto {
    let private = call.privacy_mode == KaigiPrivacyMode::ZkRosterV1;
    KaigiCallViewDto {
        call_id: call.id.to_string(),
        domain: call.id.domain_id.to_string(),
        call_name: call.id.call_name.to_string(),
        host_account_id: (!private).then(|| crate::account_literal::display_literal(&call.host)),
        // The host is paid from the members' deposits, so a typed call names no billing account.
        billing_account_id: None,
        title: call.title.clone(),
        description: call.description.clone(),
        max_participants: Some(call.max_participants),
        gas_rate_per_minute: call.gas_rate_per_minute,
        metadata: IrohaJson::from(metadata_to_json(&call.metadata)),
        scheduled_start_ms: call.scheduled_start_ms,
        privacy_mode: kaigi_privacy_mode_label(call.privacy_mode).to_owned(),
        room_policy: kaigi_room_policy_label(call.room_policy).to_owned(),
        relay_manifest: route.map(|route| IrohaJson::from(json_value(&route))),
        roster_root_hex: hex::encode(<[u8; 32]>::from(call.authorization_root())),
        instance_hex: Some(hex::encode(<[u8; 32]>::from(call.instance))),
        tariff: call.tariff.clone(),
        participant_count: (!private).then(|| call.live_seats()),
        commitment_count: if private { call.live_seats() } else { 0 },
        nullifier_count: 0,
        usage_commitment_count: 0,
        status: KaigiCallFacts::from(call).status_at(ledger_ms).to_owned(),
        expires_at_ms: call.expires_at_ms(),
        created_at_ms: call.created_at_ms,
        ended_at_ms: call.ended_at_ms,
        total_duration_ms: call.total_duration_ms,
        total_billed_gas: call.total_billed_gas,
        segments_recorded: call.segments_recorded,
    }
}

#[cfg(test)]
mod tests;
