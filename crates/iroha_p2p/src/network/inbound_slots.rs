//! Fair sharing of the connection table among connections that this node does not need.
//!
//! An accepted connection owns a slot before it proves who it is. If a full table only refused
//! newcomers, whoever arrived first could keep every other peer out and even stop this node from
//! dialing its own validators. A newcomer therefore takes over an unauthenticated slot from the
//! source that holds the most, as long as that source does not end up with fewer slots than the
//! newcomer's. Only a dial of this node may end an authenticated session.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    future::Future,
    net::IpAddr,
};

use iroha_model_base::peer::PeerId;
use tokio::sync::oneshot;

use crate::{
    peer::ConnectionId,
    preauth::{canonical_remote_ip, source_network},
};

/// What a remote address counts against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InboundSource {
    /// One IPv4 address or IPv6 /64.
    network: IpAddr,
    /// The IPv4 /24 or IPv6 /48 around it. One customer can own a whole /48 with 65536 networks.
    site: IpAddr,
}

impl InboundSource {
    pub(super) fn new(ip: IpAddr) -> Self {
        let site = match canonical_remote_ip(ip) {
            IpAddr::V4(ip) => IpAddr::V4((u32::from(ip) & (u32::MAX << 8)).into()),
            IpAddr::V6(ip) => IpAddr::V6((u128::from(ip) & (u128::MAX << 80)).into()),
        };
        Self {
            network: source_network(ip),
            site,
        }
    }

    pub(super) fn same_network(self, other: Self) -> bool {
        self.network == other.network
    }
}

/// One accepted connection that has not joined the network yet.
#[derive(Debug)]
pub(super) struct PendingInbound {
    pub(super) source: InboundSource,
    pub(super) holder: Holder,
}

/// Who is at the other end of an accepted connection.
#[derive(Debug)]
pub(super) enum Holder {
    /// Nobody knows yet. The sender ends the connection at once.
    Stranger(oneshot::Sender<()>),
    /// It proved this identity and owns resources that only its own teardown releases. No
    /// newcomer displaces it.
    Peer(PeerId),
}

/// Where each topology member proved its identity last.
///
/// This finds the connections of members whose configuration names a host and not an address. Only
/// the holder of a member's key can change its entry. A DNS answer cannot, so whoever forges one
/// gains nothing here. The table has one entry for a member at most. Another proof replaces it,
/// and it goes when the member has left the topology.
#[derive(Debug, Default)]
pub(super) struct ProvenSources(HashMap<PeerId, InboundSource>);

impl ProvenSources {
    /// `peer` proved its identity on a connection from `source`.
    pub(super) fn record(
        &mut self,
        peer: &PeerId,
        source: InboundSource,
        members: &HashSet<PeerId>,
    ) {
        if members.contains(peer) {
            self.0.retain(|known, _| members.contains(known));
            self.0.insert(peer.clone(), source);
        }
    }

    /// Take the connections that most likely belong to `absent` members out of `strangers`.
    ///
    /// This is one connection for each member: the newest one from where it was last. The others
    /// from there stay, so a source gets no more slots than its members would hold anyway.
    pub(super) fn split_expected(
        &self,
        absent: impl Fn(&PeerId) -> bool,
        strangers: &mut Vec<(ConnectionId, InboundSource)>,
    ) -> Vec<(ConnectionId, InboundSource)> {
        self.0
            .iter()
            .filter_map(|(peer, source)| {
                let (newest, _) = strangers
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| slot.1.same_network(*source))
                    .max_by_key(|(_, slot)| slot.0)?;
                absent(peer).then(|| strangers.swap_remove(newest))
            })
            .collect()
    }
}

/// How many slots each source holds.
#[derive(Debug, Default)]
pub(super) struct Crowding {
    networks: HashMap<IpAddr, usize>,
    sites: HashMap<IpAddr, usize>,
}

impl Crowding {
    pub(super) fn of(sources: impl IntoIterator<Item = InboundSource>) -> Self {
        let mut crowding = Self::default();
        for source in sources {
            *crowding.networks.entry(source.network).or_default() += 1;
            *crowding.sites.entry(source.site).or_default() += 1;
        }
        crowding
    }

    fn network(&self, source: InboundSource) -> usize {
        self.networks.get(&source.network).copied().unwrap_or(0)
    }

    fn site(&self, source: InboundSource) -> usize {
        self.sites.get(&source.site).copied().unwrap_or(0)
    }

    /// Whether a slot of `holder` may move to `newcomer`.
    ///
    /// The holder must not end up with fewer slots than the newcomer, so two sources never displace
    /// each other in turns. Every holder yields to a dial of this node (`None`).
    pub(super) fn yields(&self, holder: InboundSource, newcomer: Option<InboundSource>) -> bool {
        let Some(newcomer) = newcomer else {
            return true;
        };
        if newcomer.site == holder.site {
            self.network(holder) >= self.network(newcomer) + 2
        } else {
            self.site(holder) >= self.site(newcomer) + 2
        }
    }

