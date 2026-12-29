//! ABI stamps of the releases that ran Taira before this one: recognized, never executed.
//!
//! Taira keeps the contracts its earlier releases stored: their exact bytes, addresses, owners,
//! manifests and state. This release implements none of their ABIs, so every use of such code is
//! refused by its header. The bytes stay as evidence, and the owner of a bound contract can
//! replace it at the same address with a program of this release.

use ivm_abi::metadata::MAGIC;

/// The header one earlier release wrote. Its ABI version byte and ABI hash end it.
struct Stamp {
    header_size: usize,
    abi_hash: [u8; 32],
}

/// Every stamp on a program Taira stores. No other retired format is recognized.
const STAMPS: [Stamp; 3] = [
    // Taira's original release `2e0a9f61`, which founded the network.
    Stamp {
        header_size: 49,
        abi_hash: [
            0x75, 0x31, 0xb4, 0x5d, 0xd9, 0xd7, 0x9a, 0xab, 0xc3, 0xa0, 0xf6, 0x4a, 0xb3, 0x0a,
            0x05, 0x3a, 0xf8, 0x47, 0xdf, 0xe2, 0x48, 0x07, 0x8c, 0xff, 0x83, 0x9a, 0xb2, 0xe1,
            0x4e, 0x32, 0x61, 0xa7,
        ],
    },
    // An older ABI under the same header, on two programs that no address uses.
    Stamp {
        header_size: 49,
        abi_hash: [
            0xcd, 0x18, 0xf9, 0x40, 0x0b, 0x81, 0x4b, 0x2b, 0x00, 0x72, 0x4f, 0x6d, 0x3a, 0x07,
            0x7e, 0xf3, 0x4a, 0x83, 0x8c, 0x4b, 0x5b, 0xe3, 0xf5, 0xf1, 0xc0, 0x66, 0x3f, 0x45,
            0xec, 0x8e, 0xbc, 0x19,
        ],
    },
    // The release Taira was upgraded from.
    Stamp {
        header_size: 48,
        abi_hash: [
            0xbd, 0xd5, 0x18, 0x8f, 0xba, 0x28, 0xf6, 0x64, 0xa4, 0xc6, 0x72, 0x74, 0x69, 0x34,
            0x45, 0x0e, 0xf1, 0xaa, 0x4a, 0x2e, 0x53, 0xfe, 0x3f, 0x3a, 0x54, 0x33, 0xea, 0x0f,
            0xf7, 0x3d, 0xd8, 0x49,
        ],
    },
];

