//! Bounded complete World-element snapshots authenticated against certified execution.
//!
//! Every element includes its field/key/value hash preimage. An opaque remainder of
//! `LtHash` lanes is never a membership proof: it can be algebraically manufactured.
//! Native publication must capture all canonical elements at the same applied cut.
//! Target values additionally require their real canonical typed preimages.
//!
//! Confidentiality: these unsalted key/value hashes expose all row identities/counts and
//! allow dictionary recovery of low-entropy values. A full snapshot requires all-ledger
//! read authorization even when only selected typed values accompany it. This format is
//! not a privacy-preserving scoped membership or absence proof.

use super::{FinalityError, FinalityReadError, VerifiedSumeragiBlock};
use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::{
    Decode, Encode,
    derive::{JsonDeserialize, JsonSerialize},
};
use std::{collections::BTreeSet, sync::Arc};

/// Number of little-endian u16 lanes in the existing complete World accumulator.
pub const WORLD_STATE_ACCUMULATOR_LANES_V1: usize = 1024;
/// Portable reader bound, not a native consensus invalidity verdict.
pub const MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1: usize = 262_144;
/// Maximum original canonical snapshot frame accepted by the portable reader.
pub const MAX_WORLD_STATE_SNAPSHOT_BYTES_V1: usize = 32 * 1024 * 1024;
const ELEMENT_CONTEXT: &str = "iroha 2026-09-30 world-state lthash16 element v1";
const PATH: &[u8] = b"iroha:world-state:path:v1\0";
const ROOT: &[u8] = b"iroha:world-state:root:v1\0";
const VALUE: &[u8] = b"iroha:world-net-delta:value:bare-v1\0";

/// Independently qualified schemas whose typed field interpretations a reader implements.
///
/// This is a local read policy, never a wire value or a source of finality. Selecting a known
/// candidate must be followed by the ordinary complete-snapshot and typed-preimage verification
/// against the independently selected block. Its certified root binds the schema at that exact
/// height; a server cannot choose a different qualified schema for that root.
pub trait WorldStateSchemaPolicyV1 {
    /// Whether this reader has independently qualified the candidate's field interpretation.
    fn accepts_schema(&self, candidate: Hash) -> bool;

    /// Select a qualified candidate for an existing typed proof verifier.
    ///
    /// # Errors
    /// The candidate is not qualified. Success alone does not authenticate the candidate.
    fn select_schema(&self, candidate: Hash) -> Result<Hash, FinalityError> {
        if self.accepts_schema(candidate) {
            Ok(candidate)
        } else {
            Err(fail("World snapshot schema is not independently qualified"))
        }
    }
}

impl WorldStateSchemaPolicyV1 for Hash {
    fn accepts_schema(&self, candidate: Hash) -> bool {
        *self == candidate
    }
}

impl WorldStateSchemaPolicyV1 for [Hash] {
    fn accepts_schema(&self, candidate: Hash) -> bool {
        self.contains(&candidate)
    }
}

impl<T: WorldStateSchemaPolicyV1 + ?Sized> WorldStateSchemaPolicyV1 for &T {
    fn accepts_schema(&self, candidate: Hash) -> bool {
        (**self).accepts_schema(candidate)
    }
}

/// Stable canonical World field kinds used by the native authority registry.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    JsonSerialize,
    JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(tag = "kind", content = "value", deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::WorldStateElementKindV1")]
pub enum WorldStateElementKindV1 {
    /// A keyed table entry, stable discriminant zero.
    Table,
    /// The sole value of a canonical cell, stable discriminant one.
    Cell,
}
impl WorldStateElementKindV1 {
    fn tag(self) -> u8 {
        match self {
            Self::Table => 0,
            Self::Cell => 1,
        }
    }
}

/// Complete hash preimage of one canonical World element, without unrelated values.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    JsonSerialize,
    JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields, no_fast_from_json)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::WorldStateSnapshotEntryV1")]
pub struct WorldStateSnapshotEntryV1 {
    /// Full native registry identity, including the canonical `triggers.*` children.
    pub field_id: String,
    /// Exact native registry kind.
    pub kind: WorldStateElementKindV1,
    /// Bare canonical key hash for a table; explicit absence for a cell.
    #[norito(required)]
    pub key_hash: Option<Hash>,
    /// Canonical semantic value hash supplied by the field owner.
    pub value_hash: Hash,
}

/// Data-only full snapshot; callers cannot select authority by decoding it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    JsonSerialize,
    JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields, no_fast_from_json)]
#[norito_schema(
    name = "iroha_data_model::sumeragi_finality::WorldStateSnapshotV1",
    frame = "iroha.sumeragi.world-state-snapshot.v1"
)]
pub struct WorldStateSnapshotV1 {
    /// Actual native registry schema commitment, itself bound by the certified root.
    pub schema_hash: Hash,
    /// Every canonical element, in strict field/kind/key-hash order.
    pub entries: Vec<WorldStateSnapshotEntryV1>,
}

/// Snapshot authenticated against one opaque certified execution decision.
/// This is ledger-content evidence; it does not grant deployment or release custody.
#[derive(Debug, Clone)]
pub struct VerifiedWorldStateSnapshotV1 {
    height: u64,
    context_id: Hash,
    world_root: Hash,
    schema_hash: Hash,
    block_time_ms: u64,
    entries: Arc<[WorldStateSnapshotEntryV1]>,
}

fn fail(reason: &str) -> FinalityError {
    FinalityError(reason.into())
}
fn valid_hash(hash: Hash) -> bool {
    let bytes = hash.as_ref();
    bytes[31] & 1 == 1 && !(bytes[..31].iter().all(|byte| *byte == 0) && bytes[31] == 1)
}

/// Exact existing path hash; the kind is part of the field identity.
/// World fields and the trigger owner's fields retain their registry namespaces.
/// # Errors
/// Invalid or unbounded canonical field identity.
pub fn world_state_path_hash_v1(
    field_id: &str,
    kind: WorldStateElementKindV1,
) -> Result<Hash, FinalityError> {
    // Trigger child tables use these exact registry identities. Hash their
    // declared namespaces without aliases or derived trigger indexes.
    let trigger_child = matches!(
        field_id,
        "triggers.data"
            | "triggers.pipeline"
            | "triggers.time"
            | "triggers.by_call"
            | "triggers.contracts"
    );
    let world_field = field_id.strip_prefix("world.");
    if (!trigger_child && world_field.is_none_or(|field| field.split('.').any(str::is_empty)))
        || field_id.len() > 192
        || !field_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.'))
    {
        return Err(fail("World snapshot field identity is invalid"));
    }
    let len = field_id.len() as u64;
    Ok(Hash::new_from_chunks(&[
        PATH,
        &[kind.tag()],
        &len.to_le_bytes(),
        field_id.as_bytes(),
    ]))
}

/// Expand a complete canonical element preimage using the existing `LtHash` context.
/// This arithmetic helper supplies no membership or finality authority.
#[must_use]
pub fn world_state_element_v1(
    path: &Hash,
    key: Option<&Hash>,
    value: &Hash,
) -> [u8; 2 * WORLD_STATE_ACCUMULATOR_LANES_V1] {
    static DOMAIN: std::sync::LazyLock<blake3::Hasher> =
        std::sync::LazyLock::new(|| blake3::Hasher::new_derive_key(ELEMENT_CONTEXT));
    let mut hasher = DOMAIN.clone();
    hasher.update(path.as_ref());
    hasher.update(&[u8::from(key.is_some())]);
    hasher.update(key.map_or(&[0; Hash::LENGTH], |key| key.as_ref()));
    hasher.update(value.as_ref());
    let mut lanes = [0; 2 * WORLD_STATE_ACCUMULATOR_LANES_V1];
    hasher.finalize_xof().fill(&mut lanes);
    lanes
}

