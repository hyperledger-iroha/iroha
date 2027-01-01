//! A valid certificate built from real signatures, and one refusal for each check.
//!
//! The predecessor chain is the synthetic native fixture: genuine proposals, Core headers and
//! exact-quorum certificates over results that no World executed. Each refusal changes one
//! thing and then binds and signs the changed certificate again, so that only the named check
//! can fail.

#[cfg(test)]
use crate::sumeragi_finality::SumeragiFinalityProof;
use std::sync::OnceLock;

use iroha_crypto::{Algorithm, KeyPair};

use super::*;
use crate::{
    block::{SignedBlock, decode_framed_signed_block},
    runtime::{adoption::AdoptionAttestationV1, definition::SelectionId},
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
};

const HEIGHT: u64 = 4;

/// The committee keys of the four-seat native fixture.
fn validators() -> Vec<KeyPair> {
    (1..=4)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
        .collect()
}

#[derive(Clone)]
struct Chain {
    #[cfg(test)]
    proofs: Vec<SumeragiFinalityProof>,
    #[cfg(test)]
    blocks: Vec<SignedBlock>,
    draft: Draft,
}

/// A certificate before its digests and statements are made.
#[derive(Clone)]
struct Draft {
    record: AdoptionRecordV1,
    authorization: AdoptionAuthorizationV1,
    facts: AdoptionBoundaryFactsV1,
}

fn preimage(block: &SignedBlock) -> Vec<u8> {
    block
        .commit_certificate()
        .unwrap()
        .result_preimage()
        .to_vec()
}

/// A chain of [`HEIGHT`] blocks. `label` changes only the genesis, and so the network.
fn build(label: &[u8]) -> Chain {
    let mut fixture = NativeFinalityFixture::start_with_genesis_extension(
        "adoption-fixture",
        Hash::new(label).into(),
        Vec::new(),
    );
    let mut proofs = vec![fixture.genesis_proof().clone()];
    for _ in 2..=HEIGHT {
        let block = fixture.block_with_submitted_work(fixture.next_header());
        proofs.push(fixture.certify(block));
    }
    let blocks: Vec<_> = proofs
        .iter()
        .map(|proof| decode_framed_signed_block(&proof.block_wire).unwrap())
        .collect();
    let core_headers: Vec<CoreHeader> = blocks[1..]
        .iter()
        .map(|block| {
            let certificate = block.commit_certificate().unwrap();
            norito::decode_canonical(certificate.consensus_header()).unwrap()
        })
        .collect();
    let last = blocks.last().unwrap();
    let result = CertifiedResultV1::decode(
        &preimage(last),
        CertifiedResultScope::from(fixture.root_scope()),
    )
    .unwrap();
    let committee: Vec<_> = validators()
        .iter()
        .map(|key| key.public_key().clone())
        .collect();
    let genesis_signature = fixture.genesis().signatures().next().unwrap().signature();
    let facts = AdoptionBoundaryFactsV1 {
        chain_id: fixture.chain_id().parse().unwrap(),
        root_scope: fixture.root_scope(),
        wire_hashes: proofs
            .iter()
            .map(|proof| Hash::new(&proof.block_wire))
            .collect(),
        ledger_headers: proofs.iter().map(|proof| proof.block_header).collect(),
        proposal: last
            .canonical_resultless_proposal()
            .unwrap()
            .encode_wire()
            .unwrap(),
        result_preimage: preimage(last),
        commit_qc: norito::decode_canonical(last.commit_certificate().unwrap().commit_qc())
            .unwrap(),
        genesis: AdoptedGenesisV1 {
            authority: KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
            signature: genesis_signature.clone(),
            result: result_of_preimage(&preimage(&blocks[0])).unwrap().0,
            epoch: core_headers[0].epoch,
            // This transport fixture has no genesis execution parameter set. The
            // committee signs the configuration fact just as it signs the import.
            config_fingerprint: Hash::new(b"fixture configuration"),
            fee_policy: crate::block::consensus::RootFeePolicy {
                fee_asset_id: crate::asset::AssetDefinitionId::derive_from_components(
                    iroha_model_base::domain::DomainId::parse_fully_qualified("app.acme").unwrap(),
                    "gas".parse().unwrap(),
                ),
                fee_sink_account_id: crate::account::AccountId::new(
                    validators()[0].public_key().clone(),
                ),
                sponsor_vault_custody_account_id: crate::account::AccountId::new(
                    validators()[1].public_key().clone(),
                ),
                successful_claim_fee_exempt_authorities: Default::default(),
                base_fee: 37u32.into(),
                per_byte_fee: 0u32.into(),
                per_instruction_fee: 0u32.into(),
                per_gas_unit_fee: 0u32.into(),
            },
            handshake: crate::sumeragi_finality::authenticated_genesis(fixture.genesis())
                .unwrap()
                .metadata(),
            signing_policy: crate::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Ed25519,
            ])
            .unwrap(),
        },
        core_headers,
    };
    let record = AdoptionRecordV1 {
        network: fixture.network_id(),
        height: HEIGHT,
        block_hash: Hash::from(proofs.last().unwrap().block_header.hash()).into(),
        predecessor_world_root: *result.commitment().execution.world_state_root.payload(),
        imported_state_root: [3; 32],
        committee: committee_digest(&committee).unwrap(),
        selection: SelectionId([4; 32]),
        authorization: [0; 32],
    };
    let authorization = AdoptionAuthorizationV1 {
        boundary: [0; 32],
        import_evidence: [5; 32],
        approval: [6; 32],
    };
    Chain {
        #[cfg(test)]
        proofs,
        #[cfg(test)]
        blocks,
        draft: Draft {
            record,
            authorization,
            facts,
        },
    }
}

