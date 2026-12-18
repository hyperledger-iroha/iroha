//! Keep supervision active through bursts with no possible webhook delivery.
//! The cursor and the empty-registry observation share a linearization point.
//! A nonempty, replaced or reloaded registry never excuses a lost event.

use super::{RegistryInner, lock_unpoisoned, registry};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast::{Receiver, Sender, error::RecvError};

pub(crate) struct EventIngest<'a, T> {
    registry: &'a Mutex<RegistryInner>,
    events: Receiver<T>,
    empty: Option<Arc<()>>,
}

impl<T: Clone> EventIngest<'static, T> {
    pub(crate) fn subscribe(events: &Sender<T>) -> Self {
        Self::new(events, registry())
    }
}

impl<'a, T: Clone> EventIngest<'a, T> {
    fn new(events: &Sender<T>, registry: &'a Mutex<RegistryInner>) -> Self {
        let current = lock_unpoisoned(registry);
        Self {
            registry,
            events: events.subscribe(),
            empty: current.items.is_empty().then(|| current.revision.clone()),
        }
    }

    // None means the complete interval lay inside one empty revision.
    // Return to the supervisor's shutdown select after each drain.
    pub(crate) async fn recv(&mut self) -> Result<Option<T>, RecvError> {
        let result = self.events.recv().await;
        if matches!(result, Err(RecvError::Closed)) {
            return result.map(Some);
        }
        // Keep the ordinary path free of a second lock while draining
        // registered work. Re-arm only at a caught-up cursor.
        if self.empty.is_none() && !self.events.is_empty() {
            return result.map(Some);
        }
        let current = lock_unpoisoned(self.registry);
        if current.items.is_empty()
            && self
                .empty
                .as_ref()
                .is_some_and(|revision| Arc::ptr_eq(revision, &current.revision))
        {
            // Acquire the new tail before allowing a registration to
            // publish. Release the mutex before retiring buffered values.
            if !self.events.is_empty() {
                let next = self.events.resubscribe();
                drop(current);
                self.events = next;
            }
            return Ok(None);
        }
        self.empty = (result.is_ok() && current.items.is_empty() && self.events.is_empty())
            .then(|| current.revision.clone());
        result.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webhook::{RegisteredWebhook, WEBHOOK_GENERATION_BYTES, WebhookEntry};

    fn publish(registry: &Mutex<RegistryInner>, active: bool) {
        let mut guard = lock_unpoisoned(registry);
        let mut candidate = guard.clone();
        if active {
            candidate.next_id += 1;
            let id = candidate.next_id;
            candidate.items.insert(
                id,
                RegisteredWebhook {
                    entry: WebhookEntry {
                        id,
                        active,
                        url: "https://example.org/hook".into(),
                        filter: None,
                        secret: None,
                    },
                    generation: [1; WEBHOOK_GENERATION_BYTES],
                },
            );
        } else {
            candidate.items.clear();
        }
        *guard = candidate;
    }

    #[tokio::test]
    async fn empty_registry_bursts_keep_the_first_registered_event_and_channel_closure() {
        let registry = Mutex::new(RegistryInner::default());
        let (events, _) = tokio::sync::broadcast::channel(2);
        let mut cursor = EventIngest::new(&events, &registry);
        let mut control = events.subscribe();
        for n in 0..20_000 {
            events.send(n).unwrap();
        }
        assert!(matches!(control.recv().await, Err(RecvError::Lagged(_))));
        assert_eq!(cursor.recv().await, Ok(None));
        assert!(cursor.events.is_empty());
        publish(&registry, true);
        events.send(20_000).unwrap();
        assert_eq!(cursor.recv().await, Ok(Some(20_000)));
        drop(events);
        assert_eq!(cursor.recv().await, Err(RecvError::Closed));
    }

    #[tokio::test]
    async fn active_transient_and_reloaded_registries_never_mask_lag() {
        for mode in 0..5 {
            let registry = Mutex::new(RegistryInner::default());
            let (events, _) = tokio::sync::broadcast::channel(1);
            if mode == 0 {
                publish(&registry, true);
            }
            let mut cursor = EventIngest::new(&events, &registry);
            if mode != 0 && mode != 4 {
                publish(&registry, true);
            }
            events.send(1).unwrap();
            events.send(2).unwrap();
            match mode {
                2 => publish(&registry, false),
                3 => *lock_unpoisoned(&registry) = RegistryInner::default(),
                4 => publish(&registry, true),
                _ => {}
            }
            assert_eq!(cursor.recv().await, Err(RecvError::Lagged(1)));
        }
    }

    #[tokio::test]
    async fn idle_revision_rearms_only_after_prior_backlog_has_drained() {
        let registry = Mutex::new(RegistryInner::default());
        let (events, _) = tokio::sync::broadcast::channel(2);
        publish(&registry, true);
        let mut cursor = EventIngest::new(&events, &registry);
        events.send(1).unwrap();
        events.send(2).unwrap();
        publish(&registry, false);
        assert_eq!(cursor.recv().await, Ok(Some(1)));
        assert!(cursor.empty.is_none());
        assert_eq!(cursor.recv().await, Ok(Some(2)));
        assert!(cursor.empty.is_some());
        for n in 3..10 {
            events.send(n).unwrap();
        }
        assert_eq!(cursor.recv().await, Ok(None));
        drop(events);
        assert_eq!(cursor.recv().await, Err(RecvError::Closed));
    }
}
