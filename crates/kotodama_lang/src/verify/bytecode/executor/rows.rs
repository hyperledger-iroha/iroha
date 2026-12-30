//! A scheduling hint for private list producers with several early exits.
//! Run each branch all the way to the common instruction. Failed guards,
//! arithmetic checks and other continuations stay on their original paths.

use super::{Executor, FormulaId, Op, Path, State, Word};
use std::collections::BTreeMap;

impl Executor<'_, '_> {
    /// Multiple out-of-line break blocks can jump back to the same
    /// continuation. Pick only one meeting per execution. The target may
    /// be arbitrary. Reaching it conveys no fact about outcomes or bounds.
    pub(super) fn row_meetings(&self) -> BTreeMap<usize, usize> {
        let mut counts = BTreeMap::new();
        if self.machine.track_rows {
            for (pc, op) in self.image.code.iter().enumerate() {
                if let Op::Jump {
                    link: 0,
                    target: Some(t),
                } = op
                    && *t < pc
                    && pc - *t <= 2048
                    && *t > 0
                    && !matches!(
                        self.image.code[*t - 1],
                        Op::JumpRegister { .. } | Op::Jump { link: 0, .. }
                    )
                {
                    *counts.entry(*t).or_default() += 1;
                }
            }
            counts.retain(|_, n| *n >= 3);
        }
        counts
    }

    /// Combine the deepest complementary siblings first. A failed
    /// attempt leaves both original paths available for ordinary replay.
    pub(super) fn gather_rows(&mut self, mut paths: Vec<Path>, waiting: &mut Vec<(Path, bool)>) {
        while !paths.is_empty() {
            paths.sort_by_key(|p| p.forks.len());
            let a = paths.pop().expect("nonempty");
            let sibling = paths
                .iter()
                .enumerate()
                .filter_map(|(i, b)| {
                    let pos = a.forks.iter().zip(&b.forks).position(|(x, y)| x != y)?;
                    (self.machine.arena.not(a.forks[pos]) == b.forks[pos]).then_some((pos, i))
                })
                .max();
            if let Some((pos, i)) = sibling
                && let Some(merged) = self.join_rows(&a, &paths[i], pos)
            {
                paths[i] = merged;
            } else {
                waiting.push((a, false));
            }
        }
    }

    pub(super) fn join_rows(&mut self, left: &Path, right: &Path, pos: usize) -> Option<Path> {
        // Extra allocations remain disjoint from the shorter arm. The
        // common prefix must agree at every address except for validated
        // private lists. No unselected pointer is observed by join_word.
        let (a, b) = if left.regions.len() <= right.regions.len() {
            (left, right)
        } else {
            (right, left)
        };
        let yes: FormulaId = *a.forks.get(pos)?;
        let no = self.machine.arena.not(yes);
        let idx = a
            .state
            .path
            .iter()
            .zip(&b.state.path)
            .position(|(x, y)| x != y)?;
        if a.at != b.at
            || a.forks.get(..pos) != b.forks.get(..pos)
            || b.forks.get(pos) != Some(&no)
            || a.state.path[idx] != yes
            || b.state.path[idx] != no
            || a.present != b.present
            || a.pending_query != b.pending_query
            || a.state.durable != b.state.durable
            || a.state.handles != b.state.handles
            || a.state.lists != b.state.lists
        {
            return None;
        }
        let common = a
            .state
            .commit
            .iter()
            .zip(&b.state.commit)
            .take_while(|(x, y)| x == y)
            .count();
        let (mut a, mut b) = (a.clone(), b.clone());
        // A spill initialized in only one arm remains unreadable. Higher
        // frames and protected tables have to match exactly.
        let (left, right) = (
            &mut a.frames.last_mut()?.words,
            &mut b.frames.last_mut()?.words,
        );
        for offset in left.keys() {
            right.entry(*offset).or_insert(Word::MaybeUnset);
        }
        for offset in right.keys() {
            left.entry(*offset).or_insert(Word::MaybeUnset);
        }
        self.join_frame(yes, no, &mut a, &mut b)?;
        self.merge_shape(&a.regions, &a, &mut b, yes, false)?;
        b.state = State::merge(
            &mut self.machine.arena,
            yes,
            (idx, common),
            &a.state,
            &b.state,
        )
        .ok()?;
        self.join_registers(yes, no, a.registers, &mut b.registers);
        b.forks.truncate(pos);
        b.replay_at = a.replay_at.min(b.replay_at);
        Some(b)
    }
}
