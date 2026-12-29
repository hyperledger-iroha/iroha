use super::*;
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;

use std::{fmt::Display, format, string::String};
isi! {
    /// Generic instruction for a transfer of an object from the identifiable source to the identifiable destination.
    #[norito_schema(name = "iroha_data_model::isi::transfer::Transfer")]
    #[derive(crate::DeriveJsonSerialize)]
    pub struct Transfer<S: Identifiable, O, D: Identifiable> {
        /// Source object `Id`.
        pub source: S::Id,
        /// Object which should be transferred.
        pub object: O,
        /// Destination object `Id`.
        pub destination: D::Id,
    }
}
impl Transfer<Account, DomainId, Account> {
    /// Constructs a new [`Transfer`] for a [`Domain`].
    pub fn domain(from: AccountId, domain_id: DomainId, to: AccountId) -> Self {
        Self {
            source: from,
            object: domain_id,
            destination: to,
        }
    }
}
impl Transfer<Account, AssetDefinitionId, Account> {
    /// Constructs a new [`Transfer`] for an [`AssetDefinition`].
    pub fn asset_definition(
        from: AccountId,
        asset_definition_id: AssetDefinitionId,
        to: AccountId,
    ) -> Self {
        Self {
            source: from,
            object: asset_definition_id,
            destination: to,
        }
    }
}
impl Transfer<Asset, Quantity, Account> {
    /// Constructs a new [`Transfer`] for a non-negative [`Asset`] quantity.
    pub fn asset_quantity(asset_id: AssetId, quantity: impl Into<Quantity>, to: AccountId) -> Self {
        Self {
            source: asset_id,
            object: quantity.into(),
            destination: to,
        }
    }
}
impl Transfer<Account, NftId, Account> {
    /// Constructs a new [`Transfer`] for an [`Nft`].
    pub fn nft(from: AccountId, nft_id: NftId, to: AccountId) -> Self {
        Self {
            source: from,
            object: nft_id,
            destination: to,
        }
    }
}
impl_display! {
    Transfer<S, O, D>
    where
        S: Identifiable,
        S::Id: Display,
        O: Display,
        D: Identifiable,
        D::Id: Display,
    =>
    "TRANSFER `{}` FROM `{}` TO `{}`",
    object,
    source,
    destination,
}
impl_into_box! {
    Transfer<Account, DomainId, Account> |
    Transfer<Account, AssetDefinitionId, Account> |
    Transfer<Asset, Quantity, Account> | Transfer<Account, NftId, Account>
=> TransferBox
}
isi_box! {
    /// Enum with all supported [`Transfer`] instructions.
    ///
    /// Dev note: this is an enum that groups concrete `Transfer<_, _, _>`
    /// variants (not a heap box).
    #[norito_schema(name = "iroha_data_model::isi::transfer::TransferBox")]
    pub enum TransferBox {
        /// Transfer [`Domain`] to another [`Account`].
        Domain(Transfer<Account, DomainId, Account>),
        /// Transfer [`AssetDefinition`] to another [`Account`].
        AssetDefinition(Transfer<Account, AssetDefinitionId, Account>),
        /// Transfer [`Asset`] to another [`Account`].
        Asset(Transfer<Asset, Quantity, Account>),
        /// Transfer [`Nft`] to another [`Account`].
        Nft(Transfer<Account, NftId, Account>),
    }
}
enum_type! {
    #[norito_schema(name = "iroha_data_model::isi::transfer::TransferType")]
    pub(crate) enum TransferType {
        Domain,
        AssetDefinition,
        Asset,
        Nft,
    }
}
// Seal implementations
impl crate::seal::Instruction for TransferBox {}
impl crate::seal::Instruction for Transfer<Account, DomainId, Account> {}
impl crate::seal::Instruction for Transfer<Account, AssetDefinitionId, Account> {}
impl crate::seal::Instruction for Transfer<Asset, Quantity, Account> {}
impl crate::seal::Instruction for Transfer<Account, NftId, Account> {}
impl<'a, S, O, D> norito::core::DecodeFromSlice<'a> for Transfer<S, O, D>
where
    S: Identifiable,
    S::Id: for<'de> norito::core::NoritoDeserialize<'de> + norito::core::NoritoSerialize,
    O: for<'de> norito::core::NoritoDeserialize<'de> + norito::core::NoritoSerialize,
    D: Identifiable,
    D::Id: for<'de> norito::core::NoritoDeserialize<'de> + norito::core::NoritoSerialize,
    Self: norito::codec::Decode,
{
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        norito::core::with_slice_record_decoder(|decoder| {
            let mut offset = 0;
            // Each child still owns its canonical depth and allocations. Use
            // the borrowed layout guard separately so one cannot affect the next.
            let source = decoder.take_field(bytes, &mut offset)?;
            let source = decoder.with_layout(|| super::decode_complete_member::<S::Id>(source))?;
            let object = decoder.take_field(bytes, &mut offset)?;
            let object = decoder.with_layout(|| super::decode_complete_member::<O>(object))?;
            let destination = decoder.take_field(bytes, &mut offset)?;
            let destination =
                decoder.with_layout(|| super::decode_complete_member::<D::Id>(destination))?;
            if offset != bytes.len() {
                return Err(norito::core::Error::LengthMismatch);
            }
            norito::core::note_payload_access(bytes, offset);
            Ok((
                Self {
                    source,
                    object,
                    destination,
                },
                offset,
            ))
        })
    }
}
super::impl_box_decode_from_slice!(TransferBox {
    0 => Domain(Transfer<Account, DomainId, Account>),
    1 => AssetDefinition(Transfer<Account, AssetDefinitionId, Account>),
    2 => Asset(Transfer<Asset, Quantity, Account>),
    3 => Nft(Transfer<Account, NftId, Account>),
});
// Stable wire ID for encoding
impl TransferBox {
    /// Norito wire identifier for boxed transfer instructions.
    pub const WIRE_ID: &'static str = "iroha.transfer";
}
isi! {
    /// Single entry within a [`TransferAssetBatch`] instruction.
    #[norito_schema(name = "iroha_data_model::isi::transfer::TransferAssetBatchEntry")]
    #[derive(crate::DeriveJsonSerialize)]
    pub struct TransferAssetBatchEntry {
        /// Caller-selected identifier used to correlate this leg with its receipt.
        leg_id: String,
        /// Account sending the asset.
        from: AccountId,
        /// Account receiving the asset.
        to: AccountId,
        /// Asset definition being transferred.
        asset_definition: AssetDefinitionId,
        /// Amount to transfer.
        amount: Quantity,
    }
}
impl TransferAssetBatchEntry {
    /// Construct a new batch entry with a deterministic identifier.
    ///
    /// Public SDKs should prefer [`Self::with_leg_id`] so business identifiers are
    /// visible in the submitted payload and returned receipt.
    #[must_use]
    pub fn new(
        from: AccountId,
        to: AccountId,
        asset_definition: AssetDefinitionId,
        amount: impl Into<Quantity>,
    ) -> Self {
        let amount = amount.into();
        let leg_id = format!("{from}>{to}:{asset_definition}:{amount}");
        Self {
            leg_id,
            from,
            to,
            asset_definition,
            amount,
        }
    }
    /// Construct a new batch entry with an explicit receipt correlation identifier.
    #[must_use]
    pub fn with_leg_id(
        leg_id: impl Into<String>,
        from: AccountId,
        to: AccountId,
        asset_definition: AssetDefinitionId,
        amount: impl Into<Quantity>,
    ) -> Self {
        Self {
            leg_id: leg_id.into(),
            from,
            to,
            asset_definition,
            amount: amount.into(),
        }
    }
}
/// Settlement semantics for [`TransferAssetBatch`].
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    norito::codec::Decode,
    norito::codec::Encode,
    iroha_schema::IntoSchema,
    crate :: DeriveJsonSerialize,
    crate :: DeriveJsonDeserialize,
)]
#[norito(tag = "mode", content = "value")]
#[repr(u8)]
pub enum BatchMode {
    /// Any rejected leg rejects the transaction and rolls back every leg.
    #[default]
    Atomic,
    /// Leg-local admission or policy failures reject only that leg and execution continues.
    ///
    /// Batch structure remains transaction-fatal. Participant accounts must
    /// already exist so a rejected independent leg cannot leak implicit
    /// account-creation state or fees into a passing sibling leg.
    Independent,
}
isi! {
    /// Deterministic batch transfer instruction covering multiple `Transfer::asset_quantity` calls.
    #[norito_schema(name = "iroha_data_model::isi::transfer::TransferAssetBatch")]
    #[derive(crate::DeriveJsonSerialize)]
    pub struct TransferAssetBatch {
        /// Whether failures roll back the whole batch or only the affected leg.
        mode: BatchMode,
        /// Ordered transfer entries executed sequentially.
        entries: Vec<TransferAssetBatchEntry>,
    }
}
impl TransferAssetBatch {
    /// Stable wire identifier for Norito encoding.
    pub const WIRE_ID: &'static str = "iroha.transfer_batch";
    /// Construct a new batch instruction.
    #[must_use]
    pub fn new(entries: Vec<TransferAssetBatchEntry>) -> Self {
        Self {
            mode: BatchMode::Atomic,
            entries,
        }
    }
    /// Construct an independently settling batch instruction.
    #[must_use]
    pub fn independent(entries: Vec<TransferAssetBatchEntry>) -> Self {
        Self {
            mode: BatchMode::Independent,
            entries,
        }
    }
    /// Set explicit batch settlement semantics.
    #[must_use]
    pub fn with_mode(mut self, mode: BatchMode) -> Self {
        self.mode = mode;
        self
    }
}
impl crate::seal::Instruction for TransferAssetBatch {}
super::impl_aos_decode_from_slice!(TransferAssetBatchEntry {
    leg_id: String,
    from: AccountId,
    to: AccountId,
    asset_definition: AssetDefinitionId,
    amount: Quantity,
});
impl<'a> norito::core::DecodeFromSlice<'a> for TransferAssetBatch {
    fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
        let flags = super::instruction_tuple_flags();
        let mut offset = 0usize;
        let mode = super::decode_aos_canonical_field::<BatchMode>(
            super::read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        let entries = super::decode_aos_slice_field::<Vec<TransferAssetBatchEntry>>(
            super::read_aos_field(bytes, &mut offset, flags)?,
            flags,
        )?;
        if offset != bytes.len() {
            return Err(norito::core::Error::LengthMismatch);
        }
        norito::core::note_payload_access(bytes, offset);
        Ok((Self { mode, entries }, offset))
    }
}
impl From<TransferAssetBatch> for InstructionBox {
    fn from(instruction: TransferAssetBatch) -> Self {
        InstructionBox::from_boxed(Box::new(instruction))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_primitives::numeric::{Numeric, NumericOperationError};
    use norito::core::DecodeFromSlice;
    fn account(seed: u8) -> AccountId {
        let key_pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive checked transfer fixture account keypair");
        AccountId::new(key_pair.public_key().clone())
    }
    fn asset_definition() -> AssetDefinitionId {
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal").expect("domain id"),
            "rose".parse().expect("asset name"),
        )
    }

