//! The account of one deployed route (`specs/sccp.md` §5.6): its parameters, the committee it
//! accepts now, and its pauses.

use crate::v1::committee::{CommitteeStateV1, KEY_LEN, committee_root};

/// First bytes of a route account.
pub const ROUTE_MAGIC: &[u8; 8] = b"SCCPRTE1";
/// Bytes of a route's deployment parameters.
pub const PARAMS_LEN: usize = 132;
/// Most keys that a committee has.
const MAX_KEYS: usize = 31;
/// Bytes of a route account.
pub const ROUTE_LEN: usize = KEYS + MAX_KEYS * KEY_LEN;

/// Offset of the deployment parameters.
const PARAMS: usize = 16;
/// Offset of the fields after the parameters.
const OWN: usize = PARAMS + PARAMS_LEN;
/// Offset of the committee's numbers.
const NUMBERS: usize = OWN + 3 * 32;
/// Offset of the committee's keys.
const KEYS: usize = NUMBERS + 7 * 8;

/// What the account of a deployed route says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolanaRouteV1 {
    /// The deployment parameters, whose hash names the account.
    pub params: [u8; PARAMS_LEN],
    /// Taira's network.
    pub network_id: [u8; 32],
    /// The consensus instance whose certificates the route accepts.
    pub consensus_instance: [u8; 32],
    /// The route revision.
    pub revision: u32,
    /// Most tokens that may exist.
    pub supply_cap: u64,
    /// The token mint.
    pub mint: [u8; 32],
    /// The committee that the route accepts now.
    pub committee: CommitteeStateV1,
    /// That committee's keys in their canonical order.
    pub keys: Vec<[u8; KEY_LEN]>,
    /// Whether Parliament paused minting.
    pub parliament_paused: bool,
    /// End of the last fast pause.
    pub fast_pause_until_ms: u64,
    /// Nonce of the last pause control that the route applied.
    pub control_nonce: u64,
}

impl SolanaRouteV1 {
    /// Reads the data of the account `address`.
    ///
    /// Only the program writes accounts that it owns, and it writes these first bytes only here.
    /// So the caller must have checked the account's owner. `None` means that the data is no route
    /// account of that address, or that it holds a committee which contradicts its own root.
    #[must_use]
    pub fn parse(address: &[u8; 32], data: &[u8]) -> Option<Self> {
        let data: &[u8; ROUTE_LEN] = data.try_into().ok()?;
        let word = |at: usize| -> [u8; 32] { core::array::from_fn(|index| data[at + index]) };
        let number = |at: usize| u64::from_be_bytes(core::array::from_fn(|index| data[at + index]));
        let flag = |at: usize| match data[at] {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
        if data[..8] != *ROUTE_MAGIC || word(OWN) != *address {
            return None;
        }
        let count = usize::from(data[10]);
        let (keys, _) = data[KEYS..].as_chunks::<KEY_LEN>();
        let keys = keys.get(..count)?.to_vec();
        let root = word(OWN + 64);
        if committee_root(&keys)? != root {
            return None;
        }
        let [
            generation,
            start,
            high,
            until_ms,
            fast_pause_until_ms,
            control_nonce,
        ] = core::array::from_fn(|index| number(NUMBERS + 8 * index));
        Some(Self {
            params: core::array::from_fn(|index| data[PARAMS + index]),
            network_id: word(PARAMS),
            consensus_instance: word(PARAMS + 32),
            revision: u32::from_be_bytes(core::array::from_fn(|index| data[PARAMS + 64 + index])),
            supply_cap: number(PARAMS + 68),
            mint: word(OWN + 32),
            committee: CommitteeStateV1 {
                root,
                generation,
                start,
                high,
                until_ms,
                equivocated: flag(11)?,
            },
            keys,
            parliament_paused: flag(12)?,
            fast_pause_until_ms,
            control_nonce,
        })
    }
}

#[cfg(test)]
mod tests {
    use norito::json::Value;

    use super::*;

    fn bytes(value: &Value) -> Vec<u8> {
        let text = value.as_str().expect("a hex string");
        hex::decode(text.trim_start_matches("0x")).expect("hex")
    }

    /// The account that the program writes at a deployment with the shared vectors' parameters.
    fn account() -> ([u8; 32], Vec<u8>) {
        let fixture: Value =
            norito::json::from_str(include_str!("../../../../fixtures/sccp/solana_v1.json"))
                .expect("the shared fixture");
        let known = |name: &str| bytes(&fixture["addresses"][name]);
        let committee = &fixture["committees"]["K40_4"];
        let keys = committee["keys"].as_array().expect("keys");
        let mut data = ROUTE_MAGIC.to_vec();
        data.extend([253, 254, 4, 0, 0, 0, 0, 0]);
        data.extend(known("params"));
        data.extend(known("route"));
        data.extend(known("mint"));
        data.extend(bytes(&committee["root"]));
        for number in [5_u64, 1_000, 999, 1_791_209_600_000, 0, 0, 0] {
            data.extend(number.to_be_bytes());
        }
        data.extend(keys.iter().flat_map(bytes));
        data.resize(ROUTE_LEN, 0);
        let route = known("route").try_into().expect("32 bytes");
        (route, data)
    }

    #[test]
    fn a_new_route_is_read() {
        let (address, mut data) = account();
        let route = SolanaRouteV1::parse(&address, &data).expect("a route");
        assert_eq!(route.network_id, [0xa1; 32]);
        assert_eq!(route.consensus_instance, [0x77; 32]);
        assert_eq!((route.revision, route.supply_cap), (1, 10_000_000_000));
        assert_eq!(route.keys.len(), 4);
        let committee = route.committee;
        assert_eq!(
            Some(committee),
            CommitteeStateV1::from_pin(
                committee.generation,
                committee.root,
                committee.start,
                committee.until_ms
            )
        );
        assert!(!route.parliament_paused);
        data[12] = 1;
        data[NUMBERS + 47] = 9;
        let route = SolanaRouteV1::parse(&address, &data).expect("a route");
        assert_eq!((route.parliament_paused, route.control_nonce), (true, 9));
    }

    #[test]
    fn other_data_is_no_route() {
        let (address, data) = account();
        assert_eq!(SolanaRouteV1::parse(&[1; 32], &data), None);
        assert_eq!(SolanaRouteV1::parse(&address, &data[1..]), None);
        // The magic, the number of keys, both flags, the root and a key.
        for (at, value) in [
            (0, 0),
            (10, 3),
            (10, 32),
            (11, 2),
            (12, 2),
            (OWN + 64, 0),
            (KEYS, 0),
        ] {
            let mut changed = data.clone();
            changed[at] = value;
            assert_eq!(SolanaRouteV1::parse(&address, &changed), None, "byte {at}");
        }
    }
}
