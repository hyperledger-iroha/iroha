//! Reads of certified blocks and of the World that go on when the node is busy (`specs/sccp.md` §7).
//!
//! A node that answers 429, 500 or 503 can often answer the same question a moment later, so a
//! command asks again, for a limited time. Only reads come here: nothing in this module ever sends
//! a transaction.

use eyre::{Result, eyre};
use iroha::{
    Error,
    client::{CapabilityProbeError, Client, NativeReadHttpError},
    data_model::{block::consensus::SumeragiRootScope, sumeragi_finality::SumeragiFinalityProof},
};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use std::{
    collections::VecDeque,
    num::NonZeroU64,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use url::{Host, Url};

/// So long a command waits for one answer: in requests that end in a refusal, and in the pauses
/// after them.
pub(super) const PATIENCE: Duration = Duration::from_secs(120);
/// So long it waits for a single block.
const SHORT_PATIENCE: Duration = Duration::from_secs(30);
/// All of this in one walk over the blocks together. Many commands that share a node all get on,
/// but slowly, so each answer renews the patience for the next one, and this is the end of it.
const WHOLE_PATIENCE: Duration = Duration::from_secs(1_800);
/// The pauses double from the first to the longest one, unless the node names one. Each becomes up
/// to twice as long, see [`spread`].
const FIRST_PAUSE: Duration = Duration::from_millis(200);
const LONGEST_PAUSE: Duration = Duration::from_secs(1);

/// Most blocks in one answer, a limit of the node.
const MOST_BLOCKS: u64 = 64;
/// A question for many blocks starts so long after the last one, and a little later, so that two
/// of them do not come too close to each other when the way of the first one takes longer.
const PACE: Duration = Duration::from_secs(2);
/// So few blocks are here sooner one by one than after a break of [`PACE`].
const FEW_BLOCKS: u64 = 8;

/// The node refused a read until the patience of the command ended. The text names the pause that
/// the node asks for, if it asks for one.
#[derive(Debug, thiserror::Error)]
#[error(
    "the Taira node is busy and refused this read again and again{0}. This is no fault of the \
     account or of the command: run the same command again later"
)]
pub(super) struct Busy(String);

impl Busy {
    fn new(pause: Option<Duration>) -> Self {
        Self(pause.map_or_else(String::new, |pause| {
            format!(" and asks for a pause of {} s", pause.as_secs())
        }))
    }
}

/// The status of a refusal, and the pause that the node asks for.
fn refusal(error: &eyre::Report) -> Option<(u16, Option<Duration>)> {
    Some(
        if let Some(error) = error.downcast_ref::<NativeReadHttpError>() {
            (error.status(), None)
        } else if let Some(error) = error.downcast_ref::<CapabilityProbeError>() {
            // The first question of every client is which node this is.
            let status = number_after(error.details(), "node capabilities: ")?;
            (u16::try_from(status).ok()?, None)
        } else {
            match error.downcast_ref::<Error>()? {
                // Of a refused certificate the client keeps only the text that it makes itself:
                // `<operation>; status: 503 …; response body: …; retry_after_seconds=1`.
                Error::Decode { details, .. } => (
                    u16::try_from(number_after(details, "; status: ")?).ok()?,
                    number_after(details, "; retry_after_seconds=").map(Duration::from_secs),
                ),
                error => (error.http_status()?, error.retry_after()),
            }
        },
    )
}

/// The refusal of a node that only could not answer now.
fn refused_for_now(error: &eyre::Report) -> Option<(u16, Option<Duration>)> {
    refusal(error).filter(|(status, _)| matches!(status, 429 | 500 | 503))
}

/// Whether the node does not answer such a question at all.
fn refused_for_good(error: &eyre::Report) -> bool {
    refusal(error).is_some_and(|(status, _)| matches!(status, 400..=499) && status != 429)
}

