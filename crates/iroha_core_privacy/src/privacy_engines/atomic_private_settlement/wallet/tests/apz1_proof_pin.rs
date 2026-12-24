//! Full-proof pin of APZ1 over frozen, complete and valid adapter inputs.
//!
//! The funded fixture cannot reproduce its own inputs. Hybrid key generation
//! and encapsulation hedge their caller-supplied seeds with fresh system
//! entropy (`iroha_crypto::hybrid`), so the auditor key, the sealed capsule,
//! the policy digest and therefore the statement change on every run; a seeded
//! caller RNG fixes only the proof coins. This module instead reads one
//! recorded output of that fixture from `apz1_pinned_inputs_v1.hex`: the proof
//! intent, the leg statement with its proof profile, the witness (auditor
//! plaintext and two membership inputs), the governed audit policy, the
//! auditor's hybrid secret key and the sealed capsule. It checks that the
//! recording is complete and valid, gives exactly these inputs to the ordinary
//! prover with seed 741, verifies the proof with the ordinary 138-coefficient
//! verifier and compares the SHA-256 of the entire canonical proof with the
//! golden value. Production randomness is unchanged.
//!
//! The golden value was taken from a separate run of
//! `record_apz1_seed_741_proof`, by an external SHA-256 of the proof it wrote.
//! A new recording of the inputs or of the golden value needs the same
//! independent derivation.

use super::funded_wallet_case_from;
use crate::privacy_engines::{
    atomic_private_settlement::{
        AtomicPrivateSettlementInputWitnessV1, AtomicPrivateSettlementProofErrorV1,
        AtomicPrivateSettlementProverWitnessV1, AtomicPrivateSettlementRelationErrorV1,
        audit::{
            open_private_settlement_audit_capsule_v1,
            private_settlement_audit_plaintext_commitment_v1,
        },
        prove_atomic_private_settlement_intent_v1_with_rng,
        stark::tests::check_quotient_mask_proofs,
        test_fixtures::aps_sidecar_material_fixture_v1,
        verify_atomic_private_settlement_intent_v1,
    },
    ivm_private_note::PRIVATE_NOTE_TREE_DEPTH_V1,
};
use iroha_crypto::HybridSecretKey;
use iroha_data_model::nexus::{
    PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditPlaintextV1,
    PrivateSettlementAuditPolicyV1, PrivateSettlementProofIntentV1,
    PrivateSettlementProofProfileV1, PrivateSettlementProofStatementV1,
};
use rand::SeedableRng as _;
use rand_chacha::ChaCha12Rng;

/// Recorded adapter inputs in the format written by [`FrozenApz1InputsV1::to_text`].
const FROZEN_INPUTS: &str = include_str!("apz1_pinned_inputs_v1.hex");
/// Proof coins of the pinned proof.
const PINNED_SEED: u64 = 741;
/// SHA-256 of the entire canonical seed-741 proof over [`FROZEN_INPUTS`].
const PINNED_PROOF_SHA256: &str =
    "2ff25a6d6dce26286c1f08ef00ee6e0aa8c3324855cc9ffdb7737e73ea5aaa3d";
/// Canonical APZ1 proof length under the 138-coefficient profile.
const PINNED_PROOF_BYTES: usize = 2_527_280;

const FROZEN_HEADER: &str = "\
# APZ1 frozen adapter inputs v1, recorded by record_apz1_frozen_inputs from the funded fixture.\n\
# Test-only material. One field per line: label, space, lowercase hex. intent, statement,\n\
# policy, capsule and plaintext are canonical Norito frames; auditor-x25519 and\n\
# auditor-ml-kem are the auditor's hybrid secret key; input-N is the spending secret,\n\
# the leaf position (u32 little endian) and the 32 authentication siblings.\n";

/// One recorded membership input of the witness.
struct FrozenInputV1 {
    spending_secret: [u8; 32],
    leaf_position: u32,
    authentication_path: [[u8; 32]; PRIVATE_NOTE_TREE_DEPTH_V1],
}

impl FrozenInputV1 {
    const BYTES: usize = 32 + 4 + 32 * PRIVATE_NOTE_TREE_DEPTH_V1;

    fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(Self::BYTES);
        bytes.extend_from_slice(&self.spending_secret);
        bytes.extend_from_slice(&self.leaf_position.to_le_bytes());
        for sibling in &self.authentication_path {
            bytes.extend_from_slice(sibling);
        }
        bytes
    }

    fn from_bytes(bytes: &[u8]) -> Self {
        assert_eq!(bytes.len(), Self::BYTES, "recorded input length");
        let (secret, rest) = bytes.split_at(32);
        let (position, path) = rest.split_at(4);
        Self {
            spending_secret: secret.try_into().expect("32-byte spending secret"),
            leaf_position: u32::from_le_bytes(position.try_into().expect("u32 leaf position")),
            authentication_path: core::array::from_fn(|level| {
                path[32 * level..32 * (level + 1)]
                    .try_into()
                    .expect("32-byte sibling")
            }),
        }
    }

    fn witness(&self) -> AtomicPrivateSettlementInputWitnessV1 {
        AtomicPrivateSettlementInputWitnessV1::new(
            self.spending_secret,
            self.leaf_position,
            &self.authentication_path,
        )
        .expect("recorded membership input")
    }
}

/// Complete adapter inputs of one settlement leg, including the sealed capsule.
struct FrozenApz1InputsV1 {
    intent: PrivateSettlementProofIntentV1,
    statement: PrivateSettlementProofStatementV1,
    policy: PrivateSettlementAuditPolicyV1,
    capsule: PrivateSettlementAuditCapsuleV1,
    plaintext: PrivateSettlementAuditPlaintextV1,
    auditor: HybridSecretKey,
    inputs: [FrozenInputV1; 2],
}

fn canonical<T: norito::NoritoSerialize>(value: &T) -> Vec<u8> {
    norito::encode_canonical(value).expect("canonical Norito frame")
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(<sha2::Sha256 as sha2::Digest>::digest(bytes))
}

fn assert_pinned_proof(proof: &[u8]) {
    assert_eq!(
        proof.len(),
        PINNED_PROOF_BYTES,
        "canonical APZ1 proof length"
    );
    assert_eq!(
        sha256_hex(proof),
        PINNED_PROOF_SHA256,
        "SHA-256 of the entire seed-741 APZ1 proof"
    );
}

impl FrozenApz1InputsV1 {
    /// Take one new output of the funded fixture; its auditor key and capsule are fresh.
    fn record() -> Self {
        let fixture = aps_sidecar_material_fixture_v1();
        let case = funded_wallet_case_from(&fixture);
        Self {
            intent: case.manifest.proof_intent(),
            statement: case.statement,
            policy: case.policy,
            capsule: case.capsule,
            plaintext: case.plaintext,
            auditor: fixture.hybrid.secret().clone(),
            inputs: case.inputs.each_ref().map(|input| FrozenInputV1 {
                spending_secret: input.spending_secret,
                leaf_position: input.leaf_position,
                authentication_path: input.authentication_path,
            }),
        }
    }

    fn to_text(&self) -> String {
        let (x25519, ml_kem) = self.auditor.to_bytes();
        let mut text = String::from(FROZEN_HEADER);
        for (label, bytes) in [
            ("intent", canonical(&self.intent)),
            ("statement", canonical(&self.statement)),
            ("policy", canonical(&self.policy)),
            ("capsule", canonical(&self.capsule)),
            ("plaintext", canonical(&self.plaintext)),
            ("auditor-x25519", x25519.to_vec()),
            ("auditor-ml-kem", ml_kem.to_vec()),
            ("input-0", self.inputs[0].to_bytes()),
            ("input-1", self.inputs[1].to_bytes()),
        ] {
            text.push_str(label);
            text.push(' ');
            text.push_str(&hex::encode(bytes));
            text.push('\n');
        }
        text
    }