/// Whether `program` carries the header of a release that ran Taira before this one: the program
/// magic, ABI version 1 and exactly one of the three ABI hashes, at that header's own offsets.
///
/// It only identifies such code so that its owner can replace it; it admits nothing. The bytes
/// alone decide. No World row or node setting takes part.
#[must_use]
pub fn stamped_on(program: &[u8]) -> bool {
    STAMPS.iter().any(|stamp| {
        let hash_offset = stamp.header_size - stamp.abi_hash.len();
        program.len() >= stamp.header_size
            && program.starts_with(&MAGIC[..])
            && program[hash_offset - 1] == 1
            && program[hash_offset..stamp.header_size] == stamp.abi_hash
    })
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use iroha_data_model::isi::error::{InstructionExecutionError, InvalidParameterError};
    use ivm_abi::metadata::HEADER_SIZE;

    /// A retired header, in the order of [`STAMPS`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Format {
        /// 49 bytes with a cycle budget, from Taira's original release.
        Original,
        /// The original header with the older ABI hash.
        Older,
        /// 48 bytes, from the release Taira was upgraded from.
        Later,
    }

    impl Format {
        pub(crate) const ALL: [Self; 3] = [Self::Original, Self::Older, Self::Later];

        /// The retired ABI hash the format names.
        pub(crate) fn abi_hash(self) -> [u8; 32] {
            STAMPS[self as usize].abi_hash
        }

        /// `program` of this release under the retired header.
        ///
        /// Its code would run if anything looked past the header.
        pub(crate) fn stamp(self, program: &[u8]) -> Vec<u8> {
            let mut bytes = program[..7].to_vec();
            if STAMPS[self as usize].header_size == HEADER_SIZE {
                bytes.extend_from_slice(&[0; 8]);
            } else {
                bytes.push(0);
                bytes.extend_from_slice(&1_000_000_u64.to_le_bytes());
            }
            bytes.push(1);
            bytes.extend_from_slice(&self.abi_hash());
            bytes.extend_from_slice(&program[HEADER_SIZE..]);
            bytes
        }

        /// The reason the header check gives for refusing the format.
        pub(crate) fn refusal(self) -> String {
            ivm::ProgramMetadata::parse(&self.stamp(&ivm::ProgramMetadata::default().encode()))
                .expect_err("a retired header never parses")
                .to_string()
        }

        /// Activation reports an artifact error. For a current-width header it describes
        /// the ABI mismatch without exposing the hashes in the raw metadata trap.
        pub(crate) fn assert_activation_refusal(self, error: InstructionExecutionError) {
            let expected = match self {
                Self::Original | Self::Older => {
                    "invalid contract artifact: metadata parse failed: unsupported IVM program ABI version 0"
                }
                Self::Later => {
                    "invalid contract artifact: contract interface abi_hash does not match the runtime ABI descriptor"
                }
            };
            assert_eq!(
                error,
                InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                    expected.into(),
                )),
                "{self:?}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{test_support::Format, *};
    use ivm_abi::{IvmProfileId, metadata::HEADER_SIZE};

    fn program() -> Vec<u8> {
        kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                "seiyaku Kept { view fn amount() authorize(anyone) -> int { return 4; } }",
            )
            .expect("compile fixture")
            .0
    }

    #[test]
    fn exactly_the_three_retired_stamps_are_recognized() {
        let program = program();
        assert!(!stamped_on(&program));
        for (stamp, format) in STAMPS.iter().zip(Format::ALL) {
            let retired = format.stamp(&program);
            assert!(stamped_on(&retired), "{format:?}");
            for length in 0..stamp.header_size {
                assert!(!stamped_on(&retired[..length]), "{format:?} {length} bytes");
            }
            // Every bit of the magic, the version and the hash is significant.
            for index in (0..4).chain(stamp.header_size - 33..stamp.header_size) {
                for bit in 0..8 {
                    let mut other = retired.clone();
                    other[index] ^= 1 << bit;
                    assert!(!stamped_on(&other), "{format:?} byte {index} bit {bit}");
                }
            }
        }
        // Neither an unknown ABI nor a known one under the other header is a fourth stamp.
        for header_size in [48, 49] {
            for hash in STAMPS
                .iter()
                .map(|stamp| stamp.abi_hash)
                .chain([[0x5e; 32]])
            {
                let mut other = program[..7].to_vec();
                other.resize(header_size - 33, 0);
                other.push(1);
                other.extend_from_slice(&hash);
                other.extend_from_slice(&program[HEADER_SIZE..]);
                let known = STAMPS
                    .iter()
                    .any(|stamp| stamp.header_size == header_size && stamp.abi_hash == hash);
                assert_eq!(
                    stamped_on(&other),
                    known,
                    "{header_size} {}",
                    hex::encode(hash)
                );
            }
        }
    }

    #[test]
    fn no_program_of_this_release_is_recognized() {
        for profile in IvmProfileId::IMPLEMENTED {
            let hash = profile.abi_hash();
            assert!(STAMPS.iter().all(|stamp| stamp.abi_hash != hash));
            // The 49-byte header has its version byte where this release's hash begins.
            for stamp in &STAMPS {
                assert_ne!((hash[0], &hash[1..]), (1, &stamp.abi_hash[..31]));
            }
        }
    }

    #[test]
    fn no_implemented_profile_admits_retired_code() {
        let program = program();
        for (format, refusal) in [
            (Format::Original, "unsupported IVM program ABI version 0"),
            (Format::Older, "unsupported IVM program ABI version 0"),
        ] {
            assert_eq!(format.refusal(), refusal);
        }
        for format in Format::ALL {
            let bytes = format.stamp(&program);
            assert_eq!(IvmProfileId::declared(&bytes), None, "{format:?}");
            for profile in IvmProfileId::IMPLEMENTED {
                assert!(ivm::ProgramMetadata::parse_for_profile(&bytes, profile).is_err());
                assert!(ivm::verify_contract_artifact_for_profile(&bytes, profile).is_err());
                assert!(
                    ivm::IVM::new(1)
                        .load_program_for_profile(&bytes, profile)
                        .is_err()
                );
            }
        }
    }
}
