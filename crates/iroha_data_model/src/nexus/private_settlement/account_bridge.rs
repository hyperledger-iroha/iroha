//! Restricted openings that bind an account-side transfer to an APZ1 note.
//!
//! An account transaction may publish the opaque ticket alongside the ordinary
//! account bucket and quantity. Publishing a note, opening, or replay marker
//! beside that ticket would disclose the association.
use super::{
    NetworkId, PrivateSettlementAuditOutputRoleV1, PrivateSettlementAuditPlaintextV1,
    PrivateSettlementRouteV1,
};
use crate::{
    asset::{AssetBalanceScope, AssetId},
    escrow::EscrowId,
    isi::escrow::OpenAssetLock,
    privacy::{PrivacyCommitmentV1, PrivacyPoolIdV1},
};
use iroha_primitives::numeric::{Numeric, NumericSpec, Quantity};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// An account-side ticket names either a debit into custody or a credit out of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateSettlementAccountDirectionV1 {
    /// Debit the payer for an active input note.
    Fund,
    /// Credit the owner of an active output note.
    Redeem,
}

impl PrivateSettlementAccountDirectionV1 {
    fn tag(self) -> u8 {
        match self {
            Self::Fund => 1,
            Self::Redeem => 2,
        }
    }
}

/// Private reference bound to an account ticket. A redemption binds its
/// one-time retirement authority before the output commitment exists.
#[derive(Clone, Copy)]
pub enum PrivateSettlementAccountNoteBindingV1 {
    /// An already prepared input note commitment.
    Funding(PrivacyCommitmentV1),
    /// The output will use the authority derived from the ticket secret.
    Redemption,
}

/// Restricted location to which a funding ticket or redemption is bound.
/// The route and pool enter only the salted commitment. Account transactions
/// carry the resulting opaque bytes.
#[derive(Clone, Copy)]
pub struct PrivateSettlementAccountNoteV1 {
    /// Exact governed route, including its incarnation.
    pub route: PrivateSettlementRouteV1,
    /// Opaque private pool on that route.
    pub pool_id: PrivacyPoolIdV1,
    /// Fixed ordinal among inputs or role-ordered outputs.
    pub slot: u8,
    /// Direction-specific binding for the APZ1 note.
    pub binding: PrivateSettlementAccountNoteBindingV1,
}

/// Independent wallet-generated randomness for exactly one account ticket.
/// Its opening belongs exclusively to the wallet and authorized auditors.
pub struct PrivateSettlementAccountTicketSecretV1(Zeroizing<[u8; 32]>);

/// Redacted validation failure for a restricted account ticket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid private settlement account ticket")]
pub struct PrivateSettlementAccountTicketErrorV1;

impl PrivateSettlementAccountTicketSecretV1 {
    /// Import 32 bytes generated independently for this ticket by a secure RNG.
    ///
    /// # Errors
    /// Rejects the reserved all-zero opening.
    pub fn new(bytes: Zeroizing<[u8; 32]>) -> Result<Self, PrivateSettlementAccountTicketErrorV1> {
        if *bytes == [0; 32] {
            return Err(PrivateSettlementAccountTicketErrorV1);
        }
        Ok(Self(bytes))
    }

    /// Derive a shareable nonce without disclosing the ticket opening. The proof
    /// verifier can compute a provably retired spending authority from this nonce.
    #[must_use]
    pub fn retirement_nonce(&self, network: NetworkId) -> [u8; 32] {
        Sha256::new()
            .chain_update(b"iroha.private-settlement.account-ticket.retirement-nonce.v1")
            .chain_update(network.as_bytes())
            .chain_update(self.0.as_slice())
            .finalize()
            .into()
    }

    /// Derive the spending authority for an output to be redeemed. The wallet
    /// assigns this value before APZ1 output commitments and authorizations.
    /// Its domain differs from the APZ1 spending-secret hash, so spending the
    /// note privately as well would require a preimage under that other domain.
    #[must_use]
    pub fn redemption_authority(&self, network: NetworkId) -> [u8; 32] {
        private_settlement_retired_authority_v1(network, self.retirement_nonce(network))
    }

