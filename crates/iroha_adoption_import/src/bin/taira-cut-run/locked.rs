//! The blocks that can still bind this seat, executed before anybody signs with a new program.
//!
//! Three seats that prepared one block in one view make a Prepare certificate, and it names the
//! result of the block. A seat that has seen it is locked: it helps no other block at this height
//! unless a later certificate frees it. If the four then correct a program, that block can come
//! back. A program that gets another result for it cannot finish it. `vote` and `check` look at this
//! while the seat can still take another program: before the key is read, and before a mark names
//! the new choices.
//!
//! The certificate can also come later than this look. A seat sends its recorded Prepare votes
//! again after a restart, and a dishonest seat can keep a certificate back. So the look also takes
//! the own votes of the record. One vote alone binds nobody, so its result never refuses.
//!
//! Only another result for a certified block refuses. An executor that breaks ends the step too,
//! whatever block it was: this process cannot use it any more. The text then names the block. The
//! body can be missing here, because the other seats still have it, and a vote after the order is
//! worth more than this look. So everything else is only said. Nothing is kept of the execution.

use super::{
    Result,
    limits::{RecordPlaces, bodies},
    seat::Records,
    source::Source,
};
use iroha_adoption_import::taira_cut::AllowedTransactions;
use iroha_core::{
    state::WorldReadOnly as _,
    sumeragi::{
        bodies::{BodyLimits, FileBodyStore},
        body_read::{BodyReadPoll, BodyReader as _},
        crypto::BlsCrypto,
        driver::{
            SharedCrypto,
            traits::{Executor as _, PublicationError},
        },
        payload,
        records::SafetyRecord,
    },
};
use iroha_sumeragi::{
    api::ExecOutcome,
    availability::{AvailabilitySource, AvailableBody},
    types::Hash32,
};
use std::sync::Arc;

/// What to do after a [`Made::NotNow`]. The program itself tries only once.
const AGAIN: &str = "Start this step again until this line says Good or refuses";

/// A block that the live record of this seat names, with the result that belongs to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Bound {
    pub(super) height: u64,
    pub(super) view: u64,
    pub(super) block: [u8; 32],
    pub(super) result: [u8; 32],
    /// Three seats certified it, and this seat is locked on it. Without this it is an own vote.
    pub(super) certified: bool,
}

/// The lock of a record, then its last and its first Prepare vote. The same block with the same
/// result comes once.
pub(super) fn bound_by(record: &SafetyRecord) -> Vec<Bound> {
    let lock = record.lock.as_ref().map(|lock| Bound {
        height: lock.height,
        view: lock.view,
        block: lock.block_hash.0,
        result: lock.result.0,
        certified: true,
    });
    let first = record.first_prepare.as_ref().map(|(vote, _)| *vote);
    let votes = record.prepare.into_iter().chain(first).map(|vote| Bound {
        height: record.height,
        view: vote.view,
        block: vote.block_hash.0,
        result: vote.result.0,
        certified: false,
    });
    let mut found: Vec<Bound> = Vec::new();
    for one in lock.into_iter().chain(votes) {
        if found
            .iter()
            .all(|known| (known.block, known.result) != (one.block, one.result))
        {
            found.push(one);
        }
    }
    found
}

/// What this program made of such a block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Made {
    Executed {
        /// `None` if this program calls the block invalid.
        result: Option<[u8; 32]>,
        /// Whether the present choices or an earlier link name its transaction.
        named: bool,
    },
    /// No body of it is on this seat.
    NoBody,
    /// The body could not be read or executed here and now. That says nothing about the block.
    NotNow(String),
}

/// The seat as [`look`] needs it. A test has no State at A.
pub(super) trait Locked {
    /// The blocks of the live record, see [`bound_by`].
    fn bound(&self) -> Result<Vec<Bound>>;
    /// Height of the last block that is final and executed here.
    fn height(&self) -> Result<u64>;
    /// Execute the body of this block on the State. Nothing stays of it.
    ///
    /// # Errors
    /// The executor of this process is broken. Then it must not start either.
    fn execute(&mut self, block: &Bound) -> Result<Made>;
}

