//! Bounded capacity for DA ingest work, shared fairly between accounts.

#[cfg(feature = "app_api")]
use std::time::Duration;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

#[cfg(feature = "app_api")]
use axum::http::StatusCode;
use iroha_data_model::account::AccountId;
use tokio::sync::oneshot;

/// Longest time an accepted request waits for its turn.
#[cfg(feature = "app_api")]
const MAX_WAIT: Duration = Duration::from_secs(30);

/// Capacity for DA work. The accounts that wait for it are served in turn.
///
/// One request needs several jobs, and a live publisher cannot slow its encoder.
/// Waiting for a turn costs less than refusing a request whose payload has
/// already been received, hashed and encoded.
///
/// A repeated fragment costs its sender nothing, so an account waits for at most one job of
/// each other account, and a full queue refuses the last request of the account that has the
/// most in it. For finished uploads one job is the complete ingest of one upload.
///
/// Whether somebody paid for a stream is only known after the first job. Requests of accounts
/// that this node does not know yet therefore wait in a line of their own. While others wait,
/// they get every second turn, and a full queue keeps only a quarter of its places for them.
#[derive(Clone)]
#[cfg_attr(not(feature = "app_api"), allow(dead_code))]
pub(crate) struct DaWorkLimit {
    queue: Arc<parking_lot::Mutex<Queue>>,
    waiting: usize,
    share: usize,
}

/// What this node knows about a request that needs a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "app_api"), allow(dead_code))]
pub(super) enum Standing {
    /// Anyone with an account can send it. It names an opening that is not authenticated yet.
    New,
    /// The account may use the lane, or this node has authenticated its opening before.
    Known,
    /// The request has had a turn. That work would be lost with its place, so a full queue
    /// refuses any other request first.
    Begun,
}

#[cfg_attr(not(feature = "app_api"), allow(dead_code))]
struct Request {
    turn: oneshot::Sender<Permit>,
    begun: bool,
}

/// Accounts that wait for a turn.
#[derive(Default)]
#[cfg_attr(not(feature = "app_api"), allow(dead_code))]
struct Line {
    /// Waiting requests of each account, those that had a turn first. No list is empty.
    waiting: BTreeMap<AccountId, VecDeque<Request>>,
    /// The accounts in `waiting`, each once, in the order of their next turn.
    turns: VecDeque<AccountId>,
}

#[cfg(feature = "app_api")]
impl Line {
    fn len(&self) -> usize {
        self.waiting.values().map(VecDeque::len).sum()
    }

    fn of(&self, account: &AccountId) -> usize {
        self.waiting.get(account).map_or(0, VecDeque::len)
    }

    fn push(&mut self, account: &AccountId, request: Request) {
        if let Some(requests) = self.waiting.get_mut(account) {
            let place = if request.begun {
                requests.partition_point(|other| other.begun)
            } else {
                requests.len()
            };
            requests.insert(place, request);
        } else {
            self.waiting
                .insert(account.clone(), VecDeque::from([request]));
            self.turns.push_back(account.clone());
        }
    }

    fn next(&mut self) -> Option<Request> {
        while let Some(account) = self.turns.pop_front() {
            let Some(requests) = self.waiting.get_mut(&account) else {
                continue;
            };
            let request = requests.pop_front();
            if requests.is_empty() {
                self.waiting.remove(&account);
            } else {
                self.turns.push_back(account);
            }
            if request.is_some() {
                return request;
            }
        }
        None
    }

    /// Forget requests of `account` that nobody waits for any more.
    fn settle(&mut self, account: &AccountId) {
        if let Some(requests) = self.waiting.get_mut(account) {
            requests.retain(|request| !request.turn.is_closed());
            if requests.is_empty() {
                self.leave(account);
            }
        }
    }

    fn leave(&mut self, account: &AccountId) {
        self.waiting.remove(account);
        self.turns.retain(|turn| turn != account);
    }