    /// Commit to the exact account bucket, amount, note and direction.
    /// The funding wallet can compute this before the private bundle exists.
    ///
    /// # Errors
    /// Rejects zero notes or amounts and noncanonical bucket encoding.
    pub fn commitment(
        &self,
        network: NetworkId,
        direction: PrivateSettlementAccountDirectionV1,
        bucket: &AssetId,
        quantity: &Quantity,
        note: PrivateSettlementAccountNoteV1,
    ) -> Result<[u8; 32], PrivateSettlementAccountTicketErrorV1> {
        let (binding, slots) = match (direction, note.binding) {
            (
                PrivateSettlementAccountDirectionV1::Fund,
                PrivateSettlementAccountNoteBindingV1::Funding(commitment),
            ) if !commitment.is_zero() => (
                *commitment.as_bytes(),
                super::PRIVATE_SETTLEMENT_INPUT_SLOTS_V1,
            ),
            (
                PrivateSettlementAccountDirectionV1::Redeem,
                PrivateSettlementAccountNoteBindingV1::Redemption,
            ) => (
                self.redemption_authority(network),
                super::PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1,
            ),
            _ => return Err(PrivateSettlementAccountTicketErrorV1),
        };
        if note.pool_id.is_zero() || usize::from(note.slot) >= slots || quantity.is_zero() {
            return Err(PrivateSettlementAccountTicketErrorV1);
        }
        let mut h = Sha256::new();
        h.update(b"iroha.private-settlement.account-ticket.commit.v1");
        h.update(network.as_bytes());
        h.update([direction.tag()]);
        for field in [
            super::encode_confidential_canonical(&note.route),
            super::encode_confidential_canonical(bucket),
            super::encode_confidential_canonical(quantity),
        ] {
            let bytes = field.map_err(|_| PrivateSettlementAccountTicketErrorV1)?;
            h.update(
                u64::try_from(bytes.len())
                    .map_err(|_| PrivateSettlementAccountTicketErrorV1)?
                    .to_be_bytes(),
            );
            h.update(bytes.as_slice());
        }
        h.update(note.pool_id.as_bytes());
        h.update([note.slot]);
        h.update(binding);
        h.update(self.0.as_slice());
        Ok(h.finalize().into())
    }
}

/// Public verifier-selected digest outside the note spending-key domain.
#[must_use]
pub fn private_settlement_retired_authority_v1(network: NetworkId, nonce: [u8; 32]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"iroha.private-settlement.account-ticket.retirement.v1")
        .chain_update(network.as_bytes())
        .chain_update(nonce)
        .finalize()
        .into()
}

/// Build a refundable, payer-signed native lock for a positive funding note.
/// The transfer moves the payer's balance into protocol custody upon application.
/// The ordinary drawdown destination and release authority are the payer, so a
/// cancelled attempt can return only to that payer. Neither the note nor its
/// opening appears in the instruction. The batch authorization is shared by
/// every participating lock and must commit to the exact unordered payout set.
///
/// # Errors
/// Rejects a reserved opening, zero note, zero amount or zero expiry.
pub fn prepare_private_settlement_account_funding_v1(
    network: NetworkId,
    bucket: &AssetId,
    quantity: &Quantity,
    note: PrivateSettlementAccountNoteV1,
    secret: &PrivateSettlementAccountTicketSecretV1,
    batch_authorization: [u8; 32],
    expires_at_ms: u64,
) -> Result<OpenAssetLock, PrivateSettlementAccountTicketErrorV1> {
    if expires_at_ms == 0 || batch_authorization == [0; 32] {
        return Err(PrivateSettlementAccountTicketErrorV1);
    }
    let ticket = secret.commitment(
        network,
        PrivateSettlementAccountDirectionV1::Fund,
        bucket,
        quantity,
        note,
    )?;
    let lock = private_settlement_account_funding_lock_id_v1(network, &ticket);
    Ok(OpenAssetLock::with_options(
        lock,
        bucket.definition().clone(),
        bucket.account().clone(),
        quantity.clone(),
        Some(bucket.account().clone()),
        Some(expires_at_ms),
        vec![private_settlement_account_batch_authorization_v1(
            network,
            &batch_authorization,
        )],
    ))
}

