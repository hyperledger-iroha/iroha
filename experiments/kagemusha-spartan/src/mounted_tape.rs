//! An installed program's matrix tape, which leaves memory while it is not
//! evaluated.
//!
//! A verifier-only program is its tape: for the five wallet kinds on both
//! curves, 8.26 million instructions of eight bytes each, 66 MB that every
//! proof of the process used to carry from its first allocation to its
//! last. A native operation evaluates the tapes while it wires its circuits
//! (the masked accumulator fold reads every kind) and when it verifies its
//! output, and at no point in between, which is where its memory peaks.
//!
//! [`Mounted::unmount`] drops a tape's register instructions.
//! [`Mounted::try_tape`] gives the tape, deriving the register instructions
//! again first when they are out. They are derived as installation derived
//! them, from the same bytes: the program's own instruction planes, kept
//! compressed from installation on (under a megabyte per million
//! instructions, with zstd's frame checksum). Every restore is compared
//! with a digest of the installed register instructions taken at
//! installation: a restore that differs, or that cannot get its memory, is
//! refused with its reason and leaves the tape out, to be restored by a
//! later call. No evaluation ever runs on anything but the installed tape.
//! A program whose instructions cannot be kept that way stays mounted.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use super::{RegisterInstructions, Regs, Slot, Tape, program_artifact};
use crate::fs::Scalar;

/// Why an installed tape could not be restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Restore {
    /// The restore's buffers could not be allocated.
    Memory,
    /// The stored instructions no longer give the installed ones.
    Corrupted,
}

impl Restore {
    pub(crate) fn reason(self) -> &'static str {
        match self {
            Restore::Memory => "no memory to restore an installed program",
            Restore::Corrupted => "an installed program's stored instructions are corrupted",
        }
    }
}

/// A tape's instructions out of memory, with what else rebuilds it.
struct Stored<F> {
    /// The instruction planes, compressed, and their length.
    frame: Box<[u8]>,
    plane_bytes: usize,
    /// A digest of the installed register instructions.
    registers: [u8; 32],
    inputs: usize,
    pool: Vec<F>,
    out: [Slot; 3],
    muls: usize,
    scales: usize,
}

/// A digest of register instructions in their packed form (none for the
/// wide form, which no installed wallet program has).
fn registers_digest(regs: &Regs) -> Option<[u8; 32]> {
    let RegisterInstructions::Packed(words) = &regs.ops else {
        return None;
    };
    let mut hasher = blake3::Hasher::new();
    hasher.update(&(regs.count as u64).to_le_bytes());
    hasher.update(&(regs.inputs.len() as u64).to_le_bytes());
    for slot in regs.inputs.iter().chain(&regs.out) {
        hasher.update(&slot.to_le_bytes());
    }
    let mut bytes = [0u8; 8 << 10];
    for chunk in words.chunks(bytes.len() / 8) {
        for (word, bytes) in chunk.iter().zip(bytes.chunks_exact_mut(8)) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        hasher.update(&bytes[..8 * chunk.len()]);
    }
    Some(*hasher.finalize().as_bytes())
}

impl<F: Scalar> Stored<F> {
    fn tape(&self) -> Result<Tape<F>, Restore> {
        let regs = program_artifact::restore_instructions(
            &self.frame,
            self.plane_bytes,
            self.inputs,
            self.pool.len(),
            self.out,
        )?;
        if registers_digest(&regs) != Some(self.registers) {
            return Err(Restore::Corrupted);
        }
        Ok(Tape {
            inputs: self.inputs,
            pool: self.pool.clone(),
            word_scales: OnceLock::new(),
            out: self.out,
            muls: self.muls,
            scales: self.scales,
            regs,
        })
    }
}

pub(super) struct Mounted<F> {
    tape: RwLock<Option<Arc<Tape<F>>>>,
    /// What restores the tape; none for a tape that stays mounted.
    stored: Option<Stored<F>>,
    /// Restores so far (measurement).
    restored: AtomicUsize,
    /// A test's order to refuse restores: 1 for want of memory, 2 as
    /// corrupted ([`Mounted::refuse_restores`]).
    #[cfg(test)]
    refuse: AtomicUsize,
}

impl<F: Scalar> Mounted<F> {
    /// The tape of a program being installed, and the stored form and
    /// length of the instruction planes its register instructions were just
    /// derived from ([`program_artifact::store_planes`]).
    pub(super) fn new(tape: Tape<F>, planes: Option<(Box<[u8]>, usize)>) -> Self {
        let stored =
            registers_digest(&tape.regs)
                .zip(planes)
                .map(|(registers, (frame, plane_bytes))| Stored {
                    frame,
                    plane_bytes,
                    registers,
                    inputs: tape.inputs,
                    pool: tape.pool.clone(),
                    out: tape.out,
                    muls: tape.muls,
                    scales: tape.scales,
                });
        Mounted {
            tape: RwLock::new(Some(Arc::new(tape))),
            stored,
            restored: AtomicUsize::new(0),
            #[cfg(test)]
            refuse: AtomicUsize::new(0),
        }
    }

    /// The tape if it is in memory now.
    pub(super) fn resident(&self) -> Option<Arc<Tape<F>>> {
        self.tape
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The installed tape, restored first if it is out of memory.
    pub(super) fn try_tape(&self) -> Result<Arc<Tape<F>>, Restore> {
        if let Some(tape) = self.resident() {
            return Ok(tape);
        }
        let mut slot = self.tape.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(tape) = slot.as_ref() {
            return Ok(tape.clone());
        }
        #[cfg(test)]
        match self.refuse.load(Ordering::Relaxed) {
            1 => return Err(Restore::Memory),
            2 => return Err(Restore::Corrupted),
            _ => {}
        }
        // (Only a tape with a stored form is ever unmounted.)
        let stored = self.stored.as_ref().ok_or(Restore::Corrupted)?;
        let tape = Arc::new(stored.tape()?);
        self.restored.fetch_add(1, Ordering::Relaxed);
        *slot = Some(tape.clone());
        Ok(tape)
    }

    /// Drops the tape's register instructions until it is next used. A
    /// caller evaluating the tape keeps its own reference: the instructions
    /// are freed when the last one is done.
    pub(super) fn unmount(&self) {
        if self.stored.is_some() {
            *self.tape.write().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }

    /// Bytes of the stored form, and restores so far.
    pub(super) fn stored_bytes(&self) -> (usize, usize) {
        (
            self.stored.as_ref().map_or(0, |stored| stored.frame.len()),
            self.restored.load(Ordering::Relaxed),
        )
    }

    /// Damage the stored form (tests of a refused restore): 0 a byte of the
    /// compressed frame, 1 the digest of the installed instructions, 2 the
    /// recorded length of the planes. Calling it again with the same choice
    /// undoes it.
    #[cfg(test)]
    pub(super) fn damage_stored(&mut self, what: usize) -> bool {
        let Some(stored) = &mut self.stored else {
            return false;
        };
        match what {
            0 => {
                let middle = stored.frame.len() / 2;
                stored.frame[middle] ^= 0x40;
            }
            1 => stored.registers[0] ^= 1,
            _ => stored.plane_bytes ^= 16,
        }
        true
    }

    /// Have every restore refused from now on (1 for want of memory, 2 as
    /// corrupted), or (0) restore again: what a restore that fails for
    /// either reason looks like to the engine, on a shared installation.
    #[cfg(test)]
    pub(super) fn refuse_restores(&self, how: usize) {
        self.refuse.store(how, Ordering::Relaxed);
    }
}