/// Execute every block that can still bind this seat, if its parent is the last final block here.
///
/// Returns what the operator reads about them, one line each.
///
/// # Errors
/// This program gets another result than the certified one, or its executor broke.
pub(super) fn look(seat: &mut impl Locked) -> Result<Vec<String>> {
    let found = match seat.bound() {
        Ok(found) => found,
        Err(error) => {
            return Ok(vec![format!(
                "NOTE: this start did not see whether the seat is locked on a block or voted for \
                 one: {error}"
            )]);
        }
    };
    let last = seat.height()?;
    let locked_in = found.iter().find(|one| one.certified).map(|one| one.view);
    let mut lines = Vec::new();
    for one in &found {
        // A block up to `last` is final here and was executed again already.
        if one.height == last + 1 {
            let made = seat.execute(one).map_err(|error| broke(one, &*error))?;
            lines.push(said(one, made, locked_in)?);
        } else if one.height > last {
            lines.push(format!(
                "NOTE: {}. The block before it is not in RUN, so nobody can try it here now",
                name(one)
            ));
        }
    }
    Ok(lines)
}

/// Block, height and result. Before the four sign a corrected program they need all three: that
/// program must get the same result.
fn name(one: &Bound) -> String {
    let (verb, which) = if one.certified {
        ("is locked on", "the certified")
    } else {
        ("voted for", "the")
    };
    format!(
        "this seat {verb} block {} at height {} with {which} result {}",
        hex::encode(one.block),
        one.height,
        hex::encode(one.result)
    )
}

/// The line about one executed block. `locked_in` is the view of the certificate on which the
/// seat is locked.
fn said(one: &Bound, made: Made, locked_in: Option<u64>) -> Result<String> {
    let name = name(one);
    Ok(match made {
        Made::Executed { result, named } if result == Some(one.result) => {
            if named {
                format!("Good: {name}, and this program gets the same one")
            } else {
                format!(
                    "NOTE: {name}, and no link of the signed choices of this seat names its \
                     transaction. So the other seats have newer choices. Stop this seat and give \
                     it the newer ones. With the present ones it stops at this block again and \
                     again"
                )
            }
        }
        Made::Executed { result, .. } if one.certified => {
            return Err(format!(
                "{name}, and this program {}. So this program must not vote here: it cannot \
                 finish this block, and every running seat learns of the lock. Then no other block \
                 can come at this height. Nothing was signed here, and no mark was changed. \
                 Normally the four validators need a program that gives the certified result, \
                 mostly the one before. If the other seats run with newer choices, take those. If \
                 no other seat names this block, as locked or as its own vote, the other three can \
                 also go on without this seat",
                got(result)
            )
            .into());
        }
        Made::Executed { result, .. } => format!(
            "NOTE: {name}, and this program {}. {}",
            got(result),
            if locked_in.is_some_and(|view| view > one.view) {
                "Three seats certified something else in a later view, so this vote is over. Go on"
            } else {
                "Compare this line on all four seats. If a second seat names the same block and \
                 the same result, a certificate for it can exist: treat it as a certified block, \
                 and use a program that gets this result. If only this seat names it, go on"
            }
        ),
        Made::NoBody if one.certified => format!(
            "NOTE: {name}, and its body is not here. The seat gets it from another seat. If no \
             seat has it, this height gets no block any more: compare this line on all four seats \
             before they go on"
        ),
        Made::NoBody => {
            format!("NOTE: {name}, and its body is not here, so this program could not try it")
        }
        Made::NotNow(reason) => {
            format!("NOTE: {name}. This program could not try it now: {reason}. {AGAIN}")
        }
    })
}

/// The executor of this process broke at this block. The other seats need the block too, so that
/// they can compare it.
fn broke(one: &Bound, error: &dyn std::error::Error) -> String {
    format!(
        "{}, and this program broke while it executed this block: {error}. It can execute nothing \
         more, so this step ends. Nothing was signed here, and no mark was changed. Start this \
         step again. If it breaks here again, compare this line on all four seats. Normally the \
         four validators then need a program that can execute this block, mostly the one before. \
         If no other seat names this block, as locked or as its own vote, the other three can \
         also go on without this seat",
        name(one)
    )
}

fn got(result: Option<[u8; 32]>) -> String {
    result.map_or_else(
        || "calls the block invalid".to_owned(),
        |result| format!("gets the result {}", hex::encode(result)),
    )
}