/// Hash the existing complete accumulator; no root can authenticate its own inputs.
#[must_use]
pub fn world_state_root_from_accumulator_v1(
    schema: Hash,
    entries: u64,
    lanes: &[u16; WORLD_STATE_ACCUMULATOR_LANES_V1],
) -> Hash {
    let mut bytes = [0; 2 * WORLD_STATE_ACCUMULATOR_LANES_V1];
    for (encoded, lane) in bytes.as_chunks_mut::<2>().0.iter_mut().zip(lanes) {
        encoded.copy_from_slice(&lane.to_le_bytes());
    }
    Hash::new_from_chunks(&[ROOT, schema.as_ref(), &entries.to_le_bytes(), &bytes])
}

/// Exact existing semantic-value hash with bare Norito V1 payload and encoded length.
/// Cache-bearing native fields must supply their registry-declared semantic projection.
/// # Errors
/// Canonical payload encoding or streaming hash failure.
pub fn world_state_value_hash_v1<T: norito::codec::Encode>(
    value: &T,
) -> Result<Hash, FinalityError> {
    Hash::new_from_writer(|mut writer| {
        writer.write_all(VALUE)?;
        let len = norito::codec::encode_adaptive_into(value, &mut writer)
            .map_err(std::io::Error::other)?;
        let len = u64::try_from(len)
            .map_err(|_| std::io::Error::other("World value length exceeds u64"))?;
        writer.write_all(&len.to_le_bytes())
    })
    .map_err(|_| fail("World snapshot canonical value encoding failed"))
}

impl WorldStateSnapshotV1 {
    /// Decode only an exact bounded original canonical native frame.
    /// # Errors
    /// Oversized, noncanonical, truncated, invalid or duplicate-entry snapshot, or the
    /// original unfinished decoder refusal. Resource refusal grants no invalidity verdict.
    pub fn decode_bounded_canonical(wire: &[u8]) -> Result<Self, FinalityReadError> {
        if wire.is_empty() || wire.len() > MAX_WORLD_STATE_SNAPSHOT_BYTES_V1 {
            return Err(fail("World snapshot original exceeds its byte bound").into());
        }
        let value: Self = norito::decode_canonical_for_admission(
            wire,
            norito::canonical_decode_limits(MAX_WORLD_STATE_SNAPSHOT_BYTES_V1),
        )?;
        value.root()?;
        Ok(value)
    }

    /// Recompute the complete World root from every full element preimage.
    /// This result remains untrusted until compared with certified execution.
    /// # Errors
    /// Bounds, invalid kind/key/hash, duplicate identity or noncanonical order.
    pub fn root(&self) -> Result<Hash, FinalityError> {
        let mut lanes = [0u16; WORLD_STATE_ACCUMULATOR_LANES_V1];
        self.visit_checked_entries(|_, entry, path| add_element(&mut lanes, entry, path))?;
        Ok(self.finish_root(&lanes))
    }

    fn finish_root(&self, lanes: &[u16; WORLD_STATE_ACCUMULATOR_LANES_V1]) -> Hash {
        world_state_root_from_accumulator_v1(self.schema_hash, self.entries.len() as u64, lanes)
    }

    fn visit_checked_entries(
        &self,
        mut visit: impl FnMut(usize, &WorldStateSnapshotEntryV1, &Hash),
    ) -> Result<(), FinalityError> {
        if self.entries.len() > MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1 || !valid_hash(self.schema_hash)
        {
            return Err(fail("World snapshot entries or schema exceed their bound"));
        }
        let mut previous = None;
        let mut field_path = None;
        for (position, entry) in self.entries.iter().enumerate() {
            if !valid_hash(entry.value_hash)
                || entry.key_hash.is_some_and(|key| !valid_hash(key))
                || (entry.kind == WorldStateElementKindV1::Table) != entry.key_hash.is_some()
            {
                return Err(fail(
                    "World snapshot element kind or canonical hashes differ",
                ));
            }
            let identity = (&entry.field_id, entry.kind, entry.key_hash);
            if previous.as_ref().is_some_and(|prior| prior >= &identity) {
                return Err(fail(
                    "World snapshot repeats or reorders an element identity",
                ));
            }
            // Strict field-first ordering makes all rows of one field contiguous.
            // Detect a kind boundary without an auxiliary allocation at this cut.
            if previous
                .as_ref()
                .is_some_and(|(field, kind, _)| *field == &entry.field_id && *kind != entry.kind)
            {
                return Err(fail("World snapshot gives one field incompatible kinds"));
            }
            // Ordered table rows share an identical field path. The identity check
            // above still validates every row and refuses mixed kinds in one field.
            let path = match field_path {
                Some((field, path)) if field == entry.field_id.as_str() => path,
                _ => {
                    let path = world_state_path_hash_v1(&entry.field_id, entry.kind)?;
                    field_path = Some((entry.field_id.as_str(), path));
                    path
                }
            };
            previous = Some(identity);
            visit(position, entry, &path);
        }
        Ok(())
    }

    /// Authenticate the complete snapshot against an opaque certified successor block.
    /// The caller must independently select the verifier's real root and fresh tip.
    /// # Errors
    /// Genesis-only execution, invalid snapshot, or a different certified World root.
    pub fn authenticate(
        &self,
        block: &VerifiedSumeragiBlock,
    ) -> Result<VerifiedWorldStateSnapshotV1, FinalityError> {
        self.authenticate_root(block, self.root()?)
    }

    fn authenticate_root(
        &self,
        block: &VerifiedSumeragiBlock,
        world_root: Hash,
    ) -> Result<VerifiedWorldStateSnapshotV1, FinalityError> {
        if block.height() < 2 || block.execution().world_state_root != world_root {
            return Err(fail(
                "World snapshot differs from certified successor execution",
            ));
        }
        Ok(VerifiedWorldStateSnapshotV1 {
            height: block.height(),
            context_id: block.context_id(),
            world_root,
            schema_hash: self.schema_hash,
            block_time_ms: block.header().creation_time_ms,
            entries: Arc::from(self.entries.clone()),
        })
    }
}

fn add_element(
    lanes: &mut [u16; WORLD_STATE_ACCUMULATOR_LANES_V1],
    entry: &WorldStateSnapshotEntryV1,
    path: &Hash,
) {
    let element = world_state_element_v1(path, entry.key_hash.as_ref(), &entry.value_hash);
    for (lane, bytes) in lanes.iter_mut().zip(element.as_chunks::<2>().0) {
        *lane = lane.wrapping_add(u16::from_le_bytes(*bytes));
    }
}

const ROOT_REFERENCE_RANGE: usize = 256;

/// Precomputed native accumulator contributions for contiguous ranges of an immutable snapshot.
/// Equal ranges can be added together when computing the root of a subsequent complete snapshot.
pub struct WorldStateRootReferenceV1 {
    original: WorldStateSnapshotV1,
    ranges: Vec<[u16; WORLD_STATE_ACCUMULATOR_LANES_V1]>,
}

impl WorldStateRootReferenceV1 {
    /// Prepare a bounded reference from the canonical entry identities and their values.
    ///
    /// # Errors
    /// Rejects malformed or oversized snapshots and storage reservation failures.
    pub fn new(original: WorldStateSnapshotV1) -> Result<Self, FinalityError> {
        if original.entries.len() > MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1 {
            return Err(fail("World snapshot reference exceeds its entry bound"));
        }
        let mut ranges = Vec::new();
        ranges
            .try_reserve_exact(original.entries.len().div_ceil(ROOT_REFERENCE_RANGE))
            .map_err(|_| fail("World snapshot reference allocation failed"))?;
        original.visit_checked_entries(|position, entry, path| {
            if position.is_multiple_of(ROOT_REFERENCE_RANGE) {
                ranges.push([0; WORLD_STATE_ACCUMULATOR_LANES_V1]);
            }
            add_element(&mut ranges[position / ROOT_REFERENCE_RANGE], entry, path);
        })?;
        Ok(Self { original, ranges })
    }

