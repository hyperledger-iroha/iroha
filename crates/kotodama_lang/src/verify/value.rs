//! Symbolic values.
//!
//! Every scalar is an integer term of the obligation logic. An `int` is itself; a `decimal` or
//! `quantity` is its exact count of `10^-28` units; a Boolean stored in a map or used as a key is
//! `0` or `1`; every other scalar type is an opaque code whose equality is integer equality.

use crate::semantic::{Type, resolve_struct_type, type_name};
use kotodama_verify::rational::BigInt;
use kotodama_verify::{
    rational::Rational,
    term::{Arena, FormulaId, Poly, Sort, TermNode},
};

/// A construct the verifier does not model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Unsupported(pub(super) String);

impl Unsupported {
    pub(super) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// Result of an operation that may meet an unmodelled construct.
pub(super) type Modelled<T> = Result<T, Unsupported>;

/// Units per whole decimal.
pub(super) fn units_per_one() -> Rational {
    Rational::from(BigInt::from(10).pow(28))
}

/// Largest `int`.
pub(super) fn max_int() -> BigInt {
    BigInt::from(2).pow(511) - 1
}

/// Smallest `int`.
pub(super) fn min_int() -> BigInt {
    -BigInt::from(2).pow(511)
}

/// Whether exact units are a `decimal` value: after removing trailing zeros the mantissa fits the
/// integer domain.
pub(super) fn representable(units: &Rational) -> bool {
    if !units.is_integer() {
        return false;
    }
    let ten = BigInt::from(10);
    let zero = BigInt::from(0);
    let mut mantissa = units.numer().clone();
    let mut scale = 28;
    while scale > 0 && &mantissa % &ten == zero {
        mantissa /= &ten;
        scale -= 1;
    }
    min_int() <= mantissa && mantissa <= max_int()
}

/// A bound integer in units of 10^-28 represents a decimal iff some permitted scale
/// yields an integral, signed 512-bit mantissa. At scale 28 - k this requires
/// divisibility by 10^k and bounds scaled by the same factor. A noncanonical
/// representation is sufficient because removing trailing zeros only shrinks it.
fn decimal_domain(arena: &mut Arena, units: &Poly) -> FormulaId {
    let min = min_int();
    let max = max_int();
    let mut scales = Vec::with_capacity(29);
    for k in 0..=28 {
        let factor = BigInt::from(10).pow(k);
        let low = arena.le(&Poly::constant(Rational::from(&min * &factor)), units);
        let high = arena.le(units, &Poly::constant(Rational::from(&max * &factor)));
        let integral = if k == 0 {
            arena.truth()
        } else {
            let remainder = arena.rem(units.clone(), Poly::constant(Rational::from(factor)));
            arena.eq_zero(&Poly::term(remainder))
        };
        scales.push(arena.and(vec![low, high, integral]));
    }
    arena.or(scales)
}

/// Scalar kinds of the leaves of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Leaf {
    Int,
    Decimal,
    Quantity,
    Bool,
    Opaque,
}

/// A symbolic Kotodama value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Value {
    Unit,
    /// `int`, `decimal` units, `quantity` units, enum codes and opaque codes.
    Scalar(Poly),
    Bool(FormulaId),
    /// Tuples and structs, in field order.
    Product(Vec<Value>),
    Option {
        some: FormulaId,
        payload: Box<Value>,
    },
    Result {
        ok: FormulaId,
        value: Box<Value>,
        error: Box<Value>,
    },
    /// Contents of a bounded list: length and elements up to the static capacity. Durable state,
    /// encoded values and inactive slots hold lists as contents; executable code holds handles.
    List {
        len: Poly,
        items: Vec<Value>,
    },
    /// Handle of a list of the current invocation (`State::lists`).
    ListRef(u32),
}

impl Value {
    pub(super) fn scalar(&self) -> Modelled<&Poly> {
        match self {
            Self::Scalar(poly) => Ok(poly),
            other => Err(Unsupported::new(format!(
                "expected a scalar value, found {}",
                other.describe()
            ))),
        }
    }