/// Encode the signed funding-lock evidence specific to this network and payout set.
#[must_use]
pub fn private_settlement_account_batch_authorization_v1(
    network: NetworkId,
    batch: &[u8; 32],
) -> iroha_crypto::Hash {
    iroha_crypto::Hash::new_from_chunks(&[
        b"iroha.private-settlement.account-batch.authorization.v1",
        network.as_bytes(),
        batch,
    ])
}

/// Identify the unique native refundable lock backing a public funding ticket.
#[must_use]
pub fn private_settlement_account_funding_lock_id_v1(
    network: NetworkId,
    ticket: &[u8; 32],
) -> EscrowId {
    let mut digest: [u8; 32] = Sha256::new()
        .chain_update(b"iroha.private-settlement.account-lock.v1")
        .chain_update(network.as_bytes())
        .chain_update(ticket)
        .finalize()
        .into();
    // Keep native generic locks disjoint from the controlled and orderbook namespaces.
    digest[..4].copy_from_slice(b"PSF1");
    EscrowId::new(iroha_crypto::Hash::prehashed(digest))
}

/// Check one account ticket against an already proof-verified restricted opening.
/// The caller resolves the bucket scope and numeric specification from the same
/// committed asset definition used to debit or credit the account. An unbounded
/// decimal asset requires a governed note denomination before it can be bridged.
///
/// This verifies the economic terms alone. It does not establish an applied
/// debit, a funded note origin, finality of the retired output, or a replay check.
///
/// # Errors
/// Rejects a wrong party, scope, asset, amount, role, commitment or slot.
#[allow(clippy::too_many_arguments)]
pub fn verify_private_settlement_account_ticket_v1(
    plaintext: &PrivateSettlementAuditPlaintextV1,
    direction: PrivateSettlementAccountDirectionV1,
    slot: usize,
    bucket: &AssetId,
    scope: AssetBalanceScope,
    spec: NumericSpec,
    quantity: &Quantity,
    ticket: &[u8; 32],
    secret: &PrivateSettlementAccountTicketSecretV1,
) -> Result<(), PrivateSettlementAccountTicketErrorV1> {
    let invalid = PrivateSettlementAccountTicketErrorV1;
    let (account, note) = match direction {
        PrivateSettlementAccountDirectionV1::Fund => {
            (&plaintext.payer, plaintext.inputs.get(slot).ok_or(invalid)?)
        }
        PrivateSettlementAccountDirectionV1::Redeem => {
            use PrivateSettlementAuditOutputRoleV1::{
                PayerChange, SettlementRecipient, SponsorReimbursement,
            };
            let output = plaintext.outputs.get(slot).ok_or(invalid)?;
            let (role, account) = match slot {
                0 => (SettlementRecipient, &plaintext.recipient),
                1 => (PayerChange, &plaintext.payer),
                2 => (SponsorReimbursement, &plaintext.sponsor),
                _ => return Err(invalid),
            };
            if output.role != role
                || output.note.spending_authority
                    != secret.redemption_authority(plaintext.network_id)
            {
                return Err(invalid);
            }
            (account, &output.note)
        }
    };
    if !note.active
        || note.value == 0
        || bucket.account() != account
        || bucket.definition() != &plaintext.asset_definition_id
        || bucket.scope() != &scope
    {
        return Err(invalid);
    }
    let expected =
        Numeric::try_new(note.value, spec.scale().ok_or(invalid)?).map_err(|_| invalid)?;
    if quantity.as_numeric() != &expected
        || &secret.commitment(
            plaintext.network_id,
            direction,
            bucket,
            quantity,
            PrivateSettlementAccountNoteV1 {
                route: plaintext.route,
                pool_id: plaintext.pool_id,
                slot: u8::try_from(slot).map_err(|_| invalid)?,
                binding: match direction {
                    PrivateSettlementAccountDirectionV1::Fund => {
                        PrivateSettlementAccountNoteBindingV1::Funding(note.commitment)
                    }
                    PrivateSettlementAccountDirectionV1::Redeem => {
                        PrivateSettlementAccountNoteBindingV1::Redemption
                    }
                },
            },
        )? != ticket
    {
        return Err(invalid);
    }
    Ok(())
}

