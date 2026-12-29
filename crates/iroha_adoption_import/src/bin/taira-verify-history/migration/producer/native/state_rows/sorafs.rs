//! Re-key the native `SoraFS` rows by replacing only their account fields.
//!
//! The rest of each authenticated frame is copied as it is. The result must
//! decode as the current type and pass its own validation. The reserve policy
//! digest covers four account IDs, so it changes with them. References to the
//! active policy follow. References to an earlier policy stay: Core only ever
//! compares them with the active digest, and they still differ from it.
use super::{Checked, Rekey, exact};
use iroha_data_model::{
    account::AccountController,
    events::data::sorafs::SorafsReserveLedgerEvent,
    sorafs::{
        provider_admission::history::AdmissionHistoryRecordV1,
        reserve::{
            ReserveAppealRecordV1, ReserveAuthorityPolicyV1, ReserveMovementRecordV1,
            ReserveProviderAccountV1,
            history::{
                ReserveStateV1, decode_reserve_provider_frame, reserve_provider_key,
                reserve_state_key,
            },
        },
    },
};
use iroha_model_base::state_path::StatePath;
use norito::core::{
    WireLayout, frame_bare_with_header_flags, header_flags::COMPACT_LEN,
    read_len_from_slice_with_flags, write_varint_len_to_vec,
};

const APPEAL: &str = "sorafs_reserve_appeal_v1_";
const EVENT: &str = "sorafs_reserve_event_v1_";
const MOVEMENT: &str = "sorafs_reserve_movement_v1_";
const PROVIDER: &str = "sorafs_reserve_provider_v1_";
const ADMISSION: &str = "sorafs/provider_admission/";

// Mirrors the private record in iroha_core's sorafs_reserve.rs.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::smartcontracts::isi::sorafs_reserve::ReservePersistedEventV1")]
struct Event {
    sequence: u64,
    target_block_height: u64,
    event_index: u32,
    event: SorafsReserveLedgerEvent,
}

/// Take a compact struct payload apart into exactly `N` fields.
pub(super) fn split<const N: usize>(mut raw: &[u8]) -> Checked<[Vec<u8>; N]> {
    let mut fields = [const { Vec::new() }; N];
    for field in &mut fields {
        let (len, skip) =
            read_len_from_slice_with_flags(raw, WireLayout::Compact.code()).map_err(|_| 1614u32)?;
        let (value, rest) = raw
            .get(skip..)
            .and_then(|rest| rest.split_at_checked(len))
            .ok_or(1614u32)?;
        *field = value.to_vec();
        raw = rest;
    }
    if !raw.is_empty() {
        return Err(1614);
    }
    Ok(fields)
}

pub(super) fn join(fields: &[Vec<u8>]) -> Vec<u8> {
    let mut raw = Vec::new();
    for field in fields {
        write_varint_len_to_vec(&mut raw, field.len() as u64);
        raw.extend_from_slice(field);
    }
    raw
}

pub(super) fn payload<T: norito::NoritoSerialize>(raw: &[u8]) -> Checked<&[u8]> {
    norito::canonical_frame_payload::<T>(raw, WireLayout::Compact.code()).map_err(|_| 1614)
}

/// Frame a changed payload and require that it is the canonical current value.
pub(super) fn framed<T>(payload: &[u8]) -> Checked<(T, Vec<u8>)>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let raw = frame_bare_with_header_flags::<T>(payload, COMPACT_LEN).map_err(|_| 1615u32)?;
    let value: T =
        norito::decode_canonical_with_limits(&raw, norito::canonical_decode_limits(raw.len()))
            .map_err(|_| 1615u32)?;
    if norito::encode_canonical(&value).map_err(|_| 1615u32)? != raw {
        return Err(1615);
    }
    Ok((value, raw))
}