    /// Refuse the last request of the account that has the most, if that is at least `least`.
    /// A request that has begun stays. Returns whether there is a place now.
    fn make_room(&mut self, least: usize) -> bool {
        let Some((account, requests)) = self
            .waiting
            .iter_mut()
            .filter(|(_, requests)| requests.back().is_some_and(|last| !last.begun))
            .max_by_key(|(_, requests)| requests.len())
        else {
            return false;
        };
        if requests.len() < least {
            return false;
        }
        requests.pop_back();
        if requests.is_empty() {
            let account = account.clone();
            self.leave(&account);
        }
        true
    }
}

#[cfg_attr(not(feature = "app_api"), allow(dead_code))]
struct Queue {
    /// Jobs that can start now. Nobody waits while there is one.
    free: usize,
    known: Line,
    new: Line,
    /// Whose turn it is, if somebody waits in both lines.
    new_is_next: bool,
    /// Requests of each producer that are running or waiting.
    publishers: BTreeMap<AccountId, usize>,
}

#[cfg(feature = "app_api")]
impl Queue {
    fn waiting(&self) -> usize {
        self.known.len() + self.new.len()
    }

    /// The request whose turn it is, or one more free place if nobody waits.
    fn next(&mut self) -> Option<oneshot::Sender<Permit>> {
        let (first, second) = if self.new_is_next {
            (&mut self.new, &mut self.known)
        } else {
            (&mut self.known, &mut self.new)
        };
        if let Some(request) = first.next() {
            self.new_is_next = !self.new_is_next;
            return Some(request.turn);
        }
        if let Some(request) = second.next() {
            return Some(request.turn);
        }
        self.free += 1;
        None
    }

    /// Find a place for a request of `account` in a queue that already holds `limit`.
    /// Within a line only an account with at least two more requests loses one, unless the new
    /// request comes back for its next job.
    fn make_room(&mut self, account: &AccountId, standing: Standing, limit: usize) -> bool {
        let kept = limit / 4;
        if standing == Standing::New {
            if self.new.len() < kept {
                return self.known.make_room(2);
            }
            let least = self.new.of(account) + 2;
            return self.new.make_room(least);
        }
        if self.new.len() > kept {
            return self.new.make_room(1);
        }
        if standing == Standing::Begun {
            return self.known.make_room(1) || self.new.make_room(1);
        }
        let least = self.known.of(account) + 2;
        self.known.make_room(least)
    }
}

/// The right to run one job. Dropping it gives the turn to the next account.
#[cfg_attr(not(feature = "app_api"), allow(dead_code))]
pub(super) struct Permit {
    /// Empty after the permit could not be handed over.
    queue: Option<Arc<parking_lot::Mutex<Queue>>>,
}

#[cfg(feature = "app_api")]
impl Drop for Permit {
    fn drop(&mut self) {
        let Some(queue) = self.queue.take() else {
            return;
        };
        loop {
            // The lock is released before the next request gets its permit.
            let next = queue.lock().next();
            let Some(request) = next else {
                return;
            };
            match request.send(Self {
                queue: Some(Arc::clone(&queue)),
            }) {
                Ok(()) => return,
                // This request gave up meanwhile, so its turn goes to the next one.
                Err(mut permit) => permit.queue = None,
            }
        }
    }
}

/// One request in the queue. Dropping it, also while it waits, gives its place back.
#[cfg(feature = "app_api")]
struct Waiting {
    queue: Arc<parking_lot::Mutex<Queue>>,
    account: AccountId,
    turn: Option<oneshot::Receiver<Permit>>,
}

#[cfg(feature = "app_api")]
impl Drop for Waiting {
    fn drop(&mut self) {
        // This also releases a permit that arrived too late.
        drop(self.turn.take());
        let mut queue = self.queue.lock();
        queue.known.settle(&self.account);
        queue.new.settle(&self.account);
    }
}

