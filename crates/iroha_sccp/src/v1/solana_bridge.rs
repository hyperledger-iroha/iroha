//! A Solana route's bridge account (`specs/sccp_solana.md` §3): its address, its content and the
//! certificates that the program accepts.
//!
//! The address commits to the program and to every argument of its `Initialize` instruction, so
//! Taira recomputes it when a route is registered.

use iroha_data_model::{bridge::SccpNetworkV1, sccp::deployment::SccpCommitteePinV1};

use crate::{
    solana_native::find_program_address,
    v1::{
        committee::CommitteeStateV1, evm_abi::PauseViewV1, finality::QC_FIXED_LEN,
        hashes::keccak256, network,
    },
};

/// Bytes of a bridge account.
pub const SOLANA_BRIDGE_BYTES: usize = 8 + 32 + 2 + ARGS_BYTES + STATUS_BYTES;
const BRIDGE_TAG: &[u8; 8] = b"SCCPbrg1";
const ARGS_BYTES: usize = 133;
const STATUS_BYTES: usize = 90;
/// Instruction of the program that submits a certificate.
const SUBMIT_CHECKPOINT: u8 = 4;
const HEADER_BYTES: usize = 221;
/// Bytes that help the program to hash to the curve. They prove nothing.
const HINT_BYTES: usize = 288;

/// Arguments of `Initialize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaBridgeArgsV1 {
    /// Taira network id.
    pub taira_network_id: [u8; 32],
    /// Consensus instance of the Global root.
    pub consensus_instance: [u8; 32],
    /// The Solana profile.
    pub network: SccpNetworkV1,
    /// Route revision.
    pub route_revision: u32,
    /// Supply cap.
    pub max_wrapped_supply: u64,
    /// First committee.
    pub pin: SccpCommitteePinV1,
}

impl SolanaBridgeArgsV1 {
    /// The 133 bytes that follow the instruction's tag.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        [
            &self.taira_network_id[..],
            &self.consensus_instance,
            &[network::tag(self.network)],
            &self.route_revision.to_be_bytes(),
            &self.max_wrapped_supply.to_be_bytes(),
            &self.pin.generation.to_be_bytes(),
            &self.pin.committee_root,
            &self.pin.start_height.to_be_bytes(),
            &self.pin.until_ms.to_be_bytes(),
        ]
        .concat()
    }

    /// The hash of the arguments, which the address and the account commit to.
    fn config_id(&self) -> [u8; 32] {
        keccak256(&[b"SCCP/SOLANA/CONFIG/V1", &self.encode()])
    }

    /// The bridge account that `program` creates for these arguments.
    ///
    /// `None` if the program can create none, which no known input causes.
    #[must_use]
    pub fn address(&self, program: &[u8; 32]) -> Option<[u8; 32]> {
        let id = self.config_id();
        find_program_address(&[b"bridge", &id], program).map(|(address, _)| address)
    }
}

/// The content of a bridge account.
///
/// Only the program writes it, so it speaks for `args` alone if the account that holds it has the
/// address of `args` and belongs to the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaBridgeStateV1 {
    /// The arguments that created it.
    pub args: SolanaBridgeArgsV1,
    /// Its current committee.
    pub committee: CommitteeStateV1,
    /// Parliament's persistent pause flag.
    pub parliament_paused: bool,
    /// Fast-pause expiry, in milliseconds.
    pub fast_pause_until_ms: u64,
    /// Latest control nonce.
    pub control_nonce: u64,
}

fn split<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (head, tail) = bytes.split_first_chunk::<N>()?;
    *bytes = tail;
    Some(*head)
}

fn flag(bytes: &mut &[u8]) -> Option<bool> {
    match split::<1>(bytes)? {
        [0] => Some(false),
        [1] => Some(true),
        _ => None,
    }
}