/// Restricted proof projection of a funded input above an authenticated pool frontier.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    norito::Encode,
    norito::Decode,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::nexus::PrivateSettlementFundingRootV1")]
pub struct PrivateSettlementFundingRootV1 {
    /// Digest shared by all participating funding locks and certified deltas.
    pub batch_digest: iroha_crypto::Hash,
    /// Positive first input committed to by its payer-signed funding ticket.
    pub commitment: PrivacyCommitmentV1,
    /// Public nonce selecting the principal output's unspendable authority.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub retirement_nonce: [u8; 32],
    /// First empty position at the retained anchor, before funding.
    pub position: u32,
    /// Siblings at that position, from leaf to root. The same path must
    /// authenticate the empty leaf under the anchor and the funded leaf under
    /// the temporary root. No historical frontier needs to be stored.
    #[norito(json = "funding_path_json")]
    pub path: [[u8; 32]; 32],
    /// Input membership root after extending the authenticated frontier by exactly that commitment.
    pub root: crate::privacy::PrivacyRootV1,
}

mod funding_path_json {
    use norito::json::{Error, Parser};

    pub(super) use crate::json_helpers::fixed_bytes::vec::{serialize, serialize_bounded};

    pub(super) fn deserialize(parser: &mut Parser<'_>) -> Result<[[u8; 32]; 32], Error> {
        let mut path = [[0; 32]; 32];
        if parser.preflight_array_entries()? != path.len() {
            return Err(Error::Message("expected 32 funding path nodes".into()));
        }
        parser.expect(b'[')?;
        for (i, node) in path.iter_mut().enumerate() {
            if i != 0 {
                parser.expect(b',')?;
            }
            if parser.preflight_array_entries()? != node.len() {
                return Err(Error::Message(
                    "expected 32 bytes per funding path node".into(),
                ));
            }
            *node = crate::json_helpers::fixed_bytes::deserialize(parser)?;
        }
        parser.expect(b']')?;
        Ok(path)
    }
}

/// One normal-account balance change in a settlement batch. Account-side rows
/// are ordered by opaque ticket, independently of the private leg order.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    norito::Encode,
    norito::Decode,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::nexus::PrivateSettlementAccountRowV1")]
pub struct PrivateSettlementAccountRowV1 {
    /// Salted ticket for this exact economic action.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub ticket: [u8; 32],
    /// Actual normal-account bucket, including its scope.
    pub bucket: AssetId,
    /// Governed number of decimal places per APZ1 atomic unit.
    pub atomic_scale: u32,
    /// Exact quantity in ledger decimal units.
    pub quantity: Quantity,
}

/// The set of debits and the separately ordered set of principal credits
/// authorized by all depositors. There is one debit and one recipient credit
/// per private leg. Change and sponsor reimbursement keep their ordinary note
/// roles. Neither array carries a route, pool, note, or leg ordinal.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    norito::Encode,
    norito::Decode,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::nexus::PrivateSettlementAccountBatchV1")]
pub struct PrivateSettlementAccountBatchV1 {
    /// Genesis-bound identity of the settlement network.
    pub network_id: NetworkId,
    /// Principal debits in strictly increasing ticket order.
    pub debits: Vec<PrivateSettlementAccountRowV1>,
    /// Principal credits in strictly increasing ticket order.
    pub credits: Vec<PrivateSettlementAccountRowV1>,
}

