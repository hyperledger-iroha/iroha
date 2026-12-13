//! Canonical field destinations for the two authorizations and their containing pin intent.
use super::witnesses::{Witness, Witnesses};
use super::*;
use crate::{
    NetworkId,
    account::AccountId,
    da::{
        ingest::{
            DaIngestAuthorizationV1, DaIngestSignatureV1, DaPinScopeAuthorizationV1,
            DaPinScopeSignatureV1, DaPinScopeV1,
        },
        types::{BlobDigest, StorageTicketId},
    },
    inline_fields::{InlineFields, InlineLeaf},
    sorafs::pin_registry::ManifestDigest,
};
use iroha_model_base::topology::LaneId;

// Fixed fields are copied, while variable fields are filled directly in their final storage.
struct PinInline {
    lane_id: LaneId,
    epoch: u64,
    sequence: u64,
    storage_ticket: StorageTicketId,
    manifest_hash: ManifestDigest,
    ingest: IngestInline,
    scope: ScopeInline,
}
struct IngestInline {
    network_id: NetworkId,
    lane_id: LaneId,
    epoch: u64,
    sequence: u64,
    payload_hash: BlobDigest,
    payload_bytes: u64,
    request_content_hash: Hash,
}
struct ScopeInline {
    network_id: NetworkId,
    request_authorization_digest: BlobDigest,
    lane_id: LaneId,
    epoch: u64,
    sequence: u64,
    storage_ticket: StorageTicketId,
    manifest_hash: ManifestDigest,
}
struct Authorization<W> {
    // The owner: a 50-byte ID that retains no allocation.
    owner: Option<AccountId>,
    signatures: Witnesses<W>,
}
impl<W: Witness> Authorization<W> {
    fn new(pool: &AllocationBudget) -> Self {
        Self {
            owner: None,
            signatures: Witnesses::new(pool),
        }
    }
}
pub(super) struct PinRow {
    alias: Slot<u8>,
    scope_alias: Slot<u8>,
    ingest: Authorization<DaIngestSignatureV1>,
    scope: Authorization<DaPinScopeSignatureV1>,
    inline: Option<PinInline>,
}
impl PinRow {
    pub(super) fn new(pool: &AllocationBudget) -> Self {
        Self {
            alias: Slot::default(),
            scope_alias: Slot::default(),
            ingest: Authorization::new(pool),
            scope: Authorization::new(pool),
            inline: None,
        }
    }
    pub(super) fn belongs_to(&self, pool: &AllocationBudget) -> bool {
        self.alias.belongs_to(pool)
            && self.scope_alias.belongs_to(pool)
            && self.ingest.signatures.belongs_to(pool)
            && self.scope.signatures.belongs_to(pool)
    }
    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        pool: &AllocationBudget,
        cached: Option<&DaPinIntent>,
    ) -> Result<(), Error> {
        let ((lane_id, epoch, sequence, storage_ticket, manifest_hash, (), ingest, scope), used) =
            DaPinIntent::decode_fields(
                bytes,
                &mut PinFields {
                    row: self,
                    pool,
                    cached,
                },
            )?;
        complete(bytes, used)?;
        self.inline = Some(PinInline {
            lane_id,
            epoch,
            sequence,
            storage_ticket,
            manifest_hash,
            ingest,
            scope,
        });
        Ok(())
    }
    pub(super) fn finish(&mut self) -> (DaPinIntent, IntentCustody) {
        let v = self.inline.take().expect("complete canonical pin record");
        let owner = self.ingest.owner.take().expect("complete ingest owner");
        let scope_owner = self.scope.owner.take().expect("complete scope owner");
        let (alias, alias_charge) = finish_alias(&mut self.alias);
        let (scope_alias, scope_alias_charge) = finish_alias(&mut self.scope_alias);
        let (signatures, ingest_witnesses) = self.ingest.signatures.finish();
        let ingest = v.ingest;
        let authorization = DaIngestAuthorizationV1 {
            network_id: ingest.network_id,
            owner,
            lane_id: ingest.lane_id,
            epoch: ingest.epoch,
            sequence: ingest.sequence,
            payload_hash: ingest.payload_hash,
            payload_bytes: ingest.payload_bytes,
            request_content_hash: ingest.request_content_hash,
            signatures,
        };
        let (signatures, scope_witnesses) = self.scope.signatures.finish();
        let s = v.scope;
        let scope = DaPinScopeV1 {
            network_id: s.network_id,
            owner: scope_owner,
            request_authorization_digest: s.request_authorization_digest,
            lane_id: s.lane_id,
            epoch: s.epoch,
            sequence: s.sequence,
            storage_ticket: s.storage_ticket,
            manifest_hash: s.manifest_hash,
            alias: scope_alias,
        };
        let value = DaPinIntent {
            lane_id: v.lane_id,
            epoch: v.epoch,
            sequence: v.sequence,
            storage_ticket: v.storage_ticket,
            manifest_hash: v.manifest_hash,
            alias,
            authorization,
            pin_scope_authorization: DaPinScopeAuthorizationV1 { scope, signatures },
        };
        (
            value,
            IntentCustody {
                alias: alias_charge,
                scope_alias: scope_alias_charge,
                ingest_witnesses,
                scope_witnesses,
            },
        )
    }
}
#[allow(unsafe_code)]
fn finish_alias(slot: &mut Slot<u8>) -> (Option<String>, Option<AllocationCharge>) {
    let Some(bytes) = slot.value.take() else {
        return (None, None);
    };
    // SAFETY: borrow_canonical_string validated this exact byte sequence; the enclosing
    // immutable value and charge are installed together and dropped in value-first order.
    let (bytes, credit) = unsafe { bytes.into_allocation_parts() };
    (
        Some(String::from_utf8(bytes).expect("validated original UTF-8")),
        Some(credit),
    )
}
fn read_alias(
    f: CanonicalField<'_, Option<String>>,
    slot: &mut Slot<u8>,
    pool: &AllocationBudget,
    cached: Option<&Option<String>>,
) -> Result<(), DecodeIntoError<Error>> {
    let decoded = f.decode_optional(|inner| {
        inner.with_payload(|b| {
            let (text, used) = ncore::borrow_canonical_string(b)?;
            complete(b, used)?;
            if let Some(original) = cached {
                if original.as_deref() != Some(text) {
                    return Err(destination(Error::SourceChanged));
                }
                return Ok(());
            }
            let buf = slot.ensure(text.len(), pool).map_err(destination)?;
            if buf.as_slice().is_empty() {
                for &byte in text.as_bytes() {
                    buf.push_reserved(byte);
                }
            } else if buf.as_slice() != text.as_bytes() {
                return Err(destination(Error::SourceChanged));
            }
            Ok(())
        })
    })?;
    if cached.is_some_and(|alias| alias.is_some() != decoded.is_some()) {
        return Err(destination(Error::SourceChanged));
    }
    Ok(())
}
struct PinFields<'a> {
    row: &'a mut PinRow,
    cached: Option<&'a DaPinIntent>,
    pool: &'a AllocationBudget,
}
struct IngestFields<'a> {
    auth: &'a mut Authorization<DaIngestSignatureV1>,
    cached_owner: Option<&'a AccountId>,
    cached_signatures: Option<&'a [DaIngestSignatureV1]>,
    pool: &'a AllocationBudget,
}
struct ScopeFields<'a> {
    auth: &'a mut Authorization<DaPinScopeSignatureV1>,
    cached_owner: Option<&'a AccountId>,
    cached_signatures: Option<&'a [DaPinScopeSignatureV1]>,
    alias: &'a mut Slot<u8>,
    cached_alias: Option<&'a Option<String>>,
    pool: &'a AllocationBudget,
}
macro_rules! destination_type {
    ($($name:ident),+) => {$(impl FieldDestination for $name<'_> {type Error=Error;})+};
}
destination_type!(PinFields, IngestFields, ScopeFields);

trait Fixed: Copy {
    fn read(f: CanonicalField<'_, Self>) -> Result<Self, DecodeIntoError<Error>>;
}
macro_rules! leaf {
    ($($ty:ty),+) => {$(impl Fixed for $ty {
        fn read(f:CanonicalField<'_,Self>)->Result<Self,DecodeIntoError<Error>> {
            <Self as InlineLeaf>::read_field(f).map_err(|e|DecodeIntoError::Codec(e.into_codec()))
        }
    })+};
}
leaf!(u64, NetworkId);
impl Fixed for Hash {
    fn read(f: CanonicalField<'_, Self>) -> Result<Self, DecodeIntoError<Error>> {
        f.decode_owned().map_err(DecodeIntoError::Codec)
    }
}
macro_rules! tuple_leaf {
    ($ty:ty,$constructor:expr) => {
        impl Fixed for $ty {
            fn read(f: CanonicalField<'_, Self>) -> Result<Self, DecodeIntoError<Error>> {
                f.with_payload(|bytes| {
                    let ((value,), used) = Self::decode_fields(bytes, &mut InlineFields)
                        .map_err(|e| DecodeIntoError::Codec(e.into_codec()))?;
                    complete(bytes, used)?;
                    Ok(($constructor)(value))
                })
            }
        }
    };
}
tuple_leaf!(LaneId, LaneId::new);
tuple_leaf!(StorageTicketId, StorageTicketId::new);
tuple_leaf!(ManifestDigest, ManifestDigest);
tuple_leaf!(BlobDigest, BlobDigest::new);
macro_rules! fixed_fields {
    ($dst:ident,$($index:literal => $ty:ty),+) => {$(
        impl DecodeField<$index,$ty> for $dst<'_> {
            type Value=$ty;
            fn decode_field(&mut self,f:CanonicalField<'_,$ty>)->Result<$ty,DecodeIntoError<Error>>{<$ty as Fixed>::read(f)}
        }
    )+};
}
fixed_fields!(PinFields,0=>LaneId,1=>u64,2=>u64,3=>StorageTicketId,4=>ManifestDigest);
fixed_fields!(IngestFields,0=>NetworkId,2=>LaneId,3=>u64,4=>u64,5=>BlobDigest,6=>u64,7=>Hash);
fixed_fields!(ScopeFields,0=>NetworkId,2=>BlobDigest,3=>LaneId,4=>u64,5=>u64,6=>StorageTicketId,7=>ManifestDigest);

macro_rules! owner_field {
    ($dst:ident) => {
        impl DecodeField<1, AccountId> for $dst<'_> {
            type Value = ();
            fn decode_field(
                &mut self,
                f: CanonicalField<'_, AccountId>,
            ) -> Result<(), DecodeIntoError<Error>> {
                f.with_payload(|b| {
                    // `AccountId`'s own decoder over its exact payload.
                    let (owner, used) =
                        <AccountId as ncore::DecodeFromSlice>::decode_from_slice(b)?;
                    complete(b, used)?;
                    // A retry, or a cached intent, must carry the owner it read first.
                    match self.cached_owner.or(self.auth.owner.as_ref()) {
                        Some(original) if *original != owner => {
                            Err(destination(Error::Invariant("original owner changed")))
                        }
                        Some(_) => Ok(()),
                        None => {
                            self.auth.owner = Some(owner);
                            Ok(())
                        }
                    }
                })
            }
        }
    };
}
owner_field!(IngestFields);
owner_field!(ScopeFields);
impl DecodeField<5, Option<String>> for PinFields<'_> {
    type Value = ();
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, Option<String>>,
    ) -> Result<(), DecodeIntoError<Error>> {
        read_alias(
            f,
            &mut self.row.alias,
            self.pool,
            self.cached.map(|r| &r.alias),
        )
    }
}
impl DecodeField<8, Option<String>> for ScopeFields<'_> {
    type Value = ();
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, Option<String>>,
    ) -> Result<(), DecodeIntoError<Error>> {
        read_alias(f, self.alias, self.pool, self.cached_alias)
    }
}
impl DecodeField<8, Vec<DaIngestSignatureV1>> for IngestFields<'_> {
    type Value = ();
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, Vec<DaIngestSignatureV1>>,
    ) -> Result<(), DecodeIntoError<Error>> {
        f.with_payload(|b| {
            self.auth
                .signatures
                .decode(b, self.pool, self.cached_signatures)
                .map_err(destination)
        })
    }
}
impl DecodeField<1, Vec<DaPinScopeSignatureV1>> for ScopeFields<'_> {
    type Value = ();
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, Vec<DaPinScopeSignatureV1>>,
    ) -> Result<(), DecodeIntoError<Error>> {
        f.with_payload(|b| {
            self.auth
                .signatures
                .decode(b, self.pool, self.cached_signatures)
                .map_err(destination)
        })
    }
}
impl DecodeField<6, DaIngestAuthorizationV1> for PinFields<'_> {
    type Value = IngestInline;
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, DaIngestAuthorizationV1>,
    ) -> Result<IngestInline, DecodeIntoError<Error>> {
        f.with_payload(|b| {
            let (
                (
                    network_id,
                    (),
                    lane_id,
                    epoch,
                    sequence,
                    payload_hash,
                    payload_bytes,
                    request_content_hash,
                    (),
                ),
                used,
            ) = DaIngestAuthorizationV1::decode_fields(
                b,
                &mut IngestFields {
                    auth: &mut self.row.ingest,
                    cached_owner: self.cached.map(|r| &r.authorization.owner),
                    cached_signatures: self.cached.map(|r| r.authorization.signatures.as_slice()),
                    pool: self.pool,
                },
            )?;
            complete(b, used)?;
            Ok(IngestInline {
                network_id,
                lane_id,
                epoch,
                sequence,
                payload_hash,
                payload_bytes,
                request_content_hash,
            })
        })
    }
}
impl DecodeField<7, DaPinScopeAuthorizationV1> for PinFields<'_> {
    type Value = ScopeInline;
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, DaPinScopeAuthorizationV1>,
    ) -> Result<ScopeInline, DecodeIntoError<Error>> {
        f.with_payload(|b| {
            let ((scope, ()), used) = DaPinScopeAuthorizationV1::decode_fields(
                b,
                &mut ScopeFields {
                    auth: &mut self.row.scope,
                    cached_owner: self.cached.map(|r| &r.pin_scope_authorization.scope.owner),
                    cached_signatures: self
                        .cached
                        .map(|r| r.pin_scope_authorization.signatures.as_slice()),
                    cached_alias: self.cached.map(|r| &r.pin_scope_authorization.scope.alias),
                    alias: &mut self.row.scope_alias,
                    pool: self.pool,
                },
            )?;
            complete(b, used)?;
            Ok(scope)
        })
    }
}
impl DecodeField<0, DaPinScopeV1> for ScopeFields<'_> {
    type Value = ScopeInline;
    fn decode_field(
        &mut self,
        f: CanonicalField<'_, DaPinScopeV1>,
    ) -> Result<ScopeInline, DecodeIntoError<Error>> {
        f.with_payload(|b| {
            let (
                (
                    network_id,
                    (),
                    request_authorization_digest,
                    lane_id,
                    epoch,
                    sequence,
                    storage_ticket,
                    manifest_hash,
                    (),
                ),
                used,
            ) = DaPinScopeV1::decode_fields(b, self)?;
            complete(b, used)?;
            Ok(ScopeInline {
                network_id,
                request_authorization_digest,
                lane_id,
                epoch,
                sequence,
                storage_ticket,
                manifest_hash,
            })
        })
    }
}
