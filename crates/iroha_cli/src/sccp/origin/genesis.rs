//! Select the manifest format of the independently pinned SCCP origin.
use super::*;
use iroha::data_model::block::SignedBlock;
use std::collections::BTreeMap;

// Taira was created at 8786c5b03a567321274c886998eafe22ba896a17, before the
// crypto_admission_policy field. Its manifest and signed wire are immutable.
// Scope this archive entry to this exact pair, signer and genesis only.
const TAIRA_GENESIS: &str = "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91";
const TAIRA_MANIFEST_SHA256: &str =
    "014f9282825382f503ec51d2ce9a6b08a4af441de1e8b8c1f7cbd9317913c713";
const TAIRA_WIRE_SHA256: &str = "1fdac02bc0e68eb4ef9c6136168cf3ce397281622f0e80537ac6ae068651be7f";
const TAIRA_GENESIS_KEY: &str =
    "ed0120A2C21C82180812C164B94878DEAAD0AF678891CACC1EC8902F514AB39D6C27A5";
const TAIRA_CHAIN: &str = "fc56984b-2be7-431d-840e-21514d1883f0";

fn verifier(
    block: &SignedBlock,
    chain: &str,
    pops: &BTreeMap<PublicKey, Vec<u8>>,
) -> Result<SumeragiFinalityVerifier> {
    let mut validators: Vec<_> = pops
        .iter()
        .map(|(key, pop)| FinalityValidator {
            public_key: key.clone(),
            proof_of_possession: pop.clone(),
        })
        .collect();
    validators.sort_by(|left, right| {
        left.public_key
            .to_bytes()
            .1
            .cmp(right.public_key.to_bytes().1)
    });
    Ok(SumeragiFinalityVerifier::new(block, chain, validators)?)
}

pub(super) fn authenticate(
    wire: &[u8],
    manifest: &[u8],
    key: &PublicKey,
    hash: HashOf<BlockHeader>,
) -> Result<SumeragiFinalityVerifier> {
    if hex::encode(hash.as_ref()) != TAIRA_GENESIS {
        let manifest: iroha_genesis::RawGenesisTransaction = norito::json::from_slice(manifest)?;
        let genesis = iroha_genesis::validate_prepared_genesis_bundle(wire, &manifest, key, hash)?;
        return verifier(
            genesis.block(),
            manifest.chain_id().as_ref(),
            genesis.validator_pops(),
        );
    }
    ensure!(
        hex::encode(iroha::crypto::sha256(manifest)) == TAIRA_MANIFEST_SHA256
            && hex::encode(iroha::crypto::sha256(wire)) == TAIRA_WIRE_SHA256,
        "original Taira manifest or signed wire differs from its historical genesis bundle"
    );
    ensure!(
        key == &TAIRA_GENESIS_KEY.parse::<PublicKey>()?,
        "original Taira genesis signer differs"
    );
    let block = iroha_genesis::decode_signed_genesis(wire)?;
    ensure!(block.hash() == hash, "original Taira genesis hash differs");
    let mut signatures = block.signatures();
    let signature = signatures
        .next()
        .ok_or_else(|| eyre!("missing genesis block signature"))?;
    ensure!(
        signature.index() == 0 && signatures.next().is_none(),
        "non-canonical genesis signature set"
    );
    signature.signature().verify_hash(key, hash)?;
    ensure!(
        block.external_transactions().len() > 0,
        "empty Taira genesis"
    );
    for transaction in block.external_transactions() {
        ensure!(
            transaction.authority().try_signatory() == Some(key),
            "original Taira transaction authority differs"
        );
        transaction.verify_signature()?;
    }
    verifier(
        &block,
        TAIRA_CHAIN,
        &iroha_genesis::signed_genesis_validator_pops(&block)?,
    )
}
