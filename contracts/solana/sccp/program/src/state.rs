//! Account contents. Every account starts with its own eight-byte tag, and only this program can
//! write one, so an account of the right owner, tag and bridge is the one this program created.
use crate::{
    error::SccpError,
    machine::{Config, Current, PAGE_BYTES, Status},
    wire::{Hash, Reader, X_LEN, keccak},
};

pub const BRIDGE_TAG: &[u8; 8] = b"SCCPbrg1";
pub const COMMITTEE_TAG: &[u8; 8] = b"SCCPcom1";
pub const CHECKPOINT_TAG: &[u8; 8] = b"SCCPchk1";
pub const CONSUMED_TAG: &[u8; 8] = b"SCCPnon1";
pub const EVENT_TAG: &[u8; 8] = b"SCCPevt1";
pub const BUFFER_TAG: &[u8; 8] = b"SCCPbuf1";
pub const SET_TAG: &[u8; 8] = b"SCCPset1";
pub const EPOCH_TAG: &[u8; 8] = b"SCCPepo1";
pub const LOCATOR_TAG: &[u8; 8] = b"SCCPloc1";

pub const CONFIG_LEN: usize = 133;
const STATUS_LEN: usize = 90;
/// tag ‖ config id ‖ bridge bump ‖ mint bump ‖ config ‖ status.
pub const BRIDGE_LEN: usize = 8 + 32 + 2 + CONFIG_LEN + STATUS_LEN;
const STATUS_AT: usize = BRIDGE_LEN - STATUS_LEN;
/// tag ‖ root, then 96 bytes for each key.
pub const COMMITTEE_HEAD: usize = 40;
/// tag ‖ bridge ‖ `X`.
pub const CHECKPOINT_LEN: usize = 40 + X_LEN;
/// tag ‖ bridge ‖ page number ‖ bits.
pub const CONSUMED_LEN: usize = 48 + PAGE_BYTES;
/// tag ‖ authority, then the staged bytes.
pub const BUFFER_HEAD: usize = 40;
/// tag ‖ author ‖ the fields of `ValidatorSet`, then its records.
pub const SET_HEAD: usize = 40 + 8 + 32 + 4 + 8 + 32 + 1;
/// tag ‖ the fields of `Locator`.
pub const LOCATOR_LEN: usize = 8 + 32 + 32 + 3 * 8;
/// vote account ‖ node identity ‖ BLS key ‖ stake.
pub const RECORD_LEN: usize = 32 + 80 + 8;

impl Config {
    /// The arguments of `Initialize`, big-endian. The supply cap is a `u64` because SPL supply is.
    pub fn decode(bytes: &[u8]) -> Option<Config> {
        let mut r = Reader::new(bytes);
        let config = Config {
            taira_network_id: *r.array()?,
            consensus_instance: *r.array()?,
            network_tag: r.u8()?,
            route_revision: r.u32()?,
            max_wrapped_supply: r.u64()?.into(),
            generation: r.u64()?,
            committee_root: *r.array()?,
            start_height: r.u64()?,
            until_ms: r.u64()?,
        };
        r.finish()?;
        Some(config)
    }
}

