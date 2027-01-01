//! The immutable event records of the Solana program (`specs/sccp.md` §5.6).
//!
//! A record is the whole data of one account. Integers are big-endian. Every record starts with
//! its magic, the route that wrote it and the time of its transaction in milliseconds.

use core::fmt;

/// Bytes shared by all records: magic, route and time.
const HEAD: usize = 8 + 32 + 8;
/// Bytes of a checkpoint record.
const CHECKPOINT: usize = HEAD + 8 + 32 + 8 + 8 + 32;
/// Bytes of a void record.
const VOID: usize = HEAD + 8 + 32;
/// Bytes of a mint record.
const MINT: usize = HEAD + 8 + 32;
/// Bytes of a burn record before its payload.
const BURN: usize = HEAD + 32;

/// First bytes of a burn record.
pub const BURN_MAGIC: &[u8; 8] = b"SCCPBRN1";
/// First bytes of a checkpoint record.
pub const CHECKPOINT_MAGIC: &[u8; 8] = b"SCCPCKP1";
/// First bytes of a void record.
pub const VOID_MAGIC: &[u8; 8] = b"SCCPVOD1";
/// First bytes of a mint record.
pub const MINT_MAGIC: &[u8; 8] = b"SCCPMNT1";
/// Longest record: a burn with the longest transfer payload.
pub const MAX_RECORD_BYTES: usize = BURN + crate::v1::constants::MAX_PAYLOAD_BYTES;

/// Why account data is no event record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaRecordError {
    /// The first bytes name no record.
    UnknownMagic,
    /// The length does not fit the record.
    BadLength,
    /// The route is zero or the time is not a positive number of whole seconds.
    BadHead,
    /// A field has a value that the program never writes.
    BadField,
}

impl fmt::Display for SolanaRecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnknownMagic => "the account is no SCCP event record",
            Self::BadLength => "the record has a wrong length",
            Self::BadHead => "the record names no route or time",
            Self::BadField => "the record has an impossible field",
        })
    }
}

impl std::error::Error for SolanaRecordError {}

/// The committee that a rotation installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaInstalledCommitteeV1 {
    /// Its generation.
    pub generation: u64,
    /// Last time at which the route accepts it.
    pub until_ms: u64,
    /// Root of its keys.
    pub root: [u8; 32],
}

/// What a record says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaEventV1<'a> {
    /// Tokens were burned for Taira.
    Burn {
        /// Message id that the program computed.
        message_id: [u8; 32],
        /// The transfer payload (§3.2). Its rules are not checked here.
        payload: &'a [u8],
    },
    /// A certificate of Taira was accepted.
    Checkpoint {
        /// Certified height.
        height: u64,
        /// `keccak256(X)`.
        id: [u8; 32],
        /// The successor, if the certificate rotated the committee.
        installed: Option<SolanaInstalledCommitteeV1>,
    },
    /// The nonce of a transfer from Taira was voided.
    Void {
        /// The nonce. It never has a mint as well: both records would have the same address.
        nonce: u64,
        /// The voided message after its deadline, or `None` on a frozen route.
        message_id: Option<[u8; 32]>,
    },
    /// A transfer from Taira was minted.
    Mint {
        /// Its nonce.
        nonce: u64,
        /// Its message id.
        message_id: [u8; 32],
    },
}

/// A parsed record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaRecordV1<'a> {
    /// Address of the route account that wrote the record.
    pub route: [u8; 32],
    /// Clock of the transaction, a multiple of 1,000.
    pub time_ms: u64,
    /// The event.
    pub event: SolanaEventV1<'a>,
}

/// Big-endian fields of a slice whose length was checked.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn array<const N: usize>(&mut self) -> Result<[u8; N], SolanaRecordError> {
        let (head, rest) = self
            .0
            .split_first_chunk::<N>()
            .ok_or(SolanaRecordError::BadLength)?;
        self.0 = rest;
        Ok(*head)
    }

    fn u64(&mut self) -> Result<u64, SolanaRecordError> {
        self.array().map(u64::from_be_bytes)
    }
}

