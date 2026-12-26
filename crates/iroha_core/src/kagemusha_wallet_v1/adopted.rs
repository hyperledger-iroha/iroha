//! Permanent evidence for receipts already funded at the adoption boundary.
//!
//! The request key and native Issuance type remain singular. A second, immutable
//! key opens the original signed account commitments to current IDs. It is never
//! produced by an instruction. A complete checked snapshot is staging data only.
//! Historical reads additionally require this Kura's signed, published migration.

use super::{storage, *};
use crate::state::{
    BlockHashRead, StateReadOnly as _, StateView, TransactionsReadOnly as _, WorldReadOnly as _,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::AccountController,
    block::{BlockHeader, consensus::SumeragiRootScope},
    sumeragi_finality::{
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::TairaEncodingBoundaryV1,
    },
    transaction::TransactionEntrypoint,
};
use mv::storage::StorageReadOnly as _;
use sha2::{Digest as _, Sha256};

#[cfg(test)]
mod tests;

type Key = KagemushaWalletLedgerKeyV1;
pub(super) const KIND: u8 = 23;

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::AdoptedLoadOpeningV1")]
struct Opening {
    source_snapshot: Digest,
    through: u64,
    // The importer reopens the original row and compares the complete opening.
    // Core authenticates this metadata via the published World.
    source_row_sha256: Digest,
    receipt: Digest,
    payer: AccountController,
    beneficiary: Option<AccountController>,
}

// One-way signing transcript only. No parser, address alias or alternative
// AccountId constructor. The payer's signature committed to this schema domain
// and the canonical controller payload, not to the current commitment ID.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
struct SignedAccountTranscript(AccountController);

impl norito::SerializePayload for SignedAccountTranscript {
    fn serialize(
        &self,
        writer: &mut norito::core::Encoder<'_>,
    ) -> std::result::Result<(), norito::Error> {
        norito::SerializePayload::serialize(&self.0, writer)
    }
}

fn opens(controller: &AccountController, current: &AccountId, original: Digest) -> Result<()> {
    let transcript = norito::encode_canonical(&SignedAccountTranscript(controller.clone()))
        .map_err(|_| Error::Binding)?;
    if !current.is_bound_to(controller)
        || kagemusha_wallet_digest_v1(KagemushaWalletDigestRoleV1::Account, &transcript) != original
        || kagemusha_wallet_account_digest_v1(current)? == original
    {
        return Err(Error::Binding);
    }
    Ok(())
}

pub(super) fn key(issuance: &Key) -> Key {
    let (_, scheme, wallet, request) = issuance.components();
    Key::from_parts(KIND, scheme, wallet, request)
}

impl Opening {
    fn check(&self, key: &Key, row: &Issuance) -> Result<()> {
        let body = &row.body;
        let command = &row.command;
        body.require_charge_quote(command.charge.as_ref().map(|c| &c.quote))?;
        if *key != storage::issuance_key(body.scheme_id, body.wallet_id, body.request_id)
            || self.source_snapshot == [0; 32]
            || self.source_row_sha256 == [0; 32]
            || self.through < body.block_height
            || self.receipt != body.receipt_digest()?
            || command.scheme != body.scheme_id
            || command.wallet != body.wallet_id
            || command.request_id != body.request_id
            || command.asset != body.asset_digest
            || command.amount != body.amount
            || command.ordinal != body.ordinal
        {
            return Err(Error::Binding);
        }
        opens(&self.payer, &row.payer, body.payer_account_digest)?;
        match (&command.charge, &self.beneficiary) {
            (Some(charge), Some(controller)) => opens(
                controller,
                &charge.beneficiary,
                charge.quote.body.beneficiary_account_digest,
            ),
            (None, None) => Ok(()),
            _ => Err(Error::Binding),
        }
    }
}

/// Construct an offline opening from one independently authenticated source
/// row. This returns data only. It has no insertion, commission or retry path.
///
/// # Errors
/// Rejects changed signed terms, wrong keys, unbound controllers or empty evidence.
pub fn stage_adopted_load(
    source_snapshot: Digest,
    through: u64,
    source_row: &[u8],
    key_id: &Key,
    row: &Issuance,
    payer: AccountController,
    beneficiary: Option<AccountController>,
) -> Result<(Key, Vec<u8>)> {
    if source_row.is_empty() {
        return Err(Error::Binding);
    }
    let proof = Opening {
        source_snapshot,
        through,
        source_row_sha256: Sha256::digest(source_row).into(),
        receipt: row.body.receipt_digest()?,
        payer,
        beneficiary,
    };
    proof.check(key_id, row)?;
    Ok((key(key_id), storage::encode(&proof)?))
}

