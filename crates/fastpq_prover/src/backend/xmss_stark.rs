//! Development relation for leanXMSS-160 over a binary Keccak trace.
//!
//! Each vote occupies 160 local slots. Slot 0 hashes the signed message,
//! 1–80 hold the active WOTS+C steps in arbitrary order, 81–93 absorb their
//! endpoints, and 94–125 hold the vote's prefix of the shared XMSS path.
//! Slot 126 is auxiliary.
//! Slots 127–140 authenticate the public vote and 141–148 hold the 80
//! signature openings. The remaining slots are unused.
//!
//! The caller validates the roster and reserved indices and binds the count
//! and root of the ordered (key, message, reserved index, path metadata)
//! tree to the proof transcript. The proof kernel separately checks the
//! Keccak permutations, target sum, auxiliary bit selectors and metadata.
//! It routes WOTS+C values and links both children at shared XMSS parents.

const MAX_VOTES: usize = 21 * 256;
const FRAME: &[u8; 20] = b"\x00\x12leanXMSS:160-v1\0\0\0";
const CHAINS: usize = 80;
const ACTIVE_STEPS: usize = 3 * CHAINS - 160; // WOTS+C target sum
const HEIGHT: usize = 32;

const LEAF: usize = 1 + ACTIVE_STEPS;
const TREE: usize = LEAF + 13;
const PUBLIC: usize = TREE + HEIGHT + 1;

// All state offsets below count little-endian 16-bit words.
const STATE: usize = 100;
const RATE: usize = 68;
const PREFIX: usize = 21;
const DIGEST: usize = 10;
const LEAF_WORDS: usize = PREFIX + CHAINS * DIGEST;

/// Selector for one equation or routing projection within a vote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XmssGate {
    /// Apply the equation unconditionally.
    Always,
    /// Expose one absorbed WOTS+C endpoint word to the routing check.
    /// The arguments are the chain (0..80) and word within its digest (0..10).
    /// XORing the terms removes the previous sponge state, if present.
    Endpoint(usize, usize),
    /// Apply if this vote owns the parent at this zero-based level.
    Parent(usize),
    /// Expose a raw right-child input to the shared-path routing check.
    /// The arguments are the zero-based level and digest word.
    Branch(usize, usize),
    /// Expose a raw parent output to the shared-path routing check.
    /// The arguments are the zero-based level and digest word.
    Exit(usize, usize),
    /// For an owned parent, link the preceding result to the child selected
    /// by the given bit of the XMSS leaf index.
    /// Bit zero is the least significant bit, false selects the left child.
    LeafSide(usize, bool),
    /// Apply if the given bit of the vote ordinal matches the side, LSB first.
    VoteSide(usize, bool),
    /// For an owned parent, XOR in one word of the XMSS index shifted right by
    /// the first argument (1–32). The second selects bytes 0–1 or 2–3 of
    /// that big-endian integer, read as a little-endian state word.
    Shifted(usize, usize),
}

/// One XOR expression over 16-bit words. Endpoint, branch and exit projections
/// supply words to the routing checks. For selected equations, the terms XOR
/// the constant and any shifted index word must sum to zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XmssWire {
    /// Each term is (output flag, slot, word). False reads the input state,
    /// true the output. Absent terms are zero.
    pub terms: [Option<(bool, usize, usize)>; 3],
    /// Public constant in Keccak byte order.
    pub constant: u16,
    /// Application rule, routing coordinate or additional index term.
    pub gate: XmssGate,
}

/// Public wiring shared by the prover and verifier of one ordered vote batch.
#[derive(Clone, Copy, Debug)]
pub struct XmssRelation {
    root: [u8; 32],
    depth: usize,
}

impl XmssRelation {
    /// Bind the root of the public vote tree and derive its depth. Reject
    /// empty batches and batches exceeding 256 quorums of 21 votes.
    pub fn new(count: usize, root: [u8; 32]) -> Option<Self> {
        if !(1..=MAX_VOTES).contains(&count) {
            return None;
        }
        Some(Self {
            root,
            depth: count.next_power_of_two().ilog2() as usize,
        })
    }

