//! How values are laid out in machine words.
//!
//! The same layout is derived three times: from the callable schemas of the artifact, from the
//! state schemas of the artifact and from the typed source. A function is compared only when they
//! agree.

use super::{
    super::value::{Modelled, Unsupported, Value},
    word::WORD,
};
use crate::semantic::{Type, resolve_struct_type, type_name};
use ivm_abi::{
    call::CallTypeNodeV1,
    entrypoint::{EntrypointValueKindV1, EntrypointValueTypeNodeV1, EntrypointValueTypeV1},
    pointer_abi::PointerType,
    state_value::{StateValueKindV1, StateValueNodeV1},
};
use kotodama_verify::term::{Arena, Poly};

/// Layout of one value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    /// One zero word: the unit value or a product without fields.
    Unit { product: bool },
    /// One word, zero or one.
    Bool,
    /// One word: a code of a finite nominal type.
    Code(Vec<u32>),
    /// One typed pointer.
    Pointer(PointerType),
    /// Fields one after the other.
    Product(Vec<Layout>),
    /// One pointer to `[tag][payload]`.
    Option(Box<Layout>),
    /// One pointer to `[tag][payload]`.
    Result(Box<Layout>, Box<Layout>),
    /// One pointer to `[len][capacity][element words...]` (`ivm_abi::list::ListLayoutV1`).
    List { element: Box<Layout>, capacity: u8 },
    /// One pointer to a scan continuation for the key schema with this hash, which the machine
    /// checks at every typed boundary (`ivm_abi::state_cursor::validate_cursor_envelope`).
    Cursor([u8; 32]),
}

impl Layout {
    /// Words of one value.
    pub(super) fn width(&self) -> usize {
        match self {
            Self::Product(fields) => fields.iter().map(Self::width).sum(),
            _ => 1,
        }
    }

    /// Payload layout of the branch a sum tag selects.
    pub(super) fn branch(&self, tag: bool) -> Option<&Self> {
        match (self, tag) {
            (Self::Option(some), true) => Some(some),
            (Self::Result(ok, _), true) => Some(ok),
            (Self::Result(_, error), false) => Some(error),
            _ => None,
        }
    }

    /// Bytes of a list allocation: the two header words and every slot of the capacity.
    pub(super) fn list_bytes(element: &Self, capacity: u8) -> Modelled<i64> {
        let words = i64::try_from(element.width())
            .ok()
            .and_then(|width| width.checked_mul(i64::from(capacity)))
            .and_then(|slots| slots.checked_add(2))
            .and_then(|words| words.checked_mul(WORD))
            .ok_or_else(|| Unsupported::new("a list allocation is too large"))?;
        Ok(words)
    }

    /// Payload words a sum allocation reserves.
    pub(super) fn payload_capacity(&self) -> usize {
        [true, false]
            .into_iter()
            .filter_map(|tag| self.branch(tag))
            .map(Self::width)
            .max()
            .unwrap_or(0)
    }

    /// The zero value, used for inactive payloads.
    pub(super) fn placeholder(&self, arena: &mut Arena) -> Value {
        match self {
            Self::Unit { product: false } => Value::Unit,
            Self::Unit { product: true } => Value::Product(Vec::new()),
            Self::Bool => Value::Bool(arena.falsity()),
            Self::Code(_) | Self::Pointer(_) | Self::Cursor(_) => Value::Scalar(Poly::zero()),
            Self::Product(fields) => Value::Product(
                fields
                    .iter()
                    .map(|field| field.placeholder(arena))
                    .collect(),
            ),
            Self::Option(some) => Value::Option {
                some: arena.falsity(),
                payload: Box::new(some.placeholder(arena)),
            },
            Self::Result(ok, error) => Value::Result {
                ok: arena.falsity(),
                value: Box::new(ok.placeholder(arena)),
                error: Box::new(error.placeholder(arena)),
            },
            Self::List { element, capacity } => Value::List {
                len: Poly::zero(),
                items: (0..*capacity).map(|_| element.placeholder(arena)).collect(),
            },
        }
    }