/// The seed of the bridge address. The address therefore commits to the program and to every
/// argument, and whoever initializes the same arguments creates the same bridge.
pub fn config_id(arguments: &[u8]) -> Hash {
    keccak(&[b"SCCP/SOLANA/CONFIG/V1", arguments])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bridge {
    pub config_id: Hash,
    pub bump: u8,
    pub mint_bump: u8,
    pub config: Config,
    pub status: Status,
}

impl Bridge {
    #[inline(never)]
    pub fn read(data: &[u8]) -> Result<Bridge, SccpError> {
        Self::decode(data).ok_or(SccpError::BadAccount)
    }

    fn decode(data: &[u8]) -> Option<Bridge> {
        let mut r = Reader::new(data);
        if r.array::<8>()? != BRIDGE_TAG {
            return None;
        }
        let config_id = *r.array()?;
        let (bump, mint_bump) = (r.u8()?, r.u8()?);
        let config = Config::decode(r.take(CONFIG_LEN)?)?;
        let status = Status {
            cur: Current {
                root: *r.array()?,
                generation: r.u64()?,
                start: r.u64()?,
                high: r.u64()?,
                until_ms: r.u64()?,
            },
            equivocated: r.u8()? != 0,
            parliament_paused: r.u8()? != 0,
            fast_pause_until_ms: r.u64()?,
            control_nonce: r.u64()?,
            op_count: r.u64()?,
        };
        r.finish()?;
        Some(Bridge {
            config_id,
            bump,
            mint_bump,
            config,
            status,
        })
    }

    /// Write a new bridge from its arguments.
    pub fn create(data: &mut [u8], arguments: &[u8], bump: u8, mint_bump: u8, status: &Status) {
        data[..8].copy_from_slice(BRIDGE_TAG);
        data[8..40].copy_from_slice(&config_id(arguments));
        data[40] = bump;
        data[41] = mint_bump;
        data[42..STATUS_AT].copy_from_slice(arguments);
        write_status(data, status);
    }
}

/// Replace the mutable part. The configuration is never written again.
pub fn write_status(data: &mut [u8], s: &Status) {
    let mut out = [0u8; STATUS_LEN];
    out[..32].copy_from_slice(&s.cur.root);
    for (i, v) in [s.cur.generation, s.cur.start, s.cur.high, s.cur.until_ms]
        .iter()
        .enumerate()
    {
        out[32 + 8 * i..40 + 8 * i].copy_from_slice(&v.to_be_bytes());
    }
    out[64] = s.equivocated.into();
    out[65] = s.parliament_paused.into();
    for (i, v) in [s.fast_pause_until_ms, s.control_nonce, s.op_count]
        .iter()
        .enumerate()
    {
        out[66 + 8 * i..74 + 8 * i].copy_from_slice(&v.to_be_bytes());
    }
    data[STATUS_AT..].copy_from_slice(&out);
}

/// What the bridge records for Taira. The kind is part of the event id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EventKind {
    /// Body: `message_id ‖ payload` of a burn (§3.2, §3.3).
    Transfer = 1,
    /// Body: `u64 nonce ‖ u64 1 ‖ message_id`.
    VoidExpired = 2,
    /// Body: `u64 first ‖ u64 count ‖ 0^32`.
    VoidFrozen = 3,
    /// Body: `u64 X.height ‖ keccak256(X) ‖ u64 generation ‖ root ‖ u64 start ‖ u64 until_ms ‖
    /// u64 now_ms` of the installed committee.
    Rotation = 4,
    /// Body: `message_id ‖ u64 nonce ‖ u64 amount` of a mint.
    Finalized = 5,
    /// Body: `u64 epoch ‖ u32 count ‖ u64 total stake ‖ hash` of a `ValidatorSet`. It belongs to
    /// no bridge, so its bridge field is zero.
    ValidatorSet = 6,
}

/// The contents of an event record: tag ‖ bridge ‖ kind ‖ body.
pub fn event_record(bridge: &Hash, kind: EventKind, body: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(41 + body.iter().map(|b| b.len()).sum::<usize>());
    out.extend_from_slice(EVENT_TAG);
    out.extend_from_slice(bridge);
    out.push(kind as u8);
    body.iter().for_each(|b| out.extend_from_slice(b));
    out
}

/// The identity of an event: it commits to the bridge, the kind and the whole body.
pub fn event_id(record: &[u8]) -> Hash {
    keccak(&[b"SCCP/SOLANA/EVENT/V1", &record[8..]])
}

