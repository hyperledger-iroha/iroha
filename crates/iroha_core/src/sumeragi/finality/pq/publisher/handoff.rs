//! One locally approved, append-only execution plan. Read only at an
//! authenticated PQ boundary, before any execution intent for that height.
//! A mirror or peer can never supply a key assignment.

use super::*;
use PqPublisherErrorV1::Transition;
use iroha_fs::PrivateDirectory;

// The local authorization identifies both roles in exact native slot order.
type Plan = BTreeMap<u64, Vec<(PublicKey, PublicKey)>>;

fn execution(seats: &[(PublicKey, PublicKey)]) -> Vec<PublicKey> {
    seats.iter().map(|(_, key)| key.clone()).collect()
}
const MAX_PLAN_BYTES: usize = PqFinalityPublisherV1::MAX_TRANSITIONS * 128 * 1024;

pub(super) struct LivePlan {
    root: PrivateDirectory,
    pinned: Plan,
    reserved: Vec<PublicKey>,
    replicas: usize,
    validator: PublicKey,
    waiting: Option<u64>,
}

impl LivePlan {
    fn read(&mut self, boundary: Option<u64>, local: &PublicKey) -> Result<(), PqPublisherErrorV1> {
        self.root.revalidate().map_err(|_| Transition)?;
        let original = self
            .root
            .read_optional("transitions.norito", MAX_PLAN_BYTES)
            .map_err(|_| Transition)?;
        let plan: Plan = match original {
            None => Plan::new(),
            Some(bytes) => norito::decode_canonical_with_limits(
                &bytes,
                norito::canonical_decode_limits(bytes.len()),
            )
            .map_err(|_| Transition)?,
        };
        if plan.len() > PqFinalityPublisherV1::MAX_TRANSITIONS
            || self
                .pinned
                .iter()
                .any(|(h, keys)| plan.get(h) != Some(keys))
        {
            return Err(Transition);
        }
        for (&h, seats) in &plan {
            if self.pinned.contains_key(&h) {
                continue;
            }
            let native = seats.iter().map(|(v, _)| v.clone()).collect::<Vec<_>>();
            let keys = execution(seats);
            if h < 2
                || boundary.is_some_and(|b| b != h)
                || !valid_assignment(&native)
                || !valid_assignment(&keys)
                || keys
                    .iter()
                    .any(|k| self.reserved.contains(k) || native.contains(k))
                || seats
                    .iter()
                    .any(|(v, k)| k == local && v != &self.validator)
                || iroha_sumeragi::types::quorum(keys.len())
                    .saturating_sub(usize::from(keys.contains(local)))
                    > self.replicas
            {
                return Err(Transition);
            }
        }
        // A new entry becomes binding once observed. Sync the operator's
        // atomic rename before allowing the publisher to reserve a vote.
        if self.pinned.len() != plan.len() {
            self.root.sync().map_err(|_| Transition)?;
        }
        self.root.revalidate().map_err(|_| Transition)?;
        self.pinned = plan;
        Ok(())
    }

    pub(super) fn check(&self, challenge: &PqChallengeV1) -> Result<(), PqPublisherErrorV1> {
        let seats = self.pinned.get(&challenge.height()).ok_or(Transition)?;
        if !challenge
            .successor_validators()
            .is_some_and(|next| next.iter().eq(seats.iter().map(|(v, _)| v)))
        {
            return Err(Transition);
        }
        Ok(())
    }
}

impl PqFinalityPublisherV1 {
    /// Accept additional assignments from an original owner-only directory.
    /// Startup entries and every observed assignment remain immutable.
    /// This source is consulted exclusively after an independently verified
    /// PQ pulse. The original native schedule still authenticates the roster.
    ///
    /// # Errors
    /// Refuses a replacement source, a migration, advanced publisher, missing
    /// original pin, untrusted directory or insufficient replica capacity.
    pub fn with_live_transitions(
        mut self,
        root: PrivateDirectory,
        reserved: Vec<PublicKey>,
        replicas: usize,
    ) -> Result<Self, PqPublisherErrorV1> {
        if self.live.is_some()
            || self.taira.is_some()
            || self.next_height() != Some(2)
            || self.pending.is_some()
            || self.minimum_vote_replicas() > replicas
            || replicas > 31
            || reserved.len() > 33
            || reserved.is_empty()
        {
            return Err(Transition);
        }
        let mut source = LivePlan {
            root,
            pinned: Plan::new(),
            validator: self
                .signer
                .record
                .lock()
                .map_err(|_| PqSigningErrorV1::Record)?
                .validator
                .clone(),
            reserved,
            replicas,
            waiting: None,
        };
        source.read(None, self.signer.key_pair.public_key())?;
        if source.pinned.len() != self.transitions.len()
            || source
                .pinned
                .iter()
                .any(|(h, seats)| self.transitions.get(h) != Some(&execution(seats)))
        {
            return Err(Transition);
        }
        self.live = Some(Box::new(source));
        Ok(self)
    }

