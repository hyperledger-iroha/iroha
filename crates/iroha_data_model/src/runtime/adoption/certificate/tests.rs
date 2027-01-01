//! Positive and single-fault adoption certificate checks.
use std::num::NonZeroU64;

use iroha_model_base::topology::DataSpaceId;

use super::*;

/// The refusal of an otherwise valid certificate after `edit`, for the network it names.
fn refusal(edit: impl FnOnce(&mut Draft)) -> AdoptionCertificateError {
    let mut draft = chain().draft.clone();
    edit(&mut draft);
    let network = draft.record.network;
    let (certificate, pin) = draft.seal();
    certificate.verify(network, &pin).unwrap_err()
}

macro_rules! assert_refused {
    ($edit:expr, $pattern:pat $(if $guard:expr)?) => {{
        let error = refusal($edit);
        assert!(matches!(error, $pattern $(if $guard)?), "{error:?}");
    }};
}

#[test]
fn valid_certificate_exposes_the_checked_boundary() {
    let (certificate, pin) = valid();
    let network = certificate.record.network;
    let expected = certificate.clone();
    let verified = certificate.verify(network, &pin).unwrap();
    let last = expected.facts.core_headers.last().unwrap();
    assert_eq!(verified.record(), &expected.record);
    assert_eq!(verified.record_id(), &pin);
    assert_eq!(verified.authorization(), &expected.authorization);
    assert_eq!(verified.facts(), &expected.facts);
    assert_eq!(
        Some(verified.checkpoint_header()),
        expected.facts.ledger_headers.last()
    );
    assert_eq!(verified.ledger_header(0), None);
    assert_eq!(
        verified.ledger_header(1),
        expected.facts.ledger_headers.first()
    );
    assert_eq!(
        verified.ledger_header(HEIGHT),
        Some(verified.checkpoint_header())
    );
    assert_eq!(verified.ledger_header(HEIGHT + 1), None);
    assert_eq!(verified.certified_result().commitment().height, HEIGHT);
    assert_eq!(verified.committee().len(), 4);
    assert_eq!(verified.instance(), last.instance);
    assert_eq!(verified.core_hash(), last.hash(&crypto()));
    assert_eq!(verified.core_hash(), expected.facts.commit_qc.block_hash);
    assert_eq!(verified.result(), expected.facts.commit_qc.result);
    assert_eq!(verified.first_core_height(), 2);
}

#[test]
fn shorter_core_window_is_accepted_and_reported() {
    let mut draft = chain().draft.clone();
    draft.facts.core_headers.remove(0);
    let network = draft.record.network;
    let (certificate, pin) = draft.seal();
    let verified = certificate.verify(network, &pin).unwrap();
    assert_eq!(verified.first_core_height(), 3);
}

#[test]
fn certificate_round_trips_as_canonical_norito() {
    let (certificate, _) = valid();
    let bytes = certificate.encode_canonical().unwrap();
    assert_eq!(
        AdoptionCertificateV1::decode_canonical(&bytes).unwrap(),
        certificate
    );
    let json = norito::json::to_json(&certificate.authorization).unwrap();
    assert_eq!(
        norito::json::from_str::<AdoptionAuthorizationV1>(&json).unwrap(),
        certificate.authorization
    );
}

#[test]
fn decoder_refuses_noncanonical_and_oversized_input() {
    let (certificate, _) = valid();
    let mut bytes = certificate.encode_canonical().unwrap();
    bytes.push(0);
    assert!(matches!(
        AdoptionCertificateV1::decode_canonical(&bytes),
        Err(AdoptionCertificateError::Decode(_))
    ));
    assert!(matches!(
        AdoptionCertificateV1::decode_canonical(&[]),
        Err(AdoptionCertificateError::Decode(_))
    ));
    let oversized = vec![0_u8; MAX_ADOPTION_CERTIFICATE_BYTES + 1];
    assert!(matches!(
        AdoptionCertificateV1::decode_canonical(&oversized),
        Err(AdoptionCertificateError::Size(size)) if size == oversized.len()
    ));
}

#[test]
fn encoder_refuses_what_the_decoder_would_refuse_by_size() {
    let (mut certificate, _) = valid();
    certificate.facts.proposal = vec![0; MAX_ADOPTION_CERTIFICATE_BYTES];
    assert!(matches!(
        certificate.encode_canonical(),
        Err(AdoptionCertificateError::Size(size)) if size > MAX_ADOPTION_CERTIFICATE_BYTES
    ));
}

