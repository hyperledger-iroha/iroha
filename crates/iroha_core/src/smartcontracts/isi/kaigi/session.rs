//! Calls in typed tables, under the governed `iroha.kaigi.sessions.v1` addition
//! (`specs/kaigi_sessions.md`).
//!
//! [`dispatch`] answers the nine earlier Kaigi instructions once a root selects the addition. A
//! new call goes to the typed tables. A call that is still in domain metadata keeps the rules it
//! started with, so the caller gives it back to the earlier handlers.
//!
//! Each handler checks everything that is cheap before it verifies a proof, and changes State
//! only after the proof. Every changed account goes through [`rows::sync_dependency`], which is
//! the only place that writes the typed part of the account-dependency index.

use super::*;
use iroha_data_model::{
    isi::{
        InstructionBox,
        kaigi_session::{PruneKaigiV1, SetKaigiMediaKeyV1},
    },
    kaigi::{
        KaigiRoomPolicy,
        session::{
            KAIGI_CALL_PROFILE_MAX_BYTES_V1, KAIGI_CLOSED_RETENTION_MS_V1, KAIGI_PRUNE_SEATS_V1,
            KAIGI_RETAINED_SEATS_MAX_V1, KAIGI_ROSTER_MAX_PAGES_V1, KAIGI_ROSTER_PAGE_SEATS_V1,
            KaigiAdmissionV1, KaigiCallV1, KaigiLiveSeatV1, KaigiRelayRouteV1,
            KaigiRosterPageKeyV1, KaigiSeatKeyV1, KaigiSeatV1, KaigiSessionError,
            kaigi_instance_v1,
        },
    },
};

pub(super) mod readers;
pub(super) mod restore;
pub(super) mod rows;
pub(super) mod view;

use rows::{KaigiSeatsOfCall, seat_key};

pub(super) fn session_error(error: KaigiSessionError) -> Error {
    Error::InvariantViolation(error.to_string().into())
}

pub(super) fn overflow(what: &str) -> Error {
    Error::InvariantViolation(format!("Kaigi {what} overflows").into())
}

/// Refuse to run under a root that selects only a part of the addition.
pub(super) fn require_selected(stx: &StateTransaction<'_, '_>) -> Result<(), Error> {
    match crate::runtime::kaigi_sessions_enabled(stx.world.runtime_selection()) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error::InvariantViolation(
            "typed Kaigi calls are not selected".into(),
        )),
        Err(error) => Err(Error::InvariantViolation(error.to_string().into())),
    }
}