    /// Recompute the native root, reusing only ranges whose complete entry preimages match.
    /// The caller still compares the result with its independently verified certificate.
    ///
    /// # Errors
    /// Reports the same canonical order, identity, hash and bound failures as `WorldStateSnapshotV1::root`.
    pub fn root_for(&self, current: &WorldStateSnapshotV1) -> Result<Hash, FinalityError> {
        use core::cmp::Ordering;
        if self.original.schema_hash != current.schema_hash {
            return current.root();
        }
        let mut lanes = [0u16; WORLD_STATE_ACCUMULATOR_LANES_V1];
        let mut ranges = self
            .original
            .entries
            .chunks(ROOT_REFERENCE_RANGE)
            .zip(&self.ranges)
            .peekable();
        let mut checked_through = 0;
        current.visit_checked_entries(|position, entry, path| {
            if position < checked_through {
                return;
            }
            while let Some(&(range, sums)) = ranges.peek() {
                let first = &range[0];
                let order = (&first.field_id, first.kind, first.key_hash).cmp(&(
                    &entry.field_id,
                    entry.kind,
                    entry.key_hash,
                ));
                match order {
                    Ordering::Less => {
                        ranges.next();
                    }
                    Ordering::Greater => break,
                    Ordering::Equal => {
                        ranges.next();
                        let end = position + range.len();
                        if current.entries.get(position..end) == Some(range) {
                            for (lane, contribution) in lanes.iter_mut().zip(sums) {
                                *lane = lane.wrapping_add(*contribution);
                            }
                            checked_through = end;
                            return;
                        }
                        break;
                    }
                }
            }
            add_element(&mut lanes, entry, path);
        })?;
        Ok(current.finish_root(&lanes))
    }

    /// Authenticate the entire current snapshot against the supplied verified successor.
    ///
    /// # Errors
    /// Rejects invalid snapshots, genesis, and a different certified World root.
    pub fn authenticate(
        &self,
        current: &WorldStateSnapshotV1,
        block: &VerifiedSumeragiBlock,
    ) -> Result<VerifiedWorldStateSnapshotV1, FinalityError> {
        current.authenticate_root(block, self.root_for(current)?)
    }
}

impl VerifiedWorldStateSnapshotV1 {
    const NOT_A_TABLE: &str = "Selected canonical native field is not a table";

    // Both authentication paths run visit_checked_entries. Each field is a contiguous
    // run of strictly increasing table keys or one cell. Match that cell for any key
    // so a single search distinguishes an incompatible kind from an absent key.
    fn table_contains_key(
        &self,
        field: &str,
        key: Hash,
        kind_error: &str,
    ) -> Result<bool, FinalityError> {
        let found = self.entries.binary_search_by(|entry| {
            entry
                .field_id
                .as_str()
                .cmp(field)
                .then_with(|| match entry.kind {
                    WorldStateElementKindV1::Table => entry.key_hash.cmp(&Some(key)),
                    WorldStateElementKindV1::Cell => core::cmp::Ordering::Equal,
                })
        });
        match found {
            Ok(i) if self.entries[i].kind != WorldStateElementKindV1::Table => {
                Err(fail(kind_error))
            }
            Ok(_) => Ok(true),
            Err(_) => Ok(false),
        }
    }

    // Within the suffix starting at the lower bound, equality is a prefix predicate.
    fn table_entries(&self, field: &str) -> Result<&[WorldStateSnapshotEntryV1], FinalityError> {
        let start = self
            .entries
            .partition_point(|entry| entry.field_id.as_str() < field);
        let tail = &self.entries[start..];
        let rows = &tail[..tail.partition_point(|entry| entry.field_id == field)];
        if rows
            .first()
            .is_some_and(|entry| entry.kind != WorldStateElementKindV1::Table)
        {
            return Err(fail(Self::NOT_A_TABLE));
        }
        Ok(rows)
    }

    /// Height of the same certified applied-cut World root.
    #[must_use]
    pub fn height(&self) -> u64 {
        self.height
    }
    /// Exact certified consensus decision used to authenticate these values.
    #[must_use]
    pub fn context_id(&self) -> Hash {
        self.context_id
    }
    /// Certified complete World root, distinct from the ordinary write-witness root.
    #[must_use]
    pub fn world_root(&self) -> Hash {
        self.world_root
    }

    /// Registry schema commitment authenticated by this complete World root.
    /// Typed field interpretation must compare it with an independently selected
    /// native registry; an authenticated foreign schema does not authorize absence.
    #[must_use]
    pub fn schema_hash(&self) -> Hash {
        self.schema_hash
    }

    /// Original ledger timestamp of the same opaque certified execution decision.
    /// Native lease evaluation must use this time rather than a supplied wall clock.
    #[must_use]
    pub fn block_time_ms(&self) -> u64 {
        self.block_time_ms
    }

    /// Prove that an exact native asset-definition key is absent from the complete
    /// certified World snapshot. The field and key type are fixed by the native
    /// authority registry; derived alias/domain indexes are not absence authority.
    ///
    /// The caller must select the real network, qualified schema and fresh applied
    /// cut independently. HTTP errors, an unavailable asset-specific publisher,
    /// unverified snapshot data or failed membership checks cannot call this API.
    ///
    /// # Errors
    /// Canonical key encoding fails, the exact definition exists, or the selected
    /// native field has an incompatible kind.
    pub fn verify_asset_definition_absent(
        &self,
        asset: &crate::asset::AssetDefinitionId,
    ) -> Result<(), FinalityError> {
        const FIELD: &str = "world.asset_definitions";
        let key = world_state_value_hash_v1(asset)?;
        if self.table_contains_key(FIELD, key, "Asset definition field is not a native table")? {
            return Err(fail(
                "Certified World snapshot contains the asset definition",
            ));
        }
        Ok(())
    }

    /// Prove an exact canonical universal account key exists, without projecting its value.
    /// # Errors
    /// Missing key, incompatible field kind, or failed canonical key encoding.
    pub fn verify_account_key_present(
        &self,
        key: &crate::account::AccountId,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_present("world.accounts", key)
    }

    /// Prove an exact canonical definition key exists, without projecting its value.
    /// # Errors
    /// Missing key, incompatible field kind, or failed canonical key encoding.
    pub fn verify_asset_definition_key_present(
        &self,
        key: &crate::asset::AssetDefinitionId,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_present("world.asset_definitions", key)
    }

    /// Prove an exact canonical domain key exists, without projecting its owner.
    /// # Errors
    /// Missing key, incompatible field kind, or failed canonical key encoding.
    pub fn verify_domain_key_present(
        &self,
        key: &iroha_model_base::domain::DomainId,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_present("world.domains", key)
    }

    fn verify_native_table_key_present<K: norito::codec::Encode>(
        &self,
        field: &str,
        key: &K,
    ) -> Result<(), FinalityError> {
        let key = world_state_value_hash_v1(key)?;
        if self.table_contains_key(field, key, Self::NOT_A_TABLE)? {
            return Ok(());
        }
        Err(fail("Certified canonical native table omits the exact key"))
    }

    /// Prove the exact asset has no direct-dataspace home at this certified complete cut.
    /// The caller independently selects the canonical native World schema. This check
    /// does not authenticate the asset definition or its domain; those require exact
    /// semantic membership at the same cut. Query errors and derived indexes are not
    /// absence evidence.
    /// # Errors
    /// Present or unencodable key, or incompatible native table kind.
    pub fn verify_asset_definition_direct_home_absent(
        &self,
        key: &crate::asset::AssetDefinitionId,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.asset_definition_direct_homes", key)
    }