    /// Layout of a source type.
    pub(super) fn of_type(ty: &Type) -> Modelled<Self> {
        let ty = resolve_struct_type(ty);
        Ok(match &ty {
            Type::Unit => Self::Unit { product: false },
            Type::Bool => Self::Bool,
            Type::ErrorEnum(descriptor) => Self::Code(
                descriptor
                    .variants
                    .iter()
                    .map(|variant| variant.code)
                    .collect(),
            ),
            Type::Enum(descriptor) => Self::Code(
                descriptor
                    .variants
                    .iter()
                    .map(|variant| variant.code)
                    .collect(),
            ),
            Type::Struct { fields, .. } => product(
                fields
                    .iter()
                    .map(|(_, field)| Self::of_type(field))
                    .collect::<Modelled<_>>()?,
            ),
            Type::Tuple(items) => {
                product(items.iter().map(Self::of_type).collect::<Modelled<_>>()?)
            }
            Type::Option(some) => Self::Option(Box::new(Self::of_type(some)?)),
            Type::Result(ok, error) => Self::Result(
                Box::new(Self::of_type(ok)?),
                Box::new(Self::of_type(error)?),
            ),
            Type::List(element, capacity) => Self::List {
                element: Box::new(Self::of_type(element)?),
                capacity: *capacity,
            },
            Type::StateCursor(key) => Self::Cursor(cursor_key(
                &crate::abi_schema::state_map_key_schema(key)
                    .ok_or_else(|| Unsupported::new("a cursor key has no key schema"))?,
            )?),
            other => Self::Pointer(pointer_type(other).ok_or_else(|| {
                Unsupported::new(format!(
                    "values of type `{}` are not compared with bytecode",
                    type_name(other)
                ))
            })?),
        })
    }

    /// Layouts of a callable schema, one per root.
    pub(super) fn of_call(nodes: &[CallTypeNodeV1]) -> Modelled<Vec<Self>> {
        let mut rest = nodes;
        let mut out = Vec::new();
        while !rest.is_empty() {
            out.push(Self::take_call(&mut rest)?);
        }
        Ok(out)
    }

    fn take_call(rest: &mut &[CallTypeNodeV1]) -> Modelled<Self> {
        let Some((node, tail)) = rest.split_first() else {
            return Err(Unsupported::new("a callable schema is incomplete"));
        };
        *rest = tail;
        Ok(match node {
            CallTypeNodeV1::Unit => Self::Unit { product: false },
            CallTypeNodeV1::Leaf(EntrypointValueKindV1::Bool) => Self::Bool,
            CallTypeNodeV1::Error(descriptor) => Self::Code(
                descriptor
                    .variants
                    .iter()
                    .map(|variant| variant.code)
                    .collect(),
            ),
            CallTypeNodeV1::Enum(descriptor) => Self::Code(
                descriptor
                    .variants
                    .iter()
                    .map(|variant| variant.code)
                    .collect(),
            ),
            CallTypeNodeV1::Struct { fields, .. } => product(
                fields
                    .iter()
                    .map(|_| Self::take_call(rest))
                    .collect::<Modelled<_>>()?,
            ),
            CallTypeNodeV1::Tuple(arity) => product(
                (0..*arity)
                    .map(|_| Self::take_call(rest))
                    .collect::<Modelled<_>>()?,
            ),
            CallTypeNodeV1::Option => Self::Option(Box::new(Self::take_call(rest)?)),
            CallTypeNodeV1::Result => {
                let ok = Self::take_call(rest)?;
                let error = Self::take_call(rest)?;
                Self::Result(Box::new(ok), Box::new(error))
            }
            CallTypeNodeV1::Leaf(_) => Self::Pointer(
                node.pointer_type()
                    .ok_or_else(|| Unsupported::new("a callable schema has an unknown leaf"))?,
            ),
            CallTypeNodeV1::List { capacity } => Self::List {
                element: Box::new(Self::take_call(rest)?),
                capacity: *capacity,
            },
            CallTypeNodeV1::StateCursor(key) => Self::Cursor(cursor_key(key)?),
            CallTypeNodeV1::StateRoot
            | CallTypeNodeV1::Pointer(_)
            | CallTypeNodeV1::SecretNumeric(_)
            | CallTypeNodeV1::PendingAction => {
                return Err(Unsupported::new(
                    "a function takes or returns a state handle, secret or pending action, which \
                     are not compared with bytecode",
                ));
            }
        })
    }

    /// Layout of a public value schema.
    pub(super) fn of_entry(nodes: &[EntrypointValueTypeNodeV1]) -> Modelled<Self> {
        let mut rest = nodes;
        let layout = Self::take_entry(&mut rest)?;
        if rest.is_empty() {
            Ok(layout)
        } else {
            Err(Unsupported::new("a value schema has trailing nodes"))
        }
    }