    fn parse(text: &str) -> Self {
        let mut lines = text.lines().filter(|line| !line.starts_with('#'));
        let mut field = |label: &str| {
            let line = lines
                .next()
                .unwrap_or_else(|| panic!("missing recorded field {label}"));
            let (name, value) = line.split_once(' ').expect("label, space, hex");
            assert_eq!(name, label, "recorded field order");
            hex::decode(value).expect("hex field")
        };
        let intent: PrivateSettlementProofIntentV1 =
            norito::decode_canonical(&field("intent")).expect("canonical intent");
        let statement: PrivateSettlementProofStatementV1 =
            norito::decode_canonical(&field("statement")).expect("canonical statement");
        let policy: PrivateSettlementAuditPolicyV1 =
            norito::decode_canonical(&field("policy")).expect("canonical policy");
        let capsule: PrivateSettlementAuditCapsuleV1 =
            norito::decode_canonical(&field("capsule")).expect("canonical capsule");
        let plaintext: PrivateSettlementAuditPlaintextV1 =
            norito::decode_canonical(&field("plaintext")).expect("canonical plaintext");
        let auditor = HybridSecretKey::from_bytes(field("auditor-x25519"), field("auditor-ml-kem"))
            .expect("auditor hybrid secret key");
        let inputs = [
            FrozenInputV1::from_bytes(&field("input-0")),
            FrozenInputV1::from_bytes(&field("input-1")),
        ];
        assert!(lines.next().is_none(), "no field after input-1");
        Self {
            intent,
            statement,
            policy,
            capsule,
            plaintext,
            auditor,
            inputs,
        }
    }

    /// Check that the recording is one consistent, valid set of adapter inputs.
    fn assert_complete_and_valid(&self) {
        let statement = &self.statement;
        statement.validate().expect("valid leg statement");
        assert_eq!(
            statement.profile,
            PrivateSettlementProofProfileV1::IvmPrivateNoteFixed2In3OutMaskedQuotient
        );
        assert_eq!(statement.proof_profile_digest, statement.profile.digest());
        self.policy.validate().expect("valid audit policy");
        assert_eq!(self.policy.policy_digest, statement.audit_policy_digest);
        assert_eq!(self.policy.body.key_epoch, statement.audit_key_epoch);
        assert_eq!(
            self.capsule.digest().expect("capsule digest"),
            statement.audit_capsule_digest
        );
        let aad = self.capsule.aad;
        assert_eq!(
            (
                aad.network_id,
                aad.bundle_id,
                aad.leg_ordinal,
                aad.route,
                aad.authority_context_height,
            ),
            (
                statement.network_id,
                statement.bundle_id,
                statement.leg_ordinal,
                statement.route,
                statement.authority_context_height,
            )
        );
        assert_eq!(
            (
                aad.audit_policy_digest,
                aad.audit_key_epoch,
                aad.plaintext_commitment
            ),
            (
                statement.audit_policy_digest,
                statement.audit_key_epoch,
                statement.audit_plaintext_commitment,
            )
        );
        let [auditor] = self.policy.body.auditors.as_slice() else {
            panic!("the recorded policy governs one auditor");
        };
        let opened = open_private_settlement_audit_capsule_v1(
            &self.capsule,
            &self.policy,
            &auditor.auditor_id,
            &self.auditor,
        )
        .expect("the recorded auditor key opens the recorded capsule");
        assert!(
            *opened == canonical(&self.plaintext),
            "the capsule seals exactly the witness plaintext"
        );
        assert_eq!(
            private_settlement_audit_plaintext_commitment_v1(&opened)
                .expect("plaintext commitment"),
            statement.audit_plaintext_commitment
        );
    }

    fn witness(&self) -> AtomicPrivateSettlementProverWitnessV1 {
        AtomicPrivateSettlementProverWitnessV1::new(
            self.plaintext.clone(),
            self.inputs.each_ref().map(FrozenInputV1::witness),
        )
    }

    fn genesis(&self) -> [u8; 32] {
        *self.intent.network_id.as_genesis_hash().as_ref()
    }

    /// Prove through the ordinary prover, which also self-verifies the candidate.
    fn prove(&self, seed: u64) -> Vec<u8> {
        prove_atomic_private_settlement_intent_v1_with_rng(
            &self.intent,
            &self.statement,
            self.genesis(),
            self.intent.authority_context_height,
            &self.witness(),
            &mut ChaCha12Rng::seed_from_u64(seed),
        )
        .expect("the ordinary prover accepts the recorded inputs")
    }