impl<'a> SolanaRecordV1<'a> {
    /// Parse the whole data of an account.
    ///
    /// # Errors
    ///
    /// The first violated rule. A buffer, a nonce page and a route account are no records.
    pub fn parse(data: &'a [u8]) -> Result<Self, SolanaRecordError> {
        let mut fields = Fields(data);
        let magic: [u8; 8] = fields
            .array()
            .map_err(|_| SolanaRecordError::UnknownMagic)?;
        let length_fits = match &magic {
            BURN_MAGIC => data.len() > BURN && data.len() <= MAX_RECORD_BYTES,
            CHECKPOINT_MAGIC => data.len() == CHECKPOINT,
            VOID_MAGIC => data.len() == VOID,
            MINT_MAGIC => data.len() == MINT,
            _ => return Err(SolanaRecordError::UnknownMagic),
        };
        if !length_fits {
            return Err(SolanaRecordError::BadLength);
        }
        let (route, time_ms) = (fields.array()?, fields.u64()?);
        if route == [0; 32] || time_ms == 0 || time_ms % 1_000 != 0 {
            return Err(SolanaRecordError::BadHead);
        }
        let event = match &magic {
            BURN_MAGIC => SolanaEventV1::Burn {
                message_id: nonzero(fields.array()?)?,
                payload: fields.0,
            },
            CHECKPOINT_MAGIC => {
                let (height, id) = (fields.u64()?, nonzero(fields.array()?)?);
                let installed = SolanaInstalledCommitteeV1 {
                    generation: fields.u64()?,
                    until_ms: fields.u64()?,
                    root: fields.array()?,
                };
                let zero = [
                    installed.generation == 0,
                    installed.until_ms == 0,
                    installed.root == [0; 32],
                ];
                let installed = match zero {
                    [true, true, true] => None,
                    [false, false, false] => Some(installed),
                    _ => return Err(SolanaRecordError::BadField),
                };
                if height == 0 {
                    return Err(SolanaRecordError::BadField);
                }
                SolanaEventV1::Checkpoint {
                    height,
                    id,
                    installed,
                }
            }
            VOID_MAGIC => {
                let nonce = fields.u64()?;
                let id: [u8; 32] = fields.array()?;
                SolanaEventV1::Void {
                    nonce,
                    message_id: (id != [0; 32]).then_some(id),
                }
            }
            _ => SolanaEventV1::Mint {
                nonce: fields.u64()?,
                message_id: nonzero(fields.array()?)?,
            },
        };
        Ok(Self {
            route,
            time_ms,
            event,
        })
    }
}