/// The staked vote accounts of an epoch, read in ascending order of their addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ValidatorSet {
    /// The epoch whose blocks these validators certify: the one after the epoch of the reading.
    pub epoch: u64,
    pub last: Hash,
    pub count: u32,
    pub stake: u64,
    pub hash: Hash,
    /// The set is recorded, so its account keeps it until its epoch has ended.
    pub recorded: bool,
}

impl ValidatorSet {
    pub fn new(epoch: u64) -> Self {
        let hash = keccak(&[b"SCCP/SOLANA/SET/V1", &epoch.to_be_bytes()]);
        ValidatorSet {
            epoch,
            last: [0; 32],
            count: 0,
            stake: 0,
            hash,
            recorded: false,
        }
    }

    /// Add a vote account and return its record. The identity is that of [`vote_identity`].
    ///
    /// The order makes a repeated account impossible, and the final stake shows that none is left
    /// out.
    pub fn push(
        &mut self,
        address: &Hash,
        identity: &[u8; 80],
        stake: u64,
    ) -> Result<[u8; RECORD_LEN], SccpError> {
        if *address <= self.last || stake == 0 {
            return Err(SccpError::BadAccount);
        }
        self.last = *address;
        self.count = self.count.checked_add(1).ok_or(SccpError::BadAccount)?;
        self.stake = self.stake.checked_add(stake).ok_or(SccpError::BadAccount)?;
        let mut record = [0; RECORD_LEN];
        record[..32].copy_from_slice(address);
        record[32..112].copy_from_slice(identity);
        record[112..].copy_from_slice(&stake.to_be_bytes());
        self.hash = keccak(&[&self.hash, &record]);
        Ok(record)
    }

    pub fn read(data: &[u8]) -> Result<Self, SccpError> {
        (|| {
            let mut r = Reader::new(data.get(40..SET_HEAD)?);
            let set = ValidatorSet {
                epoch: r.u64()?,
                last: *r.array()?,
                count: r.u32()?,
                stake: r.u64()?,
                hash: *r.array()?,
                recorded: r.u8()? == 1,
            };
            r.finish()?;
            Some(set)
        })()
        .ok_or(SccpError::BadAccount)
    }

    pub fn write(&self, data: &mut [u8]) {
        data[40..48].copy_from_slice(&self.epoch.to_be_bytes());
        data[48..80].copy_from_slice(&self.last);
        data[80..84].copy_from_slice(&self.count.to_be_bytes());
        data[84..92].copy_from_slice(&self.stake.to_be_bytes());
        data[92..124].copy_from_slice(&self.hash);
        data[124] = self.recorded.into();
    }

    /// Bytes of the account that holds the set and its records.
    pub fn account_len(&self) -> Result<usize, SccpError> {
        usize::try_from(self.count)
            .ok()
            .and_then(|count| count.checked_mul(RECORD_LEN)?.checked_add(SET_HEAD))
            .ok_or(SccpError::BadAccount)
    }
}

/// Where a witness was last spent, for whoever builds its proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Locator {
    /// Address of the event record.
    pub record: Hash,
    /// Nonce authority of the witness.
    pub authority: Hash,
    /// Slot whose block set the nonce that the witness holds now.
    pub nonce_slot: u64,
    /// Slot of the last spend, or 0.
    pub spent_slot: u64,
    /// Slot whose block had set the nonce that the last spend used.
    pub origin_slot: u64,
}

impl Locator {
    pub fn read(data: &[u8]) -> Result<Self, SccpError> {
        (|| {
            let mut r = Reader::new(data.get(8..)?);
            let locator = Locator {
                record: *r.array()?,
                authority: *r.array()?,
                nonce_slot: r.u64()?,
                spent_slot: r.u64()?,
                origin_slot: r.u64()?,
            };
            r.finish()?;
            Some(locator)
        })()
        .ok_or(SccpError::BadAccount)
    }