#[test]
fn digests_have_separate_domains_and_cover_their_values() {
    let draft = &chain().draft;
    let boundary = draft.facts.digest().unwrap();
    let mut changed = draft.facts.clone();
    changed.genesis.config_fingerprint = Hash::new(b"another configuration");
    assert_ne!(changed.digest().unwrap(), boundary);
    let bytes = norito::encode_canonical(&draft.facts).unwrap();
    let foreign: [u8; 32] = Hash::new_from_chunks(&[ADOPTION_AUTHORIZATION_DOMAIN, &bytes]).into();
    assert_ne!(foreign, boundary);
}

#[test]
fn pin_and_network_come_from_the_caller() {
    let (certificate, mut pin) = valid();
    let network = certificate.record.network;
    assert!(matches!(
        certificate
            .clone()
            .verify(other_chain().draft.record.network, &pin),
        Err(AdoptionCertificateError::Network)
    ));
    pin[0] ^= 1;
    assert!(matches!(
        certificate.verify(network, &pin),
        Err(AdoptionCertificateError::Pin)
    ));
}

#[test]
fn taira_has_no_adoption_certificate() {
    let taira = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        TAIRA_NETWORK_ID_V1,
    )));
    assert_eq!(taira.as_bytes(), &TAIRA_NETWORK_ID_V1);
    assert_refused!(
        |draft: &mut Draft| draft.record.network = taira,
        AdoptionCertificateError::Taira
    );
}

#[test]
fn height_bounds_are_refused_not_truncated() {
    assert_refused!(
        |draft: &mut Draft| draft.record.height = 1,
        AdoptionCertificateError::Height(1)
    );
    let above = MAX_ADOPTION_LEDGER_HEADERS + 1;
    assert_refused!(
        |draft: &mut Draft| {
            let last = *draft.facts.ledger_headers.last().unwrap();
            draft
                .facts
                .ledger_headers
                .resize(usize::try_from(above).unwrap(), last);
            draft.record.height = above;
        },
        AdoptionCertificateError::ChainTooLong(height) if height == above
    );
}

#[test]
fn authorization_must_bind_the_preimage_and_the_facts() {
    let (certificate, _) = valid();
    let network = certificate.record.network;
    let sealed = Draft {
        record: certificate.record,
        authorization: certificate.authorization,
        facts: certificate.facts,
    };

    let mut other_approval = sealed.clone();
    other_approval.authorization.approval[0] ^= 1;
    let (certificate, pin) = other_approval.sign();
    assert!(matches!(
        certificate.verify(network, &pin),
        Err(AdoptionCertificateError::Authorization)
    ));

    let mut other_facts = sealed;
    other_facts.facts.genesis.config_fingerprint = Hash::new(b"another configuration");
    let (certificate, pin) = other_facts.sign();
    assert!(matches!(
        certificate.verify(network, &pin),
        Err(AdoptionCertificateError::Boundary)
    ));
}

#[test]
fn zero_member_of_the_authorization_is_refused() {
    let clear: [fn(&mut AdoptionAuthorizationV1); 3] = [
        |value| value.boundary = [0; 32],
        |value| value.import_evidence = [0; 32],
        |value| value.approval = [0; 32],
    ];
    for clear in clear {
        let (mut certificate, pin) = valid();
        let network = certificate.record.network;
        clear(&mut certificate.authorization);
        assert!(matches!(
            certificate.authorization.digest(),
            Err(AdoptionCertificateError::ZeroAuthorizationMember)
        ));
        assert!(matches!(
            certificate.verify(network, &pin),
            Err(AdoptionCertificateError::ZeroAuthorizationMember)
        ));
    }
}

#[test]
fn certificate_requires_a_complete_wire_inventory_and_valid_handshake() {
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.wire_hashes.pop();
        },
        AdoptionCertificateError::WireInventory
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.genesis.handshake.wire_protocol_version = 0,
        AdoptionCertificateError::GenesisHandshake
    );
    let (mut certificate, pin) = valid();
    let network = certificate.record.network;
    certificate.facts.wire_hashes.swap(0, 1);
    assert!(matches!(
        certificate.verify(network, &pin),
        Err(AdoptionCertificateError::Boundary)
    ));
}