// Paired validation for an isolated complete generation. Neither row can
// grant live historical reads here. Registration, path, ordinals and funding
// are checked by the same snapshot owner as every other Load.
pub(super) fn validate_pair<'a>(
    issuance: &Key,
    row: &Issuance,
    proof_bytes: &[u8],
    lookup: &impl Fn(&Key) -> Option<&'a [u8]>,
) -> Result<(Digest, u64)> {
    let proof: Opening = storage::decode(proof_bytes, proof_bytes.len())?;
    proof.check(issuance, row)?;
    let command = &row.command;
    let reg = storage::key(storage::REGISTRATION, command.scheme, command.asset);
    let bytes = lookup(&reg).ok_or(Error::Unavailable)?;
    let registration: Registration = storage::decode(bytes, bytes.len())?;
    registration.require(&command.scheme, &command.asset)?;
    if registration.scheme.network_id != TAIRA_NETWORK_ID_V1 || registration.reserve == row.payer {
        return Err(Error::Binding);
    }
    if let Some(charge) = &command.charge {
        let quote = &charge.quote;
        let cert = storage::key(
            storage::CERTIFICATE,
            command.scheme,
            quote.body.signer_certificate,
        );
        let bytes = lookup(&cert).ok_or(Error::Unavailable)?;
        validate_row(&cert, bytes)?;
        let signer: KagemushaWalletSignerCertificateV1 = storage::decode(bytes, bytes.len())?;
        quote.verify(&registration.scheme, &signer)?;
    }
    Ok((proof.source_snapshot, proof.through))
}

// The first current snapshot ends at A+1. Its A+2 certificate is in Kura's
// verified successor, outside the snapshot. Every later view must also carry
// that exact A+2 hash in its own journal.
fn require_published_cut(
    network: NetworkId,
    chain: &str,
    scope: Option<SumeragiRootScope>,
    hashes: &dyn BlockHashRead,
    pins: &TairaEncodingBoundaryV1,
    second: HashOf<BlockHeader>,
) -> Result<()> {
    let archived = usize::try_from(pins.last_archived).map_err(|_| Error::Overflow)?;
    let first = archived.checked_add(1).ok_or(Error::Overflow)?;
    if network != pins.network
        || network.as_bytes() != &TAIRA_NETWORK_ID_V1
        || chain != TAIRA_CHAIN_ID_V1
        || scope != Some(SumeragiRootScope::Global)
        || hashes.len() < first
        || hashes.get(archived.checked_sub(1).ok_or(Error::Binding)?) != Some(&pins.archived_block)
        || hashes.get(archived) != Some(&pins.current_block)
        || hashes.get(first) != (hashes.len() > first).then_some(&second)
    {
        return Err(Error::NotCommitted);
    }
    Ok(())
}

/// Read exactly one committed issuance, including commissioned account openings
/// where present. A returned record is historical data and grants no credit.
///
/// # Errors
/// Refuses inconsistent pairs, unavailable evidence, an uncommissioned archive,
/// a different chain, cut or transaction, or a record exceeding the caller's limit.
pub fn committed_issuance(
    view: &StateView<'_>,
    issuance: &Key,
    limit: usize,
) -> Result<Option<Issuance>> {
    if issuance.components().0 != storage::ISSUANCE {
        return Err(Error::Binding);
    }
    let rows = view.world().kagemusha_wallet_ledger();
    let evidence = rows.get(&key(issuance));
    let Some(bytes) = rows.get(issuance) else {
        return if evidence.is_some() {
            Err(Error::Binding)
        } else {
            Ok(None)
        };
    };
    if bytes.len() > limit || evidence.is_some_and(|e| e.len() > limit) {
        return Err(Error::Unavailable);
    }
    let Some(evidence) = evidence else {
        validate_row(issuance, bytes)?;
        return storage::decode(bytes, bytes.len()).map(Some);
    };
    let kura = view.kura();
    let pins = kura.taira_encoding_boundary().ok_or(Error::NotCommitted)?;
    let (source, second) = kura
        .published_taira_source_snapshot()
        .ok_or(Error::NotCommitted)?;
    require_published_cut(
        *view.network_id(),
        view.chain_id().as_str(),
        crate::sumeragi::lanes::routing::committed_root_scope(view.world()),
        &view.block_hashes,
        pins,
        second,
    )?;
    let tip = view.native_execution_tip().ok_or(Error::NotCommitted)?;
    if tip.height() != u64::try_from(view.height()).map_err(|_| Error::Overflow)?
        || Some(tip.iroha_hash()) != view.latest_block_hash()
    {
        return Err(Error::NotCommitted);
    }
    let row: Issuance = storage::decode(bytes, bytes.len())?;
    let origin = validate_pair(issuance, &row, evidence, &|k| {
        rows.get(k).filter(|r| r.len() <= limit).map(Vec::as_slice)
    })?;
    let transaction = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::prehashed(
        row.body.transaction_hash,
    ));
    let height = view
        .transactions
        .get(&transaction)
        .ok_or(Error::NotCommitted)?;
    if origin != (source, pins.last_archived)
        || u64::try_from(height.get()).map_err(|_| Error::Overflow)? != row.body.block_height
    {
        return Err(Error::Binding);
    }
    Ok(Some(row))
}