/// Derive the only pool identities eligible for this fixed account bridge cohort.
/// Every member commits to the whole public asset set and the complete set of
/// routes. No individual asset is paired with a route when hashing. Overlapping
/// subsets therefore cannot reuse a pool to reveal its asset by intersection.
///
/// # Errors
/// Rejects repeated assets, repeated or unordered routes and unsupported sizes.
pub fn private_settlement_account_pools_v1(
    network: NetworkId,
    routes: &[PrivateSettlementRouteV1],
    assets: &[crate::asset::AssetDefinitionId],
) -> Result<Vec<PrivacyPoolIdV1>, PrivateSettlementAccountTicketErrorV1> {
    let invalid = PrivateSettlementAccountTicketErrorV1;
    if routes.len() != assets.len()
        || !(super::ATOMIC_PRIVATE_SETTLEMENT_MIN_LEGS_V1
            ..=super::ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1)
            .contains(&routes.len())
        || routes.windows(2).any(|r| r[0] >= r[1])
    {
        return Err(invalid);
    }
    let mut assets = assets.to_vec();
    assets.sort_unstable();
    if assets.windows(2).any(|a| a[0] == a[1]) {
        return Err(invalid);
    }
    let bytes = super::encode_confidential_canonical(&(network, routes.to_vec(), assets))
        .map_err(|_| invalid)?;
    let group = Sha256::new()
        .chain_update(b"iroha.private-settlement.account-cohort.v1")
        .chain_update(bytes.as_slice())
        .finalize();
    Ok((0..routes.len())
        .map(|index| {
            PrivacyPoolIdV1::new(
                Sha256::new()
                    .chain_update(b"iroha.private-settlement.account-cohort.pool.v1")
                    .chain_update(group)
                    .chain_update([index as u8])
                    .finalize()
                    .into(),
            )
        })
        .collect())
}

impl PrivateSettlementAccountBatchV1 {
    /// Check all global endpoint buckets and the membership of the complete fixed cohort.
    ///
    /// # Errors
    /// Rejects a batch which would use a different asset set for any existing pool,
    /// or publish a balance scope which identifies its data space.
    pub fn authorization_for_pools(
        &self,
        placement: impl IntoIterator<Item = (PrivateSettlementRouteV1, PrivacyPoolIdV1)>,
    ) -> Result<[u8; 32], PrivateSettlementAccountTicketErrorV1> {
        let (routes, pools): (Vec<_>, Vec<_>) = placement.into_iter().unzip();
        let digest = self.authorization(routes.len())?;
        let invalid = PrivateSettlementAccountTicketErrorV1;
        if self
            .debits
            .iter()
            .chain(&self.credits)
            .any(|row| row.bucket.scope() != &AssetBalanceScope::Global)
        {
            return Err(invalid);
        }
        let assets = self
            .debits
            .iter()
            .map(|row| row.bucket.definition().clone())
            .collect::<Vec<_>>();
        if pools != private_settlement_account_pools_v1(self.network_id, &routes, &assets)? {
            return Err(invalid);
        }
        Ok(digest)
    }