    // Exact-key completeness helpers below name fixed canonical native tables.
    // The separate finite-domain verifier checks complete native table containment;
    // derived indexes and partial snapshots never establish any absence.
    fn verify_native_table_keys_complete<K: norito::codec::Encode>(
        &self,
        field: &str,
        keys: &[K],
    ) -> Result<(), FinalityError> {
        if keys.len() > MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1 {
            return Err(fail("Native table key originals exceed their bound"));
        }
        let mut supplied = BTreeSet::new();
        for key in keys {
            if !supplied.insert(world_state_value_hash_v1(key)?) {
                return Err(fail("Native table key originals repeat a canonical key"));
            }
        }
        // The certified keys are already sorted and unique. Keep checking each
        // hash before reporting a set mismatch, even if the lengths differ.
        let rows = self.table_entries(field)?;
        let mut exact = rows.len() == supplied.len();
        let mut supplied = supplied.iter();
        for entry in rows {
            let key = entry
                .key_hash
                .as_ref()
                .ok_or_else(|| fail("Native table key hash is absent"))?;
            exact &= supplied.next() == Some(key);
        }
        if !exact {
            return Err(fail(
                "Native table key originals omit or add a certified canonical key",
            ));
        }
        Ok(())
    }

    /// Authenticate absence of the exact optional committed protocol-policy row.
    /// # Errors
    /// The complete certified World contains the key, the field is not a table, or encoding fails.
    pub fn verify_privacy_protocol_policy_absent(
        &self,
        protocol: crate::privacy::PrivacyRuntimeProtocolIdV1,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent(
            "world.privacy_protocol_policies",
            &crate::privacy::PrivacyProtocolPolicyKeyV1::new(protocol),
        )
    }

    fn verify_native_table_key_absent<K: norito::codec::Encode>(
        &self,
        field: &str,
        key: &K,
    ) -> Result<(), FinalityError> {
        let key = world_state_value_hash_v1(key)?;
        if self.table_contains_key(field, key, Self::NOT_A_TABLE)? {
            return Err(fail(
                "Certified canonical native table contains the exact key",
            ));
        }
        Ok(())
    }