#[test]
fn ledger_headers_must_be_the_whole_linked_chain() {
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.ledger_headers.pop();
        },
        AdoptionCertificateError::LedgerHeaderCount(3)
    );
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.ledger_headers[1].set_height(NonZeroU64::new(9).unwrap());
        },
        AdoptionCertificateError::LedgerHeaderHeight(2)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.ledger_headers[1].creation_time_ms += 1,
        AdoptionCertificateError::LedgerHeaderLink(3)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.ledger_headers[0].creation_time_ms += 1,
        AdoptionCertificateError::GenesisHash
    );
    assert_refused!(
        |draft: &mut Draft| draft.record.block_hash[0] ^= 1,
        AdoptionCertificateError::CheckpointHash
    );
}

#[test]
fn data_availability_bundles_are_refused() {
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.ledger_headers[1].set_da_commitments_hash(Some(
                HashOf::from_untyped_unchecked(Hash::new(b"commitments")),
            ));
        },
        AdoptionCertificateError::DataAvailability(2)
    );
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.ledger_headers[2]
                .set_da_pin_intents_hash(Some(HashOf::from_untyped_unchecked(Hash::new(b"pins"))));
        },
        AdoptionCertificateError::DataAvailability(3)
    );
}

#[test]
fn genesis_signature_must_be_the_named_authoritys() {
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.genesis.authority = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519)
                .public_key()
                .clone();
        },
        AdoptionCertificateError::GenesisSignature(_)
    );
}

#[test]
fn result_must_be_the_certified_one_of_the_block() {
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.result_preimage.pop();
        },
        AdoptionCertificateError::Result(_)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.result_preimage = preimage(&chain().blocks[2]),
        AdoptionCertificateError::ResultBlock
    );
    assert_refused!(
        |draft: &mut Draft| {
            draft
                .facts
                .result_preimage
                .clone_from(&other_chain().draft.facts.result_preimage);
        },
        AdoptionCertificateError::ResultNetwork
    );
    assert_refused!(
        |draft: &mut Draft| draft.record.predecessor_world_root[0] ^= 1,
        AdoptionCertificateError::WorldRoot
    );
    assert_refused!(
        |draft: &mut Draft| draft.record.committee[0] ^= 1,
        AdoptionCertificateError::Committee
    );
}

#[test]
fn approved_genesis_fees_must_fit_the_root_scope() {
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.root_scope = SumeragiRootScope::Dataspace {
                parent_network_id: other_chain().draft.record.network,
                dataspace_id: DataSpaceId::new(1),
            };
            draft.facts.genesis.fee_policy.per_gas_unit_fee = 0u32.into();
        },
        AdoptionCertificateError::GenesisFeePolicy
    );
}

#[test]
fn instance_is_derived_from_scope_and_chain_label() {
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.root_scope = SumeragiRootScope::Dataspace {
                parent_network_id: other_chain().draft.record.network,
                dataspace_id: DataSpaceId::UNIVERSAL,
            };
        },
        AdoptionCertificateError::RootScope(ValidationError::InvalidRootScope)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.chain_id = ChainId::from("another-chain"),
        AdoptionCertificateError::CoreHeaderInstance(2)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.core_headers[1].instance.0[0] ^= 1,
        AdoptionCertificateError::CoreHeaderInstance(3)
    );
}

#[test]
fn core_headers_must_be_a_linked_window_that_ends_at_the_checkpoint() {
    assert_refused!(
        |draft: &mut Draft| draft.facts.core_headers.clear(),
        AdoptionCertificateError::CoreHeaderCount(0)
    );
    // One header for every height up to H would put the first one at height 1.
    assert_refused!(
        |draft: &mut Draft| {
            let first = draft.facts.core_headers[0].clone();
            draft.facts.core_headers.insert(0, first);
        },
        AdoptionCertificateError::CoreHeaderCount(4)
    );
    assert_refused!(
        |draft: &mut Draft| {
            let first = draft.facts.core_headers[0].clone();
            draft
                .facts
                .core_headers
                .resize(MAX_ADOPTION_CORE_HEADERS + 1, first);
        },
        AdoptionCertificateError::CoreHeaderCount(count) if count == MAX_ADOPTION_CORE_HEADERS + 1
    );
    // Without the header of H the window no longer ends there.
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.core_headers.pop();
        },
        AdoptionCertificateError::CoreHeaderHeight(3)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.core_headers[0].origin_view += 1,
        AdoptionCertificateError::CoreHeaderLink(3)
    );
}