impl Rekey<'_> {
    pub(super) fn id_field(&mut self, field: &mut Vec<u8>) -> Checked<()> {
        let old: AccountController = exact(field, 1614)?;
        *field = norito::codec::Encode::encode(&self.identity(&old)?);
        Ok(())
    }

    fn optional_id_field(&mut self, field: &mut Vec<u8>) -> Checked<()> {
        match field.as_slice() {
            [0] => Ok(()),
            [1, value @ ..] => {
                let [mut id] = split::<1>(value)?;
                self.id_field(&mut id)?;
                *field = [vec![1], join(&[id])].concat();
                Ok(())
            }
            _ => Err(1614),
        }
    }

    fn policy_reference(&self, field: &mut Vec<u8>) -> Checked<()> {
        let old: [u8; 32] = field.as_slice().try_into().map_err(|_| 1614u32)?;
        if let Some(new) = self.reserve_policies.get(&old) {
            *field = new.to_vec();
        }
        Ok(())
    }

    fn reserve_state(&mut self, raw: &[u8]) -> Checked<([u8; 32], [u8; 32], Vec<u8>)> {
        let [record, head] = split::<2>(payload::<ReserveStateV1>(raw)?)?;
        let [policy, digest, mut activated_by, activated_at] = split::<4>(&record)?;
        let old: [u8; 32] = digest.as_slice().try_into().map_err(|_| 1614u32)?;
        // Fields 5 to 8: custody, treasury, operations and decision accounts.
        let mut fields = split::<14>(&policy)?;
        for field in &mut fields[5..9] {
            self.id_field(field)?;
        }
        self.id_field(&mut activated_by)?;
        let policy = join(&fields);
        let (native, _) = framed::<ReserveAuthorityPolicyV1>(&policy)?;
        let new = native.digest().map_err(|_| 1615u32)?;
        let record = join(&[policy, new.to_vec(), activated_by, activated_at]);
        let (state, bytes) = framed::<ReserveStateV1>(&join(&[record, head]))?;
        state.validate().map_err(|_| 1615u32)?;
        Ok((old, new, bytes))
    }

    /// Learn how the active policy digest moves. Call this for both images of
    /// the reserve state before any other row is converted.
    pub(super) fn learn_reserve_policy(&mut self, path: &StatePath, raw: &[u8]) -> Checked<()> {
        if path != reserve_state_key() {
            return Ok(());
        }
        // A row that no rule can read refuses the State later, with its path.
        let Ok((old, new, _)) = self.reserve_state(raw) else {
            return Ok(());
        };
        if self
            .reserve_policies
            .insert(old, new)
            .is_some_and(|previous| previous != new)
        {
            return Err(1615);
        }
        Ok(())
    }

    fn reserve_provider(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let mut fields = split::<14>(payload::<ReserveProviderAccountV1>(raw)?)?;
        let mut terms = split::<6>(&fields[0])?;
        self.id_field(&mut terms[1])?;
        fields[0] = join(&terms);
        self.policy_reference(&mut fields[1])?;
        let (account, bytes) = framed::<ReserveProviderAccountV1>(&join(&fields))?;
        let provider = account.terms.provider_id;
        if reserve_provider_key(provider) != *path
            || decode_reserve_provider_frame(&bytes, provider).is_err()
        {
            return Err(1615);
        }
        Ok(bytes)
    }

    fn reserve_movement(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let mut fields = split::<12>(payload::<ReserveMovementRecordV1>(raw)?)?;
        self.id_field(&mut fields[4])?;
        self.policy_reference(&mut fields[6])?;
        self.optional_id_field(&mut fields[9])?;
        let (movement, bytes) = framed::<ReserveMovementRecordV1>(&join(&fields))?;
        if path.as_ref() != format!("{MOVEMENT}{}", hex::encode(movement.movement_id)) {
            return Err(1615);
        }
        Ok(bytes)
    }

    fn reserve_event(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let mut fields = split::<4>(payload::<Event>(raw)?)?;
        let mut event = split::<8>(&fields[3])?;
        self.policy_reference(&mut event[3])?;
        self.id_field(&mut event[6])?;
        fields[3] = join(&event);
        let (event, bytes) = framed::<Event>(&join(&fields))?;
        if path.as_ref() != format!("{EVENT}{:016x}", event.sequence) {
            return Err(1615);
        }
        Ok(bytes)
    }

    /// The appeal of a provider against its stage, and the answer.
    fn reserve_appeal(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let mut fields = split::<12>(payload::<ReserveAppealRecordV1>(raw)?)?;
        self.id_field(&mut fields[2])?;
        self.optional_id_field(&mut fields[9])?;
        let (appeal, bytes) = framed::<ReserveAppealRecordV1>(&join(&fields))?;
        if path.as_ref() != format!("{APPEAL}{}", hex::encode(appeal.appeal_id)) {
            return Err(1615);
        }
        Ok(bytes)
    }

    fn admission(&mut self, raw: &[u8]) -> Checked<Vec<u8>> {
        let mut fields = split::<9>(payload::<AdmissionHistoryRecordV1>(raw)?)?;
        if fields[6] == [0] {
            return Ok(raw.to_vec());
        }
        // A later revision commits to the bytes of the one before it. None
        // exists in the reviewed history, and re-linking one needs a new rule.
        if fields[3] != [0] {
            return Err(1616);
        }
        self.optional_id_field(&mut fields[6])?;
        let (_, bytes) = framed::<AdmissionHistoryRecordV1>(&join(&fields))?;
        AdmissionHistoryRecordV1::decode_frame(&bytes).map_err(|_| 1615u32)?;
        Ok(bytes)
    }

    /// Re-key one native `SoraFS` row. `None` means that no rule applies.
    pub(super) fn sorafs(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Option<Vec<u8>>> {
        let text = path.as_ref();
        if path == reserve_state_key() {
            return self.reserve_state(raw).map(|(_, _, bytes)| Some(bytes));
        }
        if text.starts_with(PROVIDER) {
            return self.reserve_provider(path, raw).map(Some);
        }
        if text.starts_with(MOVEMENT) {
            return self.reserve_movement(path, raw).map(Some);
        }
        if text.starts_with(EVENT) {
            return self.reserve_event(path, raw).map(Some);
        }
        if text.starts_with(APPEAL) {
            return self.reserve_appeal(path, raw).map(Some);
        }
        let Some(suffix) = text
            .strip_prefix(ADMISSION)
            .and_then(|rest| rest.split_once('/'))
            .map(|(_, suffix)| suffix)
        else {
            return Ok(None);
        };
        if suffix == "head" || suffix.starts_with("history/") {
            return self.admission(raw).map(Some);
        }
        // The council signed these bytes, or they only count.
        Ok(Some(raw.to_vec()))
    }
}