    pub(super) fn boolean(&self) -> Modelled<FormulaId> {
        match self {
            Self::Bool(formula) => Ok(*formula),
            other => Err(Unsupported::new(format!(
                "expected a Boolean value, found {}",
                other.describe()
            ))),
        }
    }

    const fn describe(&self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Scalar(_) => "a scalar",
            Self::Bool(_) => "a Boolean",
            Self::Product(_) => "a product",
            Self::Option { .. } => "an Option",
            Self::Result { .. } => "a Result",
            Self::List { .. } => "a List",
            Self::ListRef(_) => "a List handle",
        }
    }

    /// Numbers that identify the value as a map key.
    pub(super) fn key(&self, arena: &mut Arena, out: &mut Vec<Poly>) -> Modelled<()> {
        match self {
            Self::Scalar(poly) => out.push(poly.clone()),
            Self::Bool(formula) => {
                let code = arena.ite(*formula, Poly::int(1), Poly::zero());
                out.push(code);
            }
            Self::Product(fields) => {
                for field in fields {
                    field.key(arena, out)?;
                }
            }
            other => {
                return Err(Unsupported::new(format!(
                    "{} cannot be a map key",
                    other.describe()
                )));
            }
        }
        Ok(())
    }

    /// Leaves in declaration order, as integers (Booleans as `0`/`1`).
    pub(super) fn leaves(&self, arena: &mut Arena, out: &mut Vec<Poly>) -> Modelled<()> {
        match self {
            Self::Unit => {}
            Self::Scalar(poly) => out.push(poly.clone()),
            Self::Bool(formula) => {
                let code = arena.ite(*formula, Poly::int(1), Poly::zero());
                out.push(code);
            }
            Self::Product(fields) => {
                for field in fields {
                    field.leaves(arena, out)?;
                }
            }
            Self::Option { some, payload } => {
                let code = arena.ite(*some, Poly::int(1), Poly::zero());
                out.push(code);
                payload.leaves(arena, out)?;
            }
            Self::Result { ok, value, error } => {
                let code = arena.ite(*ok, Poly::int(1), Poly::zero());
                out.push(code);
                value.leaves(arena, out)?;
                error.leaves(arena, out)?;
            }
            Self::List { len, items } => {
                // The length, then every slot with the inactive ones as zero, so equal contents
                // have equal leaves whatever the inactive slots hold.
                out.push(len.clone());
                for (at, item) in items.iter().enumerate() {
                    let position =
                        i64::try_from(at).map_err(|_| Unsupported::new("a list is too long"))?;
                    let active = arena.lt(&Poly::int(position), len);
                    let mut slot = Vec::new();
                    item.leaves(arena, &mut slot)?;
                    for leaf in slot {
                        out.push(arena.ite(active, leaf, Poly::zero()));
                    }
                }
            }
            Self::ListRef(_) => {
                return Err(Unsupported::new(
                    "a list handle has no leaves; its contents have",
                ));
            }
        }
        Ok(())
    }

    /// `cond ? then : els`.
    pub(super) fn ite(
        arena: &mut Arena,
        cond: FormulaId,
        then: &Self,
        els: &Self,
    ) -> Modelled<Self> {
        if then == els || cond == arena.truth() {
            return Ok(then.clone());
        }
        if cond == arena.falsity() {
            return Ok(els.clone());
        }
        Ok(match (then, els) {
            (Self::Scalar(a), Self::Scalar(b)) => {
                Self::Scalar(arena.ite(cond, a.clone(), b.clone()))
            }
            (Self::Bool(a), Self::Bool(b)) => Self::Bool(arena.ite_formula(cond, *a, *b)),
            (Self::Product(a), Self::Product(b)) if a.len() == b.len() => Self::Product(
                a.iter()
                    .zip(b)
                    .map(|(a, b)| Self::ite(arena, cond, a, b))
                    .collect::<Modelled<_>>()?,
            ),
            (
                Self::Option {
                    some: a,
                    payload: pa,
                },
                Self::Option {
                    some: b,
                    payload: pb,
                },
            ) => Self::Option {
                some: arena.ite_formula(cond, *a, *b),
                payload: Box::new(Self::ite(arena, cond, pa, pb)?),
            },
            (
                Self::Result {
                    ok: a,
                    value: va,
                    error: ea,
                },
                Self::Result {
                    ok: b,
                    value: vb,
                    error: eb,
                },
            ) => Self::Result {
                ok: arena.ite_formula(cond, *a, *b),
                value: Box::new(Self::ite(arena, cond, va, vb)?),
                error: Box::new(Self::ite(arena, cond, ea, eb)?),
            },
            (Self::List { len: a, items: ia }, Self::List { len: b, items: ib })
                if ia.len() == ib.len() =>
            {
                Self::List {
                    len: arena.ite(cond, a.clone(), b.clone()),
                    items: ia
                        .iter()
                        .zip(ib)
                        .map(|(a, b)| Self::ite(arena, cond, a, b))
                        .collect::<Modelled<_>>()?,
                }
            }
            (Self::ListRef(_), Self::ListRef(_)) => {
                return Err(Unsupported::new(
                    "two different List handles meet at a join",
                ));
            }
            _ => {
                return Err(Unsupported::new(
                    "values of different shapes meet at a join",
                ));
            }
        })
    }

    /// Canonical value equality.
    pub(super) fn equal(arena: &mut Arena, left: &Self, right: &Self) -> Modelled<FormulaId> {
        Ok(match (left, right) {
            (Self::Unit, Self::Unit) => arena.truth(),
            (Self::Scalar(a), Self::Scalar(b)) => arena.eq(a, b),
            (Self::Bool(a), Self::Bool(b)) => arena.iff(*a, *b),
            (Self::Product(a), Self::Product(b)) if a.len() == b.len() => {
                let parts = a
                    .iter()
                    .zip(b)
                    .map(|(a, b)| Self::equal(arena, a, b))
                    .collect::<Modelled<Vec<_>>>()?;
                arena.and(parts)
            }
            (
                Self::Option {
                    some: a,
                    payload: pa,
                },
                Self::Option {
                    some: b,
                    payload: pb,
                },
            ) => {
                let same = arena.iff(*a, *b);
                let payload = Self::equal(arena, pa, pb)?;
                let active = arena.implies(*a, payload);
                arena.and(vec![same, active])
            }
            (
                Self::Result {
                    ok: a,
                    value: va,
                    error: ea,
                },
                Self::Result {
                    ok: b,
                    value: vb,
                    error: eb,
                },
            ) => {
                let same = arena.iff(*a, *b);
                let value = Self::equal(arena, va, vb)?;
                let error = Self::equal(arena, ea, eb)?;
                let success = arena.implies(*a, value);
                let failure = arena.or(vec![*a, error]);
                arena.and(vec![same, success, failure])
            }
            (Self::List { len: a, items: ia }, Self::List { len: b, items: ib }) => {
                let mut parts = vec![arena.eq(a, b)];
                for (index, (x, y)) in ia.iter().zip(ib).enumerate() {
                    let same = Self::equal(arena, x, y)?;
                    let position = i64::try_from(index)
                        .map_err(|_| Unsupported::new("list capacity is too large"))?;
                    let inactive = arena.le(a, &Poly::int(position));
                    parts.push(arena.or(vec![inactive, same]));
                }
                arena.and(parts)
            }
            (Self::ListRef(_), _) | (_, Self::ListRef(_)) => {
                return Err(Unsupported::new(
                    "List handles are compared without their contents",
                ));
            }
            _ => {
                return Err(Unsupported::new("values of different shapes are compared"));
            }
        })
    }
}