    pub fn write(&self, data: &mut [u8]) {
        data[..8].copy_from_slice(LOCATOR_TAG);
        data[8..40].copy_from_slice(&self.record);
        data[40..72].copy_from_slice(&self.authority);
        data[72..80].copy_from_slice(&self.nonce_slot.to_be_bytes());
        data[80..88].copy_from_slice(&self.spent_slot.to_be_bytes());
        data[88..].copy_from_slice(&self.origin_slot.to_be_bytes());
    }
}

/// The identity of a vote account in a format that this program does not know. Its key is no point
/// of the curve. Taira's light client counts the stake of such an account in the total but accepts
/// no signature from it: if most validators moved to a new format, the few that remain in the old
/// one must not finalize blocks alone.
pub const UNREADABLE_IDENTITY: [u8; 80] = {
    let mut identity = [0; 80];
    let mut at = 32;
    while at < 80 {
        identity[at] = 0xff;
        at += 1;
    }
    identity
};

/// `node identity(32) ‖ BLS key(48)` of a vote account (`VoteStateV4`), zeros if it has no key, or
/// [`UNREADABLE_IDENTITY`].
///
/// Solana does not count accounts without a key, nor those that share a key or a node. The vote
/// program checked the owner's proof of possession when it stored the key.
pub fn vote_identity(data: &[u8]) -> [u8; 80] {
    let version = data
        .first_chunk()
        .map(|version| u32::from_le_bytes(*version));
    match (version, data.get(144), data.get(145..193)) {
        // Versions before 4 hold no key.
        (Some(0..=2), _, _) | (Some(3), Some(0), _) => [0; 80],
        (Some(3), Some(1), Some(key)) => {
            let mut identity = [0; 80];
            identity[..32].copy_from_slice(&data[4..36]);
            identity[32..].copy_from_slice(key);
            identity
        }
        _ => UNREADABLE_IDENTITY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments() -> Vec<u8> {
        let mut a = vec![0x11; 32];
        a.extend([0x22; 32]);
        a.push(0x47);
        a.extend(1u32.to_be_bytes());
        a.extend(1_000u64.to_be_bytes());
        a.extend(5u64.to_be_bytes());
        a.extend([0x33; 32]);
        a.extend(100u64.to_be_bytes());
        a.extend(9_000u64.to_be_bytes());
        a
    }

    #[test]
    fn a_bridge_round_trips_and_keeps_its_configuration() {
        let arguments = arguments();
        assert_eq!(arguments.len(), CONFIG_LEN);
        let config = Config::decode(&arguments).unwrap();
        let mut data = vec![0u8; BRIDGE_LEN];
        assert_eq!(Bridge::read(&data), Err(SccpError::BadAccount));
        Bridge::create(&mut data, &arguments, 254, 253, &config.initial());
        let bridge = Bridge::read(&data).unwrap();
        assert_eq!(
            (bridge.bump, bridge.mint_bump, bridge.config),
            (254, 253, config)
        );
        assert_eq!(bridge.status, config.initial());
        let changed = Status {
            cur: Current {
                root: [7; 32],
                generation: 8,
                start: 9,
                high: 10,
                until_ms: 11,
            },
            equivocated: true,
            parliament_paused: true,
            fast_pause_until_ms: 12,
            control_nonce: 13,
            op_count: 14,
        };
        write_status(&mut data, &changed);
        assert_eq!(
            Bridge::read(&data).unwrap(),
            Bridge {
                status: changed,
                ..bridge
            }
        );
        assert!(Config::decode(&arguments[1..]).is_none());
        assert!(Bridge::read(&data[..BRIDGE_LEN - 1]).is_err());
    }

    #[test]
    fn an_event_id_commits_to_the_bridge_the_kind_and_the_body() {
        let base = event_record(&[1; 32], EventKind::VoidExpired, &[b"ab", b"c"]);
        assert_eq!(&base[..8], EVENT_TAG);
        assert_eq!(&base[40..], b"\x02abc");
        let ids = [
            event_id(&base),
            event_id(&event_record(&[2; 32], EventKind::VoidExpired, &[b"abc"])),
            event_id(&event_record(&[1; 32], EventKind::VoidFrozen, &[b"abc"])),
            event_id(&event_record(&[1; 32], EventKind::VoidExpired, &[b"abd"])),
        ];
        assert_eq!(
            ids[0],
            event_id(&event_record(&[1; 32], EventKind::VoidExpired, &[b"abc"]))
        );
        for i in 0..4 {
            for j in 0..i {
                assert_ne!(ids[i], ids[j]);
            }
        }
    }

    #[test]
    fn a_validator_set_is_ordered_and_commits_to_every_field() {
        let mut set = ValidatorSet::new(7);
        set.push(&[1; 32], &[0xa; 80], 10).unwrap();
        for (address, stake) in [
            ([1; 32], 5),
            ([0; 32], 5),
            ([2; 32], 0),
            ([2; 32], u64::MAX),
        ] {
            assert_eq!(
                { set }.push(&address, &[0xb; 80], stake),
                Err(SccpError::BadAccount)
            );
        }
        set.push(&[2; 32], &[0; 80], 20).unwrap();
        assert_eq!(
            (set.epoch, set.count, set.stake, set.last),
            (7, 2, 30, [2; 32])
        );
        let mut data = [0u8; SET_HEAD];
        set.write(&mut data);
        assert_eq!(ValidatorSet::read(&data), Ok(set));
        assert!(ValidatorSet::read(&data[..SET_HEAD - 1]).is_err());
        let build = |epoch, address, key, stake| {
            let mut other = ValidatorSet::new(epoch);
            other.push(&[1; 32], &[0xa; 80], 10).unwrap();
            other.push(&[address; 32], &[key; 80], stake).unwrap();
            other.hash
        };
        assert_eq!(build(7, 2, 0, 20), set.hash);
        for other in [
            build(8, 2, 0, 20),
            build(7, 3, 0, 20),
            build(7, 2, 1, 20),
            build(7, 2, 0, 21),
        ] {
            assert_ne!(other, set.hash);
        }
    }

    #[test]
    fn only_a_v4_vote_account_with_a_key_has_an_identity() {
        let mut data = vec![0u8; 3_762];
        data[0] = 3;
        data[4..36].fill(7);
        data[144] = 1;
        data[145..193].fill(9);
        let identity = vote_identity(&data);
        assert_eq!(
            (&identity[..32], &identity[32..]),
            (&[7; 32][..], &[9; 48][..])
        );
        data[144] = 0;
        assert_eq!(vote_identity(&data), [0; 80]);
        (data[144], data[0]) = (1, 2);
        assert_eq!(vote_identity(&data), [0; 80]);
        // The next version, an unknown option, and content that is cut off.
        for (at, value) in [(0, 4), (1, 1), (144, 2)] {
            let mut data = data.clone();
            data[0] = 3;
            data[at] = value;
            assert_eq!(vote_identity(&data), UNREADABLE_IDENTITY);
        }
        data[0] = 3;
        assert_eq!(vote_identity(&data[..192]), UNREADABLE_IDENTITY);
        assert_eq!(vote_identity(&[]), UNREADABLE_IDENTITY);
        assert_eq!(UNREADABLE_IDENTITY[..32], [0; 32]);
        assert_eq!(UNREADABLE_IDENTITY[32..], [0xff; 48]);
    }

    #[test]
    fn a_locator_round_trips() {
        let locator = Locator {
            record: [1; 32],
            authority: [2; 32],
            nonce_slot: 3,
            spent_slot: 4,
            origin_slot: 5,
        };
        let mut data = vec![0; LOCATOR_LEN];
        locator.write(&mut data);
        assert_eq!(&data[..8], LOCATOR_TAG);
        assert_eq!(Locator::read(&data), Ok(locator));
        assert_eq!(Locator::read(&data[1..]), Err(SccpError::BadAccount));
    }
}