    /// Emit the fixed schedule once for all votes. No witness or per-vote
    /// allocation is needed. The maximum depth emits fewer than 2^14 words.
    pub fn visit(&self, visitor: impl FnMut(XmssWire)) {
        let mut emit = Emitter(visitor);
        // Slot 0 absorbs R || P || root || FRAME || message || BE32(index).
        // R is the private randomizer. Slot 127 binds all other variable words.
        for (i, pair) in FRAME.as_chunks::<2>().0.iter().enumerate() {
            emit.fixed(0, 30 + i, u16::from_le_bytes(*pair));
        }
        emit.pad(0, 62, None);

        // The routing check supplies each step's address and input digest.
        for row in 1..LEAF {
            emit.prefix(row, Address::Chain);
            emit.pad(row, PREFIX + DIGEST, None);
        }

        // The routing check matches each endpoint to its final step or to
        // the opening itself for digit 3. A digest may span two rate blocks.
        emit.prefix(LEAF, Address::Leaf);
        for pos in PREFIX..LEAF_WORDS {
            let chain = (pos - PREFIX) / DIGEST;
            let word = (pos - PREFIX) % DIGEST;
            let row = LEAF + pos / RATE;
            let dst = pos % RATE;
            (emit.0)(XmssWire {
                terms: [
                    Some((false, row, dst)),
                    (row != LEAF).then_some((true, row - 1, dst)),
                    None,
                ],
                constant: 0,
                gate: XmssGate::Endpoint(chain, word),
            });
        }
        for row in LEAF..TREE {
            let end = if row + 1 == TREE {
                LEAF_WORDS % RATE
            } else {
                RATE
            };
            emit.pad(row, end, (row != LEAF).then_some(row - 1));
        }

        // Each vote owns a prefix of its authentication path. A merge
        // connects one vote's last output to the right input of the owner
        // on the left. Its primary child is already linked by LeafSide.
        // Only the vote owning the final parent compares it to the root.
        for bit in 0..HEIGHT {
            let row = TREE + bit;
            emit.prefix(row, Address::Parent(bit + 1));
            emit.child(row, PREFIX, DIGEST, XmssGate::LeafSide(bit, false));
            emit.child(row, PREFIX + DIGEST, DIGEST, XmssGate::LeafSide(bit, true));
            emit.pad(row, PREFIX + 2 * DIGEST, None);
            for word in 0..DIGEST {
                for (gate, output, offset) in [
                    (XmssGate::Branch(bit, word), false, PREFIX + DIGEST),
                    (XmssGate::Exit(bit, word), true, 0),
                ] {
                    (emit.0)(XmssWire {
                        terms: [Some((output, row, offset + word)), None, None],
                        constant: 0,
                        gate,
                    });
                }
            }
        }
        for word in 0..DIGEST {
            (emit.0)(XmssWire {
                terms: [
                    Some((true, TREE + HEIGHT - 1, word)),
                    Some((false, 0, 20 + word)),
                    None,
                ],
                constant: 0,
                gate: XmssGate::Parent(HEIGHT - 1),
            });
        }

        // Public leaf: 00 00 || key || message || BE32(index) || metadata.
        // The shared-path kernel consumes the 24 bytes at offsets 86..110.
        emit.fixed(PUBLIC, 0, 0);
        for (dst, source) in (10..30).chain(40..62).enumerate() {
            emit.copy_input(PUBLIC, dst + 1, source);
        }
        emit.pad(PUBLIC, 55, None);
        // Public parent: 01 00 || left || right. Both children are 32 bytes.
        for bit in 0..self.depth {
            let row = PUBLIC + bit + 1;
            emit.fixed(row, 0, 1);
            emit.child(row, 1, 16, XmssGate::VoteSide(bit, false));
            emit.child(row, 17, 16, XmssGate::VoteSide(bit, true));
            emit.pad(row, 33, None);
        }
        for (word, pair) in self.root.as_chunks::<2>().0.iter().enumerate() {
            (emit.0)(XmssWire {
                terms: [Some((true, PUBLIC + self.depth, word)), None, None],
                constant: u16::from_le_bytes(*pair),
                gate: XmssGate::Always,
            });
        }
    }
}

#[derive(Clone, Copy)]
enum Address {
    Chain,
    Leaf,
    Parent(usize),
}

struct Emitter<F>(F);

// Only the prefix and padding of an owned XMSS parent are required.
fn linear_gate(row: usize) -> XmssGate {
    if (TREE..TREE + HEIGHT).contains(&row) {
        XmssGate::Parent(row - TREE)
    } else {
        XmssGate::Always
    }
}

impl<F: FnMut(XmssWire)> Emitter<F> {
    fn fixed(&mut self, row: usize, word: usize, constant: u16) {
        (self.0)(XmssWire {
            terms: [Some((false, row, word)), None, None],
            constant,
            gate: linear_gate(row),
        });
    }

    fn copy_input(&mut self, row: usize, word: usize, source: usize) {
        (self.0)(XmssWire {
            terms: [Some((false, row, word)), Some((false, 0, source)), None],
            constant: 0,
            gate: linear_gate(row),
        });
    }