    /// Verify through the ordinary verifier of the 138-coefficient APZ1 profile.
    fn verify(&self, proof: &[u8]) -> Result<(), AtomicPrivateSettlementProofErrorV1> {
        self.verify_at(self.intent.authority_context_height, proof)
    }

    fn verify_at(
        &self,
        height: u64,
        proof: &[u8],
    ) -> Result<(), AtomicPrivateSettlementProofErrorV1> {
        verify_atomic_private_settlement_intent_v1(
            &self.intent,
            &self.statement,
            self.genesis(),
            height,
            proof,
        )
    }
}

#[test]
fn apz1_seed_741_proof_of_frozen_inputs_has_the_pinned_sha256() {
    let frozen = FrozenApz1InputsV1::parse(FROZEN_INPUTS);
    assert!(
        frozen.to_text() == FROZEN_INPUTS,
        "the recording is the canonical text of its inputs"
    );
    frozen.assert_complete_and_valid();

    let proof = frozen.prove(PINNED_SEED);
    frozen
        .verify(&proof)
        .expect("the ordinary verifier accepts the pinned proof");
    assert_pinned_proof(&proof);
    eprintln!(
        "APZ1 pinned proof: seed {PINNED_SEED}, {} bytes, sha256 {}",
        proof.len(),
        sha256_hex(&proof)
    );

    // The height decides only the live window: `iroha_core` reuses one verdict
    // for the same input at every live height of the committee.
    let (first, last) = (
        frozen.intent.authority_context_height,
        frozen.intent.expiry_height,
    );
    assert!(first > 0 && first < last);
    for height in [first + 1, last] {
        frozen
            .verify_at(height, &proof)
            .expect("the same proof verifies at every live height");
    }
    for height in [first - 1, last + 1] {
        assert!(matches!(
            frozen.verify_at(height, &proof),
            Err(AtomicPrivateSettlementProofErrorV1::Relation(
                AtomicPrivateSettlementRelationErrorV1::NotLive
            ))
        ));
    }

    // One changed byte fails the pin, and the ordinary verifier rejects it.
    let mut altered = proof.clone();
    altered[PINNED_PROOF_BYTES / 2] ^= 1;
    eprintln!("APZ1 pin negative: one changed proof byte; the next panic message is expected");
    assert!(
        std::panic::catch_unwind(|| assert_pinned_proof(&altered)).is_err(),
        "changing one proof byte must fail the pin"
    );
    assert!(frozen.verify(&altered).is_err());

    // The seed-742, corrupted-opening and old-split controls on the same inputs.
    let (controlled, other_seed) =
        check_quotient_mask_proofs(&frozen.intent, &frozen.statement, &frozen.witness());
    assert!(
        controlled == proof,
        "the controls' seed-741 proof is the pinned proof"
    );
    assert_ne!(
        sha256_hex(&other_seed),
        PINNED_PROOF_SHA256,
        "seed 742 proves the same inputs with different bytes"
    );
}

#[test]
#[ignore = "records new inputs: the fixture's auditor key and capsule change on every run"]
fn record_apz1_frozen_inputs() {
    let frozen = FrozenApz1InputsV1::record();
    frozen.assert_complete_and_valid();
    let text = frozen.to_text();
    assert!(
        FrozenApz1InputsV1::parse(&text).to_text() == text,
        "the recording round-trips"
    );
    let path = std::env::temp_dir().join("apz1_pinned_inputs_v1.hex");
    std::fs::write(&path, &text).expect("write the recorded inputs");
    eprintln!("APZ1 frozen inputs recorded at {}", path.display());
}

#[test]
#[ignore = "records the seed-741 proof for an independent SHA-256 of the golden value"]
fn record_apz1_seed_741_proof() {
    let frozen = FrozenApz1InputsV1::parse(FROZEN_INPUTS);
    frozen.assert_complete_and_valid();
    let proof = frozen.prove(PINNED_SEED);
    frozen
        .verify(&proof)
        .expect("the ordinary verifier accepts the recorded proof");
    let path = std::env::temp_dir().join("apz1_pinned_proof_seed741.bin");
    std::fs::write(&path, &proof).expect("write the recorded proof");
    eprintln!(
        "APZ1 seed-{PINNED_SEED} proof recorded at {}: {} bytes",
        path.display(),
        proof.len()
    );
}