    pub(super) fn resolve_handoff(
        &mut self,
        view: &impl StateReadOnly,
        height: u64,
        target: NonZeroUsize,
        ready: &dyn Fn() -> bool,
    ) -> Result<bool, PqPublisherErrorV1> {
        let Some(source) = self.live.as_mut() else {
            return Ok(true);
        };
        if self.pending.is_some() || self.retained.is_none() {
            return Ok(true);
        }
        source.read(Some(height), self.signer.key_pair.public_key())?;
        let approved = source.pinned.get(&height);
        if source.waiting == Some(height) && approved.is_none() {
            return Ok(false);
        }
        let proof = current_proof(view, &self.verifier, target, height, ready)?;
        let changed = self
            .verifier
            .pq_voters_changed(&proof)
            .map_err(PqSigningErrorV1::from)?;
        if let Some(seats) = approved {
            // A cancelled preparation must never move replacement keys onto
            // incumbent seats. On retention an execution-only rotation needs
            // an explicit assignment to the exact continuing validators.
            if changed
                || seats
                    .iter()
                    .map(|(v, _)| v)
                    .eq(proof.committee.iter().map(|m| &m.public_key))
            {
                self.transitions.insert(height, execution(seats));
                self.retained = None;
            } else {
                self.transitions.remove(&height);
            }
            source.waiting = None;
            return Ok(true);
        }
        if changed {
            source.waiting = Some(height);
            iroha_logger::warn!(
                height,
                "PQ execution waiting for the approved successor assignment"
            );
            return Ok(false);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;
    use iroha_fs::PublishMode;

    #[test]
    fn approved_assignments_only_extend_unvoted_heights() {
        let scratch = tempfile::tempdir().unwrap();
        let root = PrivateDirectory::open_or_create(scratch.path().join("pins")).unwrap();
        let key = |seed| {
            KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
                .public_key()
                .clone()
        };
        let keys = (1..=4).map(key).collect::<Vec<_>>();
        let next = (5..=8).map(key).collect::<Vec<_>>();
        let native = (12..=15).map(key).collect::<Vec<_>>();
        let pair = |keys: &[PublicKey]| {
            native
                .iter()
                .cloned()
                .zip(keys.iter().cloned())
                .collect::<Vec<_>>()
        };
        let local = key(9);
        let reserved = key(10);
        let publish = |plan: &Plan| {
            root.write_atomic(
                "transitions.norito",
                &norito::encode_canonical(plan).unwrap(),
                PublishMode::Replace,
            )
            .unwrap();
        };
        let mut reader = LivePlan {
            root: root.retain().unwrap(),
            pinned: Plan::new(),
            reserved: vec![reserved.clone()],
            replicas: 3,
            validator: native[0].clone(),
            waiting: None,
        };
        reader.read(Some(6), &local).unwrap();
        assert!(reader.pinned.is_empty());
        for invalid in [
            vec![local.clone(); 4],
            vec![local.clone()],
            vec![
                keys[0].clone(),
                local.clone(),
                keys[2].clone(),
                keys[3].clone(),
            ],
            native.clone(),
            vec![keys[0].clone(), keys[1].clone(), keys[2].clone(), reserved],
        ] {
            publish(&Plan::from([(6, pair(&invalid))]));
            assert!(reader.read(Some(6), &local).is_err());
        }
        for other in [5, 7] {
            publish(&Plan::from([(6, pair(&keys)), (other, pair(&next))]));
            assert!(reader.read(Some(6), &local).is_err());
        }
        publish(&Plan::from([(6, pair(&keys))]));
        reader.replicas = 2;
        assert!(reader.read(Some(6), &local).is_err());
        reader.replicas = 3;
        reader.read(Some(6), &local).unwrap();
        assert_eq!(execution(&reader.pinned[&6]), keys);
        let mut reordered = pair(&keys);
        reordered.swap(1, 2);
        publish(&Plan::from([(6, reordered)]));
        assert!(reader.read(Some(6), &local).is_err());
        publish(&Plan::from([(6, pair(&next))]));
        assert!(reader.read(Some(6), &local).is_err());
        publish(&Plan::new());
        assert!(reader.read(Some(12), &local).is_err());
        publish(&Plan::from([(6, pair(&keys)), (12, pair(&next))]));
        reader.read(Some(12), &local).unwrap();
        assert_eq!(execution(&reader.pinned[&12]), next);
    }
}