/// Scalar leaf of a type that is not a product, sum, list or unit.
pub(super) fn scalar_leaf(ty: &Type) -> Option<Leaf> {
    Some(match ty {
        Type::Int => Leaf::Int,
        Type::Decimal => Leaf::Decimal,
        Type::Quantity => Leaf::Quantity,
        Type::Bool => Leaf::Bool,
        Type::String
        | Type::Bytes
        | Type::DataSpaceId
        | Type::AxtDescriptor
        | Type::AxtAnchoredSpendV1
        | Type::ProofBlob
        | Type::SoracloudRequest
        | Type::SoracloudResponse
        | Type::AccountId
        | Type::AssetDefinitionId
        | Type::AssetId
        | Type::NftId
        | Type::DomainId
        | Type::Name
        | Type::Json
        | Type::PendingAction
        | Type::ContractRef(_)
        | Type::StateCursor(_)
        | Type::ErrorEnum(_)
        | Type::Enum(_) => Leaf::Opaque,
        _ => return None,
    })
}

/// The scalar is the code of a value of its opaque type.
pub(super) fn code_fact(arena: &mut Arena, ty: &Type, value: &Value) -> Option<FormulaId> {
    if scalar_leaf(ty) != Some(Leaf::Opaque) {
        return None;
    }
    let poly = value.scalar().ok()?.clone();
    let predicate = arena.predicate(&format!("is:{}", type_name(ty)));
    Some(arena.pred(predicate, vec![poly]))
}