    /// The oldest connection of the fullest source among `holders`.
    pub(super) fn fullest(
        &self,
        holders: impl IntoIterator<Item = (ConnectionId, InboundSource)>,
    ) -> Option<ConnectionId> {
        holders
            .into_iter()
            // A listener numbers its connections in the order of their arrival.
            .max_by_key(|&(id, source)| (self.site(source), self.network(source), Reverse(id)))
            .map(|(id, _)| id)
    }
}

/// Run an accepted connection until it ends or its slot goes to another one.
pub(super) async fn until_evicted(
    evicted: oneshot::Receiver<()>,
    connection: impl Future<Output = ()>,
) {
    tokio::pin!(connection);
    tokio::select! {
        biased;
        // The network actor drops the sender once the peer proved its identity.
        Ok(()) = evicted => iroha_logger::debug!("Unauthenticated connection gave up its slot"),
        () = &mut connection => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(ip: &str) -> InboundSource {
        InboundSource::new(ip.parse().expect("IP address"))
    }

    #[test]
    fn sources_group_addresses_that_one_customer_owns() {
        assert_eq!(source("2001:db8:1:2::1"), source("2001:db8:1:2:ffff::9"));
        assert_eq!(source("::ffff:192.0.2.1"), source("192.0.2.1"));
        let (one, other) = (source("2001:db8:1:2::1"), source("2001:db8:1:3::1"));
        assert!(!one.same_network(other));
        assert_eq!(one.site, other.site);
        assert_ne!(one.site, source("2001:db8:2:2::1").site);
        assert_eq!(source("192.0.2.1").site, source("192.0.2.200").site);
        assert_ne!(source("192.0.2.1").site, source("192.0.3.1").site);
    }

    #[test]
    fn slots_move_only_towards_an_equal_share() {
        let (full, other) = (source("192.0.2.1"), source("198.51.100.1"));
        let crowding = Crowding::of([full, full, full, other]);
        assert!(crowding.yields(full, Some(other)));
        assert!(!crowding.yields(other, Some(full)));
        assert!(!crowding.yields(full, Some(full)));
        assert!(crowding.yields(other, None), "this node's dials come first");
        assert!(crowding.yields(full, Some(source("192.0.2.9"))));

        let even = Crowding::of([full, full, other]);
        assert!(
            !even.yields(full, Some(other)),
            "two sources must not displace each other in turns"
        );
    }

    #[test]
    fn many_networks_of_one_site_count_together() {
        let spread: Vec<_> = (0..8)
            .map(|subnet| source(&format!("2001:db8:7:{subnet}::1")))
            .collect();
        let other = source("192.0.2.1");
        let crowding = Crowding::of(spread.iter().copied().chain([other]));
        assert!(crowding.yields(spread[0], Some(other)));
        let holders = (10..).zip(std::iter::once(other).chain(spread));
        assert_eq!(crowding.fullest(holders), Some(11));
    }

    fn peers<const N: usize>() -> [PeerId; N] {
        std::array::from_fn(|_| PeerId::new(iroha_crypto::KeyPair::random().public_key().clone()))
    }

    #[test]
    fn only_members_leave_a_source_and_only_the_last_one() {
        let [member, other, observer] = peers();
        let mut members = HashSet::from([member.clone(), other.clone()]);
        let (old, new) = (source("192.0.2.1"), source("198.51.100.1"));
        let mut proven = ProvenSources::default();
        proven.record(&observer, old, &members);
        assert!(proven.0.is_empty(), "anybody can prove an identity");
        proven.record(&member, old, &members);
        proven.record(&member, new, &members);
        assert_eq!(proven.0, HashMap::from([(member.clone(), new)]));

        members.remove(&member);
        proven.record(&other, old, &members);
        assert_eq!(proven.0, HashMap::from([(other, old)]));
    }

    #[test]
    fn each_absent_member_accounts_for_one_connection() {
        let [one, two, present] = peers();
        let members = HashSet::from([one.clone(), two.clone(), present.clone()]);
        let (shared, single) = (source("192.0.2.1"), source("198.51.100.1"));
        let mut proven = ProvenSources::default();
        proven.record(&one, shared, &members);
        proven.record(&two, shared, &members);
        proven.record(&present, single, &members);
        let slots = [(1, shared), (2, shared), (3, shared), (4, single)];

        let mut strangers = slots.to_vec();
        let mut expected = proven.split_expected(|peer| peer != &present, &mut strangers);
        expected.sort_unstable_by_key(|slot| slot.0);
        strangers.sort_unstable_by_key(|slot| slot.0);
        assert_eq!(expected, slots[1..3], "two members behind one address");
        assert_eq!(strangers, [slots[0], slots[3]]);

        let mut strangers = slots.to_vec();
        assert!(proven.split_expected(|_| false, &mut strangers).is_empty());
        assert_eq!(strangers, slots);
    }

    #[tokio::test]
    async fn only_an_eviction_ends_a_running_connection() {
        let (evict, evicted) = oneshot::channel();
        evict.send(()).expect("connection is alive");
        until_evicted(evicted, std::future::pending()).await;

        let (evict, evicted) = oneshot::channel();
        drop(evict);
        let mut ended = false;
        until_evicted(evicted, async {
            tokio::task::yield_now().await;
            ended = true;
        })
        .await;
        assert!(ended, "a connection that may stay runs to its own end");
    }
}