impl SolanaBridgeStateV1 {
    /// Read a bridge account of `network`.
    ///
    /// `None` if `data` is no such account.
    #[must_use]
    pub fn decode(network: SccpNetworkV1, data: &[u8]) -> Option<Self> {
        let rest = &mut &*data;
        if split(rest)? != *BRIDGE_TAG {
            return None;
        }
        let config_id = split::<32>(rest)?;
        let _bumps = split::<2>(rest)?;
        let u64_be = |rest: &mut &[u8]| split(rest).map(u64::from_be_bytes);
        let taira_network_id = split(rest)?;
        let consensus_instance = split(rest)?;
        if split(rest)? != [network::tag(network)] {
            return None;
        }
        let args = SolanaBridgeArgsV1 {
            taira_network_id,
            consensus_instance,
            network,
            route_revision: u32::from_be_bytes(split(rest)?),
            max_wrapped_supply: u64_be(rest)?,
            pin: SccpCommitteePinV1 {
                generation: u64_be(rest)?,
                committee_root: split(rest)?,
                start_height: u64_be(rest)?,
                until_ms: u64_be(rest)?,
            },
        };
        let root = split(rest)?;
        let generation = u64_be(rest)?;
        let start = u64_be(rest)?;
        let high = u64_be(rest)?;
        let until_ms = u64_be(rest)?;
        let committee = CommitteeStateV1 {
            root,
            generation,
            start,
            high,
            until_ms,
            equivocated: flag(rest)?,
        };
        let state = Self {
            args,
            committee,
            parliament_paused: flag(rest)?,
            fast_pause_until_ms: u64_be(rest)?,
            control_nonce: u64_be(rest)?,
        };
        let _operations = split::<8>(rest)?;
        (rest.is_empty() && config_id == state.args.config_id()).then_some(state)
    }

    /// The pause controls at destination time `now_ms`.
    #[must_use]
    pub const fn pause(&self, now_ms: u64) -> PauseViewV1 {
        PauseViewV1 {
            parliament_paused: self.parliament_paused,
            fast_pause_until_ms: self.fast_pause_until_ms,
            control_nonce: self.control_nonce,
            effective: self.parliament_paused || now_ms < self.fast_pause_until_ms,
        }
    }
}

/// A certificate as an instruction of the program carries it. Nothing of it is verified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaCertificateV1 {
    /// `QC_FIXED`.
    pub qc: [u8; QC_FIXED_LEN],
    /// The finality header `X`.
    pub header: [u8; HEADER_BYTES],
    /// The compressed aggregate signature.
    pub aggregate_signature: [u8; 96],
}