/// Execute one of the nine earlier instructions, or return `None` for a call that is not typed.
pub(in crate::smartcontracts::isi) fn dispatch(
    instruction: &InstructionBox,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Option<Result<(), Error>> {
    if let Err(error) = require_selected(stx) {
        return Some(Err(error));
    }
    let any = instruction.as_any();
    if let Some(value) = any.downcast_ref::<CreateKaigi>() {
        return Some(create(value, authority, stx));
    }
    macro_rules! typed {
        ($($instruction:ty => $handler:path),+ $(,)?) => { $(
            if let Some(value) = any.downcast_ref::<$instruction>() {
                stx.world.kaigi_calls.get(&value.call_id)?;
                return Some($handler(value, authority, stx));
            }
        )+ };
    }
    typed! {
        JoinKaigi => join,
        LeaveKaigi => leave,
        EndKaigi => end,
        RecordKaigiUsage => record_usage,
        SetKaigiRelayManifest => set_route,
        ReportKaigiRelayHealth => report_relay,
    }
    None
}

/// Load a typed call in any state.
pub(super) fn load_call(
    stx: &StateTransaction<'_, '_>,
    id: &KaigiId,
) -> Result<KaigiCallV1, Error> {
    match stx.world.kaigi_calls.get(id) {
        Some(call) => Ok(call.clone()),
        None => Err(Error::Find(FindError::MetadataKey(metadata_key(id)?))),
    }
}

/// Load a typed call in which members can still act.
pub(super) fn open_call(
    stx: &StateTransaction<'_, '_>,
    id: &KaigiId,
) -> Result<KaigiCallV1, Error> {
    let call = load_call(stx, id)?;
    if call.status != KaigiStatus::Active {
        return Err(Error::InvariantViolation("Kaigi is not active".into()));
    }
    if stx.block_unix_timestamp_ms() >= call.expires_at_ms() {
        return Err(unauthorized("Kaigi expired; finalize with EndKaigi"));
    }
    Ok(call)
}

/// Write a header back after checking every bound it states.
pub(super) fn store_call(
    stx: &mut StateTransaction<'_, '_>,
    call: KaigiCallV1,
) -> Result<(), Error> {
    call.check(stx.network_id()).map_err(session_error)?;
    stx.world.kaigi_calls.insert(call.id.clone(), call);
    Ok(())
}

pub(super) fn require_host(
    stx: &StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    signer: &AccountId,
    refusal: &str,
) -> Result<(), Error> {
    if current_lineage(stx, signer)?.contains(&call.host) {
        Ok(())
    } else {
        Err(unauthorized(refusal))
    }
}

/// Every account ID that `account` had or has. `account` must be the one that can sign now.
pub(super) fn current_lineage(
    stx: &StateTransaction<'_, '_>,
    account: &AccountId,
) -> Result<BTreeSet<AccountId>, Error> {
    let graph = persisted_kaigi_rekey_graph(&stx.world, [account.clone()])?;
    if registered_kaigi_successor(&stx.world, account, &graph).as_ref() != Some(account) {
        return Err(unauthorized(
            "Kaigi participation requires the account's current ID",
        ));
    }
    Ok(persisted_kaigi_rekey_component(&graph.neighbours, account))
}

/// The current ID of the account that is owed money or was named under an earlier ID.
pub(super) fn current_account(
    stx: &StateTransaction<'_, '_>,
    account: &AccountId,
) -> Result<AccountId, Error> {
    let current = match kaigi_rekey_history(&stx.world, [account.clone()])? {
        KaigiRekeyHistory::Followed(graph) => {
            registered_kaigi_successor(&stx.world, account, &graph)
        }
        // Nobody can take part in a call under an ID that was given up before, and none that is
        // given up later can be registered again (`ensure_receiving_id_was_not_given_up`). So this
        // ID is still the current one if it is registered.
        _ if stx.world.accounts.get(account).is_some() => Some(account.clone()),
        unfollowed => return unfollowed.into_result().map(|_| account.clone()),
    };
    current.ok_or_else(|| Error::Find(FindError::Account(account.clone())))
}

/// Find the member that `account` is, whichever of its account IDs owns the seat.
pub(super) fn live_member(
    stx: &StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    account: &AccountId,
) -> Result<(AccountId, KaigiSeatV1), Error> {
    let lineage = current_lineage(stx, account)?;
    live_row(stx, call, &lineage)?.ok_or_else(|| Error::Find(FindError::Account(account.clone())))
}

/// The live seat row of a lineage, if it has one.
fn live_row(
    stx: &StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    lineage: &BTreeSet<AccountId>,
) -> Result<Option<(AccountId, KaigiSeatV1)>, Error> {
    Ok(rows::seats_in_lineage(&stx.world, &call.id, lineage)?
        .into_iter()
        .next()
        .filter(|(_, seat)| seat.page.is_some()))
}

/// Check the proof of one action, or that a transparent action carries none.
///
/// Returns the commitment to store, which is absent in a transparent call.
fn authorize(
    stx: &mut StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    subject: &AccountId,
    sequence: u64,
    action: KaigiAuthorizationStateV1,
    artifacts: &PrivacyArtifacts<'_>,
    expected: Option<&KaigiAuthorizationScalarV1>,
) -> Result<Option<KaigiAuthorizationScalarV1>, Error> {
    if call.privacy_mode == KaigiPrivacyMode::Transparent {
        privacy::ensure_transparent_payload(artifacts)?;
        return Ok(None);
    }
    let context = context_from_ledger_v1(
        *stx.network_id(),
        &call.id,
        &call.host,
        subject,
        sequence,
        action,
    )?;
    privacy::verify_authorization(stx, artifacts, &context, expected)?;
    Ok(artifacts.commitment.map(|commitment| commitment.commitment))
}

fn create(
    instruction: &CreateKaigi,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let template = &instruction.call;
    let max_participants =
        template
            .max_participants
            .map_or(
                Ok(KAIGI_MAX_PARTICIPANTS_V1),
                |limit| match usize::try_from(limit) {
                    Ok(limit @ 1..=KAIGI_MAX_PARTICIPANTS_V1) => Ok(limit),
                    _ => Err(usage_error(format!(
                        "Kaigi max_participants must be between 1 and {KAIGI_MAX_PARTICIPANTS_V1}"
                    ))),
                },
            )?;
    if authority != &template.host {
        return Err(unauthorized("only the host account may create a Kaigi"));
    }
    stx.world.account(authority)?;
    current_lineage(stx, authority)?;
    if template
        .billing_account
        .as_ref()
        .is_some_and(|billing| billing != authority)
    {
        return Err(unauthorized(
            "a Kaigi host cannot name another account to bill; members pay by deposit",
        ));
    }
    let id = &template.id;
    if stx.world.kaigi_calls.get(id).is_some()
        || stx
            .world
            .domain(&id.domain_id)?
            .metadata()
            .contains(&metadata_key(id)?)
    {
        return Err(Error::InvariantViolation("Kaigi already exists".into()));
    }
    let created_at_ms = stx.block_unix_timestamp_ms();
    let mut call = KaigiCallV1 {
        id: id.clone(),
        instance: kaigi_instance_v1(stx.network_id(), id, authority, created_at_ms),
        host: authority.clone(),
        host_media_key: None,
        host_commitment: None,
        title: template.title.clone(),
        description: template.description.clone(),
        metadata: template.metadata.clone(),
        scheduled_start_ms: template.scheduled_start_ms,
        max_participants: truncate_len(max_participants),
        gas_rate_per_minute: template.gas_rate_per_minute,
        privacy_mode: template.privacy_mode,
        room_policy: template.room_policy,
        relay_route: None,
        status: KaigiStatus::Active,
        created_at_ms,
        ended_at_ms: None,
        epoch: 0,
        pages: Vec::new(),
        retained_seats: 0,
        total_duration_ms: 0,
        total_billed_gas: 0,
        segments_recorded: 0,
        tariff: None,
        next_deposit: 0,
        open_deposits: 0,
    };
    if call.profile_bytes() > KAIGI_CALL_PROFILE_MAX_BYTES_V1 {
        return Err(usage_error(format!(
            "Kaigi title, description and metadata must not exceed {KAIGI_CALL_PROFILE_MAX_BYTES_V1} bytes"
        )));
    }
    if let Some(manifest) = &template.relay_manifest {
        call.relay_route = Some(admit_route(stx, &call, manifest)?);
    }
    let commitment = authorize(
        stx,
        &call,
        authority,
        0,
        KaigiAuthorizationStateV1::HostCreate,
        &PrivacyArtifacts {
            commitment: instruction.commitment.as_ref(),
            nullifier: instruction.nullifier.as_ref(),
            roster_root: instruction.roster_root.as_ref(),
            proof: instruction.proof.as_deref(),
        },
        None,
    )?;
    call.host_commitment = commitment.map(|commitment| KaigiParticipantCommitment { commitment });
    store_call(stx, call.clone())?;
    sync_host_and_route(stx, &call, &[]);
    emit_status(stx, &call);
    emit_roster(stx, &call);
    if call.relay_route.is_some() {
        emit_route(stx, &call, "set");
    }
    emit_usage(stx, &call);
    Ok(())
}

/// Whether the host's decision about an account outside the room lets it in.
const fn policy_admits(policy: KaigiRoomPolicy, admission: KaigiAdmissionV1) -> bool {
    match policy {
        KaigiRoomPolicy::Authenticated => matches!(admission, KaigiAdmissionV1::Invited),
        KaigiRoomPolicy::Public => !matches!(admission, KaigiAdmissionV1::Banned),
    }
}

fn join(
    instruction: &JoinKaigi,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let mut call = open_call(stx, &instruction.call_id)?;
    let account = &instruction.participant;
    let artifacts = PrivacyArtifacts {
        commitment: instruction.commitment.as_ref(),
        nullifier: instruction.nullifier.as_ref(),
        roster_root: instruction.roster_root.as_ref(),
        proof: instruction.proof.as_deref(),
    };
    stx.world.account(account)?;
    if authority != account {
        require_host(
            stx,
            &call,
            authority,
            "only the host may invite other accounts",
        )?;
        ensure_no_member_artifacts(&artifacts)?;
        return invite(stx, call, account);
    }
    let lineage = current_lineage(stx, account)?;
    if lineage.contains(&call.host) {
        return Err(unauthorized("host is already part of the call"));
    }
    let mut retained = rows::seats_in_lineage(&stx.world, &call.id, &lineage)?.into_iter();
    let first = retained.next();
    let is_new = first.is_none();
    let (owner, mut seat) = first.unwrap_or_else(|| {
        let owner = rows::owner_of_new_seat(&stx.world, &call.id, &lineage, account);
        (owner, KaigiSeatV1::default())
    });
    if seat.page.is_some() {
        return Err(Error::InvariantViolation(
            "participant already joined".into(),
        ));
    }
    if !policy_admits(call.room_policy, seat.admission) {
        return Err(unauthorized(match call.room_policy {
            KaigiRoomPolicy::Authenticated => "Kaigi admission requires a fresh host invitation",
            KaigiRoomPolicy::Public => "Kaigi host revoked admission",
        }));
    }
    // An invitation admits once.
    seat.admission = KaigiAdmissionV1::Undecided;
    if call.live_seats() >= call.max_participants {
        return Err(unauthorized("participant limit reached"));
    }
    if is_new {
        retain_seat(&mut call)?;
    }
    let commitment = authorize(
        stx,
        &call,
        &owner,
        seat.sequence,
        KaigiAuthorizationStateV1::Join,
        &artifacts,
        None,
    )?;

    cancel_invitations(stx, &mut call, retained)?;
    call.epoch = call.epoch.checked_add(1).ok_or_else(|| overflow("epoch"))?;
    let index = call
        .pages
        .iter()
        .position(|seats| usize::from(*seats) < KAIGI_ROSTER_PAGE_SEATS_V1)
        .unwrap_or(call.pages.len());
    if index == call.pages.len() {
        if index >= KAIGI_ROSTER_MAX_PAGES_V1 {
            return Err(unauthorized("participant limit reached"));
        }
        call.pages.push(0);
    }
    let page = u16::try_from(index).map_err(|_| overflow("page number"))?;
    let page_key = KaigiRosterPageKeyV1 {
        call: call.id.clone(),
        page,
    };
    let mut roster = stx
        .world
        .kaigi_roster_pages
        .get(&page_key)
        .cloned()
        .unwrap_or_default();
    roster
        .insert(KaigiLiveSeatV1 {
            owner: owner.clone(),
            media_key: None,
            commitment,
            sequence: seat.sequence,
            epoch: call.epoch,
        })
        .map_err(session_error)?;
    call.pages[index] = u16::try_from(roster.seats.len()).map_err(|_| overflow("page"))?;
    stx.world.kaigi_roster_pages.insert(page_key, roster);
    seat.page = Some(page);
    let key = seat_key(&call.id, &owner);
    stx.world.kaigi_seats.insert(key.clone(), seat);
    let now_ms = stx.block_unix_timestamp_ms();
    if let Some(deposit) = stx.world.kaigi_deposits.get_mut(&key) {
        deposit.resume(now_ms);
    }
    store_call(stx, call.clone())?;
    rows::sync_dependency(stx, &call, &owner);
    emit_roster(stx, &call);
    Ok(())
}

fn ensure_no_member_artifacts(artifacts: &PrivacyArtifacts<'_>) -> Result<(), Error> {
    privacy::ensure_transparent_payload(artifacts)
        .map_err(|_| privacy_error("private Kaigi participation must be signed by the participant"))
}

/// Count one more retained row, within the call's bound.
fn retain_seat(call: &mut KaigiCallV1) -> Result<(), Error> {
    if call.retained_seats >= KAIGI_RETAINED_SEATS_MAX_V1 {
        return Err(unauthorized(
            "Kaigi has reached its limit of invitations, bans and past members",
        ));
    }
    call.retained_seats += 1;
    Ok(())
}

/// Write a seat row back, or remove one that says nothing any more.
fn keep_or_drop_seat(
    stx: &mut StateTransaction<'_, '_>,
    call: &mut KaigiCallV1,
    owner: &AccountId,
    seat: KaigiSeatV1,
) -> Result<(), Error> {
    let key = seat_key(&call.id, owner);
    if seat.is_vacant(call.privacy_mode) {
        stx.world.kaigi_seats.remove(key);
        call.retained_seats = call
            .retained_seats
            .checked_sub(1)
            .ok_or_else(|| overflow("retained seat count"))?;
    } else {
        stx.world.kaigi_seats.insert(key, seat);
    }
    Ok(())
}

/// Grant one admission to an authenticated room, or lift a ban from a public one.
fn invite(
    stx: &mut StateTransaction<'_, '_>,
    mut call: KaigiCallV1,
    account: &AccountId,
) -> Result<(), Error> {
    let lineage = current_lineage(stx, account)?;
    if lineage.contains(&call.host) {
        return Err(unauthorized("host cannot be a Kaigi participant"));
    }
    let retained = rows::seats_in_lineage(&stx.world, &call.id, &lineage)?;
    if call.room_policy == KaigiRoomPolicy::Public {
        if retained.iter().any(|(_, seat)| seat.page.is_some()) {
            return Err(privacy_error("participant already joined"));
        }
        let mut lifted = false;
        for (owner, mut seat) in retained {
            if seat.admission == KaigiAdmissionV1::Banned {
                seat.admission = KaigiAdmissionV1::Undecided;
                keep_or_drop_seat(stx, &mut call, &owner, seat)?;
                lifted = true;
            }
        }
        if !lifted {
            return Err(unauthorized(
                "a public Kaigi needs only participant consent",
            ));
        }
        return store_call(stx, call);
    }
    let first = retained.into_iter().next();
    let is_new = first.is_none();
    let (owner, mut seat) = first.unwrap_or_else(|| {
        let owner = rows::owner_of_new_seat(&stx.world, &call.id, &lineage, account);
        (owner, KaigiSeatV1::default())
    });
    if seat.page.is_some() {
        return Err(privacy_error("participant already joined"));
    }
    match seat.admission {
        KaigiAdmissionV1::Invited => return Ok(()),
        KaigiAdmissionV1::Undecided => seat.admission = KaigiAdmissionV1::Invited,
        KaigiAdmissionV1::Banned => {
            return Err(Error::InvariantViolation(
                "an authenticated Kaigi holds a ban".into(),
            ));
        }
    }
    if is_new {
        retain_seat(&mut call)?;
    }
    keep_or_drop_seat(stx, &mut call, &owner, seat)?;
    store_call(stx, call)
}

fn leave(
    instruction: &LeaveKaigi,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let mut call = open_call(stx, &instruction.call_id)?;
    let account = &instruction.participant;
    let artifacts = PrivacyArtifacts {
        commitment: instruction.commitment.as_ref(),
        nullifier: instruction.nullifier.as_ref(),
        roster_root: instruction.roster_root.as_ref(),
        proof: instruction.proof.as_deref(),
    };
    let lineage = current_lineage(stx, authority)?;
    if authority != account && lineage.contains(&call.host) {
        privacy::ensure_transparent_payload(&artifacts)?;
        return revoke(stx, call, account);
    }
    if !lineage.contains(account) {
        return Err(unauthorized(
            "only the host or participant may remove a participant",
        ));
    }
    if lineage.contains(&call.host) {
        return Err(unauthorized("host cannot leave the call without ending it"));
    }
    let (owner, seat) = live_row(stx, &call, &lineage)?
        .ok_or_else(|| Error::Find(FindError::Account(account.clone())))?;
    let stored = rows::live_seat(&stx.world, &call, &owner, &seat)?.commitment;
    let action = match (call.privacy_mode, stored) {
        (KaigiPrivacyMode::ZkRosterV1, Some(commitment)) => {
            KaigiAuthorizationStateV1::Leave(commitment)
        }
        (KaigiPrivacyMode::Transparent, None) => KaigiAuthorizationStateV1::Join,
        _ => {
            return Err(Error::InvariantViolation(
                "a live Kaigi seat does not fit its privacy mode".into(),
            ));
        }
    };
    authorize(
        stx,
        &call,
        &owner,
        seat.sequence,
        action,
        &artifacts,
        stored.as_ref(),
    )?;
    vacate(stx, &mut call, &owner, seat, KaigiAdmissionV1::Undecided)
}

/// Undo the host's admission of one account: cancel its invitation, or remove it from the call.
///
/// In a public room this bans the account, whether or not it is in the call at this moment.
/// Otherwise a member could leave just before the host's instruction and come back after it.
///
/// The host can name any account ID that the member had. This works also after the account was
/// unregistered, and when its ID history cannot be followed: such a history must not keep a
/// member in the call that the host wants to remove.
fn revoke(
    stx: &mut StateTransaction<'_, '_>,
    mut call: KaigiCallV1,
    account: &AccountId,
) -> Result<(), Error> {
    let lineage = persisted_kaigi_rekey_graph(&stx.world, [account.clone()]).map_or_else(
        |_| BTreeSet::from([account.clone()]),
        |graph| persisted_kaigi_rekey_component(&graph.neighbours, account),
    );
    if lineage.contains(&call.host) {
        return Err(unauthorized("host cannot leave the call without ending it"));
    }
    let retained = rows::seats_in_lineage(&stx.world, &call.id, &lineage)?;
    if !retained
        .iter()
        .any(|(_, seat)| seat.page.is_some() || seat.admission == KaigiAdmissionV1::Invited)
    {
        return match call.room_policy {
            KaigiRoomPolicy::Public => {
                ban_absent(stx, call, account, &lineage, retained.into_iter().next())
            }
            KaigiRoomPolicy::Authenticated => Err(Error::Find(FindError::Account(account.clone()))),
        };
    }
    cancel_invitations(stx, &mut call, retained.iter().cloned())?;
    match retained.into_iter().find(|(_, seat)| seat.page.is_some()) {
        Some((owner, seat)) => {
            let decision = match call.room_policy {
                KaigiRoomPolicy::Public => KaigiAdmissionV1::Banned,
                KaigiRoomPolicy::Authenticated => KaigiAdmissionV1::Undecided,
            };
            vacate(stx, &mut call, &owner, seat, decision)
        }
        None => store_call(stx, call),
    }
}

/// Ban an account that is not in the public room now. `first` is the decisive row it left behind.
fn ban_absent(
    stx: &mut StateTransaction<'_, '_>,
    mut call: KaigiCallV1,
    account: &AccountId,
    lineage: &BTreeSet<AccountId>,
    first: Option<(AccountId, KaigiSeatV1)>,
) -> Result<(), Error> {
    let is_new = first.is_none();
    let (owner, mut seat) = match first {
        Some(row) => row,
        // Only an account that could join gets a row.
        None => {
            let account = current_account(stx, account)?;
            let owner = rows::owner_of_new_seat(&stx.world, &call.id, lineage, &account);
            (owner, KaigiSeatV1::default())
        }
    };
    if seat.admission == KaigiAdmissionV1::Banned {
        return Ok(());
    }
    seat.admission = KaigiAdmissionV1::Banned;
    if is_new {
        retain_seat(&mut call)?;
    }
    keep_or_drop_seat(stx, &mut call, &owner, seat)?;
    store_call(stx, call)
}

/// Use up every invitation in `seats`, so that one admission never leaves a second one behind.
fn cancel_invitations(
    stx: &mut StateTransaction<'_, '_>,
    call: &mut KaigiCallV1,
    seats: impl IntoIterator<Item = (AccountId, KaigiSeatV1)>,
) -> Result<(), Error> {
    for (owner, mut seat) in seats {
        if seat.page.is_none() && seat.admission == KaigiAdmissionV1::Invited {
            seat.admission = KaigiAdmissionV1::Undecided;
            keep_or_drop_seat(stx, call, &owner, seat)?;
        }
    }
    Ok(())
}

/// Take a live member out of the call.
///
/// The seat row stays in place, so a departure never needs room that the call may not have.
fn vacate(
    stx: &mut StateTransaction<'_, '_>,
    call: &mut KaigiCallV1,
    owner: &AccountId,
    mut seat: KaigiSeatV1,
    decision: KaigiAdmissionV1,
) -> Result<(), Error> {
    let missing = || Error::InvariantViolation("a live Kaigi seat has no roster entry".into());
    let page = seat.page.take().ok_or_else(missing)?;
    let page_key = KaigiRosterPageKeyV1 {
        call: call.id.clone(),
        page,
    };
    let left = {
        let roster = stx
            .world
            .kaigi_roster_pages
            .get_mut(&page_key)
            .ok_or_else(missing)?;
        roster.remove(owner).ok_or_else(missing)?;
        roster.seats.len()
    };
    if left == 0 {
        stx.world.kaigi_roster_pages.remove(page_key);
    }
    *call.pages.get_mut(usize::from(page)).ok_or_else(missing)? =
        u16::try_from(left).map_err(|_| overflow("page"))?;
    while call.pages.last() == Some(&0) {
        call.pages.pop();
    }
    call.epoch = call.epoch.checked_add(1).ok_or_else(|| overflow("epoch"))?;
    seat.sequence = seat
        .sequence
        .checked_add(1)
        .ok_or_else(|| overflow("participation sequence"))?;
    seat.admission = decision;
    keep_or_drop_seat(stx, call, owner, seat)?;
    let now_ms = stx.block_unix_timestamp_ms();
    if let Some(deposit) = stx.world.kaigi_deposits.get_mut(&seat_key(&call.id, owner)) {
        deposit.depart(call, now_ms);
    }
    store_call(stx, call.clone())?;
    rows::sync_dependency(stx, call, owner);
    emit_roster(stx, call);
    Ok(())
}

fn end(
    instruction: &EndKaigi,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let mut call = load_call(stx, &instruction.call_id)?;
    if call.status == KaigiStatus::Ended {
        return Err(Error::InvariantViolation("Kaigi already ended".into()));
    }
    let artifacts = PrivacyArtifacts {
        commitment: instruction.commitment.as_ref(),
        nullifier: instruction.nullifier.as_ref(),
        roster_root: instruction.roster_root.as_ref(),
        proof: instruction.proof.as_deref(),
    };
    let now_ms = stx.block_unix_timestamp_ms();
    let ended_at_ms = if now_ms >= call.expires_at_ms() {
        // Anyone can close a call that ran out. It is cleanup and not an act of the host.
        if instruction.ended_at_ms.is_some()
            || privacy::ensure_transparent_payload(&artifacts).is_err()
        {
            return Err(unauthorized(
                "expiry finalization takes only the Kaigi call ID",
            ));
        }
        stx.world.account(authority)?;
        call.expires_at_ms()
    } else {
        require_host(stx, &call, authority, "only the host may end a Kaigi")?;
        if instruction.ended_at_ms.is_some_and(|ended| ended != now_ms) {
            return Err(usage_error(
                "Kaigi end timestamp must equal the current block time",
            ));
        }
        let stored = call.host_commitment;
        let action = KaigiAuthorizationStateV1::HostEnd(call.authorization_root());
        let host = call.host.clone();
        authorize(
            stx,
            &call,
            &host,
            0,
            action,
            &artifacts,
            stored.as_ref().map(|stored| &stored.commitment),
        )?;
        now_ms
    };

    let mut affected = BTreeSet::from([call.host.clone()]);
    for page in 0..call.pages.len() {
        let key = KaigiRosterPageKeyV1 {
            call: call.id.clone(),
            page: u16::try_from(page).map_err(|_| overflow("page number"))?,
        };
        if let Some(roster) = stx.world.kaigi_roster_pages.remove(key) {
            affected.extend(roster.seats.into_iter().map(|seat| seat.owner));
        }
    }
    if let Some(route) = call.relay_route.take() {
        affected.extend(route.hops.into_iter().map(|hop| hop.relay_id));
    }
    call.pages.clear();
    call.epoch = call.epoch.checked_add(1).ok_or_else(|| overflow("epoch"))?;
    call.status = KaigiStatus::Ended;
    call.ended_at_ms = Some(ended_at_ms);
    store_call(stx, call.clone())?;
    for account in &affected {
        rows::sync_dependency(stx, &call, account);
    }
    emit_status(stx, &call);
    Ok(())
}

/// Remove a bounded number of a closed call's seat rows.
fn prune_seats(stx: &mut StateTransaction<'_, '_>, call: &mut KaigiCallV1) -> Result<usize, Error> {
    let keys: Vec<KaigiSeatKeyV1> = stx
        .world
        .kaigi_seats
        .range(KaigiSeatsOfCall::new(&call.id))
        .take(KAIGI_PRUNE_SEATS_V1)
        .map(|(key, _)| key.clone())
        .collect();
    let removed = keys.len();
    for key in keys {
        stx.world.kaigi_seats.remove(key);
    }
    call.retained_seats = call
        .retained_seats
        .checked_sub(truncate_len(removed))
        .ok_or_else(|| overflow("retained seat count"))?;
    Ok(removed)
}

/// Whether a call was closed so long ago that it can be removed.
pub(super) fn is_past_retention(stx: &StateTransaction<'_, '_>, call: &KaigiCallV1) -> bool {
    call.ended_at_ms.is_some_and(|ended_at_ms| {
        stx.block_unix_timestamp_ms() >= ended_at_ms.saturating_add(KAIGI_CLOSED_RETENTION_MS_V1)
    })
}

impl Execute for PruneKaigiV1 {
    fn execute(
        self,
        authority: &AccountId,
        stx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_selected(stx)?;
        stx.world.account(authority)?;
        let mut call = load_call(stx, &self.call_id)?;
        if call.status != KaigiStatus::Ended {
            return Err(unauthorized("only a closed Kaigi can be removed"));
        }
        // Seat rows say who may read the closed call, so they stay as long as it does.
        if !is_past_retention(stx, &call) {
            return Err(unauthorized(
                "a closed Kaigi stays readable until its retention time has passed",
            ));
        }
        let removed = prune_seats(stx, &mut call)?;
        if call.retained_seats == 0 && call.open_deposits == 0 {
            stx.world.kaigi_calls.remove(call.id);
            return Ok(());
        }
        if removed == 0 {
            return Err(unauthorized(
                "a closed Kaigi cannot be removed before its deposits are returned",
            ));
        }
        store_call(stx, call)
    }
}

impl Execute for SetKaigiMediaKeyV1 {
    fn execute(
        self,
        authority: &AccountId,
        stx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_selected(stx)?;
        let mut call = open_call(stx, &self.call_id)?;
        let lineage = current_lineage(stx, authority)?;
        let next = call.epoch.checked_add(1).ok_or_else(|| overflow("epoch"))?;
        if lineage.contains(&call.host) {
            if call.host_media_key == self.media_key {
                return Ok(());
            }
            call.host_media_key = self.media_key;
        } else {
            let (owner, seat) = live_row(stx, &call, &lineage)?.ok_or_else(|| {
                unauthorized("only the host and members of a Kaigi can name a media key")
            })?;
            if rows::live_seat(&stx.world, &call, &owner, &seat)?.media_key == self.media_key {
                return Ok(());
            }
            let key = KaigiRosterPageKeyV1 {
                call: call.id.clone(),
                page: seat.page.unwrap_or_default(),
            };
            let live = stx
                .world
                .kaigi_roster_pages
                .get_mut(&key)
                .and_then(|roster| roster.seat_mut(&owner))
                .ok_or_else(|| {
                    Error::InvariantViolation("a live Kaigi seat has no roster entry".into())
                })?;
            live.media_key = self.media_key;
            live.epoch = next;
        }
        call.epoch = next;
        store_call(stx, call.clone())?;
        emit_roster(stx, &call);
        Ok(())
    }
}

fn record_usage(
    instruction: &RecordKaigiUsage,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    if instruction.duration_ms == 0 {
        return Err(usage_error("usage duration must be positive"));
    }
    let mut call = open_call(stx, &instruction.call_id)?;
    require_host(
        stx,
        &call,
        authority,
        "only the host may record usage for a Kaigi",
    )?;
    let segment_index = call.segments_recorded;
    call.total_duration_ms = call
        .total_duration_ms
        .checked_add(instruction.duration_ms)
        .ok_or_else(|| usage_error("Kaigi total duration exceeds u64::MAX"))?;
    call.total_billed_gas = call
        .total_billed_gas
        .checked_add(instruction.billed_gas)
        .ok_or_else(|| usage_error("Kaigi total billed gas exceeds u64::MAX"))?;
    call.segments_recorded = segment_index
        .checked_add(1)
        .ok_or_else(|| usage_error("Kaigi usage segment count exceeds u32::MAX"))?;
    let elapsed = stx
        .block_unix_timestamp_ms()
        .saturating_sub(call.created_at_ms);
    if call.total_duration_ms > elapsed
        || call.cumulative_usage_gas(call.total_duration_ms) != Some(call.total_billed_gas)
    {
        return Err(usage_error(
            "Kaigi usage exceeds elapsed call time or disagrees with its cumulative rate",
        ));
    }
    match (&call.host_commitment, &instruction.usage_commitment) {
        (None, None) if instruction.proof.is_none() => {}
        (None, _) => {
            return Err(privacy_error(
                "transparent Kaigi usage must not include privacy payload",
            ));
        }
        (Some(_), None) => return Err(privacy_error("privacy mode requires usage commitment")),
        (Some(host_commitment), Some(commitment)) => privacy::verify_usage_commitment(
            stx,
            &privacy::UsageStatement {
                call: &call.id,
                host: &call.host,
                host_commitment,
                pre_roster_root: call.authorization_root(),
                segment_index,
                duration_ms: instruction.duration_ms,
                billed_gas: instruction.billed_gas,
            },
            instruction.proof.as_deref(),
            commitment,
        )?,
    }
    store_call(stx, call.clone())?;
    emit_usage(stx, &call);
    Ok(())
}

/// Check a route against the live relay registrations and keep only what the call needs of it.
fn admit_route(
    stx: &StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    manifest: &KaigiRelayManifest,
) -> Result<KaigiRelayRouteV1, Error> {
    validate_relay_manifest(manifest)?;
    if manifest.expiry_ms > call.expires_at_ms() {
        return Err(relay_error("relay manifest exceeds the call lifetime"));
    }
    ensure_manifest_relays_registered(stx, manifest)?;
    Ok(KaigiRelayRouteV1::from(manifest))
}

fn set_route(
    instruction: &SetKaigiRelayManifest,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    let mut call = open_call(stx, &instruction.call_id)?;
    require_host(
        stx,
        &call,
        authority,
        "only the host may update the Kaigi relay manifest",
    )?;
    let route = instruction
        .relay_manifest
        .as_ref()
        .map(|manifest| admit_route(stx, &call, manifest))
        .transpose()?;
    if route == call.relay_route {
        return Ok(());
    }
    let previous = std::mem::replace(&mut call.relay_route, route);
    let action = match (&previous, &call.relay_route) {
        (_, None) => "clear",
        (None, Some(_)) => "set",
        (Some(_), Some(_)) => "rotate",
    };
    store_call(stx, call.clone())?;
    let hops = previous.map_or_else(Vec::new, |route| route.hops);
    sync_host_and_route(stx, &call, &hops);
    emit_route(stx, &call, action);
    Ok(())
}

/// Index the host and every relay that the call names now or named before.
fn sync_host_and_route(
    stx: &mut StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    previous: &[iroha_data_model::kaigi::session::KaigiRelayRouteHopV1],
) {
    let current = call.relay_route.iter().flat_map(|route| &route.hops);
    let affected: BTreeSet<&AccountId> = previous
        .iter()
        .chain(current)
        .map(|hop| &hop.relay_id)
        .chain([&call.host])
        .collect();
    for account in affected {
        rows::sync_dependency(stx, call, account);
    }
}

fn report_relay(
    instruction: &ReportKaigiRelayHealth,
    authority: &AccountId,
    stx: &mut StateTransaction<'_, '_>,
) -> Result<(), Error> {
    check_relay_health_notes(instruction)?;
    let call = open_call(stx, &instruction.call_id)?;
    require_host(
        stx,
        &call,
        authority,
        "only the host may report Kaigi relay health",
    )?;
    let route = call
        .relay_route
        .as_ref()
        .filter(|route| {
            route
                .hops
                .iter()
                .any(|hop| hop.relay_id == instruction.relay_id)
        })
        .ok_or_else(|| {
            relay_error("relay health updates require the relay to appear in the active manifest")
        })?;
    ensure_route_relays_registered(stx, &RouteRelays::from(route))?;
    store_relay_health(stx, instruction, authority, call.created_at_ms)
}

fn emit_status(stx: &mut StateTransaction<'_, '_>, call: &KaigiCallV1) {
    let summary = KaigiStatusSummary::new(call.id.clone(), call.status, call.ended_at_ms);
    stx.world
        .emit_events(Some(DomainEvent::KaigiStatusChanged(summary)));
}

/// Publish the size of the room. The root is the value the host's next proofs bind.
fn emit_roster(stx: &mut StateTransaction<'_, '_>, call: &KaigiCallV1) {
    let live = call.live_seats();
    let private = call.privacy_mode == KaigiPrivacyMode::ZkRosterV1;
    let summary = KaigiRosterSummary {
        call: call.id.clone(),
        privacy_mode: call.privacy_mode,
        participant_count: if private { 0 } else { live },
        commitment_count: if private { live } else { 0 },
        // The ledger keeps no list of used nullifiers for a typed call.
        nullifier_count: 0,
        roster_root: private.then(|| call.authorization_root()),
    };
    stx.world
        .emit_events(Some(DomainEvent::KaigiRosterSummary(summary)));
}

fn emit_usage(stx: &mut StateTransaction<'_, '_>, call: &KaigiCallV1) {
    let summary = KaigiUsageSummary {
        call: call.id.clone(),
        total_duration_ms: call.total_duration_ms,
        total_billed_gas: call.total_billed_gas,
        segments_recorded: call.segments_recorded,
    };
    stx.world
        .emit_events(Some(DomainEvent::KaigiUsageSummary(summary)));
}

fn emit_route(
    stx: &mut StateTransaction<'_, '_>,
    call: &KaigiCallV1,
    #[cfg_attr(not(feature = "telemetry"), expect(unused_variables))] action: &'static str,
) {
    let (hop_count, expiry_ms) = call.relay_route.as_ref().map_or((0, 0), |route| {
        (truncate_len(route.hops.len()), route.expiry_ms)
    });
    let summary = KaigiRelayManifestSummary {
        call: call.id.clone(),
        hop_count,
        expiry_ms,
    };
    stx.world
        .emit_events(Some(DomainEvent::KaigiRelayManifestUpdated(summary)));
    #[cfg(feature = "telemetry")]
    record_manifest_telemetry(stx, &call.id, action, hop_count);
}

#[cfg(test)]
pub(super) mod test_support;
#[cfg(test)]
mod tests;
