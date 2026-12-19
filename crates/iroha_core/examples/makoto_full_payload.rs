//! Emit an independently signed maximum-size RS16 codeword for native Makoto replay.
//! The availability payload is a canonical resultless Rust proposal with signed transactions.
//! The optional `signed-outer` fixture gives a forbidden block signature valid DA and QC evidence.
use iroha_allocation::AllocationBudget;
use iroha_core::sumeragi::{
    crypto::{BlsCrypto, KeyPairSigner, core_key},
    payload as driver_payload,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, bls_normal_pop_prove};
use iroha_data_model::{
    Level, NetworkId,
    block::{BlockHeader as ModelHeader, BlockSignatures, builder::BlockBuilder},
    isi::Log,
    prelude::AccountId,
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_sumeragi::{
    availability::{
        AvailabilityError, AvailabilityFrame, PayloadAuthoring, PayloadBytes, RowBytes,
        content_digest, recommended_data_availability_layout, verify_availability,
    },
    crypto::{Signer, form_qc},
    message::{
        BlockHeader, PayloadChunk, PayloadManifest, SyncEntry, SyncResponse, Vote, VoteKind,
        WireMessage,
    },
    preimage::payload_hash,
    types::{
        ChainParams, Committee, ControlWitness, EpochConfig, EpochId, Hash32, HeightConfig,
        SIGNATURE_LEN, Signature,
    },
};
use std::{
    fs,
    io::{self, Write as _},
    path::Path,
    time::Duration,
};

const GENESIS_HASH: Hash32 = Hash32([7; 32]);

fn append(out: &mut impl io::Write, msg: WireMessage) -> io::Result<()> {
    let bytes = msg
        .encode()
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    out.write_all(&u32::try_from(bytes.len()).unwrap().to_le_bytes())?;
    out.write_all(&bytes)
}

/// Construct the exact unsigned proposal the availability code will encode. Split padding across
/// transactions and bounded instructions so all strings fit the normal Norito decoder budget.
fn sized_proposal(target: usize, parent: Hash32, outer_signer: Option<&KeyPair>) -> Vec<u8> {
    let parent = HashOf::<ModelHeader>::from_untyped_unchecked(Hash::prehashed(parent.0));
    let network = NetworkId::from_genesis_hash(HashOf::<ModelHeader>::from_untyped_unchecked(
        Hash::prehashed(GENESIS_HASH.0),
    ));
    let sender = KeyPair::from_seed(vec![0x49; 32], Algorithm::Ed25519);
    let mut total_text = target.saturating_sub(4096);
    for _ in 0..5 {
        let header = ModelHeader::new(2.try_into().unwrap(), Some(parent), None, 2_000, 0);
        let mut block = BlockBuilder::new(header);
        for index in 0..2 {
            let mut remaining = total_text / 2 + usize::from(index < total_text % 2);
            let mut instructions = Vec::new();
            let mut marker = b'A' + index as u8;
            while remaining > 0 {
                let width = remaining.min(256 * 1024);
                instructions.push(Log::new(
                    Level::DEBUG,
                    char::from(marker).to_string().repeat(width),
                ));
                remaining -= width;
                marker = b'A' + (marker - b'A' + 1) % 26;
            }
            let mut tx = TransactionBuilder::new(
                network,
                AccountId::new(sender.public_key().clone()),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions(instructions);
            tx.set_creation_time(Duration::from_millis(1_000 + index as u64));
            tx.set_ttl(Duration::from_secs(60));
            block.push_transaction(tx.sign(sender.private_key()));
        }
        let mut proposal = block.build(BlockSignatures::default());
        let wire = if let Some(signer) = outer_signer {
            proposal.try_sign(signer.private_key(), 0).unwrap();
            proposal.encode_wire().expect("signed block wire")
        } else {
            driver_payload::encode(&proposal).expect("canonical unsigned Sumeragi proposal")
        };
        if wire.len() == target {
            if let Some(signer) = outer_signer {
                proposal
                    .signatures()
                    .next()
                    .unwrap()
                    .signature()
                    .verify_hash(signer.public_key(), proposal.hash())
                    .unwrap();
                assert!(
                    matches!(driver_payload::decode(&wire), Err(driver_payload::PayloadError::NotCanonical(reason)) if reason.contains("block signature"))
                );
                return wire;
            }
            let decoded = driver_payload::decode(&wire).expect("Rust Sumeragi proposal decoder");
            assert!(decoded.is_resultless_proposal());
            assert_eq!(decoded.header().height().get(), 2);
            assert_eq!(decoded.external_transactions().count(), 2);
            for tx in decoded.external_transactions() {
                tx.verify_signature().expect("signed transaction verifies");
            }
            assert_eq!(decoded.signatures().count(), 0);
            assert!(decoded.matches_resultless_proposal_wire(&wire).unwrap());
            return wire;
        }
        total_text = (total_text + target)
            .checked_sub(wire.len())
            .expect("target can hold proposal header and transactions");
    }
    panic!("could not fit canonical proposal to {target} bytes");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProposalCase {
    Canonical,
    SignedOuter,
    ForeignParent,
    InconsistentOmittedRow,
}

/// Sign an inconsistent row table in this offline fixture. The independent stock
/// verifier below authenticates the new signatures and rejects the original proposal.
fn inconsistent_table(
    header: &mut BlockHeader,
    original: &AvailabilityFrame,
    config: &HeightConfig,
    payload: &[u8],
    signer: &dyn Signer,
    crypto: &BlsCrypto,
) -> AvailabilityFrame {
    let shape = config.epoch.da_layout.shape(payload.len() as u64).unwrap();
    let count = shape.chunk_count();
    let mut content = original.as_slice()[..4 + 32 * count].to_vec();
    // Last parity row of the first stripe. The erasure driver withholds this original.
    let changed =
        usize::from(config.epoch.da_layout.data_shards + config.epoch.da_layout.parity_shards) - 1;
    content[4 + 32 * changed] ^= 0x80;
    header.availability_digest = content_digest(crypto, &content);
    let block = header.hash(crypto);
    let sign = |row: Option<(u32, u32, &[u8])>| {
        let mut message = b"sumeragi/availability/sign".to_vec();
        message.push(u8::from(row.is_some()));
        message.extend(header.instance.as_bytes());
        message.extend(header.epoch.epoch.to_be_bytes());
        message.extend(header.epoch.context.as_bytes());
        message.extend(header.height.to_be_bytes());
        message.extend(header.origin_view.to_be_bytes());
        message.extend(block.as_bytes());
        message.extend(header.availability_digest.as_bytes());
        if let Some((index, size, hash)) = row {
            message.extend(index.to_be_bytes());
            message.extend(size.to_be_bytes());
            message.extend(hash);
        }
        signer.sign(&message).unwrap()
    };
    let mut bytes = content.clone();
    bytes.extend_from_slice(sign(None).as_bytes());
    for (index, hash) in content[4..].chunks_exact(32).enumerate() {
        let size = shape.chunk_range(index).unwrap().len();
        let signature = sign(Some((
            index.try_into().unwrap(),
            size.try_into().unwrap(),
            hash,
        )));
        bytes.extend_from_slice(signature.as_bytes());
    }
    let frame = AvailabilityFrame::from_untrusted(bytes).unwrap();
    let authenticated =
        verify_availability(header.instance, config, header, frame.as_slice(), crypto)
            .expect("stock accepts the new authenticated table");
    let mut codeword = vec![0; shape.encoded_bytes()];
    let mut workspace = vec![0; shape.workspace_words()];
    assert_eq!(
        authenticated.verify_payload(payload, &mut codeword, &mut workspace, crypto),
        Err(AvailabilityError::Digest)
    );
    frame
}

fn fixture(directory: &Path, case: ProposalCase) -> io::Result<()> {
    let crypto = BlsCrypto::new();
    let mut keys: Vec<_> = (0..4)
        .map(|i| {
            let kp = KeyPair::from_seed(vec![0x75, i], Algorithm::BlsNormal);
            let pop = bls_normal_pop_prove(kp.private_key()).unwrap();
            (kp, pop)
        })
        .collect();
    keys.sort_by_key(|(kp, _)| core_key(kp.public_key()).unwrap());
    let members = crypto
        .admit_committee(
            keys.iter()
                .map(|(kp, pop)| (kp.public_key(), pop.as_slice())),
        )
        .unwrap();
    let roster = keys
        .iter()
        .zip(&members)
        .map(|((_, pop), pk)| {
            norito::json!({"key": (hex::encode(pk.as_bytes())), "pop": (hex::encode(pop))})
        })
        .collect::<Vec<_>>();
    let instance = Hash32([1; 32]);
    let epoch = EpochId {
        epoch: 0,
        context: Hash32([2; 32]),
    };
    let layout = recommended_data_availability_layout();
    let config = HeightConfig {
        committee: Committee::new(members).unwrap(),
        params: ChainParams::default(),
        epoch: Box::new(EpochConfig {
            da_layout: layout,
            id: epoch,
            authority_generation: Hash32([3; 32]),
            first_height: 2,
            last_height: 9,
            leader_seed: Hash32([5; 32]),
        }),
    };
    let parent_hash = GENESIS_HASH;
    let parent_result = Hash32([9; 32]);
    let doc = norito::json!({
        "height": 1u64, "block_hash": (hex::encode(parent_hash.as_bytes())),
        "execution_result": (hex::encode(parent_result.as_bytes())), "instance": (hex::encode(instance.as_bytes())),
        "epochs": [{"epoch": 0u64, "context": (hex::encode(epoch.context.as_bytes())), "first": 2u64, "last": 9u64,
          "layout": {"chunk_size": (layout.chunk_size_bytes), "data_shards": (layout.data_shards),
              "parity_shards": (layout.parity_shards), "max_chunks": (layout.max_chunk_count),
              "max_payload": (layout.max_payload_size_bytes)},
          "roster": roster}]
    });
    let budget = AllocationBudget::new(128 << 20);
    let proposal_parent = if case == ProposalCase::ForeignParent {
        Hash32([13; 32])
    } else {
        parent_hash
    };
    let bytes = sized_proposal(
        16 * 1024 * 1024,
        proposal_parent,
        (case == ProposalCase::SignedOuter).then_some(&keys[0].0),
    );
    let mut payload = PayloadBytes::from_untrusted(bytes).unwrap();
    payload.admit(&budget).unwrap();
    let header = BlockHeader {
        instance,
        epoch,
        height: 2,
        origin_view: 0,
        parent_hash,
        parent_result,
        payload_hash: payload_hash(&crypto, payload.as_slice()),
        availability_digest: Hash32::ZERO,
        payload_len: u32::try_from(payload.as_slice().len()).unwrap(),
        proposer: 0,
        skipped_leaders: vec![],
        control_witness: ControlWitness::empty(),
    };
    let signers: Vec<_> = keys
        .iter()
        .map(|(kp, _)| KeyPairSigner::new(kp).unwrap())
        .collect();
    let authored = PayloadAuthoring::new(header, payload)
        .complete(instance, &config, &budget, &crypto, &signers[0])
        .unwrap_or_else(|(_, e)| panic!("author maximum payload: {e:?}"));
    let mut header = authored.body.header().clone();
    let availability = if case == ProposalCase::InconsistentOmittedRow {
        inconsistent_table(
            &mut header,
            authored.body.availability(),
            &config,
            authored.body.payload().as_slice(),
            &signers[0],
            &crypto,
        )
    } else {
        authored.body.availability().clone()
    };
    let block_hash = header.hash(&crypto);
    let votes: Vec<_> = signers
        .iter()
        .take(config.committee.q())
        .enumerate()
        .map(|(index, signer)| {
            let mut v = Vote {
                kind: VoteKind::Commit,
                instance,
                epoch,
                height: 2,
                view: 0,
                block_hash,
                result: Hash32([11; 32]),
                signer: index as u32,
                sig: Signature([0; SIGNATURE_LEN]),
            };
            v.sig = signer.sign(&v.preimage()).unwrap();
            v
        })
        .collect();
    let qc = form_qc(&crypto, 4, &votes.iter().collect::<Vec<_>>()).unwrap();
    let manifest = PayloadManifest {
        header,
        availability,
    };
    fs::create_dir(directory)?;
    fs::write(
        directory.join("checkpoint.json"),
        norito::json::to_string_pretty(&doc).unwrap(),
    )?;
    let archive = directory.join("archive");
    fs::create_dir(&archive)?;
    let mut out = io::BufWriter::new(fs::File::create_new(
        archive.join("00000000000000000002.sync"),
    )?);
    append(
        &mut out,
        WireMessage::SyncResponse(SyncResponse {
            instance,
            blocks: vec![SyncEntry {
                manifest,
                commit_qc: qc,
            }],
        }),
    )?;
    let shape = authored.codeword.shape();
    for index in (0..shape.chunk_count()).rev() {
        let slice = &authored.codeword.codeword()[shape.chunk_range(index).unwrap()];
        let bytes = RowBytes::from_untrusted(slice.to_vec()).unwrap();
        append(
            &mut out,
            WireMessage::PayloadChunk(PayloadChunk {
                instance,
                height: 2,
                block_hash,
                index: index as u32,
                bytes,
            }),
        )?;
    }
    out.write_all(authored.body.payload().as_slice())?;
    out.flush()?;
    println!(
        "height 2 {} payload {} rows {} row width {}",
        hex::encode(block_hash.as_bytes()),
        shape.payload_bytes(),
        shape.chunk_count(),
        layout.chunk_size_bytes
    );
    Ok(())
}
fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [directory] => fixture(Path::new(directory), ProposalCase::Canonical),
        [directory, mode] if mode == "signed-outer" => {
            fixture(Path::new(directory), ProposalCase::SignedOuter)
        }
        [directory, mode] if mode == "foreign-parent" => {
            fixture(Path::new(directory), ProposalCase::ForeignParent)
        }
        [directory, mode] if mode == "inconsistent-omitted-row" => {
            fixture(Path::new(directory), ProposalCase::InconsistentOmittedRow)
        }
        _ => Err(io::Error::other(
            "usage: makoto_full_payload NEW_DIRECTORY [signed-outer|foreign-parent|inconsistent-omitted-row]",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_resultless_frame_fits_exact_size_and_verifies_signatures() {
        let bytes = sized_proposal(131_073, GENESIS_HASH, None);
        assert_eq!(bytes.len(), 131_073);
        assert_eq!(&bytes[..5], b"\x01NRT0");
        let signer = KeyPair::from_seed(vec![0x75, 0], Algorithm::BlsNormal);
        let signed = sized_proposal(131_073, GENESIS_HASH, Some(&signer));
        assert_eq!(signed.len(), bytes.len());
        assert_ne!(signed, bytes);
    }
}