/// Declared codes of an enum type.
fn enum_codes(ty: &Type) -> Option<Vec<u32>> {
    match ty {
        Type::ErrorEnum(descriptor) => Some(
            descriptor
                .variants
                .iter()
                .map(|variant| variant.code)
                .collect(),
        ),
        Type::Enum(descriptor) => Some(
            descriptor
                .variants
                .iter()
                .map(|variant| variant.code)
                .collect(),
        ),
        _ => None,
    }
}

/// Builds values of a type from a source of scalar leaves.
pub(super) struct Shaper<'a> {
    pub(super) arena: &'a mut Arena,
    /// Facts every admitted value of the type satisfies.
    pub(super) facts: &'a mut Vec<FormulaId>,
}

impl Shaper<'_> {
    /// Build a value; `leaf` supplies each scalar leaf in declaration order.
    pub(super) fn build(
        &mut self,
        ty: &Type,
        leaf: &mut dyn FnMut(&mut Arena, Leaf) -> Poly,
    ) -> Modelled<Value> {
        let ty = resolve_struct_type(ty);
        Ok(match &ty {
            Type::Unit => Value::Unit,
            Type::Struct { fields, .. } => Value::Product(
                fields
                    .iter()
                    .map(|(_, field)| self.build(field, leaf))
                    .collect::<Modelled<_>>()?,
            ),
            Type::Tuple(items) => Value::Product(
                items
                    .iter()
                    .map(|item| self.build(item, leaf))
                    .collect::<Modelled<_>>()?,
            ),
            Type::Option(inner) => {
                let some = self.flag(leaf);
                Value::Option {
                    some,
                    payload: Box::new(self.payload(some, inner, leaf)?),
                }
            }
            Type::Result(value, error) => {
                let ok = self.flag(leaf);
                let failed = self.arena.not(ok);
                Value::Result {
                    ok,
                    value: Box::new(self.payload(ok, value, leaf)?),
                    error: Box::new(self.payload(failed, error, leaf)?),
                }
            }
            Type::List(element, capacity) => {
                let len = leaf(self.arena, Leaf::Int);
                let low = self.arena.le(&Poly::zero(), &len);
                let high = self.arena.le(&len, &Poly::int(i64::from(*capacity)));
                self.facts.extend([low, high]);
                // Only the active slots hold values of the element type.
                let mut items = Vec::with_capacity(usize::from(*capacity));
                for at in 0..*capacity {
                    let active = self.arena.lt(&Poly::int(i64::from(at)), &len);
                    items.push(self.payload(active, element, leaf)?);
                }
                Value::List { len, items }
            }
            other => {
                let Some(kind) = scalar_leaf(other) else {
                    return Err(Unsupported::new(format!(
                        "values of type `{}` are not modelled",
                        type_name(other)
                    )));
                };
                let poly = leaf(self.arena, kind);
                self.admit(other, kind, &poly);
                match kind {
                    Leaf::Bool => Value::Bool(self.arena.eq(&poly, &Poly::int(1))),
                    _ => Value::Scalar(poly),
                }
            }
        })
    }

    /// A payload that is a value of its type only while it is active. An inactive payload can be
    /// any number: the placeholder of an enum, for example, is no declared code.
    fn payload(
        &mut self,
        active: FormulaId,
        ty: &Type,
        leaf: &mut dyn FnMut(&mut Arena, Leaf) -> Poly,
    ) -> Modelled<Value> {
        let outer = self.facts.len();
        let value = self.build(ty, leaf)?;
        for fact in self.facts.split_off(outer) {
            let fact = self.arena.implies(active, fact);
            self.facts.push(fact);
        }
        Ok(value)
    }

    fn flag(&mut self, leaf: &mut dyn FnMut(&mut Arena, Leaf) -> Poly) -> FormulaId {
        let poly = leaf(self.arena, Leaf::Bool);
        self.admit(&Type::Bool, Leaf::Bool, &poly);
        self.arena.eq(&poly, &Poly::int(1))
    }

    /// Facts about one admitted scalar.
    fn admit(&mut self, ty: &Type, kind: Leaf, poly: &Poly) {
        match kind {
            Leaf::Bool => {
                let zero = self.arena.eq_zero(poly);
                let one = self.arena.eq(poly, &Poly::int(1));
                let fact = self.arena.or(vec![zero, one]);
                self.facts.push(fact);
            }
            Leaf::Opaque => {
                // Not every integer is the code of a value; quantifiers range over codes only.
                let predicate = self.arena.predicate(&format!("is:{}", type_name(ty)));
                let fact = self.arena.pred(predicate, vec![poly.clone()]);
                self.facts.push(fact);
                if let Some(codes) = enum_codes(ty) {
                    let cases = codes
                        .into_iter()
                        .map(|code| self.arena.eq(poly, &Poly::int(i64::from(code))))
                        .collect();
                    let fact = self.arena.or(cases);
                    self.facts.push(fact);
                }
            }
            Leaf::Decimal | Leaf::Quantity => {
                // A range alone overapproximates ordinary inputs. That approximation
                // would give existential goals and universal premises extra values.
                // Keep this fact inside payload guards just like the usual range
                // facts, including the independent lower bound of zero for quantity.
                if let Some(term) = poly.as_term()
                    && matches!(self.arena.term(term), TermNode::Bound { .. })
                {
                    self.facts.push(decimal_domain(self.arena, poly));
                }
            }
            Leaf::Int => {}
        }
        if let Some((low, high)) = leaf_range(kind) {
            let low = self.arena.le(&Poly::constant(low), poly);
            let high = self.arena.le(poly, &Poly::constant(high));
            self.facts.extend([low, high]);
        }
    }
}