fn nonzero(id: [u8; 32]) -> Result<[u8; 32], SolanaRecordError> {
    if id == [0; 32] {
        Err(SolanaRecordError::BadField)
    } else {
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTE: [u8; 32] = [7; 32];
    const TIME: u64 = 1_798_700_000_000;

    fn record(magic: &[u8; 8], body: &[&[u8]]) -> Vec<u8> {
        let head: [&[u8]; 3] = [magic, &ROUTE, &TIME.to_be_bytes()];
        [head.concat(), body.concat()].concat()
    }

    fn checkpoint(generation: u64, until_ms: u64, root: [u8; 32]) -> Vec<u8> {
        record(
            CHECKPOINT_MAGIC,
            &[
                &9_u64.to_be_bytes(),
                &[3; 32],
                &generation.to_be_bytes(),
                &until_ms.to_be_bytes(),
                &root,
            ],
        )
    }

    fn void(nonce: u64, id: [u8; 32]) -> Vec<u8> {
        record(VOID_MAGIC, &[&nonce.to_be_bytes(), &id])
    }

    fn samples() -> Vec<Vec<u8>> {
        vec![
            record(BURN_MAGIC, &[&[1; 32], b"payload"]),
            checkpoint(0, 0, [0; 32]),
            checkpoint(2, TIME + 1, [4; 32]),
            void(5, [6; 32]),
            void(0, [0; 32]),
            record(MINT_MAGIC, &[&11_u64.to_be_bytes(), &[8; 32]]),
        ]
    }

    #[test]
    fn records_yield_their_fields() {
        let samples = samples();
        let events: Vec<_> = samples
            .iter()
            .map(|data| {
                let record = SolanaRecordV1::parse(data).expect("a record of the program");
                assert_eq!((record.route, record.time_ms), (ROUTE, TIME));
                record.event
            })
            .collect();
        let checkpoint = |installed| SolanaEventV1::Checkpoint {
            height: 9,
            id: [3; 32],
            installed,
        };
        assert_eq!(
            events,
            [
                SolanaEventV1::Burn {
                    message_id: [1; 32],
                    payload: b"payload",
                },
                checkpoint(None),
                checkpoint(Some(SolanaInstalledCommitteeV1 {
                    generation: 2,
                    until_ms: TIME + 1,
                    root: [4; 32],
                })),
                SolanaEventV1::Void {
                    nonce: 5,
                    message_id: Some([6; 32]),
                },
                SolanaEventV1::Void {
                    nonce: 0,
                    message_id: None,
                },
                SolanaEventV1::Mint {
                    nonce: 11,
                    message_id: [8; 32],
                },
            ]
        );
    }

    #[test]
    fn every_other_length_is_refused() {
        for data in samples() {
            for len in 0..data.len() {
                // Only a payload may be shorter; its own rules refuse it later.
                let burn = data.starts_with(BURN_MAGIC) && len > BURN;
                assert_eq!(SolanaRecordV1::parse(&data[..len]).is_ok(), burn, "{len}");
            }
            let longer = [data.as_slice(), &[0]].concat();
            assert_eq!(
                SolanaRecordV1::parse(&longer).is_ok(),
                data.starts_with(BURN_MAGIC)
            );
        }
        let longest = record(BURN_MAGIC, &[&[1; 32], &[0; MAX_RECORD_BYTES - BURN]]);
        assert!(SolanaRecordV1::parse(&longest).is_ok());
        assert_eq!(
            SolanaRecordV1::parse(&[longest.as_slice(), &[0]].concat()),
            Err(SolanaRecordError::BadLength)
        );
    }

    #[test]
    fn other_accounts_of_the_program_are_no_records() {
        for magic in [b"SCCPRTE1", b"SCCPBUF1", &[0; 8]] {
            assert_eq!(
                SolanaRecordV1::parse(&record(magic, &[&[1; 96]])),
                Err(SolanaRecordError::UnknownMagic)
            );
        }
    }

    #[test]
    fn impossible_fields_are_refused() {
        let mut no_route = samples().remove(0);
        no_route[8..40].fill(0);
        let mut no_time = samples().remove(0);
        no_time[40..48].fill(0);
        let mut fraction = samples().remove(0);
        fraction[47] ^= 1;
        for data in [no_route, no_time, fraction] {
            assert_eq!(
                SolanaRecordV1::parse(&data),
                Err(SolanaRecordError::BadHead)
            );
        }
        for data in [
            record(BURN_MAGIC, &[&[0; 32], b"payload"]),
            checkpoint(2, 0, [4; 32]),
            checkpoint(0, TIME, [4; 32]),
            checkpoint(2, TIME, [0; 32]),
            record(MINT_MAGIC, &[&11_u64.to_be_bytes(), &[0; 32]]),
        ] {
            assert_eq!(
                SolanaRecordV1::parse(&data),
                Err(SolanaRecordError::BadField)
            );
        }
    }

    fn bytes(value: &norito::json::Value) -> Vec<u8> {
        crate::decode_hex_bytes(value.as_str().expect("a hex string")).expect("hex")
    }

    /// Every record of `fixtures/sccp/solana_v1.json`, which the program's reference model writes.
    #[test]
    fn the_shared_vectors_parse() {
        let fixture: norito::json::Value =
            norito::json::from_str(include_str!("../../../../fixtures/sccp/solana_v1.json"))
                .expect("the shared fixture");
        let burns = fixture["burns"].as_array().expect("burns");
        assert_eq!(burns.len(), 3);
        for burn in burns {
            let data = bytes(&burn["record"]);
            let record = SolanaRecordV1::parse(&data).expect("a burn");
            assert_eq!(record.route.to_vec(), bytes(&fixture["addresses"]["route"]));
            assert_eq!(Some(record.time_ms), burn["now_ms"].as_u64());
            let SolanaEventV1::Burn {
                message_id,
                payload,
            } = record.event
            else {
                panic!("expected a burn");
            };
            assert_eq!(message_id.to_vec(), bytes(&burn["message_id"]));
            assert_eq!(payload, bytes(&burn["payload"]));
        }
        let [mut plain, mut rotations, mut mints, mut voids] = [0; 4];
        for scenario in fixture["scenarios"].as_array().expect("scenarios") {
            for step in scenario["steps"].as_array().expect("steps") {
                let Some(record) = step
                    .get("expected")
                    .and_then(|expected| expected.get("record"))
                else {
                    continue;
                };
                let data = bytes(record);
                match SolanaRecordV1::parse(&data).expect("a record").event {
                    SolanaEventV1::Checkpoint {
                        installed: None, ..
                    } => plain += 1,
                    SolanaEventV1::Checkpoint { .. } => rotations += 1,
                    SolanaEventV1::Mint { .. } => mints += 1,
                    SolanaEventV1::Void { .. } => voids += 1,
                    SolanaEventV1::Burn { .. } => panic!("burns have their own rows"),
                }
            }
        }
        assert_eq!([plain, rotations, mints, voids], [14, 4, 5, 7]);
    }
}