    fn assert_exact_json<T: norito::json::JsonSerialize>(value: &T) {
        let legacy = norito::json::to_json(value).expect("serialize legacy JSON");
        assert_eq!(
            norito::json::to_json_bounded(value, legacy.len()).expect("serialize at exact bound"),
            legacy
        );
        assert_eq!(
            norito::json::to_json_bounded(value, legacy.len() - 1),
            Err(norito::json::BoundedJsonError::BodyTooLarge)
        );
    }

    #[test]
    fn transfer_json_families_match_legacy_bytes_at_exact_bounds() {
        let from = account(0x0a);
        let to = account(0x0b);
        assert_exact_json(&Transfer::asset_quantity(
            AssetId::of(asset_definition(), from.clone()),
            7_u32,
            to.clone(),
        ));
        let entry =
            TransferAssetBatchEntry::with_leg_id("invoice", from, to, asset_definition(), 9_u32);
        assert_exact_json(&entry);
        assert_exact_json(&TransferAssetBatch::independent(vec![entry]));
    }
    #[test]
    fn transfer_decode_from_slice_roundtrips_asset_quantity() {
        let from = account(0x11);
        let to = account(0x22);
        let asset_id = AssetId::of(asset_definition(), from);
        let transfer = Transfer::asset_quantity(asset_id, 7_u32, to);
        let bytes = transfer.encode();
        let (decoded, used) =
            Transfer::<Asset, Quantity, Account>::decode_from_slice(&bytes).expect("decode");
        assert_eq!(used, bytes.len());
        assert_eq!(decoded, transfer);
    }
    #[test]
    fn transfer_record_charges_truncated_field_before_rejecting_it() {
        use norito::core::{DecodeLimits, Error, WireLayout, WireLayoutGuard, effective_layout};
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let raw = 3_u64.to_le_bytes();
            let bytes = if layout == WireLayout::Fixed {
                &raw[..]
            } else {
                &raw[..1]
            };
            let read = || Transfer::<Asset, Quantity, Account>::decode_from_slice(bytes);
            let limit = DecodeLimits::new(8, 8, 8, 2, 8);
            assert!(matches!(
                norito::with_decode_limits_scope(limit, read),
                Err(Error::TotalAllocationExceeded {
                    attempted: 3,
                    limit: 2
                })
            ));
            assert!(matches!(read(), Err(Error::LengthMismatch)));
            assert_eq!(effective_layout(), layout);
        }
    }
    #[test]
    fn transfer_box_preserves_each_member_charge_and_exact_extent() {
        use norito::core::{
            DecodeLimits, Error, WireLayout, WireLayoutGuard, with_decode_limits_measured,
        };
        let transfer = TransferBox::Asset(Transfer::asset_quantity(
            AssetId::of(asset_definition(), account(0x31)),
            12_u32,
            account(0x41),
        ));
        let limits = DecodeLimits::new(4096, 4096, 4096, 8192, 32);
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _layout = WireLayoutGuard::enter(layout);
            let mut bytes = norito::codec::encode_bare_with_layout(&transfer, layout).unwrap();
            let flags = crate::isi::instruction_tuple_flags();
            // Reproduce the individual charged boundaries under the ordinary
            // canonical member readers, including both owned account vectors.
            let (_, expected) = with_decode_limits_measured(limits, || {
                let (tag, mut offset) = norito::core::read_enum_tag_from_slice(&bytes).unwrap();
                assert_eq!(tag, 2);
                let body = crate::isi::read_aos_field(&bytes, &mut offset, flags).unwrap();
                assert_eq!(offset, bytes.len());
                let mut end = 0;
                let mut next = || crate::isi::read_aos_field(body, &mut end, flags).unwrap();
                crate::isi::decode_aos_canonical_field::<AssetId>(next(), flags).unwrap();
                crate::isi::decode_aos_canonical_field::<Quantity>(next(), flags).unwrap();
                crate::isi::decode_aos_canonical_field::<AccountId>(next(), flags).unwrap();
                assert_eq!(end, body.len());
            });
            let (actual, meter) =
                with_decode_limits_measured(limits, || TransferBox::decode_from_slice(&bytes));
            assert_eq!(actual.unwrap(), (transfer.clone(), bytes.len()));
            assert_eq!(meter, expected);
            bytes.push(0);
            let (trailing, meter) =
                with_decode_limits_measured(limits, || TransferBox::decode_from_slice(&bytes));
            assert!(matches!(trailing, Err(Error::LengthMismatch)));
            assert_eq!(meter, expected);
            assert_eq!(norito::core::effective_layout(), layout);
        }
    }

    #[test]
    fn negative_asset_quantity_cannot_decode_as_transfer() {
        let from = account(0x19);
        let to = account(0x29);
        let negative = Numeric::new(-25_i32, 1);
        assert_eq!(
            Quantity::try_from_numeric(negative.clone()),
            Err(NumericOperationError::NegativeQuantity)
        );
        let forged = Transfer::<Asset, Numeric, Account> {
            source: AssetId::of(asset_definition(), from),
            object: negative,
            destination: to,
        };
        assert!(
            Transfer::<Asset, Quantity, Account>::decode_from_slice(&forged.encode()).is_err(),
            "negative signed payload must not decode as an asset transfer"
        );
    }
    #[test]
    fn transfer_box_registry_decodes_stable_id_from_misaligned_payload() {
        let from = account(0x33);
        let to = account(0x44);
        let asset_id = AssetId::of(asset_definition(), from);
        let transfer_box = TransferBox::Asset(Transfer::asset_quantity(asset_id, 11_u32, to));
        let (payload, flags) = norito::codec::encode_with_header_flags(&transfer_box);
        let framed = norito::core::frame_bare_with_header_flags::<TransferBox>(&payload, flags)
            .expect("frame transfer box");
        let mut misaligned = Vec::with_capacity(framed.len() + 1);
        misaligned.push(0xAA);
        misaligned.extend_from_slice(&framed);
        let registry = crate::isi::InstructionRegistry::new()
            .register_with_id_slice::<TransferBox>(TransferBox::WIRE_ID);
        let decoded = crate::isi::InstructionRegistry::decode(
            &registry,
            TransferBox::WIRE_ID,
            &misaligned[1..],
        )
        .expect("registered transfer box")
        .expect("decode transfer box");
        assert_eq!(crate::isi::Instruction::dyn_encode(&*decoded), payload);
    }
    #[test]
    fn transfer_asset_batch_decode_from_slice_roundtrips() {
        let from = account(0x55);
        let to = account(0x66);
        let definition = asset_definition();
        let batch = TransferAssetBatch::independent(vec![
            TransferAssetBatchEntry::with_leg_id(
                "invoice-1",
                from.clone(),
                to.clone(),
                definition.clone(),
                1_u32,
            ),
            TransferAssetBatchEntry::with_leg_id("invoice-2", to, from, definition, 2_u32),
        ]);
        let bytes = batch.encode();
        let (decoded, used) = TransferAssetBatch::decode_from_slice(&bytes).expect("decode batch");
        assert_eq!(used, bytes.len());
        assert_eq!(decoded, batch);
        assert_eq!(decoded.mode, BatchMode::Independent);
        assert_eq!(decoded.entries[0].leg_id, "invoice-1");
        assert_eq!(decoded.entries[1].leg_id, "invoice-2");
    }
    #[test]
    fn transfer_asset_batch_registry_decodes_stable_id() {
        let from = account(0x77);
        let to = account(0x88);
        let batch = TransferAssetBatch::new(vec![TransferAssetBatchEntry::new(
            from,
            to,
            asset_definition(),
            3_u32,
        )]);
        let (payload, flags) = norito::codec::encode_with_header_flags(&batch);
        let framed =
            norito::core::frame_bare_with_header_flags::<TransferAssetBatch>(&payload, flags)
                .expect("frame batch");
        let registry = crate::isi::InstructionRegistry::new()
            .register_with_id_slice::<TransferAssetBatch>(TransferAssetBatch::WIRE_ID);
        let decoded = crate::isi::InstructionRegistry::decode(
            &registry,
            TransferAssetBatch::WIRE_ID,
            &framed,
        )
        .expect("registered transfer batch")
        .expect("decode transfer batch");
        assert_eq!(crate::isi::Instruction::dyn_encode(&*decoded), payload);
    }
}