/// This seat with its State, its live record and the bodies beside it.
pub(super) struct Here<'a> {
    pub(super) source: &'a mut Source,
    pub(super) live: &'a RecordPlaces,
    pub(super) allowed: &'a AllowedTransactions,
}

impl Here<'_> {
    /// Read the body that this seat stored before its own Prepare, and check it completely.
    fn body(&self, block: &Bound) -> Result<Option<AvailableBody>> {
        let instance = self.source.prepared.instance();
        let root = bodies(&self.live.records)?;
        // The store would make a missing folder.
        if !root.join("bodies").join(hex::encode(instance.0)).is_dir() {
            return Ok(None);
        }
        let state = &self.source.state;
        let config = state
            .view()
            .world()
            .consensus_schedule()
            .ready(block.height)
            .and_then(|scheduled| scheduled.height_config())
            .map_err(|error| format!("the State has no committee for this height: {error}"))?;
        let source =
            AvailabilitySource::new(instance, block.height, Hash32(block.block), config)
                .map_err(|error| format!("the State has no committee for this block: {error:?}"))?;
        let crypto: SharedCrypto = Arc::new(BlsCrypto::new());
        let budget = state.ivm_execution_budget();
        let store = FileBodyStore::open(
            &root,
            &instance,
            Arc::clone(&crypto),
            BodyLimits::default(),
            budget.clone(),
        )?;
        let found = match store.begin_read(source)?.poll(&budget)? {
            BodyReadPoll::Absent => return Ok(None),
            BodyReadPoll::Pending(error) => return Err(format!("no memory for it: {error}").into()),
            BodyReadPoll::Ready(found) => found,
        };
        found
            .complete(&budget, &*crypto)
            .map(Some)
            .map_err(|(_, error)| format!("its body is not usable: {error:?}").into())
    }

    /// The body, and whether a link of the signed choices names its transaction.
    fn named_body(&self, block: &Bound) -> Result<Option<(AvailableBody, bool)>> {
        let Some(body) = self.body(block)? else {
            return Ok(None);
        };
        let proposal = payload::decode(body.payload().as_slice())
            .map_err(|error| format!("its body does not decode: {error}"))?;
        let named = self.allowed.carried_by(&proposal).is_ok();
        Ok(Some((body, named)))
    }
}

impl Locked for Here<'_> {
    fn bound(&self) -> Result<Vec<Bound>> {
        Records::open(&self.live.records, &self.live.log, &self.live.key)?.bound()
    }

    fn height(&self) -> Result<u64> {
        Ok(u64::try_from(self.source.state.view().height())?)
    }

    fn execute(&mut self, block: &Bound) -> Result<Made> {
        let (body, named) = match self.named_body(block) {
            Ok(Some(found)) => found,
            Ok(None) => return Ok(Made::NoBody),
            Err(error) => return Ok(Made::NotNow(error.to_string())),
        };
        let executor = self.source.prepared.executor();
        // The block has a certificate or can get one, so its time is not compared with the clock.
        let outcome = executor.execute(&body, &Hash32(block.block), true);
        executor.discard(block.height, &[]);
        let executed = |result| Made::Executed { result, named };
        Ok(match outcome {
            Ok(Some(ExecOutcome::Valid { result, .. })) => executed(Some(result.0)),
            Ok(Some(ExecOutcome::Invalid)) => executed(None),
            Ok(Some(ExecOutcome::Failed(reason))) => Made::NotNow(reason),
            Ok(Some(ExecOutcome::Cancelled) | None) => {
                Made::NotNow("the State does not stand at its parent".to_owned())
            }
            Err(error @ (PublicationError::Retryable(_) | PublicationError::Deferred(_))) => {
                Made::NotNow(error.to_string())
            }
            // [`look`] names the block.
            Err(error) => return Err(error.to_string().into()),
        })
    }
}

/// [`look`] for the running program. The lines differ between the seats, so they go to standard
/// error.
pub(super) fn look_here(
    source: &mut Source,
    live: &RecordPlaces,
    allowed: &AllowedTransactions,
) -> Result<()> {
    for line in look(&mut Here {
        source,
        live,
        allowed,
    })? {
        diagnostic!("{line}.");
    }
    Ok(())
}