    fn take_entry(rest: &mut &[EntrypointValueTypeNodeV1]) -> Modelled<Self> {
        let Some((node, tail)) = rest.split_first() else {
            return Err(Unsupported::new("a value schema is incomplete"));
        };
        *rest = tail;
        Ok(match node {
            EntrypointValueTypeNodeV1::Unit => Self::Unit { product: false },
            EntrypointValueTypeNodeV1::Leaf(EntrypointValueKindV1::Bool) => Self::Bool,
            EntrypointValueTypeNodeV1::Leaf(kind) => Self::Pointer(
                CallTypeNodeV1::Leaf(*kind)
                    .pointer_type()
                    .ok_or_else(|| Unsupported::new("a value schema has an unknown leaf"))?,
            ),
            EntrypointValueTypeNodeV1::Struct(node) => product(
                node.fields
                    .iter()
                    .map(|_| Self::take_entry(rest))
                    .collect::<Modelled<_>>()?,
            ),
            EntrypointValueTypeNodeV1::Tuple(arity) => product(
                (0..*arity)
                    .map(|_| Self::take_entry(rest))
                    .collect::<Modelled<_>>()?,
            ),
            EntrypointValueTypeNodeV1::Option => Self::Option(Box::new(Self::take_entry(rest)?)),
            EntrypointValueTypeNodeV1::Result => {
                let ok = Self::take_entry(rest)?;
                let error = Self::take_entry(rest)?;
                Self::Result(Box::new(ok), Box::new(error))
            }
            EntrypointValueTypeNodeV1::Error(descriptor) => Self::Code(
                descriptor
                    .variants
                    .iter()
                    .map(|variant| variant.code)
                    .collect(),
            ),
            EntrypointValueTypeNodeV1::Enum(descriptor) => Self::Code(
                descriptor
                    .variants
                    .iter()
                    .map(|variant| variant.code)
                    .collect(),
            ),
            EntrypointValueTypeNodeV1::List(node) => Self::List {
                element: Box::new(Self::take_entry(rest)?),
                capacity: node.capacity,
            },
            // Admission refuses cursors in events.
            EntrypointValueTypeNodeV1::StateCursor(_) => {
                return Err(Unsupported::new(
                    "a cursor in an event is not compared with bytecode",
                ));
            }
        })
    }

    /// Layout of a durable-state schema.
    pub(super) fn of_state(nodes: &[StateValueNodeV1]) -> Modelled<Self> {
        let mut rest = nodes;
        let layout = Self::take_state(&mut rest)?;
        if rest.is_empty() {
            Ok(layout)
        } else {
            Err(Unsupported::new("a state schema has trailing nodes"))
        }
    }

    fn take_state(rest: &mut &[StateValueNodeV1]) -> Modelled<Self> {
        let Some((node, tail)) = rest.split_first() else {
            return Err(Unsupported::new("a state schema is incomplete"));
        };
        *rest = tail;
        Ok(match node {
            StateValueNodeV1::Unit => Self::Unit { product: false },
            StateValueNodeV1::Leaf(StateValueKindV1::Bool) => Self::Bool,
            StateValueNodeV1::Error(descriptor) => Self::Code(
                descriptor
                    .variants
                    .iter()
                    .map(|variant| variant.code)
                    .collect(),
            ),
            StateValueNodeV1::Enum(descriptor) => Self::Code(
                descriptor
                    .variants
                    .iter()
                    .map(|variant| variant.code)
                    .collect(),
            ),
            StateValueNodeV1::Struct { fields, .. } => product(
                fields
                    .iter()
                    .map(|_| Self::take_state(rest))
                    .collect::<Modelled<_>>()?,
            ),
            StateValueNodeV1::Tuple { arity } => product(
                (0..*arity)
                    .map(|_| Self::take_state(rest))
                    .collect::<Modelled<_>>()?,
            ),
            StateValueNodeV1::Option => Self::Option(Box::new(Self::take_state(rest)?)),
            StateValueNodeV1::Result => {
                let ok = Self::take_state(rest)?;
                let error = Self::take_state(rest)?;
                Self::Result(Box::new(ok), Box::new(error))
            }
            StateValueNodeV1::Leaf(kind) => Self::Pointer(
                kind.pointer_type()
                    .ok_or_else(|| Unsupported::new("a state schema has an unknown leaf"))?,
            ),
            StateValueNodeV1::List { element, capacity } => Self::List {
                element: Box::new(Self::of_state(&element.nodes)?),
                capacity: *capacity,
            },
            StateValueNodeV1::StateCursor(key) => Self::Cursor(cursor_key(key)?),
        })
    }
}