#[cfg(test)]
mod checked_container_cleanup_tests {
    //! Original owning writer refusal and nested-depth controls.
    use super::*;
    use crate::checked_container_refusal_controls::{account, asset, audit_object, definition};

    #[test]
    fn original_transfer_checked_container_retains_bytes_errors_and_depth() {
        audit_object!(
            Transfer::asset_quantity(asset(), 7_u32, account(62)),
            source,
            object,
            destination
        );
    }

    #[test]
    fn original_batch_entry_checked_container_retains_bytes_errors_and_depth() {
        audit_object!(
            TransferAssetBatchEntry::with_leg_id(
                "original",
                account(61),
                account(62),
                definition(),
                7_u32,
            ),
            leg_id,
            from,
            to,
            asset_definition,
            amount
        );
    }

    #[test]
    fn original_batch_transfer_checked_container_retains_bytes_errors_and_depth() {
        audit_object!(
            TransferAssetBatch::new(vec![TransferAssetBatchEntry::with_leg_id(
                "original",
                account(61),
                account(62),
                definition(),
                7_u32,
            )]),
            mode,
            entries
        );
        audit_object!(
            TransferAssetBatch::independent(vec![TransferAssetBatchEntry::with_leg_id(
                "original",
                account(61),
                account(62),
                definition(),
                7_u32,
            )]),
            mode,
            entries
        );
    }
}