    // P || ADRSc, with zero layer and tree. All integers in the FIPS 205
    // address are big-endian. The chain, step and height fit in one byte.
    fn prefix(&mut self, row: usize, address: Address) {
        for word in 0..10 {
            self.copy_input(row, word, 10 + word);
        }
        for word in 10..14 {
            self.fixed(row, word, 0);
        }
        let kind = match address {
            Address::Chain => 0,
            Address::Leaf => 1,
            Address::Parent(_) => 2,
        };
        self.fixed(row, 14, kind << 8);
        for i in 0..2 {
            if matches!(address, Address::Parent(_)) {
                self.fixed(row, 15 + i, 0);
            } else {
                self.copy_input(row, 15 + i, 60 + i);
            }
        }
        self.fixed(row, 17, 0);
        if let Address::Parent(height) = address {
            self.fixed(row, 18, (height as u16) << 8);
            for i in 0..2 {
                (self.0)(XmssWire {
                    terms: [Some((false, row, 19 + i)), None, None],
                    constant: 0,
                    gate: XmssGate::Shifted(height, i),
                });
            }
        } else {
            self.fixed(row, 19, 0);
            // For chain steps the kernel constrains words 18 and 20,
            // including the unused bits surrounding the 7-bit chain ID
            // at byte 37 and the 2-bit step number at byte 41.
            if matches!(address, Address::Leaf) {
                self.fixed(row, 18, 0);
                self.fixed(row, 20, 0);
            }
        }
    }

    fn child(&mut self, row: usize, offset: usize, len: usize, gate: XmssGate) {
        for i in 0..len {
            (self.0)(XmssWire {
                terms: [
                    Some((false, row, offset + i)),
                    Some((true, row - 1, i)),
                    None,
                ],
                constant: 0,
                gate,
            });
        }
    }