/// Hash of a cursor key schema, which a continuation carries and the machine compares.
pub(super) fn cursor_key(schema: &EntrypointValueTypeV1) -> Modelled<[u8; 32]> {
    iroha_data_model::smart_contract::entrypoint::state_key_schema_hash_v1(schema)
        .ok_or_else(|| Unsupported::new("a cursor key schema is not canonical"))
}

fn product(fields: Vec<Layout>) -> Layout {
    if fields.is_empty() {
        Layout::Unit { product: true }
    } else {
        Layout::Product(fields)
    }
}

/// Pointer type of a scalar source type.
pub(super) fn pointer_type(ty: &Type) -> Option<PointerType> {
    Some(match ty {
        Type::Int => PointerType::Int,
        Type::Decimal => PointerType::Decimal,
        Type::Quantity => PointerType::Quantity,
        Type::String | Type::Bytes => PointerType::Blob,
        Type::Json => PointerType::Json,
        Type::Name => PointerType::Name,
        Type::AccountId => PointerType::AccountId,
        Type::AssetDefinitionId => PointerType::AssetDefinitionId,
        Type::AssetId => PointerType::AssetId,
        Type::DomainId => PointerType::DomainId,
        Type::NftId => PointerType::NftId,
        Type::DataSpaceId => PointerType::DataSpaceId,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm_abi::entrypoint::EntrypointValueTypeNodeV1 as Entry;
    use kotodama_verify::term::FormulaNode;

    fn sample() -> Type {
        Type::Result(
            Box::new(Type::Option(Box::new(Type::Quantity))),
            Box::new(Type::Bool),
        )
    }

    #[test]
    fn schemas_and_types_have_one_layout() {
        let expected = Layout::Result(
            Box::new(Layout::Option(Box::new(Layout::Pointer(
                PointerType::Quantity,
            )))),
            Box::new(Layout::Bool),
        );
        assert_eq!(Layout::of_type(&sample()), Ok(expected.clone()));
        let call = [
            CallTypeNodeV1::Result,
            CallTypeNodeV1::Option,
            CallTypeNodeV1::Leaf(EntrypointValueKindV1::Quantity),
            CallTypeNodeV1::Leaf(EntrypointValueKindV1::Bool),
        ];
        assert_eq!(Layout::of_call(&call), Ok(vec![expected.clone()]));
        let state = [
            StateValueNodeV1::Result,
            StateValueNodeV1::Option,
            StateValueNodeV1::Leaf(StateValueKindV1::Quantity),
            StateValueNodeV1::Leaf(StateValueKindV1::Bool),
        ];
        assert_eq!(Layout::of_state(&state), Ok(expected.clone()));
        let entry = [
            Entry::Result,
            Entry::Option,
            Entry::Leaf(EntrypointValueKindV1::Quantity),
            Entry::Leaf(EntrypointValueKindV1::Bool),
        ];
        assert_eq!(Layout::of_entry(&entry), Ok(expected));
    }

    #[test]
    fn incomplete_and_trailing_schemas_are_refused() {
        assert!(Layout::of_call(&[CallTypeNodeV1::Option]).is_err());
        assert!(Layout::of_state(&[StateValueNodeV1::Tuple { arity: 2 }]).is_err());
        assert!(Layout::of_state(&[StateValueNodeV1::Unit, StateValueNodeV1::Unit]).is_err());
        assert!(Layout::of_entry(&[Entry::Unit, Entry::Unit]).is_err());
        assert!(Layout::of_call(&[CallTypeNodeV1::StateRoot]).is_err());
        assert!(Layout::of_call(&[CallTypeNodeV1::List { capacity: 4 }]).is_err());
    }

    #[test]
    fn cursors_have_one_layout_bound_to_their_key_schema() {
        let key = Type::Tuple(vec![Type::Int, Type::Name].into());
        let schema = crate::abi_schema::state_map_key_schema(&key).expect("a key schema");
        let expected = Layout::Cursor(cursor_key(&schema).expect("a canonical key schema"));
        let ty = Type::Option(Box::new(Type::StateCursor(Box::new(key))));
        assert_eq!(
            Layout::of_type(&ty),
            Ok(Layout::Option(Box::new(expected.clone())))
        );
        let call = [
            CallTypeNodeV1::Option,
            CallTypeNodeV1::StateCursor(schema.clone()),
        ];
        assert_eq!(
            Layout::of_call(&call),
            Ok(vec![Layout::Option(Box::new(expected.clone()))])
        );
        let state = [StateValueNodeV1::StateCursor(schema)];
        assert_eq!(Layout::of_state(&state), Ok(expected.clone()));
        assert_eq!(expected.width(), 1);
        // Another key type is another layout.
        let other = crate::abi_schema::state_map_key_schema(&Type::Int).expect("a key schema");
        assert_ne!(
            Layout::of_state(&[StateValueNodeV1::StateCursor(other)]),
            Ok(expected)
        );
    }

    #[test]
    fn lists_have_one_layout_and_one_allocation() {
        let ty = Type::List(Box::new(Type::Tuple(vec![Type::Int, Type::Bool].into())), 3);
        let element = Layout::Product(vec![Layout::Pointer(PointerType::Int), Layout::Bool]);
        let expected = Layout::List {
            element: Box::new(element.clone()),
            capacity: 3,
        };
        assert_eq!(Layout::of_type(&ty), Ok(expected.clone()));
        let call = [
            CallTypeNodeV1::List { capacity: 3 },
            CallTypeNodeV1::Tuple(2),
            CallTypeNodeV1::Leaf(EntrypointValueKindV1::Int),
            CallTypeNodeV1::Leaf(EntrypointValueKindV1::Bool),
        ];
        assert_eq!(Layout::of_call(&call), Ok(vec![expected.clone()]));
        let state = [StateValueNodeV1::List {
            element: Box::new(ivm_abi::state_value::StateValueSchemaV1 {
                nodes: vec![
                    StateValueNodeV1::Tuple { arity: 2 },
                    StateValueNodeV1::Leaf(StateValueKindV1::Int),
                    StateValueNodeV1::Leaf(StateValueKindV1::Bool),
                ],
            }),
            capacity: 3,
        }];
        assert_eq!(Layout::of_state(&state), Ok(expected.clone()));
        // One handle word; `[len][capacity]` and three slots of two words.
        assert_eq!(expected.width(), 1);
        assert_eq!(Layout::list_bytes(&element, 3), Ok((2 + 3 * 2) * WORD));
        let mut arena = Arena::new();
        let Value::List { len, items } = expected.placeholder(&mut arena) else {
            panic!("a list");
        };
        assert_eq!(len, Poly::zero());
        assert_eq!(items.len(), 3);
        // An event payload holds the same allocation.
        let event = [
            Entry::List(ivm_abi::entrypoint::EntrypointListTypeNodeV1 { capacity: 3 }),
            Entry::Tuple(2),
            Entry::Leaf(EntrypointValueKindV1::Int),
            Entry::Leaf(EntrypointValueKindV1::Bool),
        ];
        assert_eq!(Layout::of_entry(&event), Ok(expected.clone()));
    }

    #[test]
    fn widths_and_branches_follow_the_calling_convention() {
        let layout = Layout::of_type(&sample()).expect("modelled");
        assert_eq!(layout.width(), 1);
        assert_eq!(layout.payload_capacity(), 1);
        assert_eq!(layout.branch(false), Some(&Layout::Bool));
        let option = layout.branch(true).expect("the success branch");
        assert_eq!(option.branch(false), None);
        let pair = product(vec![Layout::Bool, Layout::Unit { product: false }]);
        assert_eq!(pair.width(), 2);
        assert_eq!(product(Vec::new()), Layout::Unit { product: true });
        assert_eq!(product(Vec::new()).width(), 1);
    }

    #[test]
    fn placeholders_are_zero() {
        let mut arena = Arena::new();
        let value = Layout::of_type(&sample())
            .expect("modelled")
            .placeholder(&mut arena);
        let Value::Result { ok, value, error } = value else {
            panic!("a result");
        };
        assert_eq!(*arena.formula(ok), FormulaNode::False);
        assert!(matches!(*value, Value::Option { .. }));
        assert!(matches!(*error, Value::Bool(_)));
        assert_eq!(pointer_type(&Type::String), Some(PointerType::Blob));
        assert_eq!(pointer_type(&Type::Unit), None);
    }
}
