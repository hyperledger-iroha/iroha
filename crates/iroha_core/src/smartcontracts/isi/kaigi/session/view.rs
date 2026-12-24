//! What the query API answers about a typed call.
//!
//! Every answer comes from one State view and uses the rules of the handlers, so a client that
//! builds a proof or a transaction from it is told what the ledger will check.

use super::*;
use iroha_data_model::kaigi::KaigiRelayHop;
use iroha_data_model::kaigi::session::KaigiDepositV1;
use rows::{live_seat, owner_of_new_seat, seats_in_lineage};

/// A typed call in one State view.
#[derive(Debug, Clone, Copy)]
pub struct KaigiSessionView<'w, W> {
    world: &'w W,
    call: &'w KaigiCallV1,
}

impl<'w, W: WorldReadOnly> KaigiSessionView<'w, W> {
    /// Find a call in the typed tables. A call that is absent may still be in domain metadata.
    #[must_use]
    pub fn find(world: &'w W, id: &KaigiId) -> Option<Self> {
        let call = world.kaigi_calls().get(id)?;
        Some(Self { world, call })
    }

    /// The stored header.
    #[must_use]
    pub const fn call(&self) -> &'w KaigiCallV1 {
        self.call
    }

    /// One account's standing, and whether the host's admission policy lets it join.
    ///
    /// The caller still has to check the block time and the member limit.
    ///
    /// # Errors
    /// Fails on malformed rekey history, and on rows that contradict each other.
    pub fn participation(
        &self,
        account: &AccountId,
    ) -> Result<(KaigiParticipationViewV1, bool), Error> {
        let private = self.call.privacy_mode == KaigiPrivacyMode::ZkRosterV1;
        let graph = persisted_kaigi_rekey_graph(self.world, [account.clone()])?;
        let lineage = persisted_kaigi_rekey_component(&graph.neighbours, account);
        if lineage.contains(&self.call.host) {
            let host = KaigiParticipationViewV1 {
                is_host: true,
                original_account: self.call.host.clone(),
                active: true,
                sequence: private.then_some(0),
                active_commitment: self
                    .call
                    .host_commitment
                    .as_ref()
                    .map(|commitment| commitment.commitment),
            };
            return Ok((host, false));
        }
        let (owner, seat) = seats_in_lineage(self.world, &self.call.id, &lineage)?
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                let owner = owner_of_new_seat(self.world, &self.call.id, &lineage, account);
                (owner, KaigiSeatV1::default())
            });
        // The rows of a closed call still say who was in it.
        let live = seat
            .page
            .filter(|_| self.call.status == KaigiStatus::Active)
            .map(|_| live_seat(self.world, self.call, &owner, &seat))
            .transpose()?;
        // Only the ID that can sign now can join, whatever its earlier IDs were granted.
        let current = registered_kaigi_successor(self.world, account, &graph);
        let admitted = self.call.status == KaigiStatus::Active
            && live.is_none()
            && current.as_ref() == Some(account)
            && policy_admits(self.call.room_policy, seat.admission);
        let standing = KaigiParticipationViewV1 {
            is_host: false,
            original_account: owner,
            active: live.is_some(),
            sequence: private.then_some(seat.sequence),
            active_commitment: live.and_then(|live| live.commitment),
        };
        Ok((standing, admitted))
    }

    /// The open deposit of the member that [`Self::participation`] names as the original account.
    #[must_use]
    pub fn deposit(&self, original_account: &AccountId) -> Option<&'w KaigiDepositV1> {
        self.world
            .kaigi_deposits()
            .get(&seat_key(&self.call.id, original_account))
    }

    /// The owner of every live seat, page by page.
    ///
    /// # Errors
    /// Fails if a page that the header counts is missing or has another number of seats.
    pub fn members(&self) -> Result<Vec<&'w AccountId>, Error> {
        let mut members = Vec::with_capacity(self.call.live_seats() as usize);
        for (page, seats) in (0_u16..).zip(&self.call.pages) {
            if *seats == 0 {
                continue;
            }
            let roster = self
                .world
                .kaigi_roster_pages()
                .get(&KaigiRosterPageKeyV1 {
                    call: self.call.id.clone(),
                    page,
                })
                .filter(|roster| roster.seats.len() == usize::from(*seats))
                .ok_or_else(|| {
                    Error::InvariantViolation("a Kaigi roster page differs from its header".into())
                })?;
            members.extend(roster.seats.iter().map(|seat| &seat.owner));
        }
        Ok(members)
    }

    /// The advertised route with each relay's current key.
    ///
    /// The header keeps only a hash of each key. Returns `None` if there is no route, or if a
    /// relay is no longer registered under the key that the host chose.
    #[must_use]
    pub fn relay_manifest(&self) -> Option<KaigiRelayManifest> {
        let route = self.call.relay_route.as_ref()?;
        let hops = route
            .hops
            .iter()
            .map(|hop| {
                let domain_id = self.world.kaigi_relay_registry().get(&hop.relay_id)?;
                let key = kaigi_relay_metadata_key(&hop.relay_id).ok()?;
                let domain = self.world.domain(domain_id).ok()?;
                let stored = domain.metadata().get(&key)?;
                let registration =
                    decode_stored_relay_registration(domain_id, &key, stored).ok()?;
                (Hash::new(&registration.hpke_public_key) == hop.hpke_key).then(|| KaigiRelayHop {
                    relay_id: hop.relay_id.clone(),
                    hpke_public_key: registration.hpke_public_key,
                    weight: hop.weight,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(KaigiRelayManifest {
            hops,
            expiry_ms: route.expiry_ms,
        })
    }
}
