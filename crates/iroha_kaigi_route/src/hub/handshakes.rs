//! Places for connections that have not joined a channel yet.
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv6Addr},
    sync::Arc,
};
use tokio::sync::{AcquireError, OwnedSemaphorePermit, Semaphore};

/// A bounded number of places, of which one source gets at most a quarter.
///
/// Anyone who reaches the port can hold a place until the handshake times out. Without shares one
/// address could hold them all, again and again, and keep every relay out.
pub(super) struct Handshakes {
    places: Arc<Semaphore>,
    per_source: usize,
    taken: Mutex<HashMap<IpAddr, usize>>,
}

impl Handshakes {
    pub(super) fn new(places: usize) -> Arc<Self> {
        Arc::new(Self {
            places: Arc::new(Semaphore::new(places)),
            per_source: (places / 4).max(1),
            taken: Mutex::default(),
        })
    }

    /// Wait until a place is free. Fails never, because the places are never withdrawn.
    pub(super) async fn free(&self) -> Result<OwnedSemaphorePermit, AcquireError> {
        Arc::clone(&self.places).acquire_owned().await
    }

    /// Give a free place to a connection from `address`, unless its source has its share already.
    pub(super) fn take(
        self: &Arc<Self>,
        permit: OwnedSemaphorePermit,
        address: IpAddr,
    ) -> Option<Place> {
        let source = source(address);
        let mut taken = self.taken.lock();
        let places = taken.entry(source).or_default();
        // An entry that was just made is below the share, so none stays behind at zero.
        if *places >= self.per_source {
            return None;
        }
        *places += 1;
        drop(taken);
        Some(Place {
            handshakes: Arc::clone(self),
            source,
            _permit: permit,
        })
    }
}

/// One IPv4 address, or the IPv6 /64 that a single host can have for itself.
fn source(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0).into()
        }
        address @ IpAddr::V4(_) => address,
    }
}

/// One connection's place. Dropping it gives the place back.
pub(super) struct Place {
    handshakes: Arc<Handshakes>,
    source: IpAddr,
    _permit: OwnedSemaphorePermit,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut taken = self.handshakes.taken.lock();
        if let Some(places) = taken.get_mut(&self.source) {
            *places -= 1;
            if *places == 0 {
                taken.remove(&self.source);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::FutureExt as _;

    fn take(handshakes: &Arc<Handshakes>, address: &str) -> Option<Place> {
        let permit = handshakes.free().now_or_never()?.expect("open semaphore");
        handshakes.take(permit, address.parse().expect("address"))
    }

    #[test]
    fn a_source_gets_a_quarter_and_others_still_get_in() {
        let handshakes = Handshakes::new(8);
        let one = [(); 2].map(|()| take(&handshakes, "192.0.2.1").expect("place"));
        assert!(take(&handshakes, "192.0.2.1").is_none());
        // The same address on a socket for both protocols.
        assert!(take(&handshakes, "::ffff:192.0.2.1").is_none());
        let two = [(); 2].map(|()| take(&handshakes, "192.0.2.2").expect("place"));
        // One host can have any address of its /64.
        let three = ["2001:db8::1", "2001:db8:0:0:ffff::9"]
            .map(|address| take(&handshakes, address).expect("place"));
        assert!(take(&handshakes, "2001:db8::2").is_none());
        let four = take(&handshakes, "2001:db8:0:1::1").expect("another /64");
        // A refused connection took no place.
        let five = take(&handshakes, "192.0.2.3").expect("the last place");
        assert!(take(&handshakes, "192.0.2.4").is_none(), "all are taken");

        let [first, second] = one;
        drop(first);
        let again = take(&handshakes, "192.0.2.1").expect("a place that is free again");
        assert!(take(&handshakes, "192.0.2.1").is_none());
        drop((second, again, two, three, four, five));
        assert!(handshakes.taken.lock().is_empty());
        assert_eq!(handshakes.places.available_permits(), 8);
    }

    #[test]
    fn a_source_gets_one_place_even_if_there_are_fewer_than_four() {
        let handshakes = Handshakes::new(1);
        let place = take(&handshakes, "192.0.2.1").expect("place");
        assert!(take(&handshakes, "192.0.2.1").is_none());
        drop(place);
        assert!(take(&handshakes, "192.0.2.1").is_some());
    }
}