impl SolanaCertificateV1 {
    /// The certificate that an instruction with this data submits, if it is of that kind.
    #[must_use]
    pub fn from_instruction(data: &[u8]) -> Option<Self> {
        let rest = &mut data.strip_prefix(&[SUBMIT_CHECKPOINT])?;
        let certificate = Self {
            qc: split(rest)?,
            header: split(rest)?,
            aggregate_signature: split(rest)?,
        };
        (rest.len() == HINT_BYTES).then_some(certificate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args() -> SolanaBridgeArgsV1 {
        SolanaBridgeArgsV1 {
            taira_network_id: [0x11; 32],
            consensus_instance: [0x22; 32],
            network: SccpNetworkV1::SolanaTestnet,
            route_revision: 1,
            max_wrapped_supply: 1_000_000_000_000,
            pin: SccpCommitteePinV1 {
                generation: 3,
                committee_root: [0x33; 32],
                start_height: 77,
                until_ms: 1_798_700_000_000,
            },
        }
    }

    #[test]
    fn the_address_matches_the_program_and_commits_to_every_argument() {
        let program = [0x91; 32];
        let good = args();
        assert_eq!(good.encode().len(), 133);
        let address = good.address(&program).expect("address");
        // `PublicKey.findProgramAddressSync` of @solana/web3.js.
        assert_eq!(
            address.to_vec(),
            crate::test_support::ethereum::plain_hex(
                "a9db86c7c926ce489af48650bcf4dac9d4f49d7de1530fd3fc0ed14a02142dfa"
            )
        );
        let changes: [fn(&mut SolanaBridgeArgsV1); 9] = [
            |args| args.taira_network_id[0] ^= 1,
            |args| args.consensus_instance[0] ^= 1,
            |args| args.network = SccpNetworkV1::TonTestnet,
            |args| args.route_revision += 1,
            |args| args.max_wrapped_supply += 1,
            |args| args.pin.generation += 1,
            |args| args.pin.committee_root[0] ^= 1,
            |args| args.pin.start_height += 1,
            |args| args.pin.until_ms += 1,
        ];
        for change in changes {
            let mut other = good;
            change(&mut other);
            assert_ne!(other.address(&program), Some(address));
        }
        assert_ne!(good.address(&[0x92; 32]), Some(address));
    }

    fn account(args: &SolanaBridgeArgsV1) -> Vec<u8> {
        [
            &BRIDGE_TAG[..],
            &args.config_id(),
            &[254, 255],
            &args.encode(),
            &[0x44; 32],
            &4_u64.to_be_bytes(),
            &100_u64.to_be_bytes(),
            &120_u64.to_be_bytes(),
            &1_799_000_000_000_u64.to_be_bytes(),
            &[0, 1],
            &1_798_800_000_000_u64.to_be_bytes(),
            &9_u64.to_be_bytes(),
            &12_u64.to_be_bytes(),
        ]
        .concat()
    }

    #[test]
    fn a_bridge_account_decodes_only_whole_and_consistent() {
        let args = args();
        let data = account(&args);
        assert_eq!(data.len(), SOLANA_BRIDGE_BYTES);
        let decode = |data: &[u8]| SolanaBridgeStateV1::decode(SccpNetworkV1::SolanaTestnet, data);
        let state = decode(&data).expect("bridge");
        assert_eq!(state.args, args);
        assert_eq!(
            state.committee,
            CommitteeStateV1 {
                root: [0x44; 32],
                generation: 4,
                start: 100,
                high: 120,
                until_ms: 1_799_000_000_000,
                equivocated: false,
            }
        );
        assert_eq!(state.control_nonce, 9);
        assert_eq!(
            SolanaBridgeStateV1::decode(SccpNetworkV1::TonTestnet, &data),
            None
        );
        assert_eq!(decode(&data[..data.len() - 1]), None);
        assert_eq!(decode(&[&data[..], &[0]].concat()), None);
        // The tag, the configuration, its hash and the flags. The rest is free.
        for at in [0, 8, 42, 174, 175 + 64, 175 + 65] {
            let mut other = data.clone();
            other[at] ^= 0x10;
            assert_eq!(decode(&other), None, "byte {at}");
        }
    }

    #[test]
    fn a_pause_is_effective_by_parliament_or_until_its_end() {
        let mut state =
            SolanaBridgeStateV1::decode(SccpNetworkV1::SolanaTestnet, &account(&args())).unwrap();
        let until = state.fast_pause_until_ms;
        assert!(state.pause(until).effective);
        state.parliament_paused = false;
        assert!(state.pause(until - 1).effective);
        let ended = state.pause(until);
        assert!(!ended.effective);
        assert_eq!((ended.control_nonce, ended.fast_pause_until_ms), (9, until));
    }

    #[test]
    fn a_certificate_instruction_has_one_length_and_tag() {
        let data = [
            &[SUBMIT_CHECKPOINT][..],
            &[1; QC_FIXED_LEN],
            &[2; HEADER_BYTES],
            &[3; 96],
            &[4; HINT_BYTES],
        ]
        .concat();
        assert_eq!(
            SolanaCertificateV1::from_instruction(&data),
            Some(SolanaCertificateV1 {
                qc: [1; QC_FIXED_LEN],
                header: [2; HEADER_BYTES],
                aggregate_signature: [3; 96],
            })
        );
        let mut other = data.clone();
        other[0] = 5;
        for refused in [&data[..721], &[&data[..], &[0]].concat(), &other, &[]] {
            assert_eq!(SolanaCertificateV1::from_instruction(refused), None);
        }
    }
}
