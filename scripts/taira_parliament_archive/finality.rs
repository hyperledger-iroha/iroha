//! Authenticate the original BLS NPoS decisions at 22410–22412 and,
//! when requested, the immediate continuation through 22417. This
//! explicitly pinned, already authenticated 22410 start is not a trust-on-
//! first-use checkpoint and does not establish independent genesis finality.
use crate::evidence::{hash, read_file};
use iroha_core::sumeragi::crypto::BlsCrypto;
use iroha_data_model::{
    block::{consensus::SumeragiRootScope, decode_framed_signed_block},
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        CertifiedResultV1, ScheduleOutcome, ScheduledSlot, SumeragiFinalityProof,
        verify_payload_availability,
    },
};
use iroha_sumeragi::{availability::AvailabilityFrame, message::BlockHeader as CoreHeader};
use std::path::Path;

struct Decision {
    raw: &'static str,
    block: &'static str,
    consensus: &'static str,
    result: &'static str,
}

const TIPS: [Decision; 8] = [
    Decision {
        raw: "4d82c99881c54341fd8a0f460343539d916a48f1ef225c5a482a53c32c2f7f80",
        block: "7c653a6e63a7a169f3bea4584b88323e470104adaaced57bc825a9b33a5891c7",
        consensus: "e32e339aca87a4d229468c16cbe94d533aae332383b36964dd3e11eb0fd08b0d",
        result: "55a7f85dbb2949f436a60a5028275d46c9dfd912c0740ab6107afc98fc9659b8",
    },
    Decision {
        raw: "1a04ca1588cce9472b9550301c9de395376463ee0b477679fa2fccc987a5b9af",
        block: "f8368f116da0a56f404a7252cd5590a3d43383c3d864c7c7fc2001cbaacf0dc7",
        consensus: "c0c045d5719d6263b4a4f2e30732f9b08c5a935dcd7cd6364ef1c8d42f6f3d67",
        result: "91b4f635d76f74854600686236bdffacc53a5f9e286f33aa308701c7c509d5df",
    },
    Decision {
        raw: "49b8fc382a1a8aea7ec52c1783dfb3cb90af389e81a41c4759d925947b7346bf",
        block: "0bfd73c1fd2d38dcbd289a2bb52bca0df8d57b7ce5daf8939d538cfe21e06e15",
        consensus: "51def3c159eeebdd6321690284908f4f2df40164b27a9c3d0b26991fb8972c5f",
        result: "98a3194ae1a7316569ac086879c09f9d07aaf7dc3a96fb70658151b738f10fd4",
    },
    Decision {
        raw: "8a4404e63b318d4c89265775508e001ccee269280e185f79cf9ba4e5f0c9c541",
        block: "db774d4162180e1b51618908f5d32f60b82f67458d8467ea323d6b89a7696a0f",
        consensus: "68f0cd78da129a4c8f6c543240bc95d9fe5d614cb2e587ab483a9898c56a8cbb",
        result: "345b392253700891f2dbea80329d15dece1dbd131732c0dce909af9d6dbfa3ac",
    },
    Decision {
        raw: "424fd15906373fff18f0007be658e1d5100faae723971e18249352dc3c1b65d7",
        block: "9ddd2a77461a0f26205835c0766059191e63d364bc2518ab151addc36c78b36d",
        consensus: "0a9a97d8eac52d690879ba0b5d2c6a989aaf4849a7a77e079f30bb184947d62f",
        result: "0d20459472ca6e3629c1f50a44b54447acf9459062cb085e5fc01da643d1965b",
    },
    Decision {
        raw: "08dea33edd0476cdd8a1533255c236c8e3af43c351cfc3488dc2763b1b690922",
        block: "01df02d01368788884909ba5047c98d946c870e8984024640de6d57a9a28652b",
        consensus: "3ed56ee2f3f39052a93d57ffe585167c6b8452810d3ac0d7691b160a57468f91",
        result: "220509c5c2f12f19982a375e07883d89eaaa661287488f4724237f51e2ff59de",
    },
    Decision {
        raw: "689089dee6ed72df9450e699870227abf59c1f6ce229cfca0d50ef6cb5701a1c",
        block: "00a7e0718e9e806779310d3d4457d75b3b384ccd307df29246102b67804fc5bb",
        consensus: "4d771f9cf14ae7e8a35081f5145b3e10bb05e466d742927816f0e163af31f92b",
        result: "645e6b65fc226cbc20e393fae7125278c574211e69620cd4adffa6ce8fe213b5",
    },
    Decision {
        raw: "ee38d11fef7ff37ec2ab2950177353b577807c36c7107b3637f31ea22b2f3ec0",
        block: "933201629c1cf0b5fc576a3d0f69780e518eff6b3a3563393bcbbaf37b8bd049",
        consensus: "59fa82f35e348c84a176867a160cc357af34e7590654605279f01f8b26095bdf",
        result: "2d6df4f48e6a96b5ea5e55956c0ba25484581b1af7f5687c1d24305817900d55",
    },
];

