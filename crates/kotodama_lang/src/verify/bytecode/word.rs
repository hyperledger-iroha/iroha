//! Symbolic machine words, pointers and memory.
//!
//! Addresses are concrete offsets inside named regions, so no arithmetic can turn one allocation
//! into another. A pointer to a typed envelope is a handle that denotes the same symbolic value the
//! source executor uses.

use super::super::value::Value;
use ivm_abi::{pointer_abi::PointerType, state_value::StateValueSchemaV1};
use kotodama_verify::term::{FormulaId, Poly};
use std::{collections::BTreeMap, rc::Rc};

/// Architectural register count shared with the C10 decoder.
pub(super) const REGISTERS: usize = ivm_abi::instruction::wide::REGISTER_COUNT;
/// Bytes of one machine word.
pub(super) const WORD: i64 = 8;

/// Where an address points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Space {
    /// Offsets are relative to the top of the stack, so they are negative inside a frame.
    Stack,
    /// One allocation.
    Region(usize),
}

/// What a typed pointer denotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Handle {
    /// A scalar of one pointer type.
    Scalar { kind: PointerType, value: Poly },
    /// A literal envelope whose payload is interpreted where it is used.
    Literal { kind: PointerType, payload: Vec<u8> },
    /// A canonical durable-state record.
    Record {
        schema: StateValueSchemaV1,
        value: Value,
    },
    /// A durable path: a declared state, or one key of a declared map.
    Path {
        state: String,
        key: Option<Vec<Poly>>,
    },
    /// A scan continuation: a canonical `StateCursorV1` frame for the key schema with this hash.
    Cursor { key: [u8; 32], value: Poly },
    /// The keys a scan of a declared map returned: `keys[..len]`.
    Page {
        state: String,
        len: usize,
        keys: Vec<Value>,
    },
}

/// One 64-bit word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Word {
    Const(u64),
    /// `1` when the formula holds and `0` otherwise.
    Bool(FormulaId),
    /// An unsigned number below `2^63`.
    Number(Poly),
    /// Temporary address of a sealed list's next row plus a byte offset.
    /// Only an in-bounds displacement or a checked field store may use it.
    Slot(usize, Poly, i64),
    /// An unsigned number below `2^64` that the host supplied.
    Unsigned(Poly),
    /// An address; never zero.
    Address(Space, i64),
    /// A temporary stack base beyond the top. Its bits could be zero.
    /// Only a checked displacement back into the stack can access memory.
    DisplacedStack(i64),
    /// A typed pointer; never zero.
    Handle(Rc<Handle>),
    /// A register or local spill with two different machine representations after a
    /// conditional read. Resolve the decision before observing this word.
    Choice {
        yes: FormulaId,
        no: FormulaId,
        arms: Rc<(Word, Word)>,
    },
    /// The address after a call instruction, or the end of the root invocation.
    Return(Option<usize>),
    /// A private entry's arbitrary register, or discarded scratch after a
    /// summarized call. May only be copied to and from local spill slots.
    OpaqueRegister(usize),
    /// A value the model does not know, such as a register nobody has written.
    Unspecified,
    /// A scratch slot initialized on only some incoming paths. Until it
    /// is overwritten, any read is unsupported, even a copy to a table.
    MaybeUnset,
}

impl Word {
    /// Reading a conditional representation requires a path decision. A
    /// caller can copy or overwrite a local word without forcing that decision.
    pub(super) fn resolve(&self, forks: &[FormulaId]) -> Result<&Self, FormulaId> {
        let mut word = self;
        while let Word::Choice { yes, no, arms } = word {
            word = if forks.contains(yes) {
                &arms.0
            } else if forks.contains(no) {
                &arms.1
            } else {
                return Err(*yes);
            };
        }
        Ok(word)
    }

    pub(super) fn handle(handle: Handle) -> Self {
        Self::Handle(Rc::new(handle))
    }

    pub(super) fn scalar(kind: PointerType, value: Poly) -> Self {
        Self::handle(Handle::Scalar { kind, value })
    }

    /// Whether the word is certainly not zero.
    pub(super) const fn is_pointer(&self) -> bool {
        matches!(self, Self::Address(..) | Self::Handle(_) | Self::Return(_))
    }
}

/// How a region may be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    /// Guest heap.
    Heap,
    /// Host-owned, read-only for the guest.
    ReadOnly,
    /// Argument table of the root call.
    Arguments,
    /// Result table of the root call.
    Results,
}

/// A fork retains the same address indices and allocation contents.
/// Copy only an allocation that this path subsequently writes. A fresh
/// address table still belongs to each path, including speculative arms.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Region(Rc<Allocation>);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Allocation {
    pub(super) list: Option<PrivateList>,
    pub(super) access: Access,
    pub(super) bytes: i64,
    pub(super) words: BTreeMap<i64, Word>,
}