fn number_after(text: &str, name: &str) -> Option<u64> {
    let (_, rest) = text.split_once(name)?;
    let end = rest
        .find(|letter: char| !letter.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// The time, and the way to let it pass. Tests have one that does not really wait.
#[derive(Clone, Copy, Debug)]
struct Clock {
    now: fn() -> Instant,
    sleep: fn(Duration),
}

const CLOCK: Clock = Clock {
    now: Instant::now,
    sleep: std::thread::sleep,
};

/// How long a command still goes on asking.
#[derive(Debug)]
pub(super) struct Patience {
    limit: Duration,
    left: Duration,
    whole: Duration,
    pause: Duration,
    /// How long the last request took.
    took: Duration,
    clock: Clock,
}

impl Patience {
    pub fn new(limit: Duration) -> Self {
        Self {
            limit,
            left: limit,
            whole: WHOLE_PATIENCE,
            pause: FIRST_PAUSE,
            took: Duration::ZERO,
            clock: CLOCK,
        }
    }

    /// Ask once.
    fn time<T>(&mut self, ask: impl FnOnce() -> Result<T>) -> Result<T> {
        let begun = (self.clock.now)();
        let answer = ask();
        self.took = (self.clock.now)() - begun;
        answer
    }

    /// Wait before the same question is asked again. An error that another try cannot change, or
    /// one after the end of the patience, comes back.
    fn wait(&mut self, error: eyre::Report) -> Result<()> {
        let Some((status, named)) = refused_for_now(&error) else {
            return Err(error);
        };
        let pause = match named {
            Some(named) => named.saturating_add(spread(FIRST_PAUSE)),
            // Too many are reading, and the client does not always tell for how long to stop.
            None if status == 429 => spread(LONGEST_PAUSE),
            None => spread(self.pause),
        };
        // A node that is slow to refuse uses up the patience too.
        let spent = std::mem::take(&mut self.took) + pause;
        let left = self
            .left
            .checked_sub(spent)
            .zip(self.whole.checked_sub(spent));
        let Some((left, whole)) = left else {
            return Err(error.wrap_err(Busy::new(named)));
        };
        (self.left, self.whole) = (left, whole);
        self.pause = (self.pause * 2).min(LONGEST_PAUSE);
        (self.clock.sleep)(pause);
        Ok(())
    }

    fn answered(&mut self) {
        self.left = self.limit;
        self.pause = FIRST_PAUSE;
    }

    /// Ask until there is an answer or a refusal for good. `ask` must be a read.
    pub fn read<T>(&mut self, mut ask: impl FnMut() -> Result<T>) -> Result<T> {
        loop {
            match self.time(&mut ask) {
                Ok(answer) => {
                    self.answered();
                    return Ok(answer);
                }
                Err(error) => self.wait(error)?,
            }
        }
    }
}

/// Up to twice as long, so that a command does not keep step with the node or with other commands.
fn spread(pause: Duration) -> Duration {
    let mut share = [0];
    // Without randomness the pause is only less spread.
    let _ = SysRng.try_fill_bytes(&mut share);
    pause + pause * u32::from(share[0]) / 255
}

/// The time from which the next question for many blocks may start.
type Turn = Mutex<Option<Instant>>;

/// Questions for many blocks at a steady pace, which leaves room for other commands.
///
/// A node on this computer serves no strangers and is asked without a break.
#[derive(Debug)]
struct Pace(Option<&'static Turn>);

impl Pace {
    /// All walks of this process share one turn.
    fn of(node: &Url) -> Self {
        static TURN: Turn = Mutex::new(None);
        let here = match node.host() {
            Some(Host::Domain(name)) => name == "localhost",
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        };
        Self((!here).then_some(&TURN))
    }

    fn turn(&self) -> Option<MutexGuard<'static, Option<Instant>>> {
        self.0
            .map(|turn| turn.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Whether a question may start now.
    fn is_free(&self, clock: Clock) -> bool {
        let next = self.turn().and_then(|turn| *turn);
        next.is_none_or(|next| next <= (clock.now)())
    }

    /// Wait for the turn, and give the next one.
    fn wait(&self, clock: Clock) {
        let Some(mut turn) = self.turn() else {
            return;
        };
        let now = (clock.now)();
        let start = turn.map_or(now, |next| next.max(now));
        *turn = Some(start + PACE + spread(PACE / 20));
        drop(turn);
        (clock.sleep)(start - now);
    }

    /// The node refused the last question, and a pause takes the place of the break.
    fn give_back(&self) {
        if let Some(mut turn) = self.turn() {
            *turn = None;
        }
    }
}

/// The certificate of one block.
pub(super) fn certificate(
    client: &Client,
    height: NonZeroU64,
    scope: SumeragiRootScope,
) -> Result<SumeragiFinalityProof> {
    Patience::new(SHORT_PATIENCE).read(|| client.get_sumeragi_finality_proof(height, scope))
}

/// Certificates of blocks up to `end`, read ahead in few questions and at a steady [`Pace`].
///
/// This saves only the way to the node. Each certificate is given out alone, and the verifier of
/// the caller checks it like one that was asked for alone. Only a walk reads ahead: the first
/// block, and one that does not follow the block before it, comes alone.
pub(super) struct Certificates<A> {
    ask: A,
    end: u64,
    /// The block after the last one that was given out.
    next: Option<u64>,
    ready: VecDeque<SumeragiFinalityProof>,
    /// Blocks in the next question, and the most that the node seems to answer.
    blocks: u64,
    most: u64,
    pace: Pace,
    patience: Patience,
}

/// Read certificates up to `end` from the node of `client`.
pub(super) fn certificates(
    client: Client,
    scope: SumeragiRootScope,
    end: u64,
) -> Certificates<impl FnMut(NonZeroU64, NonZeroU64) -> Result<Vec<SumeragiFinalityProof>>> {
    let pace = Pace::of(client.endpoint());
    let walk = Certificates::new(end, move |from, to| {
        if from == to {
            return Ok(vec![client.get_sumeragi_finality_proof(from, scope)?]);
        }
        client.get_sumeragi_finality_interval(from, to, scope)
    });
    Certificates { pace, ..walk }
}

impl<A> Certificates<A>
where
    A: FnMut(NonZeroU64, NonZeroU64) -> Result<Vec<SumeragiFinalityProof>>,
{
    /// `ask` reads all blocks from the first to the second height, and sends nothing.
    pub fn new(end: u64, ask: A) -> Self {
        Self {
            ask,
            end,
            next: None,
            ready: VecDeque::new(),
            blocks: MOST_BLOCKS,
            most: MOST_BLOCKS,
            pace: Pace(None),
            patience: Patience::new(PATIENCE),
        }
    }

    pub fn read(&mut self, height: NonZeroU64) -> Result<SumeragiFinalityProof> {
        let walks = self.next.replace(height.get().saturating_add(1)) == Some(height.get());
        if !walks {
            self.ready.clear();
        }
        if let Some(proof) = self.ready.pop_front() {
            return Ok(proof);
        }
        let left = self.end.saturating_sub(height.get()).saturating_add(1);
        let clock = self.patience.clock;
        let mut alone = !walks || (left <= FEW_BLOCKS && !self.pace.is_free(clock));
        loop {
            let blocks = if alone { 1 } else { self.blocks.min(left) };
            if blocks > 1 {
                self.pace.wait(clock);
            }
            let to = height.saturating_add(blocks - 1);
            let error = match self.patience.time(|| (self.ask)(height, to)) {
                Ok(proofs) => {
                    self.patience.answered();
                    if !alone {
                        self.blocks = (self.blocks * 2).min(self.most);
                    }
                    self.ready = proofs.into();
                    return self
                        .ready
                        .pop_front()
                        .ok_or_else(|| eyre!("the endpoint served no block {height}"));
                }
                Err(error) => error,
            };
            match refused_for_now(&error) {
                // Too many are reading, and shorter questions would only be more of them. The same
                // one comes again.
                Some((429, _)) => {
                    if blocks > 1 {
                        self.pace.give_back();
                    }
                }
                // A shorter answer is less work for the node.
                Some(_) if !alone => self.blocks = (blocks / 2).max(1),
                // One block alone shows whether the node answers at all. If it does, then it was
                // the length of the answer, or a server in between does not know this address.
                None if blocks > 1 => {
                    self.most = if refused_for_good(&error) {
                        1
                    } else {
                        blocks / 2
                    };
                    self.blocks = self.most;
                    alone = true;
                    continue;
                }
                _ => {}
            }
            self.patience.wait(error)?;
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