// A snapshot restores P_h, while the read endpoint serves X_h. Never use
// the successor's parent root for a keyed witness of the previous execution.
const PUBLISHED: [&str; 7] = [
    "f4766a7409facc7fdfa490f4016e4beaeb72a726dc15299b84749020d10d5179",
    "5bfb8016b5a44164e2f499f88000f87226226e7dc2573b09b83b1e8f44823bb8",
    "a2c9d3545c15f062542fc94147fc6a1d541558a253f5444d02fa8fcb92327317",
    "2dc949019cade06073ffa86823eb13502c994631175f7e65184f9387aaba4fa0",
    "e2230f1be7c44d861a99c5c68553fd40811bd990f58faafda4e51d031fdbfa38",
    "3ca39f9d2253aaa2c077fe8a528a6f2b73791fc7e9c1e8e78465840fb92a76f5",
    "f1d51a54140f97db93c32eda57715ccd92406f54c41183223c12ec09cc692869",
];
const EXECUTED: [&str; 7] = [
    "8ea77deb805d876cfbf4e1e5f4bfdded53b3056d1526274f88d96a159b99f401",
    "3bbf4e83b95c8bb151e6aa015082132d8a78a1e31f5f56f12ac26f237a5235b9",
    "6ada12b489a217ec0f7647f5a8f8e37fbc88a932d2c94e1c9c53aad0927aa7eb",
    "f636f2cfbdab505463eee1b9ba2c5bc9f39964a9b6475e6eecb6a7664bb816e3",
    "a9bc38b94cf38403019f05220d6b6f8e9064a055f3da8e4de1a3e36ed10bc27a",
    "dcaed560b720f49f32c426812f0f88ab644e81f22104bb7bd5142a3fb91e46f9",
    "0525b4c7061c49025aef00167050214bbc945a8f4e5537bbadd2408b7d369ce6",
];

pub struct Cuts(Vec<[u8; 32]>);
impl Cuts {
    pub fn root(&self, height: u64) -> &[u8; 32] {
        let index = height
            .checked_sub(22411)
            .and_then(|n| usize::try_from(n).ok());
        index
            .and_then(|i| self.0.get(i))
            .expect("unverified height")
    }
    #[allow(dead_code)]
    pub fn published_22413(&self) -> &'static str {
        assert!(self.0.len() >= 4);
        PUBLISHED[3]
    }
    #[allow(dead_code)]
    pub fn published_22416(&self) -> &'static str {
        assert!(self.0.len() >= 7);
        PUBLISHED[6]
    }
}
fn digest(hex: &str) -> [u8; 32] {
    hex::decode(hex).unwrap().try_into().unwrap()
}

#[allow(dead_code)]
pub fn verify(dir: &Path, successor: &Path) -> Cuts {
    verify_chain(dir, successor, &[])
}