    // For a full rate block only capacity is wired. The final block uses
    // Keccak's original suffix 0x01 and terminal bit at byte 135.
    fn pad(&mut self, row: usize, end: usize, carry: Option<usize>) {
        for word in end..STATE {
            let first = u16::from(word == end && end < RATE);
            let last = u16::from(word == RATE - 1) << 15;
            (self.0)(XmssWire {
                terms: [
                    Some((false, row, word)),
                    carry.map(|r| (true, r, word)),
                    None,
                ],
                constant: first | last,
                gate: linear_gate(row),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_and_public_root_bind_the_batch() {
        assert!(XmssRelation::new(0, [0; 32]).is_none());
        assert!(XmssRelation::new(MAX_VOTES + 1, [0; 32]).is_none());
        let root = std::array::from_fn(|i| i as u8);
        for (count, depth) in [(1, 0), (2, 1), (3, 2), (4096, 12), (5376, 13)] {
            let relation = XmssRelation::new(count, root).unwrap();
            let mut n = 0;
            let mut checked = 0;
            relation.visit(|wire| {
                n += 1;
                if let [Some((true, row, word)), None, None] = wire.terms
                    && wire.gate == XmssGate::Always
                {
                    assert_eq!((row, word), (127 + depth, checked));
                    assert_eq!(
                        wire.constant.to_le_bytes(),
                        [root[2 * word], root[2 * word + 1]]
                    );
                    checked += 1;
                }
            });
            assert_eq!(checked, 16);
            assert_eq!(n, 12_342 + 100 * depth);
            assert!(n <= 1 << 14);
        }
    }

    #[test]
    fn packed_layout_delegates_step_addresses_and_payloads_to_the_kernel() {
        let relation = XmssRelation::new(MAX_VOTES, [0; 32]).unwrap();
        let mut rows = vec![[None; STATE]; 160];
        let mut roots = 0;
        relation.visit(|wire| {
            if matches!(wire.gate, XmssGate::Branch(..) | XmssGate::Exit(..)) {
                return;
            }
            let Some((output, row, word)) = wire.terms[0] else {
                panic!("empty constraint");
            };
            if output {
                if row == 125 {
                    assert_eq!(wire.terms[1], Some((false, 0, 20 + word)));
                    assert_eq!(wire.gate, XmssGate::Parent(31));
                    roots += 1;
                }
            } else {
                assert!(rows[row][word].replace(wire).is_none());
            }
        });
        assert_eq!(roots, 10);
        for (slot, row) in rows.iter().enumerate() {
            for (word, entry) in row.iter().enumerate() {
                let free = match slot {
                    0 => word < 30 || (40..62).contains(&word),
                    1..=80 => matches!(word, 18 | 20..=30),
                    127 => (43..55).contains(&word),
                    126 | 141..=159 => true,
                    _ => false,
                };
                assert_eq!(entry.is_none(), free, "slot {slot} word {word}");
            }
        }

        let at = |slot: usize, word: usize| rows[slot][word].unwrap();
        for (slot, end) in [(0, 62), (1, 31), (93, 5), (94, 41), (127, 55), (128, 33)] {
            assert_eq!(at(slot, end).constant, 1);
            assert_eq!(at(slot, 67).constant, 0x8000);
            assert_eq!(at(slot, 99).constant, 0);
        }
        assert_eq!(at(0, 30).constant, 0x1200);
        for row in 1..=80 {
            for i in 0..10 {
                assert_eq!(at(row, i).terms[1], Some((false, 0, 10 + i)));
            }
            assert_eq!(at(row, 15).terms[1], Some((false, 0, 60)));
            assert_eq!(at(row, 16).terms[1], Some((false, 0, 61)));
            for word in [10, 11, 12, 13, 14, 17, 19] {
                assert_eq!(at(row, word).constant, 0);
                assert_eq!(at(row, word).terms[1..], [None, None]);
            }
        }
        assert_eq!(at(81, 14).constant, 0x100);
        assert_eq!(at(82, 68).terms[1], Some((true, 81, 68)));
        assert_eq!(at(93, 99).terms[1], Some((true, 92, 99)));

        for bit in 0..32 {
            let row = 94 + bit;
            for word in (0..19).chain(41..100) {
                assert_eq!(at(row, word).gate, XmssGate::Parent(bit));
            }
            assert_eq!(at(row, 14).constant, 0x200);
            assert_eq!(at(row, 18).constant, ((bit as u16) + 1) << 8);
            assert_eq!(at(row, 19).gate, XmssGate::Shifted(bit + 1, 0));
            assert_eq!(at(row, 20).gate, XmssGate::Shifted(bit + 1, 1));
            for word in 0..10 {
                for (offset, right) in [(21, false), (31, true)] {
                    let link = at(row, offset + word);
                    assert_eq!(link.gate, XmssGate::LeafSide(bit, right));
                    assert_eq!(link.terms[1], Some((true, row - 1, word)));
                }
            }
        }
        assert_eq!(at(127, 0).constant, 0);
        for (dst, src) in [(1, 10), (20, 29), (21, 40), (40, 59), (41, 60), (42, 61)] {
            assert_eq!(at(127, dst).terms[1], Some((false, 0, src)));
        }
        for bit in 0..13 {
            let row = 128 + bit;
            assert_eq!(at(row, 0).constant, 1);
            assert_eq!(at(row, 1).gate, XmssGate::VoteSide(bit, false));
            assert_eq!(at(row, 17).gate, XmssGate::VoteSide(bit, true));
            assert_eq!(at(row, 32).terms[1], Some((true, row - 1, 15)));
        }
    }

    #[test]
    fn shared_path_exposes_right_child_and_parent_at_each_level() {
        let relation = XmssRelation::new(3, [0; 32]).unwrap();
        let mut seen = [[[false; 10]; 2]; 32];
        let mut parents = 0;
        relation.visit(|wire| {
            let (bit, output, word, offset) = match wire.gate {
                XmssGate::Branch(bit, word) => (bit, false, word, 31),
                XmssGate::Exit(bit, word) => (bit, true, word, 0),
                XmssGate::Parent(bit) => {
                    parents += 1;
                    assert_eq!(wire.terms[0].unwrap().1, 94 + bit);
                    return;
                }
                _ => return,
            };
            assert!(!seen[bit][usize::from(output)][word]);
            seen[bit][usize::from(output)][word] = true;
            assert_eq!(wire.constant, 0);
            assert_eq!(
                wire.terms,
                [Some((output, 94 + bit, offset + word)), None, None]
            );
        });
        assert_eq!(seen, [[[true; 10]; 2]; 32]);
        assert_eq!(parents, 32 * 78 + 10);
    }

    #[test]
    fn endpoints_remove_the_sponge_carry_across_rate_boundaries() {
        let relation = XmssRelation::new(1, [0; 32]).unwrap();
        let mut endpoints = 0;
        let mut row = 81;
        let mut offset = 21;
        relation.visit(|wire| {
            if let XmssGate::Endpoint(chain, word) = wire.gate {
                assert_eq!((chain, word), (endpoints / 10, endpoints % 10));
                assert_eq!(wire.constant, 0);
                let carry = (row > 81).then_some((true, row - 1, offset));
                assert_eq!(wire.terms, [Some((false, row, offset)), carry, None]);
                endpoints += 1;
                offset += 1;
                if offset == 68 {
                    row += 1;
                    offset = 0;
                }
            }
        });
        assert_eq!(endpoints, 800);
        assert_eq!((row, offset), (93, 5));
    }
}