#[test]
fn core_headers_must_agree_with_the_genesis_facts_and_the_schedule() {
    assert_refused!(
        |draft: &mut Draft| draft.facts.genesis.epoch.context.0[0] ^= 1,
        AdoptionCertificateError::GenesisEpoch(2)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.genesis.epoch.epoch += 1,
        AdoptionCertificateError::GenesisEpoch(2)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.core_headers[0].parent_hash.0[0] ^= 1,
        AdoptionCertificateError::GenesisParent
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.genesis.result[0] ^= 1,
        AdoptionCertificateError::GenesisResult
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.core_headers.last_mut().unwrap().epoch.epoch += 1,
        AdoptionCertificateError::CheckpointEpoch
    );
}

#[test]
fn proposal_ties_the_core_header_to_the_ledger_header() {
    assert_refused!(
        |draft: &mut Draft| draft.facts.proposal.push(0),
        AdoptionCertificateError::ProposalLength
    );
    assert_refused!(
        |draft: &mut Draft| *draft.facts.proposal.last_mut().unwrap() ^= 1,
        AdoptionCertificateError::ProposalHash
    );
    assert_refused!(
        |draft: &mut Draft| {
            draft.facts.proposal.fill(0xFF);
            let hash = payload_hash(&crypto(), &draft.facts.proposal);
            draft.facts.core_headers.last_mut().unwrap().payload_hash = hash;
        },
        AdoptionCertificateError::ProposalPrefix(_)
    );
    // A Core header that commits another block's canonical proposal proves nothing about H.
    assert_refused!(
        |draft: &mut Draft| {
            let other = &other_chain().draft.facts;
            let source = other.core_headers.last().unwrap();
            let target = draft.facts.core_headers.last_mut().unwrap();
            target.payload_hash = source.payload_hash;
            target.payload_len = source.payload_len;
            draft.facts.proposal.clone_from(&other.proposal);
        },
        AdoptionCertificateError::ProposalHeader
    );
}

#[test]
fn commit_certificate_must_certify_this_header_and_result() {
    let edits: [fn(&mut Qc); 4] = [
        |qc| qc.kind = VoteKind::Prepare,
        |qc| qc.height += 1,
        |qc| qc.block_hash.0[0] ^= 1,
        |qc| qc.result.0[0] ^= 1,
    ];
    for edit in edits {
        assert_refused!(
            |draft: &mut Draft| edit(&mut draft.facts.commit_qc),
            AdoptionCertificateError::CommitSubject
        );
    }
    assert_refused!(
        |draft: &mut Draft| draft.facts.commit_qc.instance.0[0] ^= 1,
        AdoptionCertificateError::CommitQc(CertError::WrongInstance)
    );
    assert_refused!(
        |draft: &mut Draft| draft.facts.commit_qc.epoch.epoch += 1,
        AdoptionCertificateError::CommitQc(CertError::WrongEpoch)
    );
    // The view is signed but compared with nothing else.
    assert_refused!(
        |draft: &mut Draft| draft.facts.commit_qc.view += 1,
        AdoptionCertificateError::CommitQc(CertError::BadSignature)
    );
}

#[test]
fn every_validator_must_state_the_record_once() {
    let edits: [(
        fn(&mut AdoptionCertificateV1),
        fn(&AdoptionAttestationError) -> bool,
    ); 4] = [
        (
            |certificate| {
                certificate.statements.pop();
            },
            |error| matches!(error, AdoptionAttestationError::StatementCount),
        ),
        (
            |certificate| certificate.statements[3] = certificate.statements[0].clone(),
            |error| matches!(error, AdoptionAttestationError::DuplicateSigner),
        ),
        (
            |certificate| {
                let outsider = KeyPair::from_seed(vec![99; 32], Algorithm::BlsNormal);
                certificate.statements[3] = statement(&certificate.record, &outsider);
            },
            |error| matches!(error, AdoptionAttestationError::ForeignSigner),
        ),
        (
            |certificate| {
                let mut other = certificate.record;
                other.imported_state_root[0] ^= 1;
                certificate.statements[0] = statement(&other, &validators()[0]);
            },
            |error| matches!(error, AdoptionAttestationError::RecordMismatch),
        ),
    ];
    for (edit, expected) in edits {
        let (mut certificate, pin) = valid();
        let network = certificate.record.network;
        edit(&mut certificate);
        let error = certificate.verify(network, &pin).unwrap_err();
        assert!(
            matches!(&error, AdoptionCertificateError::Statements(inner) if expected(inner)),
            "{error:?}"
        );
    }
}