    /// Authenticate every key original of the fixed canonical `world.assets` table.
    /// Values and interpretation require their separate exact native preimages.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_asset_keys_complete(
        &self,
        keys: &[crate::asset::AssetId],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.assets", keys)
    }

    /// Prove the exact native typed key is absent from `world.assets` at this certified complete cut.
    /// HTTP failures, partial snapshots and derived indexes provide no absence authority.
    /// # Errors
    /// The key exists, has invalid encoding, or the native field has an incompatible kind.
    pub fn verify_asset_absent(&self, key: &crate::asset::AssetId) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.assets", key)
    }

    /// Prove this exact provider key is absent from the native credit table at this certified cut.
    /// The caller must independently select the canonical native World schema. Transport errors,
    /// missing partitions and query indexes cannot establish credit absence.
    /// # Errors
    /// The key is present, unencodable, or the fixed native field has an incompatible kind.
    pub fn verify_provider_credit_absent(
        &self,
        provider: &crate::sorafs::capacity::ProviderId,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.provider_credit_ledger", provider)
    }

    /// Prove this provider key is absent from the complete native capacity table at this cut.
    /// Absence grants no first-install CAS, capacity, funding or service authority.
    /// # Errors
    /// The key exists, has invalid encoding, or the fixed native field is not a table.
    pub fn verify_capacity_declaration_absent(
        &self,
        provider: &crate::sorafs::capacity::ProviderId,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.capacity_declarations", provider)
    }

    /// Authenticate every key original of the fixed canonical `world.asset_definition_alias_bindings` table.
    /// Values and interpretation require their separate exact native preimages.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_asset_definition_alias_binding_keys_complete(
        &self,
        keys: &[crate::asset::AssetDefinitionId],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.asset_definition_alias_bindings", keys)
    }

    /// Prove one exact native asset-definition alias binding is absent at this complete certified cut.
    /// A query-materialized `alias=None` and a failed query cannot establish this fact.
    /// Callers must independently enforce the selected native registry schema before interpreting it.
    /// # Errors
    /// The exact definition key is present, has invalid encoding, or the fixed native field is not a table.
    pub fn verify_asset_definition_alias_binding_absent(
        &self,
        definition: &crate::asset::AssetDefinitionId,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.asset_definition_alias_bindings", definition)
    }

    /// Authenticate every canonical key original of `world.account_aliases`.
    /// Account rows, rekey bindings and current SNS leases require their separate
    /// exact native preimages; this proves no derived resolver result by itself.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_account_alias_keys_complete(
        &self,
        keys: &[crate::account::rekey::AccountAlias],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.account_aliases", keys)
    }

    /// Authenticate every key original of the fixed canonical `world.smart_contract_state` table.
    /// Values and interpretation require their separate exact native preimages.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_smart_contract_state_keys_complete(
        &self,
        keys: &[iroha_model_base::state_path::StatePath],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.smart_contract_state", keys)
    }

    /// Prove an exact canonical native state path is absent at this complete certified cut.
    /// The caller must independently select the qualified schema and fresh decision.
    /// # Errors
    /// The key exists, cannot be encoded, or the canonical field has another kind.
    pub fn verify_smart_contract_state_absent(
        &self,
        key: &iroha_model_base::state_path::StatePath,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.smart_contract_state", key)
    }

    /// Authenticate every key original of the fixed canonical `world.fee_sponsor_programs` table.
    /// Values and interpretation require their separate exact native preimages.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_fee_sponsor_program_keys_complete(
        &self,
        keys: &[crate::nexus::FeeSponsorProgramId],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.fee_sponsor_programs", keys)
    }

    /// Prove the exact native typed key is absent from `world.fee_sponsor_programs` at this certified complete cut.
    /// HTTP failures, partial snapshots and derived indexes provide no absence authority.
    /// # Errors
    /// The key exists, has invalid encoding, or the native field has an incompatible kind.
    pub fn verify_fee_sponsor_program_absent(
        &self,
        key: &crate::nexus::FeeSponsorProgramId,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.fee_sponsor_programs", key)
    }

    /// Authenticate every key original of the fixed canonical `world.fee_sponsor_program_revisions` table.
    /// Values and interpretation require their separate exact native preimages.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_fee_sponsor_program_revision_keys_complete(
        &self,
        keys: &[crate::nexus::FeeSponsorProgramRevisionKey],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.fee_sponsor_program_revisions", keys)
    }

    /// Prove the exact native typed key is absent from `world.fee_sponsor_program_revisions` at this certified complete cut.
    /// HTTP failures, partial snapshots and derived indexes provide no absence authority.
    /// # Errors
    /// The key exists, has invalid encoding, or the native field has an incompatible kind.
    pub fn verify_fee_sponsor_program_revision_absent(
        &self,
        key: &crate::nexus::FeeSponsorProgramRevisionKey,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.fee_sponsor_program_revisions", key)
    }

    /// Authenticate every key original of the fixed canonical `world.fee_sponsor_enrollments` table.
    /// Values and interpretation require their separate exact native preimages.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_fee_sponsor_enrollment_keys_complete(
        &self,
        keys: &[crate::nexus::FeeSponsorEnrollmentKey],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.fee_sponsor_enrollments", keys)
    }

    /// Prove the exact native typed key is absent from `world.fee_sponsor_enrollments` at this certified complete cut.
    /// HTTP failures, partial snapshots and derived indexes provide no absence authority.
    /// # Errors
    /// The key exists, has invalid encoding, or the native field has an incompatible kind.
    pub fn verify_fee_sponsor_enrollment_absent(
        &self,
        key: &crate::nexus::FeeSponsorEnrollmentKey,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.fee_sponsor_enrollments", key)
    }

    /// Authenticate every key original of the fixed canonical `world.fee_sponsor_vaults` table.
    /// Values and interpretation require their separate exact native preimages.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_fee_sponsor_vault_keys_complete(
        &self,
        keys: &[crate::nexus::FeeSponsorVaultKey],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.fee_sponsor_vaults", keys)
    }

    /// Prove the exact native typed key is absent from `world.fee_sponsor_vaults` at this certified complete cut.
    /// HTTP failures, partial snapshots and derived indexes provide no absence authority.
    /// # Errors
    /// The key exists, has invalid encoding, or the native field has an incompatible kind.
    pub fn verify_fee_sponsor_vault_absent(
        &self,
        key: &crate::nexus::FeeSponsorVaultKey,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.fee_sponsor_vaults", key)
    }

    /// Authenticate every key original of the fixed canonical `world.fee_sponsor_budget_counters` table.
    /// Values and interpretation require their separate exact native preimages.
    /// # Errors
    /// Incompatible field kind, duplicate, missing, extra or unencodable keys.
    pub fn verify_fee_sponsor_budget_counter_keys_complete(
        &self,
        keys: &[crate::nexus::FeeSponsorBudgetCounterKey],
    ) -> Result<(), FinalityError> {
        self.verify_native_table_keys_complete("world.fee_sponsor_budget_counters", keys)
    }

    /// Prove the exact native typed key is absent from `world.fee_sponsor_budget_counters` at this certified complete cut.
    /// HTTP failures, partial snapshots and derived indexes provide no absence authority.
    /// # Errors
    /// The key exists, has invalid encoding, or the native field has an incompatible kind.
    pub fn verify_fee_sponsor_budget_counter_absent(
        &self,
        key: &crate::nexus::FeeSponsorBudgetCounterKey,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.fee_sponsor_budget_counters", key)
    }

    /// Prove every retained key of a certified table belongs to a finite candidate domain.
    ///
    /// This authenticates containment, not the presence of every candidate or any value.
    /// Callers must separately authenticate the selected semantic row. For ordered version
    /// domains it excludes an omitted newer key without requiring retired row values.
    /// # Errors
    /// Refuses an oversized or repeated candidate domain, a non-table field, or any retained
    /// key outside the domain. Empty certified tables satisfy an empty domain.
    pub fn verify_table_keys_within<K: norito::codec::Encode>(
        &self,
        field: &str,
        candidates: &[K],
    ) -> Result<(), FinalityError> {
        world_state_path_hash_v1(field, WorldStateElementKindV1::Table)?;
        if candidates.len() > MAX_WORLD_STATE_SNAPSHOT_ENTRIES_V1 {
            return Err(fail("Native table candidate domain exceeds its bound"));
        }
        let mut allowed = BTreeSet::new();
        for candidate in candidates {
            if !allowed.insert(world_state_value_hash_v1(candidate)?) {
                return Err(fail("Native table candidate domain repeats a key"));
            }
        }
        // Both sequences are strictly increasing, so each candidate is needed at most once.
        let mut allowed = allowed.iter();
        for entry in self.table_entries(field)? {
            if !entry
                .key_hash
                .is_some_and(|key| allowed.any(|candidate| *candidate == key))
            {
                return Err(fail(
                    "Certified native table contains a key outside the candidate domain",
                ));
            }
        }
        Ok(())
    }

    /// Authenticate absence of a route revision's risk row at this complete certified cut.
    /// An omitted status response alone cannot establish zero risk or lack of a rotation.
    /// # Errors
    /// Present key, incompatible table kind or key encoding failure.
    pub fn verify_sccp_risk_absent(
        &self,
        network: crate::bridge::SccpNetworkV1,
        revision: u32,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent(
            "world.sccp_risk",
            &crate::sccp::risk::risk_key(network, revision),
        )
    }

    /// Authenticate the zero (absent) pending-refund amount for a route revision.
    /// # Errors
    /// Present key, incompatible table kind or key encoding failure.
    pub fn verify_sccp_pending_refunds_absent(
        &self,
        network: crate::bridge::SccpNetworkV1,
        revision: u32,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent(
            "world.sccp_pending_refund_amount",
            &(network, revision),
        )
    }

    /// Prove an exact nullifier key absent from the complete canonical private pool table.
    /// The caller independently selects native schema and certified cut; derived recipient
    /// indexes and failed membership queries cannot authorize this absence.
    /// # Errors
    /// Present or unencodable key, or incompatible native table kind.
    pub fn verify_private_settlement_nullifier_absent(
        &self,
        key: &crate::nexus::PrivateSettlementNullifierKeyV1,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.private_settlement_nullifiers", key)
    }

    /// Prove an exact output key absent from the same complete canonical private pool table.
    /// This historical fact does not reserve an output or authorize a subsequent payment.
    /// # Errors
    /// Present or unencodable key, or incompatible native table kind.
    pub fn verify_private_settlement_output_absent(
        &self,
        key: &crate::nexus::PrivateSettlementOutputKeyV1,
    ) -> Result<(), FinalityError> {
        self.verify_native_table_key_absent("world.private_settlement_outputs", key)
    }

    /// Verify exact canonical key and semantic value preimages for a native table row.
    /// # Errors
    /// Encoding error, absent row or changed canonical value.
    pub fn verify_table_value<K: norito::codec::Encode, V: norito::codec::Encode>(
        &self,
        field: &str,
        key: &K,
        value: &V,
    ) -> Result<(), FinalityError> {
        self.verify_value(
            field,
            WorldStateElementKindV1::Table,
            Some(world_state_value_hash_v1(key)?),
            world_state_value_hash_v1(value)?,
        )
    }
    /// Authenticate a definition's direct dataspace home at this exact certified World cut.
    ///
    /// The definition, its direct-home row and its live incarnation must each match their
    /// canonical table values. The definition must be domainless and the row must name exactly
    /// `expected_dataspace`, which is never the universal dataspace. This never derives a home
    /// from aliases, Parameters or monetary balance scope.
    /// Query-materialized aliases are excluded from the canonical definition preimage: aliases
    /// live in `world.asset_definition_alias_bindings`. This verifies no alias claim or lease.
    /// # Errors
    /// Refuses absent, changed, conflicting, universal or foreign-incarnation home originals.
    pub fn verify_asset_definition_direct_home(
        &self,
        definition: &crate::asset::AssetDefinition,
        home: &crate::asset::AssetDefinitionDirectHomeV1,
        expected_dataspace: iroha_model_base::topology::DataSpaceId,
    ) -> Result<(), FinalityError> {
        use crate::{Identifiable, asset::AssetDefinitionHome};
        if expected_dataspace == iroha_model_base::topology::DataSpaceId::UNIVERSAL
            || definition.owning_domain.is_some()
            || home.dataspace_id != expected_dataspace
            || home.validate().is_err()
            || AssetDefinitionHome::from_definition(definition, Some(home.dataspace_id))
                .map_err(|_| fail("direct asset home conflicts with definition"))?
                != AssetDefinitionHome::Dataspace(expected_dataspace)
        {
            return Err(fail("direct asset home row differs from the expected home"));
        }
        let mut stored_definition = definition.clone();
        stored_definition.alias = None;
        self.verify_table_value(
            "world.asset_definitions",
            definition.id(),
            &stored_definition,
        )?;
        self.verify_table_value("world.asset_definition_direct_homes", definition.id(), home)?;
        self.verify_table_value(
            "world.axt_asset_incarnations",
            definition.id(),
            &home.incarnation,
        )
    }

    /// Verify an exact canonical semantic cell value (e.g. the governed release registry).
    /// # Errors
    /// Encoding error, absent cell or changed canonical value.
    pub fn verify_cell_value<V: norito::codec::Encode>(
        &self,
        field: &str,
        value: &V,
    ) -> Result<(), FinalityError> {
        self.verify_value(
            field,
            WorldStateElementKindV1::Cell,
            None,
            world_state_value_hash_v1(value)?,
        )
    }
    fn verify_value(
        &self,
        field: &str,
        kind: WorldStateElementKindV1,
        key: Option<Hash>,
        value: Hash,
    ) -> Result<(), FinalityError> {
        world_state_path_hash_v1(field, kind)?;
        let index = self
            .entries
            .binary_search_by(|entry| {
                (entry.field_id.as_str(), entry.kind, entry.key_hash).cmp(&(field, kind, key))
            })
            .map_err(|_| fail("World snapshot does not contain the selected native value"))?;
        if self.entries[index].value_hash != value {
            return Err(fail("World snapshot canonical value preimage differs"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

/// The frozen native World commitment definition used by the LtHash16 interpreter.
/// Core derives the same identity from its scheme and parameters in the release catalog.
#[must_use]
pub fn lthash16_world_profile_v1() -> crate::runtime::definition::DefinitionId {
    crate::runtime::definition::DefinitionId([
        0xe7, 0x24, 0x62, 0xa8, 0x44, 0x69, 0xa7, 0xf4, 0x15, 0xd7, 0xbf, 0xe3, 0x09, 0x70, 0x9e,
        0x33, 0xb0, 0xdb, 0x46, 0xa5, 0x11, 0x47, 0x0b, 0x81, 0x16, 0x8c, 0x1e, 0x80, 0xc2, 0xa7,
        0x29, 0xaf,
    ])
}

/// The exact World schema of the bound Ironwood storage owners.
/// Its identity is unaffected by a services-only change such as Time.
#[must_use]
pub fn ironwood_world_schema_v1() -> Hash {
    Hash::prehashed([
        0x01, 0x84, 0xa5, 0x46, 0x03, 0xbf, 0x21, 0xbc, 0x9b, 0xf9, 0x37, 0x7d, 0x33, 0xec, 0x1e,
        0xc5, 0x15, 0x38, 0x94, 0x04, 0x82, 0x9b, 0xe4, 0x42, 0x28, 0x1e, 0x95, 0xb4, 0x0d, 0x2b,
        0x38, 0x9d,
    ])
}

/// Fold the commitment profile and every installed storage identity according to the
/// complete World commitment. The caller selects the supported commitment definition.
/// # Errors
/// The storage count exceeds the wire's u64 bound.
pub fn world_state_selection_schema_v1(
    selection: &crate::runtime::definition::RootSelectionV1,
) -> Result<Hash, FinalityError> {
    const SELECTION: &[u8] = b"iroha:world-state:schema:selection:v1\0";
    const FIELD: &[u8] = b"iroha:world-state:schema:field:v1\0";
    let mut schema = Hash::new_from_chunks(&[SELECTION, &selection.commitment_profile.0]);
    for storage in &selection.installed_storage {
        schema = Hash::new_from_chunks(&[FIELD, schema.as_ref(), &storage.0]);
    }
    let count = u64::try_from(selection.installed_storage.len())
        .map_err(|_| fail("installed storage count exceeds u64"))?;
    Ok(Hash::new_from_chunks(&[
        SELECTION,
        schema.as_ref(),
        &count.to_le_bytes(),
    ]))
}

/// Release-qualified native typed World schemas. Core derives the historical paths for
/// the baseline and signed SCCP foundation, each with game partitions and then signing
/// keys. The baseline paths also have SoraFS authority successors. Each historical path,
/// including Ironwood, has a citizen referenda successor with the same schema regardless
/// of installation order.
///
/// Additional paths cover signing keys alone, signing keys followed by SoraFS authority,
/// anonymous Parliament alone, and Parliament with signing keys. The latter includes both
/// sides of the Ironwood cutover, with or without citizen referenda. A signed SCCP foundation
/// also takes signing keys without game partitions, anonymous Parliament, or both, and then
/// citizen referenda. One founded with Ironwood and signing keys takes citizen referenda with or
/// without anonymous Parliament. The SCCP token registration adds one table to each of the four
/// schemas of that network. Time and restricted read delegation preserve the installed
/// storage and therefore the World schema.
/// Every proof still authenticates its actual schema at its own certified height. This is not
/// a wildcard for future or foreign schemas.
///
/// Each change retains its independent governed admission and qualification. Recognizing
/// typed field meanings grants no authority to activate a module.
pub fn native_world_schema_family_v1() -> Vec<Hash> {
    vec![
        ironwood_world_schema_v1(),
        Hash::prehashed([
            0x08, 0xa9, 0x6a, 0x6f, 0xc6, 0x64, 0xf8, 0x70, 0x7e, 0x35, 0x97, 0xb9, 0x8c, 0xcf,
            0x7a, 0xea, 0xe4, 0x2e, 0x2d, 0xea, 0xac, 0x0a, 0x9d, 0xd4, 0x9b, 0x24, 0x92, 0x1d,
            0x66, 0xa5, 0x20, 0x7f,
        ]),
        Hash::prehashed([
            0x0b, 0x85, 0x12, 0x80, 0xe5, 0x7d, 0x60, 0xfc, 0xb9, 0x76, 0x76, 0x01, 0x43, 0x9b,
            0xc1, 0x84, 0x36, 0x52, 0x27, 0x1e, 0x07, 0x14, 0xe9, 0x40, 0x43, 0x27, 0xc8, 0x4b,
            0x1b, 0xec, 0xb7, 0x3d,
        ]),
        Hash::prehashed([
            0x0f, 0x87, 0x78, 0xbf, 0x7e, 0x52, 0xf5, 0x8f, 0x7d, 0x60, 0xe6, 0xfa, 0x9e, 0x8f,
            0xe8, 0xd1, 0x78, 0xbf, 0xf1, 0xa7, 0x98, 0x31, 0xd1, 0x64, 0x45, 0x1a, 0xaf, 0xc6,
            0xaa, 0x86, 0x20, 0x1d,
        ]),
        // With the SCCP token registration
        Hash::prehashed([
            0x17, 0x32, 0x42, 0xa4, 0x8f, 0x59, 0x13, 0x38, 0x70, 0x84, 0x20, 0x63, 0xad, 0xc3,
            0x91, 0x29, 0x72, 0x12, 0x51, 0xcf, 0xd1, 0xd9, 0x22, 0x77, 0x3c, 0xce, 0x91, 0xd6,
            0x52, 0xf0, 0xe7, 0xbf,
        ]),
        Hash::prehashed([
            0x1d, 0xda, 0xf5, 0xf3, 0x8f, 0x20, 0xa1, 0x79, 0x02, 0xac, 0x5e, 0x73, 0x02, 0xd5,
            0x1e, 0x5d, 0x3e, 0xa6, 0x34, 0x91, 0x7a, 0xc0, 0x90, 0x0f, 0xce, 0x08, 0xcf, 0x4b,
            0x7f, 0xdd, 0x26, 0xb5,
        ]),
        // With the SCCP token registration
        Hash::prehashed([
            0x26, 0x0b, 0xde, 0x74, 0x5a, 0x95, 0x8b, 0xec, 0xdc, 0x35, 0xbb, 0x3c, 0x03, 0x5c,
            0xe9, 0x80, 0xce, 0xfe, 0x77, 0xfc, 0xcb, 0x19, 0x54, 0xd1, 0xa1, 0x86, 0xb5, 0x0b,
            0x1e, 0x16, 0x1f, 0x59,
        ]),
        Hash::prehashed([
            0x2d, 0xad, 0x31, 0xb3, 0xa3, 0x18, 0x9a, 0xb4, 0xb5, 0xac, 0x27, 0x7f, 0x60, 0x16,
            0xc3, 0x9b, 0x9c, 0xd7, 0x53, 0xf1, 0xb1, 0xa9, 0x18, 0xd5, 0x17, 0x75, 0xe4, 0xa0,
            0x97, 0x84, 0x16, 0x9f,
        ]),
        // B+K
        Hash::prehashed([
            0x30, 0x0f, 0x9b, 0x71, 0x67, 0xc3, 0x9b, 0x77, 0xee, 0x9f, 0x90, 0x91, 0x46, 0x37,
            0xe7, 0x85, 0xe9, 0xde, 0x8c, 0xc7, 0x31, 0x55, 0x77, 0x73, 0x52, 0xae, 0xd3, 0x08,
            0x4e, 0x2f, 0x86, 0x5f,
        ]),
        Hash::prehashed([
            0x36, 0xc3, 0x59, 0x5c, 0x5d, 0x47, 0x6f, 0x4c, 0x56, 0x72, 0xc9, 0xf3, 0xfd, 0xb6,
            0x33, 0x6c, 0x27, 0xf7, 0xce, 0x0b, 0x01, 0xaf, 0x8a, 0x20, 0x51, 0x98, 0xfe, 0x6c,
            0x9a, 0x7c, 0xfb, 0xef,
        ]),
        // Ironwood+S+K
        Hash::prehashed([
            0x38, 0x03, 0x55, 0x2c, 0x5e, 0x2b, 0x67, 0x68, 0x23, 0x66, 0xb7, 0x26, 0x63, 0xa1,
            0x9e, 0xd6, 0xdf, 0x98, 0x35, 0x22, 0xe7, 0x04, 0x8b, 0xac, 0x8a, 0xe0, 0xec, 0x07,
            0x7d, 0x3f, 0x80, 0xe1,
        ]),
        // B+P+K
        Hash::prehashed([
            0x45, 0xc4, 0xd1, 0x13, 0xa6, 0x11, 0x7a, 0x4e, 0xbe, 0xe7, 0xfb, 0x98, 0x82, 0x00,
            0x3c, 0x95, 0xfe, 0xf0, 0x1a, 0x39, 0x34, 0x0a, 0x5b, 0xe9, 0xc3, 0xae, 0xd2, 0x81,
            0xda, 0xc3, 0xd2, 0xfd,
        ]),
        Hash::prehashed([
            0x58, 0x59, 0x75, 0xf2, 0x2d, 0x45, 0x6f, 0x6e, 0xf3, 0xd5, 0xa7, 0xeb, 0x6f, 0xea,
            0xa3, 0x99, 0x4a, 0xf5, 0xb0, 0xce, 0x28, 0x11, 0x96, 0xca, 0x2f, 0x65, 0xd2, 0xf8,
            0xde, 0x48, 0xe5, 0xfb,
        ]),
        // B+K+A
        Hash::prehashed([
            0x62, 0xe9, 0x46, 0x06, 0x3b, 0x45, 0xdf, 0xfa, 0x1f, 0xb8, 0xee, 0x44, 0x7e, 0x50,
            0xeb, 0xac, 0xf0, 0xfb, 0xb3, 0x3c, 0xb3, 0x2e, 0x3a, 0x99, 0x9d, 0xf8, 0x01, 0xb7,
            0x34, 0x85, 0x25, 0x91,
        ]),
        Hash::prehashed([
            0x68, 0xcd, 0xc4, 0x83, 0x9d, 0xf2, 0x26, 0x98, 0xa6, 0x16, 0x24, 0x64, 0xa5, 0xe2,
            0xe8, 0x4e, 0x9d, 0x4a, 0x90, 0x4b, 0x96, 0x76, 0xd6, 0x3d, 0x4b, 0x53, 0x6d, 0x72,
            0xee, 0x64, 0xd6, 0xfd,
        ]),
        // B+P+K+R
        Hash::prehashed([
            0x6e, 0xb0, 0xd5, 0x02, 0xfc, 0x94, 0xa5, 0x23, 0x0c, 0x3d, 0xdb, 0x54, 0x58, 0x9d,
            0x20, 0xfe, 0xda, 0x06, 0x7b, 0x5e, 0x2d, 0x22, 0x36, 0xa0, 0xd4, 0x3a, 0xf3, 0x4c,
            0xc6, 0xfd, 0xd2, 0xd7,
        ]),
        Hash::prehashed([
            0x70, 0xd6, 0xd3, 0x6d, 0x12, 0x69, 0xeb, 0xaa, 0x7d, 0xe1, 0x73, 0x3c, 0x95, 0x62,
            0x96, 0xbc, 0x6c, 0x30, 0xf7, 0x0f, 0xd5, 0x06, 0x0f, 0x0f, 0x16, 0xe0, 0x29, 0x71,
            0x51, 0xb8, 0xba, 0xad,
        ]),
        // S+P+K+R
        Hash::prehashed([
            0x77, 0x8a, 0x68, 0xc7, 0x0f, 0xb6, 0x87, 0x70, 0xf6, 0xc2, 0xe2, 0xba, 0x2a, 0x6d,
            0x91, 0x26, 0xb0, 0xea, 0x96, 0xa3, 0xe1, 0x42, 0xd1, 0x84, 0x07, 0xb8, 0x26, 0x9b,
            0x11, 0x4f, 0xcd, 0xcd,
        ]),
        // With the SCCP token registration
        Hash::prehashed([
            0x7d, 0x7e, 0xd6, 0x52, 0x33, 0xf8, 0x7f, 0x51, 0xc5, 0x8b, 0xdb, 0xc0, 0xce, 0xa6,
            0x92, 0x4e, 0xd7, 0xdf, 0x34, 0x2b, 0x8a, 0xb5, 0x67, 0xed, 0x29, 0x5a, 0xbd, 0x41,
            0xc0, 0x65, 0xf8, 0xfb,
        ]),
        // Ironwood+P+K
        Hash::prehashed([
            0x81, 0xf1, 0xb5, 0x11, 0x7f, 0x57, 0x61, 0xa0, 0x59, 0xc5, 0x90, 0x9d, 0x1c, 0x25,
            0x5b, 0x1e, 0x4c, 0x72, 0x5e, 0x8e, 0xff, 0x8d, 0xf5, 0x72, 0x89, 0x5c, 0x0c, 0xd9,
            0x39, 0x85, 0xaa, 0xdf,
        ]),
        Hash::prehashed([
            0x88, 0xae, 0xd6, 0x6d, 0x8f, 0x04, 0x7b, 0xb3, 0xd4, 0x2e, 0xb2, 0xcf, 0xe0, 0x47,
            0xd1, 0xef, 0x59, 0x42, 0x8f, 0x78, 0x87, 0x03, 0x4b, 0xd7, 0x07, 0xd8, 0x84, 0x6d,
            0xa0, 0xe5, 0x69, 0x39,
        ]),
        // S+P
        Hash::prehashed([
            0x8c, 0xff, 0xb1, 0x37, 0x70, 0xc8, 0xdd, 0x36, 0x48, 0xca, 0xc2, 0xb5, 0xe4, 0x2b,
            0xb6, 0x50, 0x09, 0xf0, 0xd2, 0xb2, 0xf5, 0x2d, 0xc6, 0x86, 0xd4, 0x6a, 0xa1, 0x70,
            0x1a, 0x54, 0x18, 0x45,
        ]),
        Hash::prehashed([
            0x90, 0xa9, 0xc2, 0x7b, 0xf0, 0x7c, 0x04, 0x13, 0x1c, 0x12, 0x49, 0xdb, 0x8d, 0xf5,
            0x58, 0x9b, 0xb3, 0x7f, 0xee, 0x0a, 0x7f, 0x73, 0xb7, 0x21, 0x52, 0x2e, 0x82, 0x27,
            0xc8, 0x87, 0xd0, 0xc3,
        ]),
        // With the SCCP token registration
        Hash::prehashed([
            0x95, 0x2d, 0x43, 0x86, 0x01, 0x51, 0x33, 0x55, 0xf9, 0xbd, 0x5e, 0x1f, 0x2d, 0x11,
            0x1e, 0x8f, 0xb5, 0x1e, 0x6b, 0x1b, 0x4e, 0x79, 0x9e, 0x89, 0xe0, 0x81, 0xc9, 0x32,
            0x39, 0x4d, 0x54, 0x8f,
        ]),
        // Ironwood+S+K+R
        Hash::prehashed([
            0x9b, 0xe5, 0xd4, 0x43, 0x78, 0x87, 0x04, 0xc2, 0xa2, 0x23, 0x09, 0xeb, 0x66, 0x5e,
            0xfb, 0x56, 0xa6, 0x16, 0x8e, 0x21, 0x82, 0xc0, 0x9a, 0x8f, 0xd3, 0x62, 0xed, 0xc5,
            0x45, 0x28, 0xe1, 0x1b,
        ]),
        // Ironwood+S+P+K
        Hash::prehashed([
            0x9c, 0x37, 0xc9, 0x00, 0x88, 0xcf, 0x37, 0x28, 0x2d, 0x18, 0x0f, 0x78, 0x0c, 0x2c,
            0x21, 0x28, 0xd2, 0x21, 0x38, 0x30, 0x7e, 0xec, 0xdf, 0xf3, 0x5f, 0x87, 0x7b, 0x7f,
            0x4e, 0x71, 0x6a, 0xeb,
        ]),
        // S+K
        Hash::prehashed([
            0x9d, 0x09, 0x9a, 0xe2, 0xc8, 0x2b, 0xac, 0x22, 0x35, 0x11, 0x2e, 0x39, 0x08, 0x61,
            0xb0, 0x34, 0xa4, 0xe7, 0xb5, 0xc3, 0x59, 0x88, 0xf7, 0x01, 0x0e, 0x2a, 0x42, 0xdc,
            0xcc, 0xca, 0xb8, 0xbb,
        ]),
        Hash::prehashed([
            0xab, 0xf4, 0x42, 0x10, 0xa4, 0x72, 0xcc, 0x36, 0x77, 0x7e, 0xe3, 0x49, 0xb5, 0x34,
            0xff, 0x21, 0x43, 0xa6, 0x45, 0x3a, 0x5a, 0x11, 0x62, 0x08, 0x09, 0x28, 0x53, 0x9c,
            0xe4, 0x6c, 0xee, 0xbd,
        ]),
        Hash::prehashed([
            0xaf, 0x58, 0x25, 0x29, 0x8e, 0xdc, 0x94, 0x49, 0x1d, 0xf1, 0x09, 0x6e, 0x40, 0xc1,
            0x96, 0x12, 0x14, 0x72, 0xea, 0xdc, 0x62, 0x5c, 0x9c, 0xc5, 0x77, 0x46, 0xd4, 0x8e,
            0xce, 0xde, 0x00, 0x89,
        ]),
        // S+P+K
        Hash::prehashed([
            0xbd, 0x06, 0x80, 0xe3, 0x94, 0x1f, 0x66, 0x2d, 0xb6, 0xcc, 0x99, 0x08, 0x4f, 0x40,
            0x84, 0x94, 0x16, 0x49, 0xf6, 0x92, 0xb9, 0x5f, 0x86, 0x80, 0xd0, 0x76, 0x03, 0x6f,
            0xa8, 0x0d, 0xe7, 0xcf,
        ]),
        // B+P
        Hash::prehashed([
            0xbe, 0x3a, 0x47, 0xc7, 0xad, 0x1f, 0x1d, 0xcc, 0x6f, 0xd8, 0x98, 0xd4, 0xef, 0x2a,
            0xc6, 0x69, 0x80, 0x00, 0xbe, 0x89, 0x7a, 0xb3, 0x9c, 0x7b, 0x72, 0xbc, 0x01, 0x5a,
            0xdb, 0x37, 0x9e, 0x7f,
        ]),
        Hash::prehashed([
            0xc0, 0xa1, 0x2c, 0x79, 0xb0, 0x3b, 0xeb, 0x20, 0x51, 0x0a, 0xc3, 0x43, 0x07, 0x50,
            0xb3, 0x4f, 0x6b, 0xdb, 0x65, 0xa5, 0x6c, 0x03, 0x0d, 0xc1, 0x19, 0x2c, 0xe9, 0xb9,
            0x26, 0x37, 0x14, 0xe9,
        ]),
        Hash::prehashed([
            0xdc, 0x3c, 0xa5, 0xd9, 0xf1, 0x84, 0xf0, 0x7f, 0x62, 0x7b, 0xeb, 0x4f, 0x49, 0x04,
            0xc5, 0x63, 0xf3, 0x3b, 0x70, 0xf7, 0x6f, 0x4e, 0x34, 0x0b, 0x82, 0x94, 0xcf, 0x36,
            0xf7, 0xcb, 0x04, 0xc1,
        ]),
        // S+P+R
        Hash::prehashed([
            0xde, 0xde, 0x3b, 0x12, 0x09, 0x40, 0x23, 0x0c, 0x6b, 0xd6, 0xe4, 0x42, 0xdf, 0xc0,
            0x09, 0xf4, 0x46, 0x47, 0x6c, 0x18, 0x89, 0x12, 0x90, 0x83, 0xeb, 0x4b, 0xe3, 0x40,
            0x1a, 0xa8, 0x8b, 0x85,
        ]),
        Hash::prehashed([
            0xe4, 0x32, 0x46, 0x28, 0x0c, 0x45, 0xff, 0x09, 0xfb, 0xb3, 0xc5, 0x96, 0x54, 0xac,
            0x45, 0x01, 0xf8, 0x7d, 0xa4, 0x99, 0x49, 0xd4, 0x9c, 0xeb, 0x3e, 0x5b, 0xae, 0x77,
            0x65, 0xb9, 0x11, 0x75,
        ]),
        Hash::prehashed([
            0xe6, 0x6f, 0x3a, 0x45, 0x15, 0xd9, 0x97, 0x3a, 0x87, 0xc8, 0xc8, 0xa9, 0xa4, 0x63,
            0x88, 0x01, 0xa8, 0x04, 0xc0, 0x88, 0x2f, 0xac, 0x73, 0xc4, 0xc5, 0x4e, 0x55, 0x1d,
            0x52, 0xf3, 0x5b, 0x01,
        ]),
        // Ironwood+P+K+R
        Hash::prehashed([
            0xeb, 0xe0, 0x62, 0x07, 0xfb, 0x13, 0x57, 0xa4, 0xa5, 0x5b, 0xdb, 0x7b, 0xb2, 0x13,
            0x49, 0xbf, 0x74, 0x43, 0x94, 0x5b, 0x7e, 0x3f, 0x04, 0xba, 0x3c, 0x99, 0x84, 0xa9,
            0x50, 0x42, 0x10, 0xc1,
        ]),
        Hash::prehashed([
            0xf3, 0x64, 0x72, 0xc4, 0xc8, 0xb4, 0xa2, 0x06, 0x76, 0x7a, 0x3b, 0xf1, 0x38, 0x4d,
            0xae, 0xbb, 0xc4, 0x51, 0x38, 0x51, 0xd6, 0x45, 0xf9, 0x3f, 0xe1, 0x21, 0xb8, 0x81,
            0x1c, 0x68, 0xb3, 0x43,
        ]),
        // S+K+R
        Hash::prehashed([
            0xf5, 0x29, 0xbb, 0x5e, 0x61, 0x4c, 0x3a, 0x94, 0x65, 0x60, 0x0c, 0x89, 0x0e, 0x0c,
            0xb3, 0xc9, 0x36, 0x33, 0xd4, 0xc4, 0xa5, 0x24, 0x28, 0x84, 0xae, 0xaf, 0xb6, 0x71,
            0x0d, 0x96, 0x48, 0x99,
        ]),
        Hash::prehashed([
            0xf7, 0x77, 0xfc, 0xe9, 0xa8, 0xa5, 0xd7, 0xe1, 0xf5, 0x03, 0xdb, 0x18, 0x31, 0x41,
            0xf3, 0x9d, 0xb4, 0xb3, 0x2b, 0x68, 0x35, 0x09, 0xfa, 0xc0, 0xfa, 0x45, 0x4b, 0xf2,
            0x62, 0x88, 0x1e, 0xdf,
        ]),
        // Ironwood+S+P+K+R
        Hash::prehashed([
            0xff, 0xfe, 0xbe, 0x36, 0xe1, 0x55, 0x1b, 0xcf, 0xf0, 0x7c, 0x12, 0xa6, 0x92, 0x36,
            0x96, 0x45, 0xd1, 0x0b, 0x88, 0x29, 0x6f, 0x6a, 0x59, 0xa9, 0x45, 0xea, 0xff, 0xd4,
            0xac, 0xb2, 0xa1, 0x47,
        ]),
    ]
}
/// Expand only a known native installation anchor; explicit foreign schemas remain exact.
#[must_use]
pub fn native_world_schemas_for_anchor_v1(anchor: Hash) -> Vec<Hash> {
    let family = native_world_schema_family_v1();
    if family.contains(&anchor) {
        family
    } else {
        vec![anchor]
    }
}
