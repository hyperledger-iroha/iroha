//! Fair shares of a bounded resource.
//!
//! A pool that everybody draws from protects the node, but one caller can empty it. Shares limit
//! what each key may hold of such a pool, so that others keep room.

use std::{collections::BTreeMap, net::IpAddr, sync::Arc};

use parking_lot::Mutex;

type Held = Arc<Mutex<BTreeMap<String, u64>>>;

/// What each key holds, with one limit for every key.
#[derive(Clone, Debug)]
pub struct Shares {
    limit: u64,
    held: Held,
}

/// The part of the resource that one owner holds for its key. Dropping it gives the part back.
#[derive(Debug)]
pub struct Share {
    limit: u64,
    held: Held,
    key: String,
    amount: u64,
}

impl Shares {
    /// Let each key hold at most `limit`.
    pub fn new(limit: u64) -> Self {
        Self {
            limit: limit.max(1),
            held: Held::default(),
        }
    }

    /// Open an empty share of `key`.
    pub fn open(&self, key: impl Into<String>) -> Share {
        Share {
            limit: self.limit,
            held: Arc::clone(&self.held),
            key: key.into(),
            amount: 0,
        }
    }

    /// Take `amount` for `key`, or nothing if the key would then hold more than its limit.
    pub fn try_take(&self, key: impl Into<String>, amount: u64) -> Option<Share> {
        let mut share = self.open(key);
        share.try_grow(amount).then_some(share)
    }

    /// What `key` holds now.
    #[cfg(test)]
    pub fn held(&self, key: &str) -> u64 {
        self.held.lock().get(key).copied().unwrap_or(0)
    }
}

impl Share {
    /// Take `amount` more. Returns false and changes nothing if the key has no room for it.
    pub fn try_grow(&mut self, amount: u64) -> bool {
        if amount == 0 {
            return true;
        }
        let mut held = self.held.lock();
        let total = held.get(&self.key).copied().unwrap_or(0);
        let Some(total) = total
            .checked_add(amount)
            .filter(|total| *total <= self.limit)
        else {
            return false;
        };
        held.insert(self.key.clone(), total);
        self.amount += amount;
        true
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        if self.amount == 0 {
            return;
        }
        let mut held = self.held.lock();
        if let Some(total) = held.get_mut(&self.key) {
            *total -= self.amount;
            if *total == 0 {
                held.remove(&self.key);
            }
        }
    }
}

/// The address that stands for a client in counters and limits.
///
/// A host usually controls a whole IPv6 /64, so its addresses count as one client.
pub fn client_address(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        address @ IpAddr::V4(_) => address,
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            IpAddr::from([a, b, c, d, 0, 0, 0, 0])
        }
    }
}

/// The key of a client address. Requests without an address share one key.
pub fn client_key(address: Option<IpAddr>) -> String {
    match address.map(client_address) {
        None => String::new(),
        Some(address @ IpAddr::V4(_)) => address.to_string(),
        Some(address @ IpAddr::V6(_)) => format!("{address}/64"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_limited_across_all_of_its_shares() {
        let shares = Shares::new(10);
        let mut first = shares.try_take("a", 4).expect("within the limit");
        let second = shares.try_take("a", 5).expect("within the limit");
        assert!(!first.try_grow(2), "eleven is more than the limit");
        assert_eq!(shares.held("a"), 9, "a refusal changes nothing");
        assert!(first.try_grow(1));
        assert!(shares.try_take("a", 1).is_none());
        assert!(shares.try_take("b", 10).is_some(), "another key has room");
        drop(second);
        assert_eq!(shares.held("a"), 5);
        drop(first);
        assert!(shares.held.lock().is_empty(), "unused keys are pruned");
    }

    #[test]
    fn an_overflowing_amount_is_refused() {
        let shares = Shares::new(u64::MAX);
        let _held = shares.try_take("a", 1).expect("within the limit");
        assert!(shares.try_take("a", u64::MAX).is_none());
    }

    #[test]
    fn client_keys_join_the_addresses_of_one_host() {
        let key = |address: &str| client_key(Some(address.parse().expect("address")));
        assert_eq!(key("2001:db8:1:2::1"), key("2001:db8:1:2:ffff::9"));
        assert_ne!(key("2001:db8:1:2::1"), key("2001:db8:1:3::1"));
        assert_eq!(key("::ffff:192.0.2.1"), key("192.0.2.1"));
        assert_ne!(key("192.0.2.1"), key("192.0.2.2"));
        assert_ne!(key("192.0.2.1"), client_key(None));
        assert_eq!(key("2001:db8:1:2::9"), "2001:db8:1:2::/64");
        let address = client_address("::ffff:192.0.2.1".parse().expect("address"));
        assert_eq!(address, "192.0.2.1".parse::<IpAddr>().expect("address"));
    }
}