    /// Verify cardinality, unique tickets, positive amounts and conservation
    /// separately in every asset definition and balance scope. The private
    /// participants must additionally verify coverage of their own endpoints.
    ///
    /// # Errors
    /// Rejects invalid, unbalanced or ambiguously encoded batches.
    pub fn authorization(
        &self,
        legs: usize,
    ) -> Result<[u8; 32], PrivateSettlementAccountTicketErrorV1> {
        use std::collections::{BTreeMap, BTreeSet};
        let invalid = PrivateSettlementAccountTicketErrorV1;
        if !(super::ATOMIC_PRIVATE_SETTLEMENT_MIN_LEGS_V1
            ..=super::ATOMIC_PRIVATE_SETTLEMENT_MAX_LEGS_V1)
            .contains(&legs)
            || self.debits.len() != legs
            || self.credits.len() != legs
        {
            return Err(invalid);
        }
        let mut seen = BTreeSet::new();
        let mut totals = BTreeMap::new();
        for (rows, credit) in [(&self.debits, false), (&self.credits, true)] {
            if rows.windows(2).any(|pair| pair[0].ticket >= pair[1].ticket) {
                return Err(invalid);
            }
            for row in rows {
                if row.atomic_scale > iroha_primitives::numeric::MAX_DECIMAL_SCALE
                    || row.quantity.scale() > row.atomic_scale
                    || row.ticket == [0; 32]
                    || !seen.insert(row.ticket)
                    || row.quantity.is_zero()
                {
                    return Err(invalid);
                }
                let total = totals
                    .entry((
                        row.bucket.definition(),
                        row.bucket.scope(),
                        row.atomic_scale,
                    ))
                    .or_insert_with(Quantity::zero);
                *total = if credit {
                    total.checked_sub(&row.quantity)
                } else {
                    total.checked_add(&row.quantity)
                }
                .map_err(|_| invalid)?;
            }
        }
        if totals.values().any(|balance| !balance.is_zero()) {
            return Err(invalid);
        }
        let bytes = super::encode_confidential_canonical(self).map_err(|_| invalid)?;
        Ok(Sha256::new()
            .chain_update(b"iroha.private-settlement.account-batch.plan.v1")
            .chain_update(
                u64::try_from(bytes.len())
                    .map_err(|_| invalid)?
                    .to_be_bytes(),
            )
            .chain_update(bytes.as_slice())
            .finalize()
            .into())
    }
}

impl PrivateSettlementAccountBatchV1 {
    /// Validate one principal leg from the proof-authenticated capsule. The first
    /// input is funded by the normal payer and exactly pays the recipient's first
    /// output. Other roles remain inside the existing balanced APZ1 transition.
    /// Each ticket privately binds the route and pool, so a row cannot cover two
    /// distinct certified legs. Equal batch and leg cardinalities give coverage
    /// of the complete separately ordered debit and credit sets.
    ///
    /// # Errors
    /// Rejects missing or ambiguous endpoints, a spendable recipient output, or
    /// any difference between the deposited and redeemed principal or scope.
    #[expect(
        clippy::suspicious_operation_groupings,
        reason = "the funded input and the retired output both carry the settlement amount"
    )]
    pub fn verify_principal(
        &self,
        plaintext: &PrivateSettlementAuditPlaintextV1,
        legs: usize,
    ) -> Result<[u8; 32], PrivateSettlementAccountTicketErrorV1> {
        use PrivateSettlementAccountDirectionV1::{Fund, Redeem};
        let invalid = PrivateSettlementAccountTicketErrorV1;
        let digest = self.authorization(legs)?;
        let funded = plaintext.inputs.first().ok_or(invalid)?;
        let redeemed = &plaintext.outputs.first().ok_or(invalid)?.note;
        if self.network_id != plaintext.network_id
            || funded.value != plaintext.amount
            || redeemed.value != plaintext.amount
            || !funded.active
            || !redeemed.active
            || plaintext.amount == 0
        {
            return Err(invalid);
        }
        let debit_secret =
            PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new(funded.blinding))?;
        let credit_secret =
            PrivateSettlementAccountTicketSecretV1::new(Zeroizing::new(redeemed.blinding))?;
        if funded.blinding == redeemed.blinding {
            return Err(invalid);
        }
        let endpoint = |rows: &[PrivateSettlementAccountRowV1],
                        direction,
                        secret: &PrivateSettlementAccountTicketSecretV1| {
            let mut found = None;
            for row in rows {
                let scope = *row.bucket.scope();
                let spec = NumericSpec::try_fractional(row.atomic_scale).map_err(|_| invalid)?;
                if verify_private_settlement_account_ticket_v1(
                    plaintext,
                    direction,
                    0,
                    &row.bucket,
                    scope,
                    spec,
                    &row.quantity,
                    &row.ticket,
                    secret,
                )
                .is_ok()
                {
                    if found.is_some() {
                        return Err(invalid);
                    }
                    found = Some((scope, row.atomic_scale));
                }
            }
            found.ok_or(invalid)
        };
        if endpoint(&self.debits, Fund, &debit_secret)?
            != endpoint(&self.credits, Redeem, &credit_secret)?
        {
            return Err(invalid);
        }
        Ok(digest)
    }
}