/// The place of one request in the share of its publisher.
#[cfg(feature = "app_api")]
pub(super) struct Place {
    limiter: DaWorkLimit,
    publisher: AccountId,
    /// A finished upload holds this through its last physical job, even after cancellation.
    pub(super) restored_payload: Option<Permit>,
}

#[cfg(feature = "app_api")]
impl Place {
    /// Wait for a compute turn without charging the publisher for another request.
    pub(super) async fn acquire(&self, standing: Standing) -> Result<Permit, (StatusCode, String)> {
        self.limiter.acquire(&self.publisher, standing).await
    }
}

#[cfg(feature = "app_api")]
impl Drop for Place {
    fn drop(&mut self) {
        let mut queue = self.limiter.queue.lock();
        if let Some(count) = queue.publishers.get_mut(&self.publisher) {
            *count -= 1;
            if *count == 0 {
                queue.publishers.remove(&self.publisher);
            }
        }
    }
}

impl DaWorkLimit {
    /// Run at most `running` jobs and hold at most `waiting` requests for a turn.
    pub(crate) fn new(running: usize, waiting: usize) -> Self {
        Self {
            queue: Arc::new(parking_lot::Mutex::new(Queue {
                free: running,
                known: Line::default(),
                new: Line::default(),
                new_is_next: false,
                publishers: BTreeMap::new(),
            })),
            waiting,
            share: running + waiting - (running + waiting) / 4,
        }
    }

    /// Count a request against its publisher. Anyone can open a stream, so one account
    /// leaves a quarter of the capacity to the others.
    #[cfg(feature = "app_api")]
    pub(super) fn enter(&self, publisher: &AccountId) -> Result<Place, (StatusCode, String)> {
        let mut queue = self.queue.lock();
        let count = queue.publishers.entry(publisher.clone()).or_default();
        if *count >= self.share {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                format!("this account already has {count} DA requests in progress; retry later"),
            ));
        }
        *count += 1;
        Ok(Place {
            limiter: self.clone(),
            publisher: publisher.clone(),
            restored_payload: None,
        })
    }

    /// Take a permit for a job of `account`, waiting for a bounded time.
    #[cfg(feature = "app_api")]
    pub(super) async fn acquire(
        &self,
        account: &AccountId,
        standing: Standing,
    ) -> Result<Permit, (StatusCode, String)> {
        let unavailable = |message: &str| (StatusCode::SERVICE_UNAVAILABLE, message.to_owned());
        let mut request = {
            let mut queue = self.queue.lock();
            if queue.free > 0 {
                queue.free -= 1;
                return Ok(Permit {
                    queue: Some(Arc::clone(&self.queue)),
                });
            }
            if queue.waiting() >= self.waiting && !queue.make_room(account, standing, self.waiting)
            {
                return Err(unavailable("DA ingest queue is full; retry later"));
            }
            let (sender, turn) = oneshot::channel();
            let line = if standing == Standing::New {
                &mut queue.new
            } else {
                &mut queue.known
            };
            line.push(
                account,
                Request {
                    turn: sender,
                    begun: standing == Standing::Begun,
                },
            );
            Waiting {
                queue: Arc::clone(&self.queue),
                account: account.clone(),
                turn: Some(turn),
            }
        };
        let turn = request.turn.as_mut().expect("the request is still waiting");
        tokio::time::timeout(MAX_WAIT, turn)
            .await
            .map_err(|_| unavailable("DA ingest capacity is saturated; retry later"))?
            .map_err(|_| unavailable("DA ingest queue is full; retry later"))
    }

    /// Requests that wait for a turn.
    #[cfg(all(test, feature = "app_api"))]
    pub(super) fn waiting(&self) -> usize {
        self.queue.lock().waiting()
    }

    /// Jobs that could start now.
    #[cfg(all(test, feature = "app_api"))]
    pub(super) fn free(&self) -> usize {
        self.queue.lock().free
    }
}