/// Inclusive range that contains every admitted scalar of the kind.
pub(super) fn leaf_range(kind: Leaf) -> Option<(Rational, Rational)> {
    let units = |whole: BigInt| Rational::from(whole * BigInt::from(10).pow(28));
    match kind {
        Leaf::Int => Some((Rational::from(min_int()), Rational::from(max_int()))),
        // A mantissa is asymmetric like an `int`.
        Leaf::Decimal => Some((units(min_int()), units(max_int()))),
        Leaf::Quantity => Some((Rational::zero(), units(max_int()))),
        Leaf::Bool | Leaf::Opaque => None,
    }
}

/// Number of scalar leaves of a storable type.
pub(super) fn leaf_kinds(ty: &Type) -> Modelled<Vec<Leaf>> {
    let mut kinds = Vec::new();
    let mut arena = Arena::new();
    let mut facts = Vec::new();
    Shaper {
        arena: &mut arena,
        facts: &mut facts,
    }
    .build(ty, &mut |_, kind| {
        kinds.push(kind);
        Poly::zero()
    })?;
    Ok(kinds)
}

/// The zero value of a type, used for inactive payloads.
pub(super) fn placeholder(arena: &mut Arena, ty: &Type) -> Modelled<Value> {
    let mut facts = Vec::new();
    Shaper {
        arena,
        facts: &mut facts,
    }
    .build(ty, &mut |_, _| Poly::zero())
}

/// Whether every leaf of the type is stored in one integer map per leaf.
pub(super) fn leaf_is_nonnegative(kind: Leaf) -> bool {
    matches!(kind, Leaf::Quantity | Leaf::Bool)
}

/// Every modelled scalar is an integer term.
pub(super) const SCALAR_SORT: Sort = Sort::Int;