impl Region {
    pub(super) fn new(access: Access, bytes: i64) -> Self {
        Self(Rc::new(Allocation {
            list: None,
            access,
            bytes,
            words: BTreeMap::new(),
        }))
    }
}

impl std::ops::Deref for Region {
    type Target = Allocation;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

impl std::ops::DerefMut for Region {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Rc::make_mut(&mut self.0)
    }
}

/// A table of consecutive words in caller memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Table {
    pub(super) space: Space,
    pub(super) start: i64,
    pub(super) words: i64,
}

impl Table {
    /// Index of the word at an address, if the table contains it.
    pub(super) fn index(&self, space: Space, offset: i64) -> Option<i64> {
        let end = self.start + self.words * WORD;
        (space == self.space && (self.start..end).contains(&offset))
            .then(|| (offset - self.start) / WORD)
    }

    /// Whether the tables share a word.
    pub(super) fn overlaps(&self, other: &Self) -> bool {
        self.space == other.space
            && self.start < other.start + other.words * WORD
            && other.start < self.start + self.words * WORD
    }
}

/// One activation.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Frame {
    /// Position in the callable table.
    pub(super) callable: usize,
    /// Stack pointer at entry.
    pub(super) top: i64,
    /// Lowest stack offset the activation owns.
    pub(super) base: i64,
    /// Initialized words and markers for partially initialized slots.
    pub(super) words: BTreeMap<i64, Word>,
    pub(super) arguments: Option<Table>,
    pub(super) results: Table,
    /// Result words written so far, by position.
    pub(super) written: BTreeMap<i64, Word>,
    /// Where the activation must return.
    pub(super) return_to: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forked_allocations_detach_only_on_write() {
        let mut left = vec![
            Region::new(Access::Heap, 16),
            Region::new(Access::ReadOnly, 8),
        ];
        left[0].words.insert(0, Word::Const(12));
        let mut right = left.clone();
        assert!(Rc::ptr_eq(&left[0].0, &right[0].0));
        right[0].words.insert(0, Word::Const(20));
        assert_eq!(left[0].words.get(&0), Some(&Word::Const(12)));
        assert_eq!(right[0].words.get(&0), Some(&Word::Const(20)));
        assert!(!Rc::ptr_eq(&left[0].0, &right[0].0));
        assert!(Rc::ptr_eq(&left[1].0, &right[1].0));
        left[1].access = Access::Results;
        assert_eq!(right[1].access, Access::ReadOnly);
        right[0].words.insert(0, Word::Const(12));
        assert_eq!(left[0], right[0]);
        right.push(Region::new(Access::Heap, 8));
        assert_eq!(left.len(), 2);
    }

    use kotodama_verify::term::Arena;

    #[test]
    fn tables_contain_their_words_only() {
        let table = Table {
            space: Space::Stack,
            start: -16,
            words: 2,
        };
        assert_eq!(table.index(Space::Stack, -16), Some(0));
        assert_eq!(table.index(Space::Stack, -8), Some(1));
        assert_eq!(table.index(Space::Stack, 0), None);
        assert_eq!(table.index(Space::Region(0), -8), None);
        let next = Table { start: 0, ..table };
        assert!(!table.overlaps(&next));
        assert!(table.overlaps(&Table { start: -8, ..table }));
        assert!(!table.overlaps(&Table {
            space: Space::Region(1),
            ..table
        }));
    }

    #[test]
    fn pointers_are_not_zero() {
        assert!(Word::Address(Space::Stack, -8).is_pointer());
        assert!(Word::scalar(PointerType::Int, Poly::zero()).is_pointer());
        assert!(Word::Return(None).is_pointer());
        assert!(!Word::Const(0).is_pointer());
        assert!(!Word::Unspecified.is_pointer());
    }

    #[test]
    fn conditional_pointer_requires_the_correct_decision() {
        let mut arena = Arena::new();
        let yes = arena.truth();
        let no = arena.falsity();
        let pointer = Word::Address(Space::Region(3), 8);
        let absent = Word::Const(0);
        let word = Word::Choice {
            yes,
            no,
            arms: Rc::new((pointer.clone(), absent.clone())),
        };
        assert_eq!(word.resolve(&[]), Err(yes));
        assert_eq!(word.resolve(&[yes]), Ok(&pointer));
        assert_eq!(word.resolve(&[no]), Ok(&absent));
    }
}

/// All live rows have these envelope kinds. Only a complete new row
/// at the current length may be published. A missing payload permanently
/// seals the region, including through aliases.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PrivateList {
    pub(super) fields: Vec<PointerType>,
    pub(super) written: usize,
    /// Row-major numeric fields, including arbitrary inactive values.
    pub(super) payload: Option<Rc<Vec<Poly>>>,
}