fn chain() -> &'static Chain {
    static CHAIN: OnceLock<Chain> = OnceLock::new();
    CHAIN.get_or_init(|| build(b"adoption network"))
}

#[cfg(test)]
fn other_chain() -> &'static Chain {
    static CHAIN: OnceLock<Chain> = OnceLock::new();
    CHAIN.get_or_init(|| build(b"another network"))
}

#[cfg(test)]
fn crypto() -> ProofCrypto {
    ProofCrypto::new(&chain().proofs[0].committee).unwrap().0
}

fn statement(record: &AdoptionRecordV1, key: &KeyPair) -> SignedAdoptionAttestationV1 {
    AdoptionAttestationV1 {
        adoption: record.id().unwrap(),
        validator: key.public_key().clone(),
    }
    .sign(key.private_key())
    .unwrap()
}

impl Draft {
    /// Sign the record as it stands.
    fn sign(self) -> (AdoptionCertificateV1, [u8; 32]) {
        let statements = validators()
            .iter()
            .map(|key| statement(&self.record, key))
            .collect();
        let pin = self.record.id().unwrap();
        let certificate = AdoptionCertificateV1 {
            record: self.record,
            authorization: self.authorization,
            facts: self.facts,
            statements,
        };
        (certificate, pin)
    }

    /// Bind the facts and the authorization to the record, then sign it.
    fn seal(mut self) -> (AdoptionCertificateV1, [u8; 32]) {
        self.authorization.boundary = self.facts.digest().unwrap();
        self.record.authorization = self.authorization.digest().unwrap();
        self.sign()
    }
}

fn valid() -> (AdoptionCertificateV1, [u8; 32]) {
    chain().draft.clone().seal()
}

/// A height-four certificate and its deterministic, ordered validator keys.
///
/// Its intermediate results are synthetic. Every signature covers the actual supplied bytes.
///
/// # Panics
/// Panics if the underlying native fixture cannot construct or sign a block.
#[must_use]
pub fn synthetic_adoption_certificate() -> (AdoptionCertificateV1, Vec<KeyPair>) {
    (valid().0, validators())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