pub fn verify_chain(dir: &Path, successor: &Path, tail: &[&Path]) -> Cuts {
    assert!(tail.len() <= TIPS.len() - 3);
    let mut previous: Option<ScheduleOutcome> = None;
    let mut roots = Vec::new();
    for (n, expected) in TIPS[..3 + tail.len()].iter().enumerate() {
        let height = 22410 + n as u64;
        let path = dir.join(format!("{height}.norito"));
        let input = match n {
            2 => successor,
            3.. => tail[n - 3],
            _ => &path,
        };
        let raw = read_file(input, 1 << 20);
        assert_eq!(hash(&raw), expected.raw);
        let proof: SumeragiFinalityProof =
            norito::decode_canonical_with_limits(&raw, norito::canonical_decode_limits(raw.len()))
                .unwrap();
        assert!(proof.height() == height && norito::encode_canonical(&proof).unwrap() == raw);
        // The native verifier verifies the exact quorum, original block wire,
        // execution commitments, committee proofs and global result scope.
        let checked = proof
            .decode_checked(SumeragiRootScope::Global.into())
            .unwrap();
        let block = decode_framed_signed_block(&proof.block_wire).unwrap();
        let certificate = block.commit_certificate().unwrap();
        let certified = CertifiedResultV1::decode(
            certificate.result_preimage(),
            SumeragiRootScope::Global.into(),
        )
        .unwrap();
        let commitment = certified.commitment();
        assert_eq!(hex::encode(block.hash().as_ref()), expected.block);
        assert!(checked.matches_native_execution_decision(
            &block.hash(),
            digest(expected.consensus),
            digest(expected.result),
            commitment
        ));
        assert_eq!(commitment.schedule.current.mode, ConsensusMode::Npos);
        let header: CoreHeader = norito::decode_canonical_with_limits(
            certificate.consensus_header(),
            norito::canonical_decode_limits(certificate.consensus_header().len()),
        )
        .unwrap();
        assert_eq!(
            hex::encode(header.instance.0),
            "b2e4b1d5c9d1774f9b2c497508ea4b88a4fca8b40201821a5457675b928b5bc9"
        );
        if let Some(parent) = previous.take() {
            let prior = &TIPS[n - 1];
            assert_eq!(
                hex::encode(proof.block_header.prev_block_hash().unwrap().as_ref()),
                prior.block
            );
            assert_eq!(hex::encode(header.parent_hash.0), prior.consensus);
            assert_eq!(hex::encode(header.parent_result.0), prior.result);
            parent.validate_successor(&commitment.schedule).unwrap();
            // The selected edges are inside the original epoch.
            assert!(commitment.schedule.boundary.is_none());
            let ScheduledSlot::Ready(config) = &parent.next else {
                panic!("unscheduled")
            };
            assert_eq!(config.height, height);
            let crypto = BlsCrypto::new();
            crypto
                .admit_committee(
                    proof
                        .committee
                        .iter()
                        .map(|member| (&member.public_key, member.proof_of_possession.as_slice())),
                )
                .unwrap();
            let available: AvailabilityFrame = norito::decode_canonical_with_limits(
                certificate.availability(),
                norito::canonical_decode_limits(certificate.availability().len()),
            )
            .unwrap();
            let mut payload = Vec::new();
            block.write_resultless_proposal_wire(&mut payload).unwrap();
            verify_payload_availability(
                header.instance,
                &config.height_config().unwrap(),
                &header,
                &available,
                &payload,
                &crypto,
            )
            .unwrap();
            assert_eq!(
                hex::encode(checked.execution().parent_world_state_root.0),
                PUBLISHED[n - 1]
            );
            assert_eq!(
                hex::encode(checked.execution().world_state_root.0),
                EXECUTED[n - 1]
            );
            roots.push(checked.execution().world_state_root.0);
        }
        previous = Some(commitment.schedule.clone());
    }
    Cuts(roots)
}
