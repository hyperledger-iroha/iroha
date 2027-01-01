//! Validation, evaluation, ordering, keyset paging and aggregation.
use super::{
    CollectionError,
    cursor::{self, CursorError, DIGEST_BYTES},
    memory::{self, BytePolicy},
    specs::{CanonicalFields, CollectionSpec, FieldType},
};
use iroha_primitives::numeric::{Numeric, RoundingMode};
#[cfg(test)]
use iroha_torii_shared::list_query::Page;
use iroha_torii_shared::list_query::{
    AggregateFn, AggregateMetric, AggregateSpec, CURSOR_MAX_BYTES, FieldPath, FilterExpr,
    ListQuery, Order, is_decimal_text,
};
use norito::json::{Map, Value};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, BinaryHeap},
};

/// Execution bounds for one collection read.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Page size when the request has no `limit`.
    pub(crate) default_limit: u32,
    /// Largest accepted `limit`.
    pub(crate) max_limit: u32,
    /// Rows one request may examine when it must sort the whole match set
    /// (custom sorts, aggregates, totals).
    pub(crate) max_scanned_rows: usize,
    /// Rows one identity-ordered page may examine before it ends early with
    /// a cursor at the last examined row.
    pub(crate) ordered_page_scan_budget: usize,
    /// Groups (and distinct values) one aggregate may hold.
    pub(crate) max_groups: usize,
    /// Byte ceilings backed by the current routed-read reservation.
    pub(crate) bytes: BytePolicy,
}

impl Limits {
    /// Bounds derived from the app-API page limits.
    pub(crate) fn from_page_limits(default_limit: u64, max_limit: u64) -> Self {
        let clamp = |value: u64| u32::try_from(value.max(1)).unwrap_or(u32::MAX);
        let max_limit = clamp(max_limit);
        Self {
            default_limit: clamp(default_limit).min(max_limit),
            max_limit,
            max_scanned_rows: 1 << 20,
            ordered_page_scan_budget: 1 << 16,
            max_groups: 1 << 16,
            bytes: BytePolicy::canonical(),
        }
    }
}

/// One page of rows, before or after projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowPage {
    /// Rows in the requested order.
    pub(crate) items: Vec<Map>,
    /// Keyset position after the last row, when more rows follow.
    pub(crate) next_cursor: Option<String>,
    /// Exact number of matching rows when requested.
    pub(crate) total: Option<u64>,
}

impl RowPage {
    /// The public page envelope.
    #[cfg(test)]
    pub(crate) fn into_page(self) -> Page<Value> {
        Page {
            items: self.items.into_iter().map(Value::Object).collect(),
            next_cursor: self.next_cursor,
            total: self.total,
        }
    }
}

#[derive(Clone, Debug)]
struct SortField {
    name: String,
    order: Order,
    ty: FieldType,
    /// A raw JSON value identifying a stored row must retain its exact spelling.
    json_identity: bool,
}

/// Field resolution for filters and sorting: collection rows or aggregate rows.
enum Schema<'a> {
    Collection(&'static CollectionSpec),
    Aggregate(&'a BTreeMap<String, FieldType>),
}

impl Schema<'_> {
    fn resolve(&self, name: &str) -> Option<(FieldType, bool)> {
        match self {
            Self::Collection(spec) => spec.field(name).map(|field| (field.ty, field.sortable)),
            Self::Aggregate(outputs) => outputs.get(name).map(|ty| (*ty, true)),
        }
    }

    /// Whether `name` holds a list whose elements are compared one by one.
    fn is_list(&self, name: &str) -> bool {
        match self {
            Self::Collection(spec) => spec.field(name).is_some_and(|field| field.list),
            Self::Aggregate(_) => false,
        }
    }

    fn field_list(&self) -> String {
        match self {
            Self::Collection(spec) => spec.field_list(),
            Self::Aggregate(outputs) => outputs.keys().cloned().collect::<Vec<_>>().join(", "),
        }
    }

    fn sortable_list(&self) -> String {
        match self {
            Self::Collection(spec) => spec.sortable_list(),
            Self::Aggregate(outputs) => outputs.keys().cloned().collect::<Vec<_>>().join(", "),
        }
    }

    fn noun(&self) -> String {
        match self {
            Self::Collection(spec) => format!("`{}` rows", spec.id),
            Self::Aggregate(_) => "aggregate rows".to_owned(),
        }
    }

    fn candidates(&self) -> Vec<String> {
        match self {
            Self::Collection(spec) => {
                let mut names: Vec<String> = spec
                    .fields
                    .iter()
                    .map(|field| field.name.to_owned())
                    .collect();
                if spec.metadata {
                    names.push("metadata".to_owned());
                }
                names
            }
            Self::Aggregate(outputs) => outputs.keys().cloned().collect(),
        }
    }
}

/// Pre-parsed literal.
#[derive(Clone, Debug)]
enum Literal {
    Null,
    Bool(bool),
    Number(Numeric),
    Text(String),
    /// A metadata literal and, when it is a decimal string, its value.
    Json(Value, Option<Numeric>),
}

impl Literal {
    /// Object and array literals compare whole values, never elements.
    const fn is_structured(&self) -> bool {
        matches!(self, Self::Json(Value::Array(_) | Value::Object(_), _))
    }
}

#[derive(Clone, Debug)]
struct Path {
    full: String,
    segments: Vec<String>,
}

impl Path {
    fn new(field: &FieldPath) -> Self {
        Self {
            full: field.0.clone(),
            segments: field.0.split('.').map(str::to_owned).collect(),
        }
    }

    fn get<'r>(&self, row: &'r Map) -> Option<&'r Value> {
        if let Some(value) = row.get(&self.full) {
            return Some(value);
        }
        let (first, rest) = self.segments.split_first()?;
        let mut current = row.get(first)?;
        for segment in rest {
            current = current.as_object()?.get(segment)?;
        }
        Some(current)
    }
}

#[derive(Clone, Copy, Debug)]
enum Comparison {
    Lt,
    Lte,
    Gt,
    Gte,
}

/// A filter with resolved field types and parsed literals.
#[derive(Clone, Debug)]
enum Compiled {
    And(Vec<Compiled>),
    Or(Vec<Compiled>),
    Not(Box<Compiled>),
    Eq(Path, FieldType, Literal),
    Ne(Path, FieldType, Literal),
    Range(Path, FieldType, Comparison, Literal),
    In(Path, FieldType, Vec<Literal>),
    Nin(Path, FieldType, Vec<Literal>),
    Exists(Path),
    IsNull(Path),
}

impl Compiled {
    /// Combine what `leaf` can decide about each comparison. An undecided
    /// comparison stays undecided through negation and disjunction unless another
    /// operand settles the result.
    fn decide<F>(&self, leaf: &F) -> Option<bool>
    where
        F: Fn(&Self, &Path) -> Option<bool>,
    {
        match self {
            Self::And(list) => {
                let mut unknown = false;
                for item in list {
                    match item.decide(leaf) {
                        Some(false) => return Some(false),
                        None => unknown = true,
                        Some(true) => {}
                    }
                }
                (!unknown).then_some(true)
            }
            Self::Or(list) => {
                let mut unknown = false;
                for item in list {
                    match item.decide(leaf) {
                        Some(true) => return Some(true),
                        None => unknown = true,
                        Some(false) => {}
                    }
                }
                (!unknown).then_some(false)
            }
            Self::Not(inner) => inner.decide(leaf).map(|matched| !matched),
            Self::Eq(path, ..)
            | Self::Ne(path, ..)
            | Self::Range(path, ..)
            | Self::In(path, ..)
            | Self::Nin(path, ..)
            | Self::Exists(path)
            | Self::IsNull(path) => leaf(self, path),
        }
    }

    /// Evaluate only fields present in a source prefix. Unknown fields are
    /// deferred, including through negation and disjunction; they are never
    /// treated as absent metadata.
    fn matches_partial(&self, row: &Map) -> Option<bool> {
        self.decide(&|leaf, path| leaf.matches_known(path, row))
    }

    fn matches_known(&self, path: &Path, row: &Map) -> Option<bool> {
        let known = row.contains_key(&path.full)
            || path
                .segments
                .first()
                .is_some_and(|field| row.contains_key(field));
        known.then(|| self.matches(row))
    }

    /// Decide one comparison on a field holding an object, from that fact alone.
    /// An object equals no scalar literal and has no numeric or text order against
    /// one. A structured literal compares whole values, so it stays undecided.
    fn matches_object(&self) -> Option<bool> {
        let scalar = |literal: &Literal| !literal.is_structured();
        match self {
            Self::Eq(_, _, literal) | Self::Range(_, _, _, literal) => {
                scalar(literal).then_some(false)
            }
            Self::Ne(_, _, literal) => scalar(literal).then_some(true),
            Self::In(_, _, literals) => literals.iter().all(scalar).then_some(false),
            Self::Nin(_, _, literals) => literals.iter().all(scalar).then_some(true),
            Self::Exists(_) => Some(true),
            Self::IsNull(_) => Some(false),
            Self::And(_) | Self::Or(_) | Self::Not(_) => None,
        }
    }

    fn matches(&self, row: &Map) -> bool {
        match self {
            Self::And(list) => list.iter().all(|nested| nested.matches(row)),
            Self::Or(list) => list.iter().any(|nested| nested.matches(row)),
            Self::Not(inner) => !inner.matches(row),
            Self::Eq(path, ty, literal) => path
                .get(row)
                .is_some_and(|actual| literal_matches(&path.full, *ty, actual, literal)),
            Self::Ne(path, ty, literal) => path
                .get(row)
                .is_none_or(|actual| !literal_matches(&path.full, *ty, actual, literal)),
            Self::Range(path, ty, comparison, literal) => path
                .get(row)
                .is_some_and(|actual| range_matches(*ty, actual, *comparison, literal)),
            Self::In(path, ty, literals) => path
                .get(row)
                .is_some_and(|actual| membership_matches(&path.full, *ty, actual, literals)),
            Self::Nin(path, ty, literals) => path
                .get(row)
                .is_none_or(|actual| !membership_matches(&path.full, *ty, actual, literals)),
            Self::Exists(path) => path.get(row).is_some(),
            Self::IsNull(path) => path.get(row).is_none_or(Value::is_null),
        }
    }
}

/// Longest decimal text read as a number. `Numeric` holds at most a 512-bit
/// mantissa and 28 fractional digits; longer digit strings compare as text,
/// so a huge stored value cannot make every comparison parse it.
const MAX_DECIMAL_TEXT_BYTES: usize = 200;

fn numeric(value: &Value) -> Option<Numeric> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .map(Numeric::from)
            .or_else(|| number.as_i64().map(Numeric::from))
            .or_else(|| {
                number
                    .as_u128()
                    .and_then(|wide| Numeric::try_new(wide, 0).ok())
            })
            .or_else(|| {
                // Stored metadata may hold fractional JSON numbers; read them
                // through their shortest round-trip decimal spelling.
                number
                    .as_f64()
                    .filter(|float| float.is_finite())
                    .and_then(|float| decimal_numeric(&float.to_string()))
            }),
        Value::String(text) => decimal_numeric(text),
        _ => None,
    }
}

fn decimal_numeric(text: &str) -> Option<Numeric> {
    if text.len() > MAX_DECIMAL_TEXT_BYTES || !is_decimal_text(text) {
        return None;
    }
    text.parse().ok()
}

fn literal_matches(field: &str, ty: FieldType, actual: &Value, literal: &Literal) -> bool {
    // A scalar literal matches a list when any element does; object and array
    // literals compare whole values.
    if let Value::Array(items) = actual
        && !literal.is_structured()
    {
        return items
            .iter()
            .any(|item| literal_matches(field, ty, item, literal));
    }
    match literal {
        Literal::Null => actual.is_null(),
        Literal::Bool(expected) => actual.as_bool() == Some(*expected),
        Literal::Number(expected) => numeric(actual).is_some_and(|value| value == *expected),
        Literal::Text(expected) => actual.as_str().is_some_and(|value| {
            if field.ends_with("_hex") {
                value.eq_ignore_ascii_case(expected)
            } else {
                value == expected
            }
        }),
        Literal::Json(expected, expected_number) => {
            if ty == FieldType::Json
                && let (Some(left), Some(right)) = (numeric(actual), expected_number)
            {
                return left == *right;
            }
            actual == expected
        }
    }
}

/// Sort only the compiled copy. JSON has mixed and whole-value equality rules,
/// and `_hex` text uses case-insensitive equality.
fn sorted_membership(field: &str, ty: FieldType, len: usize) -> bool {
    len >= 32 && (ty == FieldType::Number || (ty == FieldType::String && !field.ends_with("_hex")))
}

/// Equality needs only a consistent search order. Comparing canonical Numeric
/// parts directly avoids allocating to align the scales of wide decimals.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum MembershipKey<'a> {
    Null,
    Number(u32, &'a iroha_primitives::bigint::BigInt),
    Text(&'a str),
}

fn membership_key(literal: &Literal) -> MembershipKey<'_> {
    match literal {
        Literal::Null => MembershipKey::Null,
        Literal::Number(n) => MembershipKey::Number(n.scale(), n.mantissa()),
        Literal::Text(text) => MembershipKey::Text(text),
        _ => unreachable!("only typed number and text lists are sorted"),
    }
}

/// Parse each numeric scalar once. Array-valued rows retain the same element
/// and whole-value matching rules as equality.
fn membership_matches(field: &str, ty: FieldType, actual: &Value, literals: &[Literal]) -> bool {
    if sorted_membership(field, ty, literals.len()) {
        let contains = |key: MembershipKey<'_>| {
            literals
                .binary_search_by(|literal| membership_key(literal).cmp(&key))
                .is_ok()
        };
        return match (ty, actual) {
            (_, Value::Array(items)) => items
                .iter()
                .any(|item| membership_matches(field, ty, item, literals)),
            (_, Value::Null) => contains(MembershipKey::Null),
            (FieldType::Number, _) => numeric(actual)
                .is_some_and(|n| contains(MembershipKey::Number(n.scale(), n.mantissa()))),
            (FieldType::String, Value::String(text)) => contains(MembershipKey::Text(text)),
            _ => false,
        };
    }
    if ty == FieldType::Number
        && literals.len() > 1
        && matches!(actual, Value::Number(_) | Value::String(_))
    {
        // Filter validation admits only numeric literals in a number field's
        // membership list (null, mixed and duplicate lists are refused); any
        // other literal keeps the equality rules. Parse the row's decimal at
        // most once, and only when a numeric literal needs it.
        let mut number = None;
        return literals.iter().any(|literal| match literal {
            Literal::Number(expected) => {
                number.get_or_insert_with(|| numeric(actual)).as_ref() == Some(expected)
            }
            _ => literal_matches(field, ty, actual, literal),
        });
    }
    literals
        .iter()
        .any(|literal| literal_matches(field, ty, actual, literal))
}

fn range_matches(ty: FieldType, actual: &Value, comparison: Comparison, literal: &Literal) -> bool {
    let ordering = match (ty, literal) {
        (_, Literal::Number(expected)) => match numeric(actual) {
            Some(value) => value.cmp(expected),
            None => return false,
        },
        (_, Literal::Text(expected)) => match actual.as_str() {
            Some(value) => value.cmp(expected.as_str()),
            None => return false,
        },
        _ => return false,
    };
    match comparison {
        Comparison::Lt => ordering == Ordering::Less,
        Comparison::Lte => ordering != Ordering::Greater,
        Comparison::Gt => ordering == Ordering::Greater,
        Comparison::Gte => ordering != Ordering::Less,
    }
}

fn suggestion(name: &str, candidates: &[String]) -> Option<String> {
    fn distance(left: &str, right: &str) -> usize {
        let right: Vec<char> = right.chars().collect();
        let mut previous: Vec<usize> = (0..=right.len()).collect();
        for (i, lc) in left.chars().enumerate() {
            let mut current = vec![i + 1];
            for (j, rc) in right.iter().enumerate() {
                let cost = usize::from(lc != *rc);
                current.push(
                    (previous[j] + cost)
                        .min(previous[j + 1] + 1)
                        .min(current[j] + 1),
                );
            }
            previous = current;
        }
        previous[right.len()]
    }
    candidates
        .iter()
        .map(|candidate| (distance(name, candidate), candidate))
        .filter(|(distance, candidate)| *distance <= 2.max(candidate.len() / 4))
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate.clone())
}

fn unknown_field(control: &'static str, schema: &Schema<'_>, name: &str) -> CollectionError {
    let code = match control {
        "sort" => "invalid_sort",
        "select" => "invalid_select",
        "aggregate" => "invalid_aggregate",
        _ => "invalid_filter",
    };
    let mut err = CollectionError::new(
        code,
        control,
        format!("`{name}` is not a field of {}", schema.noun()),
    )
    .with_actual(name)
    .with_expected(schema.field_list());
    if let Some(candidate) = suggestion(name, &schema.candidates()) {
        err = err.with_hint(format!("did you mean `{candidate}`?"));
    } else if let Schema::Collection(spec) = schema
        && spec.metadata
        && !name.starts_with("metadata")
    {
        err = err.with_hint(format!(
            "metadata entries are addressed as `metadata.{name}`"
        ));
    }
    err
}

fn literal_for(
    control: &'static str,
    field: &FieldPath,
    ty: FieldType,
    value: &Value,
) -> Result<Literal, CollectionError> {
    let mismatch = || {
        CollectionError::new(
            if control == "filter" {
                "invalid_filter"
            } else {
                "invalid_aggregate"
            },
            control,
            format!(
                "`{}` holds {} values, so it cannot be compared with this JSON value",
                field.0,
                ty.label()
            ),
        )
        .with_actual(field.0.clone())
        .with_expected(ty.label())
    };
    if value.is_null() {
        return Ok(Literal::Null);
    }
    match ty {
        FieldType::String => value
            .as_str()
            .map(|text| Literal::Text(text.to_owned()))
            .ok_or_else(mismatch),
        FieldType::Number => numeric(value).map(Literal::Number).ok_or_else(mismatch),
        FieldType::Bool => value.as_bool().map(Literal::Bool).ok_or_else(mismatch),
        FieldType::Json => Ok(match numeric(value) {
            Some(number) if !value.is_string() => Literal::Number(number),
            number => Literal::Json(value.clone(), number),
        }),
    }
}

fn compile_filter(
    control: &'static str,
    schema: &Schema<'_>,
    expr: &FilterExpr,
) -> Result<Compiled, CollectionError> {
    let resolve = |field: &FieldPath| {
        schema
            .resolve(&field.0)
            .map(|(ty, _)| ty)
            .ok_or_else(|| unknown_field(control, schema, &field.0))
    };
    let leaf_literal =
        |field: &FieldPath, ty, value: &Value| literal_for(control, field, ty, value);
    Ok(match expr {
        FilterExpr::And(list) => Compiled::And(
            list.iter()
                .map(|nested| compile_filter(control, schema, nested))
                .collect::<Result<_, _>>()?,
        ),
        FilterExpr::Or(list) => Compiled::Or(
            list.iter()
                .map(|nested| compile_filter(control, schema, nested))
                .collect::<Result<_, _>>()?,
        ),
        FilterExpr::Not(inner) => Compiled::Not(Box::new(compile_filter(control, schema, inner)?)),
        FilterExpr::Eq(field, value) => {
            let ty = resolve(field)?;
            Compiled::Eq(Path::new(field), ty, leaf_literal(field, ty, value)?)
        }
        FilterExpr::Ne(field, value) => {
            let ty = resolve(field)?;
            Compiled::Ne(Path::new(field), ty, leaf_literal(field, ty, value)?)
        }
        FilterExpr::Lt(field, value)
        | FilterExpr::Lte(field, value)
        | FilterExpr::Gt(field, value)
        | FilterExpr::Gte(field, value) => {
            let ty = resolve(field)?;
            let code = if control == "filter" {
                "invalid_filter"
            } else {
                "invalid_aggregate"
            };
            if schema.is_list(&field.0) {
                return Err(CollectionError::new(
                    code,
                    control,
                    format!("`{}` holds a list, which cannot be range-compared", field.0),
                )
                .with_actual(field.0.clone())
                .with_hint("match list elements with `=` or `in [..]`"));
            }
            let comparison = match expr {
                FilterExpr::Lt(..) => Comparison::Lt,
                FilterExpr::Lte(..) => Comparison::Lte,
                FilterExpr::Gt(..) => Comparison::Gt,
                _ => Comparison::Gte,
            };
            let literal = match ty {
                FieldType::Number | FieldType::Json => numeric(value).map(Literal::Number),
                FieldType::String => value.as_str().map(|text| Literal::Text(text.to_owned())),
                FieldType::Bool => None,
            }
            .ok_or_else(|| {
                CollectionError::new(
                    code,
                    control,
                    format!(
                        "`{}` holds {} values; range comparisons need a {} literal",
                        field.0,
                        ty.label(),
                        if ty == FieldType::String {
                            "string"
                        } else {
                            "number"
                        }
                    ),
                )
                .with_actual(field.0.clone())
            })?;
            Compiled::Range(Path::new(field), ty, comparison, literal)
        }
        FilterExpr::In(field, values) | FilterExpr::Nin(field, values) => {
            let ty = resolve(field)?;
            let mut literals = values
                .iter()
                .map(|value| leaf_literal(field, ty, value))
                .collect::<Result<Vec<_>, _>>()?;
            if sorted_membership(field.as_str(), ty, literals.len()) {
                literals.sort_unstable_by(|a, b| membership_key(a).cmp(&membership_key(b)));
            }
            if matches!(expr, FilterExpr::In(..)) {
                Compiled::In(Path::new(field), ty, literals)
            } else {
                Compiled::Nin(Path::new(field), ty, literals)
            }
        }
        FilterExpr::Exists(field) => {
            resolve(field)?;
            Compiled::Exists(Path::new(field))
        }
        FilterExpr::IsNull(field) => {
            resolve(field)?;
            Compiled::IsNull(Path::new(field))
        }
    })
}

const NUMERIC_KEY_BYTES: usize = 256;
const IDENTITY_NUMBER_BYTES: usize = NUMERIC_KEY_BYTES + size_of::<(Numeric, String)>();

/// Variant order is the cross-type sort order. Each column uses a single
/// numeric variant for all of its rows and the corresponding cursor value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SortValue {
    Null,
    Bool(bool),
    Number(Numeric),
    // Keep the extra spelling outside ordinary sort slots. Only stored JSON
    // identities need to break numeric ties by canonical spelling.
    IdentityNumber(Box<(Numeric, String)>),
    Text(String),
    Other(String),
}

impl SortValue {
    fn from_value(
        value: &Value,
        field: &SortField,
        bytes: BytePolicy,
    ) -> Result<Self, CollectionError> {
        if value.is_null() {
            return Ok(Self::Null);
        }
        if matches!(field.ty, FieldType::Number | FieldType::Json) && numeric_may_allocate(value) {
            memory::ensure(
                NUMERIC_KEY_BYTES,
                bytes.scratch_bytes,
                "numeric ordering key",
            )?;
            if let Some(number) = numeric(value) {
                if !field.json_identity {
                    return Ok(Self::Number(number));
                }
                memory::ensure(
                    IDENTITY_NUMBER_BYTES,
                    bytes.scratch_bytes,
                    "JSON identity key",
                )?;
                let spelling = BytePolicy {
                    scratch_bytes: bytes.scratch_bytes - IDENTITY_NUMBER_BYTES,
                    ..bytes
                }
                .key(value)?;
                return Ok(Self::IdentityNumber(Box::new((number, spelling))));
            }
        }
        let text_key = |text: &str| Self::from_text(text, bytes);
        match field.ty {
            FieldType::Number => Self::other(value, bytes),
            FieldType::String => value
                .as_str()
                .map_or_else(|| Self::other(value, bytes), text_key),
            FieldType::Bool => value
                .as_bool()
                .map_or_else(|| Self::other(value, bytes), |v| Ok(Self::Bool(v))),
            FieldType::Json => value.as_bool().map_or_else(
                || {
                    value
                        .as_str()
                        .map_or_else(|| Self::other(value, bytes), text_key)
                },
                |flag| Ok(Self::Bool(flag)),
            ),
        }
    }

    fn other(value: &Value, bytes: BytePolicy) -> Result<Self, CollectionError> {
        Ok(Self::Other(bytes.key(value)?))
    }

    fn from_text(text: &str, bytes: BytePolicy) -> Result<Self, CollectionError> {
        memory::ensure(text.len(), bytes.scratch_bytes, "ordering key")?;
        Ok(Self::Text(text.to_owned()))
    }

    /// The key of a canonical JSON document, read from its text where that is exact.
    ///
    /// Objects and arrays order by their canonical rendering, which is the document
    /// itself. Scalars are decoded: a number or decimal string orders by value and a
    /// string by its unescaped text.
    fn from_canonical_json(
        json: &str,
        field: &SortField,
        bytes: BytePolicy,
    ) -> Result<Self, CollectionError> {
        if matches!(json.as_bytes().first(), Some(b'{' | b'[')) {
            memory::ensure(json.len(), bytes.scratch_bytes, "ordering key")?;
            return Ok(Self::Other(json.to_owned()));
        }
        Self::from_value(&decode_canonical_json(json)?, field, bytes)
    }
}

/// A row's position in the requested order.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RowKey {
    values: Vec<SortValue>,
    orders: Vec<Order>,
}

impl Ord for RowKey {
    fn cmp(&self, other: &Self) -> Ordering {
        for ((left, right), order) in self.values.iter().zip(&other.values).zip(&self.orders) {
            let ordering = left.cmp(right);
            if ordering != Ordering::Equal {
                return if order.is_ascending() {
                    ordering
                } else {
                    ordering.reverse()
                };
            }
        }
        Ordering::Equal
    }
}

impl PartialOrd for RowKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct Entry<R = Map> {
    key: RowKey,
    seq: u64,
    row: R,
    charge: usize,
}

impl<R> PartialEq for Entry<R> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl<R> Eq for Entry<R> {}

impl<R> Ord for Entry<R> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key.cmp(&other.key).then(self.seq.cmp(&other.seq))
    }
}

impl<R> PartialOrd for Entry<R> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// One row held as borrowed canonical text: its text field and its JSON field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanonicalRow<'a> {
    /// Value of the row's text field.
    pub(crate) text: &'a str,
    /// Canonical rendering of the row's JSON field, as ledger `Json` stores it.
    pub(crate) json: &'a str,
}

/// Decode stored canonical JSON under the active budget. A refused charge belongs
/// to the owner that set the budget, so a larger owner may serve the read.
fn decode_canonical_json(json: &str) -> Result<Value, CollectionError> {
    norito::json::from_str::<Value>(json).map_err(|error| {
        if error.is_decode_resource_limit() {
            memory::capacity("source decode")
        } else {
            CollectionError::new("internal", "row", "a stored JSON document did not parse")
        }
    })
}

/// Aggregate plan with resolved output columns.
struct AggregatePlan {
    spec: AggregateSpec,
    outputs: BTreeMap<String, FieldType>,
    /// Type of each metric's field (`Json` for `count`), in metric order.
    metric_types: Vec<FieldType>,
    having: Option<Compiled>,
}

/// A validated query bound to one collection.
pub struct Prepared<'q> {
    spec: &'static CollectionSpec,
    query: &'q ListQuery,
    filter: Option<Compiled>,
    aggregate: Option<AggregatePlan>,
    sort: Vec<SortField>,
    limit: usize,
    after: Option<RowKey>,
    after_position: Option<Vec<u64>>,
    /// Identity-ordered read: descending or not.
    ordered: Option<bool>,
    /// The cursor's `id` for an identity-ordered read.
    after_id: Option<String>,
    digest: [u8; DIGEST_BYTES],
    bytes: BytePolicy,
}

/// Where an identity-ordered page starts: strictly after `after` in
/// canonical identifier order (strictly before it when `descending`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrderedScan<'a> {
    /// The previous page's last examined `id`.
    pub(crate) after: Option<&'a str>,
    /// Whether rows are read in descending identifier order.
    pub(crate) descending: bool,
}

/// Block coordinates `(block_height, block_index)` of a positioned row.
pub type Position = (u64, u64);

/// Row fields holding a positioned row's coordinates.
const POSITION_FIELDS: [&str; 2] = ["block_height", "block_index"];

/// Validate `query` against `spec` and bind its cursor to the collection,
/// its `scope` (the path's account or asset definition, empty for top-level
/// collections), the filter, the sort and the aggregate.
///
/// # Errors
/// Returns the first rejected control.
pub fn prepare<'q>(
    spec: &'static CollectionSpec,
    scope: &str,
    query: &'q ListQuery,
    limits: &Limits,
) -> Result<Prepared<'q>, CollectionError> {
    struct SortText<'a>(&'a [iroha_torii_shared::list_query::SortKey]);
    impl core::fmt::Display for SortText<'_> {
        fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            for (index, key) in self.0.iter().enumerate() {
                if index != 0 {
                    out.write_str(",")?;
                }
                write!(out, "{key}")?;
            }
            Ok(())
        }
    }

    query.validate()?;
    let plan_charge = admit_query_plan(spec, query, limits.bytes)?;
    let mut scratch = plan_charge;
    let collection = Schema::Collection(spec);
    let filter = query
        .filter
        .as_ref()
        .map(|expr| compile_filter("filter", &collection, expr))
        .transpose()?;
    if let Some(select) = &query.select {
        for field in select {
            if collection.resolve(&field.0).is_none() {
                return Err(unknown_field("select", &collection, &field.0));
            }
        }
    }
    if spec.positioned > 0 {
        reject_unpositioned_controls(spec, query)?;
    }
    let aggregate = query
        .aggregate
        .as_ref()
        .map(|aggregate| plan_aggregate(spec, aggregate))
        .transpose()?;
    let sort = effective_sort(spec, query, aggregate.as_ref(), limits.bytes)?;
    let limit = query.limit.unwrap_or(limits.default_limit);
    if limit == 0 || limit > limits.max_limit {
        return Err(CollectionError::new(
            "invalid_limit",
            "limit",
            format!("`limit` must be between 1 and {}", limits.max_limit),
        )
        .with_actual(limit.to_string())
        .with_expected(format!("1..={}", limits.max_limit)));
    }
    let filter_text = query
        .filter
        .as_ref()
        .map(|filter| {
            BytePolicy {
                scratch_bytes: limits.bytes.scratch_bytes - scratch,
                ..limits.bytes
            }
            .key(filter)
        })
        .transpose()?
        .unwrap_or_default();
    scratch = memory::add(scratch, filter_text.capacity())?;
    let aggregate_text = query
        .aggregate
        .as_ref()
        .map(|aggregate| {
            BytePolicy {
                scratch_bytes: limits.bytes.scratch_bytes - scratch,
                ..limits.bytes
            }
            .key(aggregate)
        })
        .transpose()?
        .unwrap_or_default();
    scratch = memory::add(scratch, aggregate_text.capacity())?;

    let sort_text = BytePolicy {
        scratch_bytes: limits.bytes.scratch_bytes - scratch,
        ..limits.bytes
    }
    .display(&SortText(&query.sort))?;
    scratch = memory::add(scratch, sort_text.capacity())?;
    let digest = cursor::digest(
        &[spec.id, scope, &filter_text, &sort_text, &aggregate_text],
        limits.bytes.scratch_bytes - scratch,
    )?;
    drop(filter_text);
    drop(aggregate_text);
    drop(sort_text);
    let ordered = (spec.ordered && aggregate.is_none())
        .then(|| match query.sort.as_slice() {
            [] => Some(false),
            [key] if key.key.0 == "id" => Some(!key.order.is_ascending()),
            _ => None,
        })
        .flatten();
    let mut after_id = None;
    let (after, after_position) = match query.cursor.as_deref() {
        None => (None, None),
        Some(token) if spec.positioned > 0 => (
            None,
            Some(
                decode_position(spec, &digest, token, limits.bytes.row_bytes)
                    .map_err(cursor_error)?,
            ),
        ),
        Some(token) => {
            let values =
                cursor::decode(token, spec.tag, &digest, sort.len(), limits.bytes.row_bytes)
                    .map_err(cursor_error)?;
            let mut remaining = limits.bytes.scratch_bytes - plan_charge;
            if ordered.is_some() {
                let id = values[0]
                    .as_str()
                    .ok_or_else(|| cursor_error(CursorError::Malformed))?;
                memory::ensure(id.len(), remaining, "retained cursor identity")?;
                remaining -= id.len();
                after_id = Some(id.to_owned());
            }
            (
                Some(key_from_values(
                    &sort,
                    &values,
                    BytePolicy {
                        scratch_bytes: remaining,
                        ..limits.bytes
                    },
                )?),
                None,
            )
        }
    };
    // The compiled plan and decoded cursor remain alive for the entire scan
    // and projection. They share the scratch phase with runtime keys; they
    // cannot each consume that phase's full ceiling independently.
    let retained_cursor_bytes = memory::add(
        after.as_ref().map(row_key_bytes).transpose()?.unwrap_or(0),
        memory::add(
            after_id.as_ref().map_or(0, String::capacity),
            after_position
                .as_ref()
                .map(|position| memory::slots::<u64>(position.capacity()))
                .transpose()?
                .unwrap_or(0),
        )?,
    )?;
    let retained_plan_bytes = memory::add(plan_charge, retained_cursor_bytes)?;
    memory::ensure(
        retained_plan_bytes,
        limits.bytes.scratch_bytes,
        "retained query plan and cursor",
    )?;
    Ok(Prepared {
        spec,
        query,
        filter,
        aggregate,
        sort,
        limit: usize::try_from(limit).unwrap_or(usize::MAX),
        after,
        after_position,
        ordered,
        after_id,
        digest,
        bytes: BytePolicy {
            scratch_bytes: limits.bytes.scratch_bytes - retained_plan_bytes,
            ..limits.bytes
        },
    })
}

/// Admit owned query compilation before copying paths, literals or aggregate
/// plans. Container charges include native collection growth and Numeric's
/// bounded 512-bit arithmetic scratch; error rendering shares this phase.
fn admit_query_plan(
    spec: &CollectionSpec,
    query: &ListQuery,
    bytes: BytePolicy,
) -> Result<usize, CollectionError> {
    fn path(field: &FieldPath) -> Result<usize, CollectionError> {
        memory::add(
            field
                .0
                .len()
                .checked_mul(4)
                .ok_or_else(|| memory::capacity("query paths"))?,
            memory::slots::<String>(field.0.split('.').count().saturating_mul(2))?,
        )
    }
    fn literal(value: &Value) -> Result<usize, CollectionError> {
        memory::add(
            memory::value_heap_bytes(value)?
                .checked_mul(2)
                .ok_or_else(|| memory::capacity("query literals"))?,
            512,
        )
    }
    fn filter(expr: &FilterExpr) -> Result<usize, CollectionError> {
        let base = core::mem::size_of::<Compiled>();
        let extra = match expr {
            FilterExpr::And(children) | FilterExpr::Or(children) => children.iter().try_fold(
                memory::slots::<Compiled>(children.len().saturating_mul(2))?,
                |sum, child| memory::add(sum, filter(child)?),
            )?,
            FilterExpr::Not(inner) => memory::add(base, filter(inner)?)?,
            FilterExpr::Eq(field, value)
            | FilterExpr::Ne(field, value)
            | FilterExpr::Lt(field, value)
            | FilterExpr::Lte(field, value)
            | FilterExpr::Gt(field, value)
            | FilterExpr::Gte(field, value) => memory::add(path(field)?, literal(value)?)?,
            FilterExpr::In(field, values) | FilterExpr::Nin(field, values) => {
                values.iter().try_fold(
                    memory::add(
                        path(field)?,
                        memory::slots::<Literal>(values.len().saturating_mul(2))?,
                    )?,
                    |sum, value| memory::add(sum, literal(value)?),
                )?
            }
            FilterExpr::Exists(field) | FilterExpr::IsNull(field) => path(field)?,
        };
        memory::add(base, extra)
    }
    let mut charge = memory::add(
        sort_plan_bytes(spec, query)?,
        query.filter.as_ref().map(filter).transpose()?.unwrap_or(0),
    )?;
    for key in &query.sort {
        charge = memory::add(charge, path(&key.key)?)?;
    }
    if let Some(select) = &query.select {
        for field in select {
            charge = memory::add(charge, path(field)?)?;
        }
    }
    if let Some(aggregate) = &query.aggregate {
        for field in &aggregate.group_by {
            charge = memory::add(charge, memory::add(path(field)?, 512)?)?;
        }
        for metric in &aggregate.metrics {
            charge = memory::add(
                charge,
                memory::add(metric.alias.len().saturating_mul(4), 1024)?,
            )?;
            if let Some(field) = &metric.field {
                charge = memory::add(charge, path(field)?)?;
            }
        }
        if let Some(having) = &aggregate.having {
            charge = memory::add(charge, filter(having)?)?;
        }
    }
    memory::ensure(charge, bytes.scratch_bytes, "query plan")?;
    Ok(charge)
}

/// Admit the one exact sort vector and every field name it can own. Identity
/// names already present in the initial order may be skipped; charging all of
/// them keeps this bound independent of the later schema validation.
fn sort_plan_capacity(spec: &CollectionSpec, query: &ListQuery) -> Result<usize, CollectionError> {
    let initial = if !query.sort.is_empty() {
        query.sort.len()
    } else if let Some(aggregate) = &query.aggregate {
        aggregate.group_by.len()
    } else {
        spec.default_sort.len()
    };
    let identities = query
        .aggregate
        .as_ref()
        .map_or(spec.identity.len(), |aggregate| aggregate.group_by.len());
    memory::add(initial, identities)
}

fn sort_plan_bytes(spec: &CollectionSpec, query: &ListQuery) -> Result<usize, CollectionError> {
    let mut charge = memory::slots::<SortField>(sort_plan_capacity(spec, query)?)?;
    if !query.sort.is_empty() {
        for key in &query.sort {
            charge = memory::add(charge, key.key.0.len())?;
        }
    } else if let Some(aggregate) = &query.aggregate {
        for field in &aggregate.group_by {
            charge = memory::add(charge, field.0.len())?;
        }
    } else {
        for (name, _) in spec.default_sort {
            charge = memory::add(charge, name.len())?;
        }
    }
    if let Some(aggregate) = &query.aggregate {
        for field in &aggregate.group_by {
            charge = memory::add(charge, field.0.len())?;
        }
    } else {
        for name in spec.identity {
            charge = memory::add(charge, name.len())?;
        }
    }
    Ok(charge)
}

/// Collections whose pages may continue strictly below a completely examined public block.
fn continues_at_block_boundaries(spec: &CollectionSpec) -> bool {
    spec.tag == super::specs::ACCOUNT_HISTORY.tag
        || spec.tag == super::specs::ASSET_MOVEMENTS.tag
        || spec.tag == super::specs::TRIGGER_COMPLETIONS.tag
}

fn decode_position(
    spec: &CollectionSpec,
    digest: &[u8; DIGEST_BYTES],
    token: &str,
    allocation_bytes: usize,
) -> Result<Vec<u64>, CursorError> {
    let values = cursor::decode(token, spec.tag, digest, spec.positioned, allocation_bytes)?;
    // Account-history, asset-movement and trigger-completion pages may finish
    // between complete public blocks without seeing a visible row. Null coordinates
    // name that block boundary, never a hidden transaction or movement inside it.
    if continues_at_block_boundaries(spec)
        && matches!(values.as_slice(), [_, Value::Null, Value::Null])
    {
        let height = values[0]
            .as_u64()
            .filter(|height| *height > 0)
            .ok_or(CursorError::Malformed)?;
        return Ok(vec![height]);
    }
    let position: Vec<u64> = values
        .iter()
        .map(|value| value.as_u64().ok_or(CursorError::Malformed))
        .collect::<Result<_, _>>()?;
    if position.first() == Some(&0) {
        return Err(CursorError::Malformed);
    }
    Ok(position)
}

/// Inclusive range of `height_field` implied by `filter`'s top-level
/// conjuncts: `(0, u64::MAX)` when nothing bounds it, `low > high` for a
/// contradiction. Disjunctions and negations never narrow it, so every row
/// the complete filter matches stays inside the range and a height-ordered
/// walk may start at its top and stop below its bottom.
pub fn conjunctive_height_range(filter: Option<&FilterExpr>, height_field: &str) -> (u64, u64) {
    let mut range = (0, u64::MAX);
    if let Some(filter) = filter {
        narrow_height_range(height_field, filter, &mut range);
    }
    range
}

fn narrow_height_range(height_field: &str, expr: &FilterExpr, range: &mut (u64, u64)) {
    // Quoted bounds narrow only in the canonical decimal spelling the row
    // filter compares numerically; fractions and integers wider than `u64`
    // leave the walk unbounded on that side.
    let bound = |field: &FieldPath, value: &Value| {
        (field.0 == height_field)
            .then(|| {
                value.as_u64().or_else(|| {
                    value
                        .as_str()
                        .filter(|text| is_decimal_text(text))?
                        .parse()
                        .ok()
                })
            })
            .flatten()
    };
    match expr {
        FilterExpr::And(list) => list
            .iter()
            .for_each(|nested| narrow_height_range(height_field, nested, range)),
        FilterExpr::Eq(field, value) => {
            if let Some(height) = bound(field, value) {
                range.0 = range.0.max(height);
                range.1 = range.1.min(height);
            }
        }
        FilterExpr::Gte(field, value) => {
            if let Some(height) = bound(field, value) {
                range.0 = range.0.max(height);
            }
        }
        FilterExpr::Gt(field, value) => {
            if let Some(height) = bound(field, value) {
                range.0 = range.0.max(height.saturating_add(1));
            }
        }
        FilterExpr::Lte(field, value) => {
            if let Some(height) = bound(field, value) {
                range.1 = range.1.min(height);
            }
        }
        FilterExpr::Lt(field, value) => {
            if let Some(height) = bound(field, value) {
                range.1 = range.1.min(height.saturating_sub(1));
            }
        }
        _ => {}
    }
}

fn reject_unpositioned_controls(
    spec: &CollectionSpec,
    query: &ListQuery,
) -> Result<(), CollectionError> {
    if !query.sort.is_empty() {
        return Err(CollectionError::new(
            "invalid_sort",
            "sort",
            format!(
                "`{}` rows are returned newest first and cannot be re-sorted",
                spec.id
            ),
        )
        .with_hint("omit `sort`; filter on `block_height` or `timestamp_ms` to select a range"));
    }
    if query.include_total {
        return Err(CollectionError::new(
            "invalid_include_total",
            "include_total",
            format!(
                "totals are not available for `{}`: counting would scan the whole history",
                spec.id
            ),
        ));
    }
    if query.aggregate.is_some() {
        return Err(CollectionError::new(
            "invalid_aggregate",
            "aggregate",
            format!(
                "aggregates are not available for `{}`: they would scan the whole history",
                spec.id
            ),
        ));
    }
    Ok(())
}

fn cursor_error(err: CursorError) -> CollectionError {
    CollectionError::new("invalid_cursor", "cursor", err.message())
}

fn effective_sort(
    spec: &'static CollectionSpec,
    query: &ListQuery,
    aggregate: Option<&AggregatePlan>,
    bytes: BytePolicy,
) -> Result<Vec<SortField>, CollectionError> {
    let schema = aggregate.map_or(Schema::Collection(spec), |plan| {
        Schema::Aggregate(&plan.outputs)
    });
    memory::ensure(
        sort_plan_bytes(spec, query)?,
        bytes.scratch_bytes,
        "sort plan",
    )?;
    let mut fields = memory::vector(
        sort_plan_capacity(spec, query)?,
        bytes.scratch_bytes,
        "sort plan fields",
    )?;
    let sort_field = |name: &str, order, ty| SortField {
        name: name.to_owned(),
        order,
        ty,
        json_identity: ty == FieldType::Json
            && aggregate.is_none()
            && spec.identity.contains(&name),
    };
    for key in &query.sort {
        let Some((ty, sortable)) = schema.resolve(&key.key.0) else {
            return Err(unknown_field("sort", &schema, &key.key.0));
        };
        if !sortable {
            return Err(CollectionError::new(
                "invalid_sort",
                "sort",
                format!("`{}` cannot be sorted on", key.key.0),
            )
            .with_actual(key.key.0.clone())
            .with_expected(schema.sortable_list()));
        }
        fields.push(sort_field(&key.key.0, key.order, ty));
    }
    if fields.is_empty() {
        if let Some(plan) = aggregate {
            for field in &plan.spec.group_by {
                let ty = schema
                    .resolve(&field.0)
                    .map_or(FieldType::Json, |(ty, _)| ty);
                fields.push(sort_field(&field.0, Order::Asc, ty));
            }
        } else {
            for (name, order) in spec.default_sort {
                let ty = schema.resolve(name).map_or(FieldType::Json, |(ty, _)| ty);
                fields.push(sort_field(name, *order, ty));
            }
        }
    }
    let mut append_identity = |name: &str| {
        if !fields.iter().any(|field| field.name == name) {
            let ty = schema.resolve(name).map_or(FieldType::Json, |(ty, _)| ty);
            fields.push(sort_field(name, Order::Asc, ty));
        }
    };
    if let Some(plan) = aggregate {
        for field in &plan.spec.group_by {
            append_identity(&field.0);
        }
    } else {
        for name in spec.identity {
            append_identity(name);
        }
    }
    Ok(fields)
}

fn plan_aggregate(
    spec: &'static CollectionSpec,
    aggregate: &AggregateSpec,
) -> Result<AggregatePlan, CollectionError> {
    let collection = Schema::Collection(spec);
    let invalid = |message: String| CollectionError::new("invalid_aggregate", "aggregate", message);
    let mut outputs = BTreeMap::new();
    let mut metric_types = Vec::with_capacity(aggregate.metrics.len());
    for group in &aggregate.group_by {
        let Some((ty, _)) = collection.resolve(&group.0) else {
            return Err(unknown_field("aggregate", &collection, &group.0));
        };
        if !ty.is_scalar() && !group.0.starts_with("metadata.") {
            return Err(invalid(format!(
                "`group_by` field `{}` is not a scalar",
                group.0
            )));
        }
        if outputs.insert(group.0.clone(), ty).is_some() {
            return Err(invalid(format!("`group_by` lists `{}` twice", group.0)));
        }
    }
    // A scalar and a child of that scalar cannot both survive insert_path.
    // Losing either value also loses part of the group's cursor identity.
    for group in &aggregate.group_by {
        for (dot, _) in group.0.match_indices('.') {
            let parent = &group.0[..dot];
            if outputs.contains_key(parent) {
                return Err(invalid(format!(
                    "`group_by` field `{parent}` collides with its child `{}`",
                    group.0
                )));
            }
        }
    }
    for metric in &aggregate.metrics {
        let alias_ok = metric
            .alias
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
            && metric
                .alias
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        if !alias_ok {
            return Err(invalid(format!(
                "metric alias `{}` must be an identifier such as `total_supply`",
                metric.alias
            )));
        }
        // Group values are written at their paths; an alias naming the first
        // segment of one would overwrite it.
        if let Some(group) = aggregate.group_by.iter().find(|group| {
            group
                .0
                .split('.')
                .next()
                .is_some_and(|segment| segment == metric.alias)
                && group.0 != metric.alias
        }) {
            return Err(invalid(format!(
                "metric alias `{}` collides with the group field `{}`",
                metric.alias, group.0
            )));
        }
        match (metric.r#fn, &metric.field) {
            (AggregateFn::Count, None) => metric_types.push(FieldType::Json),
            (AggregateFn::Count, Some(_)) => {
                return Err(invalid(
                    "`count` counts rows and takes no `field`".to_owned(),
                ));
            }
            (_, None) => {
                return Err(invalid(format!(
                    "`{}` needs a `field`",
                    metric.r#fn.as_str()
                )));
            }
            (function, Some(field)) => {
                let Some((ty, _)) = collection.resolve(&field.0) else {
                    return Err(unknown_field("aggregate", &collection, &field.0));
                };
                let numeric_fn = !matches!(function, AggregateFn::DistinctCount);
                if numeric_fn && !matches!(ty, FieldType::Number | FieldType::Json) {
                    return Err(invalid(format!(
                        "`{}` needs a numeric field; `{}` holds {} values",
                        function.as_str(),
                        field.0,
                        ty.label()
                    )));
                }
                metric_types.push(ty);
            }
        }
        if outputs
            .insert(metric.alias.clone(), FieldType::Number)
            .is_some()
        {
            return Err(invalid(format!(
                "output column `{}` is defined twice",
                metric.alias
            )));
        }
    }
    let having = aggregate
        .having
        .as_ref()
        .map(|expr| compile_filter("aggregate", &Schema::Aggregate(&outputs), expr))
        .transpose()?;
    Ok(AggregatePlan {
        spec: aggregate.clone(),
        outputs,
        metric_types,
        having,
    })
}

fn key_from_values(
    sort: &[SortField],
    values: &[Value],
    bytes: BytePolicy,
) -> Result<RowKey, CollectionError> {
    let mut charge = memory::add(
        memory::slots::<SortValue>(sort.len())?,
        memory::slots::<Order>(sort.len())?,
    )?;
    memory::ensure(charge, bytes.scratch_bytes, "ordering key containers")?;
    let mut keys = memory::vector(sort.len(), bytes.scratch_bytes, "ordering key containers")?;
    let mut orders = memory::vector(sort.len(), bytes.scratch_bytes, "ordering key containers")?;
    for (field, value) in sort.iter().zip(values) {
        let remaining = bytes.scratch_bytes - charge;
        let key = SortValue::from_value(
            value,
            field,
            BytePolicy {
                scratch_bytes: remaining,
                ..bytes
            },
        )?;
        charge = memory::add(charge, sort_value_bytes(&key))?;
        memory::ensure(charge, bytes.scratch_bytes, "ordering keys")?;
        keys.push(key);
        orders.push(field.order);
    }
    Ok(RowKey {
        values: keys,
        orders,
    })
}

fn sort_value_bytes(value: &SortValue) -> usize {
    match value {
        SortValue::Text(v) | SortValue::Other(v) => v.capacity(),
        SortValue::Number(_) => NUMERIC_KEY_BYTES,
        SortValue::IdentityNumber(key) => IDENTITY_NUMBER_BYTES + key.1.capacity(),
        _ => 0,
    }
}

fn row_key_bytes(key: &RowKey) -> Result<usize, CollectionError> {
    let containers = memory::add(
        memory::slots::<SortValue>(key.values.capacity())?,
        memory::slots::<Order>(key.orders.capacity())?,
    )?;
    key.values.iter().try_fold(containers, |sum, value| {
        memory::add(sum, sort_value_bytes(value))
    })
}

fn field_value<'r>(row: &'r Map, name: &str) -> Option<&'r Value> {
    if let Some(value) = row.get(name) {
        return Some(value);
    }
    let mut segments = name.split('.');
    let mut current = row.get(segments.next()?)?;
    for segment in segments {
        current = current.as_object()?.get(segment)?;
    }
    Some(current)
}

/// Heap a projected copy of `row` allocates: the shared container shape plus each
/// selected value, or the per-path charge when the shape is not a plain trie.
fn projected_row_bytes(
    row: &Map,
    select: &[FieldPath],
    shape: Option<usize>,
) -> Result<usize, CollectionError> {
    select.iter().try_fold(shape.unwrap_or(0), |bytes, field| {
        let value = field_value(row, &field.0);
        let charge = match shape {
            Some(_) => value
                .map(memory::value_heap_bytes)
                .transpose()?
                .unwrap_or(0),
            None => memory::path_copy_bytes(&field.0, value)?,
        };
        memory::add(bytes, charge)
    })
}

fn insert_path(target: &mut Map, name: &str, value: Value) {
    let mut segments = name.split('.').peekable();
    let mut current = target;
    while let Some(segment) = segments.next() {
        if segments.peek().is_none() {
            current.insert(segment.to_owned(), value);
            return;
        }
        // Look the segment up borrowed: an existing container keeps its key, so a
        // shared prefix never allocates a second copy of it.
        if !current.contains_key(segment) {
            current.insert(segment.to_owned(), Value::Object(Map::new()));
        }
        let slot = current
            .get_mut(segment)
            .expect("the container was just ensured");
        if !slot.is_object() {
            *slot = Value::Object(Map::new());
        }
        let Value::Object(next) = slot else {
            unreachable!("slot was just made an object")
        };
        current = next;
    }
}

impl Prepared<'_> {
    /// Remaining phase ceilings after the persistent plan and cursor are charged.
    pub(crate) const fn runtime_bytes(&self) -> BytePolicy {
        self.bytes
    }
    /// Rows per page.
    pub(crate) fn limit(&self) -> usize {
        self.limit
    }

    /// Coordinates a positioned read resumes strictly before.
    pub(crate) fn resume_position(&self) -> Option<Position> {
        self.after_position
            .as_ref()
            .filter(|position| position.len() >= 2)
            .map(|position| (position[0], position[1]))
    }

    /// Three coordinates a multi-row history read resumes strictly before.
    pub(crate) fn resume_subrow_position(&self) -> Option<(u64, u64, u64)> {
        self.after_position
            .as_ref()
            .filter(|position| position.len() == 3)
            .map(|position| (position[0], position[1], position[2]))
    }

    /// Account history, asset movements and trigger completions continue strictly
    /// below this completely scanned public block.
    pub(crate) fn resume_before_block(&self) -> Option<u64> {
        self.after_position
            .as_ref()
            .filter(|position| position.len() == 1)
            .map(|position| position[0])
    }

    /// Preserve bounded scan progress without disclosing hidden subrow coordinates.
    pub(crate) fn block_boundary_page(
        &self,
        items: Vec<Map>,
        height: u64,
    ) -> Result<RowPage, CollectionError> {
        if !continues_at_block_boundaries(self.spec) || height == 0 {
            return Err(cursor_error(CursorError::Malformed));
        }
        Ok(RowPage {
            items,
            next_cursor: Some(cursor::encode(
                self.spec.tag,
                &self.digest,
                &[Value::from(height), Value::Null, Value::Null],
                self.bytes.scratch_bytes,
            )?),
            total: None,
        })
    }

    /// Encode the last examined subrow without skipping remaining rows in its output.
    pub(crate) fn subrow_page(
        &self,
        items: Vec<Map>,
        resume: Option<(u64, u64, u64)>,
    ) -> Result<RowPage, CollectionError> {
        Ok(RowPage {
            items,
            next_cursor: resume
                .map(|(height, index, movement)| {
                    cursor::encode(
                        self.spec.tag,
                        &self.digest,
                        &[
                            Value::from(height),
                            Value::from(index),
                            Value::from(movement),
                        ],
                        self.bytes.scratch_bytes,
                    )
                })
                .transpose()?,
            total: None,
        })
    }

    /// Inclusive `block_height` range implied by the filter's top-level
    /// conjuncts; history walks start at its top and stop below its bottom.
    pub(crate) fn height_range(&self) -> (u64, u64) {
        conjunctive_height_range(self.query.filter.as_ref(), POSITION_FIELDS[0])
    }

    /// The cursor after `row`.
    ///
    /// # Errors
    /// Rejects sort values too large to fit in a cursor: issuing one would
    /// only make the next request fail.
    fn cursor_after(&self, row: &Map) -> Result<String, CollectionError> {
        let values = self.key_values(row)?;
        self.cursor_from_values(&values, memory::slots::<&Value>(values.capacity())?)
    }

    /// Encode a cursor from sort values, refusing ones too large to accept.
    fn cursor_from_values<T: norito::json::JsonSerialize>(
        &self,
        values: &[T],
        retained_scratch_bytes: usize,
    ) -> Result<String, CollectionError> {
        // Count and refuse the borrowed key before the cursor encoder owns text
        // or base64 storage; encoding cannot copy a large metadata graph.
        memory::ensure(
            retained_scratch_bytes,
            self.bytes.scratch_bytes,
            "retained cursor source",
        )?;
        let token = cursor::encode(
            self.spec.tag,
            &self.digest,
            values,
            self.bytes.scratch_bytes - retained_scratch_bytes,
        )?;
        if token.len() > CURSOR_MAX_BYTES {
            return Err(CollectionError::new(
                "invalid_sort",
                "sort",
                format!(
                    "a row's sort values need a {}-byte cursor, more than the {CURSOR_MAX_BYTES} bytes a cursor may hold",
                    token.len()
                ),
            )
            .with_hint("sort by fields with shorter values"));
        }
        Ok(token)
    }

    /// A page of a positioned read; `resume` is where the next page starts
    /// (exclusive), `None` once history is exhausted.
    pub(crate) fn positioned_page(
        &self,
        items: Vec<Map>,
        resume: Option<Position>,
    ) -> Result<RowPage, CollectionError> {
        Ok(RowPage {
            items,
            next_cursor: resume
                .map(|(height, index)| {
                    cursor::encode(
                        self.spec.tag,
                        &self.digest,
                        &[Value::from(height), Value::from(index)],
                        self.bytes.scratch_bytes,
                    )
                })
                .transpose()?,
            total: None,
        })
    }

    /// Return a cheap source prefix only when it proves the full filter false.
    /// Unknown top-level fields stay undecided. Returning the rejected prefix
    /// preserves its visible identity for sparse-page continuation; a complete
    /// row is required for every source that might match.
    pub(crate) fn rejected_source_prefix(
        &self,
        source: impl FnOnce() -> Result<Map, CollectionError>,
    ) -> Result<Option<Map>, CollectionError> {
        if self.filter.is_none() {
            return Ok(None);
        }
        let row = source()?;
        Ok(self.rejects_prefix(&row).then_some(row))
    }

    /// Whether the fields already present in `row` prove the full filter false.
    /// A top-level field that is still missing leaves its comparisons undecided.
    pub(crate) fn rejects_prefix(&self, row: &Map) -> bool {
        self.filter
            .as_ref()
            .is_some_and(|filter| filter.matches_partial(row) == Some(false))
    }

    /// Whether `row` passes the filter.
    pub(crate) fn matches(&self, row: &Map) -> bool {
        self.filter
            .as_ref()
            .is_none_or(|filter| filter.matches(row))
    }

    fn key_values<'r>(&self, row: &'r Map) -> Result<Vec<&'r Value>, CollectionError> {
        let mut values = memory::vector(
            self.sort.len(),
            self.bytes.scratch_bytes,
            "cursor key references",
        )?;
        for field in &self.sort {
            values.push(field_value(row, &field.name).unwrap_or(&Value::Null));
        }
        Ok(values)
    }

    fn key_of(&self, row: &Map) -> Result<RowKey, CollectionError> {
        self.key_with(|field, bytes| {
            field_value(row, &field.name).map_or(Ok(SortValue::Null), |value| {
                SortValue::from_value(value, field, bytes)
            })
        })
    }

    /// The same key as [`Self::key_of`] on the decoded row, read from canonical text.
    fn canonical_key(
        &self,
        fields: CanonicalFields,
        row: CanonicalRow<'_>,
    ) -> Result<RowKey, CollectionError> {
        self.key_with(|field, bytes| {
            if field.name == fields.json {
                SortValue::from_canonical_json(row.json, field, bytes)
            } else if field.name == fields.text {
                SortValue::from_text(row.text, bytes)
            } else {
                Ok(SortValue::Null)
            }
        })
    }

    fn key_with(
        &self,
        value_of: impl Fn(&SortField, BytePolicy) -> Result<SortValue, CollectionError>,
    ) -> Result<RowKey, CollectionError> {
        let mut charge = memory::add(
            memory::slots::<SortValue>(self.sort.len())?,
            memory::slots::<Order>(self.sort.len())?,
        )?;
        memory::ensure(charge, self.bytes.scratch_bytes, "ordering key containers")?;
        let mut values = memory::vector(
            self.sort.len(),
            self.bytes.scratch_bytes,
            "ordering key containers",
        )?;
        let mut orders = memory::vector(
            self.sort.len(),
            self.bytes.scratch_bytes,
            "ordering key containers",
        )?;
        for field in &self.sort {
            let key = value_of(
                field,
                BytePolicy {
                    scratch_bytes: self.bytes.scratch_bytes - charge,
                    ..self.bytes
                },
            )?;
            charge = memory::add(charge, sort_value_bytes(&key))?;
            memory::ensure(charge, self.bytes.scratch_bytes, "ordering keys")?;
            values.push(key);
            orders.push(field.order);
        }
        Ok(RowKey { values, orders })
    }

    fn after_cursor(&self, key: &RowKey) -> bool {
        self.after
            .as_ref()
            .is_none_or(|after| key.cmp(after) == Ordering::Greater)
    }

    /// The seek of an identity-ordered read, when this read is one: the
    /// producer then streams rows in canonical identifier order from the
    /// cursor into [`Self::execute_ordered`].
    pub(crate) fn ordered_scan(&self) -> Option<OrderedScan<'_>> {
        self.ordered.map(|descending| OrderedScan {
            after: self.after_id.as_deref(),
            descending,
        })
    }

    /// Execute an identity-ordered read over storage entries in the requested
    /// order. Each entry carries whether its key is past the cursor and its
    /// visible row, if any. Hidden entries still consume the scan budget.
    ///
    /// The page stops after `limit` matches, or once it has examined
    /// [`Limits::ordered_page_scan_budget`] rows; a short page then carries a
    /// cursor at the last examined visible row, so sparse matches stay reachable
    /// page by page without revealing hidden keys. Totals require entries from
    /// the start of the collection, including those before the cursor, within
    /// [`Limits::max_scanned_rows`].
    ///
    /// # Errors
    /// Fails when a total exceeds the scan limit, no visible continuation can
    /// be established within the page budget, or a visible row lacks its `id`.
    pub(crate) fn execute_ordered<I>(
        &self,
        rows: I,
        limits: &Limits,
    ) -> Result<RowPage, CollectionError>
    where
        I: IntoIterator<Item = (bool, Option<Map>)>,
    {
        debug_assert!(self.ordered.is_some(), "only identity-ordered reads stream");
        let mut items =
            memory::vector(self.limit, self.bytes.retained_bytes, "ordered page slots")?;
        let mut retained = memory::slots::<Map>(items.capacity())?;
        let mut scanned = 0usize;
        let mut total = 0u64;
        let mut has_more = false;
        let mut last_examined = None;
        let mut stopped_early = false;
        for (after_cursor, row) in rows {
            scanned += 1;
            if self.query.include_total && scanned > limits.max_scanned_rows {
                return Err(CollectionError::new(
                    "query_scan_limit_exceeded",
                    "include_total",
                    format!(
                        "counting would examine more than {} rows; add a more selective filter or omit `include_total`",
                        limits.max_scanned_rows
                    ),
                ));
            }
            if let Some(row) = row {
                let row_charge = memory::map_heap_bytes(&row)?;
                memory::ensure(row_charge, self.bytes.row_bytes, "current row")?;
                let id = row.get("id").and_then(Value::as_str).ok_or_else(|| {
                    CollectionError::new("invalid_query", "query", "a row has no `id`")
                })?;
                memory::ensure(
                    memory::add(last_examined.as_ref().map_or(0, String::capacity), id.len())?,
                    self.bytes.scratch_bytes,
                    "overlapping continuation keys",
                )?;
                let id = id.to_owned();
                if self.matches(&row) {
                    total += 1;
                    if after_cursor {
                        if items.len() < self.limit {
                            retained = memory::add(retained, row_charge)?;
                            memory::ensure(
                                retained,
                                self.bytes.retained_bytes,
                                "ordered page rows",
                            )?;
                            items.push(row);
                        } else {
                            has_more = true;
                            if !self.query.include_total {
                                break;
                            }
                        }
                    }
                }
                if after_cursor {
                    last_examined = Some(id);
                }
            }
            if !self.query.include_total && scanned >= limits.ordered_page_scan_budget {
                if last_examined.is_none() {
                    return Err(CollectionError::new(
                        "query_scan_limit_exceeded",
                        "filter",
                        "the page scan budget was exhausted before a visible continuation; narrow the query",
                    ));
                }
                stopped_early = true;
                break;
            }
        }
        let resume_id = if has_more {
            // The selected page already owns its final identity. Release the
            // previous scan key before copying that identity for the cursor.
            drop(last_examined);
            items
                .last()
                .and_then(|row| row.get("id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else if stopped_early {
            last_examined
        } else {
            None
        };
        let next_cursor = resume_id
            .map(|id| {
                let charge = id.capacity();
                self.cursor_from_values(&[Value::from(id)], charge)
            })
            .transpose()?;
        Ok(RowPage {
            items,
            next_cursor,
            total: self.query.include_total.then_some(total),
        })
    }

    /// Execute against the collection's candidate rows (unordered).
    ///
    /// # Errors
    /// Fails when the scan or aggregate budgets are exceeded.
    pub(crate) fn execute<I>(&self, rows: I, limits: &Limits) -> Result<RowPage, CollectionError>
    where
        I: IntoIterator<Item = Map>,
    {
        self.execute_entries(rows.into_iter().map(Some), limits)
    }

    /// Execute an unordered read over rows held as canonical text.
    ///
    /// Ledger `Json` stores one canonical rendering of each document, so the filter,
    /// the total, the order and the cursor seek read that text, and an object or array
    /// is decoded only if its row is on the returned page. A long list of them therefore
    /// costs one scan, not the request's cumulative decode budget. What the text cannot
    /// settle is decoded under that budget: a scalar's ordering key, a non-object value
    /// under a predicate on the JSON field, and every row of an aggregate, whose metrics
    /// read decoded values. A refused decode is the owner's capacity refusal, so a larger
    /// owner may serve the same read.
    ///
    /// # Errors
    /// Fails when the scan or byte budgets are exceeded.
    pub(crate) fn execute_canonical<'r, I>(
        &self,
        fields: CanonicalFields,
        rows: I,
        limits: &Limits,
    ) -> Result<RowPage, CollectionError>
    where
        I: IntoIterator<Item = CanonicalRow<'r>>,
    {
        if self.aggregate.is_some() {
            let mut failure = None;
            let decoded = rows
                .into_iter()
                .map_while(|row| match self.canonical_row(fields, row) {
                    Ok(row) => Some(Some(row)),
                    Err(error) => {
                        failure = Some(error);
                        None
                    }
                });
            let page = self.execute_entries(decoded, limits);
            return match failure {
                Some(error) => Err(error),
                None => page,
            };
        }
        let mut kept = self.heap()?;
        let mut retained = memory::slots::<Entry<CanonicalRow<'r>>>(kept.capacity())?;
        let mut scanned = 0usize;
        let mut total = 0u64;
        let mut seq = 0u64;
        for row in rows {
            scanned += 1;
            if scanned > limits.max_scanned_rows {
                return Err(scan_limit_exceeded(limits));
            }
            if !self.canonical_row_matches(fields, row)? {
                continue;
            }
            total += 1;
            let key = self.canonical_key(fields, row)?;
            self.keep_keyed(&mut kept, &mut retained, &mut seq, key, row, |_| Ok(0))?;
        }
        let mut entries = kept.into_sorted_vec();
        let has_more = entries.len() > self.limit;
        entries.truncate(self.limit);
        retained = memory::add(retained, memory::slots::<Map>(entries.len())?)?;
        memory::ensure(retained, self.bytes.retained_bytes, "page output slots")?;
        let mut items = memory::vector(
            entries.len(),
            self.bytes.retained_bytes,
            "page output slots",
        )?;
        for entry in entries {
            let row = self.canonical_row(fields, entry.row)?;
            retained = memory::add(retained, memory::map_heap_bytes(&row)?)?;
            memory::ensure(
                retained,
                self.bytes.retained_bytes,
                "retained page and ordering keys",
            )?;
            items.push(row);
        }
        let next_cursor = has_more
            .then(|| items.last())
            .flatten()
            .map(|last| self.cursor_after(last))
            .transpose()?;
        Ok(RowPage {
            items,
            next_cursor,
            total: self.query.include_total.then_some(total),
        })
    }

    /// Whether a canonical row passes the filter. Its JSON is decoded only when
    /// its text and the row's text field cannot settle a comparison.
    fn canonical_row_matches(
        &self,
        fields: CanonicalFields,
        row: CanonicalRow<'_>,
    ) -> Result<bool, CollectionError> {
        let Some(filter) = &self.filter else {
            return Ok(true);
        };
        let known = Map::from_iter([(fields.text.to_owned(), Value::from(row.text))]);
        let object = row.json.starts_with('{');
        let decided = filter.decide(&|leaf, path| {
            if path.full == fields.json {
                object.then(|| leaf.matches_object()).flatten()
            } else {
                leaf.matches_known(path, &known)
            }
        });
        match decided {
            Some(matched) => Ok(matched),
            None => Ok(filter.matches(&self.canonical_row(fields, row)?)),
        }
    }

    /// The complete row, decoded under the active budget and the current-row ceiling.
    fn canonical_row(
        &self,
        fields: CanonicalFields,
        row: CanonicalRow<'_>,
    ) -> Result<Map, CollectionError> {
        let json = decode_canonical_json(row.json)?;
        let row = Map::from_iter([
            (fields.text.to_owned(), Value::from(row.text)),
            (fields.json.to_owned(), json),
        ]);
        memory::ensure(
            memory::map_heap_bytes(&row)?,
            self.bytes.row_bytes,
            "current row",
        )?;
        Ok(row)
    }

    /// Execute an unordered storage scan, charging skipped and hidden entries
    /// to the same budget as visible rows.
    pub(crate) fn execute_entries<I>(
        &self,
        rows: I,
        limits: &Limits,
    ) -> Result<RowPage, CollectionError>
    where
        I: IntoIterator<Item = Option<Map>>,
    {
        debug_assert!(
            self.spec.positioned == 0,
            "positioned rows are paged by their producer"
        );
        let mut scanned = 0usize;
        let mut admit = |row: &Option<Map>| -> Result<bool, CollectionError> {
            scanned += 1;
            if scanned > limits.max_scanned_rows {
                return Err(scan_limit_exceeded(limits));
            }
            if let Some(row) = row {
                memory::ensure(
                    memory::map_heap_bytes(row)?,
                    self.bytes.row_bytes,
                    "current row",
                )?;
            }
            Ok(row.as_ref().is_some_and(|row| self.matches(row)))
        };
        match &self.aggregate {
            None => {
                let mut kept = self.heap()?;
                let mut retained = memory::slots::<Entry<Map>>(kept.capacity())?;
                let mut total = 0u64;
                let mut seq = 0u64;
                for row in rows {
                    if !admit(&row)? {
                        continue;
                    }
                    if let Some(row) = row {
                        total += 1;
                        self.keep(&mut kept, &mut retained, &mut seq, row)?;
                    }
                }
                self.finish(kept, self.query.include_total.then_some(total))
            }
            Some(plan) => {
                let mut kept = self.heap()?;
                let mut retained = memory::slots::<Entry<Map>>(kept.capacity())?;
                let mut total = 0u64;
                let mut seq = 0u64;
                aggregate_rows(
                    plan,
                    rows.into_iter()
                        .map(|row| admit(&row).map(|keep| if keep { row } else { None })),
                    limits.max_groups,
                    self.bytes,
                    |row| {
                        if plan
                            .having
                            .as_ref()
                            .is_some_and(|having| !having.matches(&row))
                        {
                            return Ok(());
                        }
                        total += 1;
                        self.keep(&mut kept, &mut retained, &mut seq, row)
                    },
                )?;
                self.finish(kept, self.query.include_total.then_some(total))
            }
        }
    }

    fn heap<R>(&self) -> Result<BinaryHeap<Entry<R>>, CollectionError> {
        Ok(BinaryHeap::from(memory::vector(
            self.limit.saturating_add(2),
            self.bytes.retained_bytes,
            "page ordering slots",
        )?))
    }

    fn keep(
        &self,
        kept: &mut BinaryHeap<Entry>,
        retained: &mut usize,
        seq: &mut u64,
        row: Map,
    ) -> Result<(), CollectionError> {
        let key = self.key_of(&row)?;
        self.keep_keyed(kept, retained, seq, key, row, memory::map_heap_bytes)
    }

    fn keep_keyed<R>(
        &self,
        kept: &mut BinaryHeap<Entry<R>>,
        retained: &mut usize,
        seq: &mut u64,
        key: RowKey,
        row: R,
        row_bytes: impl FnOnce(&R) -> Result<usize, CollectionError>,
    ) -> Result<(), CollectionError> {
        if !self.after_cursor(&key) {
            return Ok(());
        }
        if kept.len() > self.limit
            && kept
                .peek()
                .is_some_and(|largest| key.cmp(&largest.key) != Ordering::Less)
        {
            return Ok(());
        }
        let charge = memory::add(row_bytes(&row)?, row_key_bytes(&key)?)?;
        let next = memory::add(*retained, charge)?;
        memory::ensure(
            next,
            self.bytes.retained_bytes,
            "retained page and ordering keys",
        )?;
        *retained = next;
        kept.push(Entry {
            key,
            seq: *seq,
            row,
            charge,
        });
        *seq += 1;
        if kept.len() > self.limit + 1
            && let Some(evicted) = kept.pop()
        {
            *retained -= evicted.charge;
        }
        Ok(())
    }

    fn finish(
        &self,
        kept: BinaryHeap<Entry>,
        total: Option<u64>,
    ) -> Result<RowPage, CollectionError> {
        let mut entries = kept.into_sorted_vec();
        let has_more = entries.len() > self.limit;
        entries.truncate(self.limit);
        let next_cursor = has_more
            .then(|| entries.last())
            .flatten()
            .map(|last| self.cursor_after(&last.row))
            .transpose()?;
        let cursor_charge = next_cursor.as_ref().map_or(0, String::capacity);
        memory::ensure(
            cursor_charge,
            self.bytes.scratch_bytes,
            "retained next cursor",
        )?;
        let mut items = memory::vector(
            entries.len(),
            self.bytes.scratch_bytes - cursor_charge,
            "page output slots",
        )?;
        for entry in entries {
            items.push(entry.row);
        }
        Ok(RowPage {
            items,
            next_cursor,
            total,
        })
    }

    /// Apply `select` to a page of full rows.
    pub(crate) fn project(&self, mut page: RowPage) -> Result<RowPage, CollectionError> {
        if let Some(select) = &self.query.select {
            let cursor_charge = page.next_cursor.as_ref().map_or(0, String::capacity);
            memory::ensure(
                cursor_charge,
                self.bytes.scratch_bytes,
                "retained next cursor",
            )?;
            let scratch_bytes = self.bytes.scratch_bytes - cursor_charge;
            let mut projected_rows =
                memory::vector(page.items.len(), scratch_bytes, "projection slots")?;
            let mut retained = memory::slots::<Map>(projected_rows.capacity())?;
            // Every projected row has the same containers and keys; charge that shape once
            // per row, not one whole B-tree node per selected field.
            let shape =
                memory::projection_shape_bytes(select.len(), |index| select[index].0.as_str())?;
            for row in page.items {
                let row_charge = projected_row_bytes(&row, select, shape)?;
                retained = memory::add(retained, row_charge)?;
                memory::ensure(retained, scratch_bytes, "projected page")?;
                let mut projected = Map::new();
                for field in select {
                    let value = field_value(&row, &field.0).cloned().unwrap_or(Value::Null);
                    insert_path(&mut projected, &field.0, value);
                }
                projected_rows.push(projected);
            }
            page.items = projected_rows;
        }
        Ok(page)
    }
}

fn scan_limit_exceeded(limits: &Limits) -> CollectionError {
    CollectionError::new(
        "query_scan_limit_exceeded",
        "filter",
        format!(
            "the query would examine more than {} rows; add a more selective filter",
            limits.max_scanned_rows
        ),
    )
}

#[derive(Debug)]
enum MetricState {
    Count(u64),
    DistinctCount(BTreeSet<String>, FieldType),
    Sum(Option<Numeric>),
    Min(Option<Numeric>),
    Max(Option<Numeric>),
    Avg { sum: Option<Numeric>, count: u64 },
}

impl MetricState {
    const fn new(metric: &AggregateMetric, ty: FieldType) -> Self {
        match metric.r#fn {
            AggregateFn::Count => Self::Count(0),
            AggregateFn::DistinctCount => Self::DistinctCount(BTreeSet::new(), ty),
            AggregateFn::Sum => Self::Sum(None),
            AggregateFn::Min => Self::Min(None),
            AggregateFn::Max => Self::Max(None),
            AggregateFn::Avg => Self::Avg {
                sum: None,
                count: 0,
            },
        }
    }

    fn update(
        &mut self,
        row: &Map,
        metric: &AggregateMetric,
        max_distinct: usize,
        bytes: BytePolicy,
        retained: &mut usize,
    ) -> Result<(), CollectionError> {
        let value = metric
            .field
            .as_ref()
            .and_then(|field| field_value(row, &field.0));
        let overflow = || {
            CollectionError::new(
                "invalid_aggregate",
                "aggregate",
                format!("`{}` overflowed the numeric range", metric.alias),
            )
        };
        match self {
            Self::Count(total) => *total += 1,
            Self::DistinctCount(values, ty) => {
                if let Some(value) = value {
                    let key = group_key_text(value, *ty, bytes)?;
                    if !values.contains(&key) && values.len() >= max_distinct {
                        return Err(CollectionError::new(
                            "query_scan_limit_exceeded",
                            "aggregate",
                            format!(
                                "`{}` would track more than {max_distinct} distinct values",
                                metric.alias
                            ),
                        ));
                    }
                    if !values.contains(&key) {
                        let previous =
                            norito::core::owned_btree_allocation_bytes::<String, ()>(values.len())
                                .map_err(|_| memory::capacity("distinct set"))?;
                        let next = norito::core::owned_btree_allocation_bytes::<String, ()>(
                            values.len() + 1,
                        )
                        .map_err(|_| memory::capacity("distinct set"))?;
                        let charge = memory::add(next - previous, key.capacity())?;
                        let admitted = memory::add(*retained, charge)?;
                        memory::ensure(
                            admitted,
                            bytes.retained_bytes,
                            "aggregate distinct values",
                        )?;
                        *retained = admitted;
                        values.insert(key);
                    }
                }
            }
            Self::Sum(total) => {
                if let Some(value) = value.and_then(numeric) {
                    *total = Some(match total.take() {
                        Some(existing) => existing.checked_add(value).ok_or_else(overflow)?,
                        None => value,
                    });
                }
            }
            Self::Min(current) => {
                if let Some(value) = value.and_then(numeric)
                    && current.as_ref().is_none_or(|existing| value < *existing)
                {
                    *current = Some(value);
                }
            }
            Self::Max(current) => {
                if let Some(value) = value.and_then(numeric)
                    && current.as_ref().is_none_or(|existing| value > *existing)
                {
                    *current = Some(value);
                }
            }
            Self::Avg { sum, count } => {
                if let Some(value) = value.and_then(numeric) {
                    *sum = Some(match sum.take() {
                        Some(existing) => existing.checked_add(value).ok_or_else(overflow)?,
                        None => value,
                    });
                    *count += 1;
                }
            }
        }
        Ok(())
    }

    fn finish(self, bytes: BytePolicy) -> Result<Value, CollectionError> {
        let render = |value: Numeric| {
            BytePolicy {
                scratch_bytes: MAX_DECIMAL_TEXT_BYTES,
                ..bytes
            }
            .display(&value)
            .map(Value::from)
        };
        Ok(match self {
            Self::Count(total) => Value::from(total),
            Self::DistinctCount(values, _) => Value::from(values.len() as u64),
            Self::Sum(value) | Self::Min(value) | Self::Max(value) => {
                value.map(render).transpose()?.unwrap_or(Value::Null)
            }
            Self::Avg { sum, count } => match sum {
                Some(sum) if count > 0 => {
                    let scale = sum.scale().max(6);
                    sum.try_decimal_div_round(
                        &Numeric::new(count, 0),
                        scale,
                        RoundingMode::TowardZero,
                    )
                    .ok()
                    .map(render)
                    .transpose()?
                    .unwrap_or(Value::Null)
                }
                _ => Value::Null,
            },
        })
    }
}

/// Identity of a group or distinct value. It follows filter equality: on
/// numeric and metadata fields a number and its decimal string are one value.
fn numeric_may_allocate(value: &Value) -> bool {
    value.is_number()
        || value
            .as_str()
            .is_some_and(|text| text.len() <= MAX_DECIMAL_TEXT_BYTES && is_decimal_text(text))
}

fn group_key_text(
    value: &Value,
    ty: FieldType,
    bytes: BytePolicy,
) -> Result<String, CollectionError> {
    let numeric_scratch = if numeric_may_allocate(value) {
        NUMERIC_KEY_BYTES
    } else {
        0
    };
    memory::ensure(numeric_scratch, bytes.scratch_bytes, "numeric group key")?;
    Ok(match value {
        Value::Null | Value::Bool(_) => bytes.key(value)?,
        _ => match numeric(value) {
            Some(number)
                if value.is_number() || matches!(ty, FieldType::Number | FieldType::Json) =>
            {
                BytePolicy {
                    scratch_bytes: bytes.scratch_bytes - numeric_scratch,
                    ..bytes
                }
                .display(&number)?
            }
            _ => bytes.key(value)?,
        },
    })
}

struct Group {
    values: Vec<(String, Value)>,
    metrics: Vec<MetricState>,
}

fn aggregate_rows<I>(
    plan: &AggregatePlan,
    rows: I,
    max_groups: usize,
    bytes: BytePolicy,
    mut emit: impl FnMut(Map) -> Result<(), CollectionError>,
) -> Result<(), CollectionError>
where
    I: Iterator<Item = Result<Option<Map>, CollectionError>>,
{
    let mut groups: BTreeMap<Vec<String>, Group> = BTreeMap::new();
    let mut retained = 0usize;
    for row in rows {
        let Some(row) = row? else {
            continue;
        };
        let mut key = memory::vector(
            plan.spec.group_by.len(),
            bytes.scratch_bytes,
            "group key slots",
        )?;
        let mut key_charge = memory::slots::<String>(key.capacity())?;
        for field in &plan.spec.group_by {
            let ty = plan
                .outputs
                .get(&field.0)
                .copied()
                .unwrap_or(FieldType::Json);
            let remaining = bytes
                .scratch_bytes
                .checked_sub(key_charge)
                .ok_or_else(|| memory::capacity("group keys"))?;
            let key_part = group_key_text(
                field_value(&row, &field.0).unwrap_or(&Value::Null),
                ty,
                BytePolicy {
                    scratch_bytes: remaining,
                    ..bytes
                },
            )?;
            key_charge = memory::add(key_charge, key_part.capacity())?;
            memory::ensure(key_charge, bytes.scratch_bytes, "group keys")?;
            key.push(key_part);
        }
        if !groups.contains_key(&key) && groups.len() >= max_groups {
            return Err(CollectionError::new(
                "query_scan_limit_exceeded",
                "aggregate",
                format!("the aggregate would produce more than {max_groups} groups; add a filter"),
            ));
        }
        let new_group = if groups.contains_key(&key) {
            None
        } else {
            let previous =
                norito::core::owned_btree_allocation_bytes::<Vec<String>, Group>(groups.len())
                    .map_err(|_| memory::capacity("group tree"))?;
            let next =
                norito::core::owned_btree_allocation_bytes::<Vec<String>, Group>(groups.len() + 1)
                    .map_err(|_| memory::capacity("group tree"))?;
            let mut charge = memory::add(key_charge, next - previous)?;
            charge = memory::add(
                charge,
                memory::slots::<(String, Value)>(plan.spec.group_by.len())?,
            )?;
            charge = memory::add(
                charge,
                memory::slots::<MetricState>(plan.spec.metrics.len())?,
            )?;
            // Numeric permits a 512-bit mantissa. Reserve its arithmetic result
            // and replacement overlap for every metric before processing rows.
            charge = memory::add(
                charge,
                plan.spec
                    .metrics
                    .len()
                    .checked_mul(512)
                    .ok_or_else(|| memory::capacity("metric state"))?,
            )?;
            for field in &plan.spec.group_by {
                charge = memory::add(charge, field.0.len())?;
                charge = memory::add(
                    charge,
                    field_value(&row, &field.0)
                        .map(memory::value_heap_bytes)
                        .transpose()?
                        .unwrap_or(0),
                )?;
            }
            let admitted = memory::add(retained, charge)?;
            memory::ensure(admitted, bytes.retained_bytes, "aggregate groups")?;
            let mut values = memory::vector(
                plan.spec.group_by.len(),
                bytes.retained_bytes,
                "group value slots",
            )?;
            for field in &plan.spec.group_by {
                values.push((
                    field.0.clone(),
                    field_value(&row, &field.0).cloned().unwrap_or(Value::Null),
                ));
            }
            let mut metrics = memory::vector(
                plan.spec.metrics.len(),
                bytes.retained_bytes,
                "metric slots",
            )?;
            for (metric, ty) in plan.spec.metrics.iter().zip(&plan.metric_types) {
                metrics.push(MetricState::new(metric, *ty));
            }
            retained = admitted;
            Some(Group { values, metrics })
        };
        let group = match groups.entry(key) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(new_group.expect("new group admitted above"))
            }
        };
        for (state, metric) in group.metrics.iter_mut().zip(&plan.spec.metrics) {
            state.update(&row, metric, max_groups, bytes, &mut retained)?;
        }
    }
    for group in groups.into_values() {
        let mut charge = 0;
        for (name, value) in &group.values {
            charge = memory::add(charge, memory::path_copy_bytes(name, Some(value))?)?;
        }
        for metric in &plan.spec.metrics {
            charge = memory::add(charge, memory::path_copy_bytes(&metric.alias, None)?)?;
            charge = memory::add(charge, MAX_DECIMAL_TEXT_BYTES)?;
        }
        memory::ensure(charge, bytes.row_bytes, "aggregate output row")?;
        let mut row = Map::new();
        for (name, value) in group.values {
            insert_path(&mut row, &name, value);
        }
        for (metric, state) in plan.spec.metrics.iter().zip(group.metrics) {
            row.insert(metric.alias.clone(), state.finish(bytes)?);
        }
        emit(row)?;
    }
    Ok(())
}

#[cfg(test)]
mod canonical_rows_tests;

#[cfg(test)]
mod tests {
    use super::super::specs::{ACCOUNT_ASSETS, ACCOUNT_TRANSACTIONS, DOMAINS};
    use super::*;
    use iroha_torii_shared::list_query::{AggregateMetric, SortKey, field};

    const LIMITS: Limits = Limits {
        default_limit: 2,
        max_limit: 10,
        max_scanned_rows: 1000,
        ordered_page_scan_budget: 1000,
        max_groups: 100,
        bytes: BytePolicy {
            source_frame_bytes: 1 << 20,
            row_bytes: 1 << 20,
            retained_bytes: 1 << 20,
            scratch_bytes: 1 << 20,
            response_bytes: 1 << 20,
        },
    };

    fn domain(id: &str, owner: &str, tier: u64) -> Map {
        let mut metadata = Map::new();
        metadata.insert("tier".into(), Value::from(tier));
        let mut row = Map::new();
        row.insert("id".into(), Value::from(id));
        row.insert("owned_by".into(), Value::from(owner));
        row.insert("logo".into(), Value::Null);
        row.insert("metadata".into(), Value::Object(metadata));
        row
    }

    fn domains() -> Vec<Map> {
        vec![
            domain("delta", "bob", 2),
            domain("alpha", "alice", 1),
            domain("echo", "alice", 3),
            domain("charlie", "bob", 1),
            domain("bravo", "alice", 2),
        ]
    }

    fn ids(page: &RowPage) -> Vec<String> {
        page.items
            .iter()
            .map(|row| row["id"].as_str().unwrap().to_owned())
            .collect()
    }

    fn run(query: &ListQuery) -> Result<RowPage, CollectionError> {
        let prepared = prepare(&DOMAINS, "", query, &LIMITS)?;
        let page = prepared.execute(domains(), &LIMITS)?;
        prepared.project(page)
    }

    #[test]
    fn tiny_byte_policy_keeps_default_sort_digest_and_cursor_walk_functional() {
        let mut limits = LIMITS;
        limits.bytes = BytePolicy {
            source_frame_bytes: 4096,
            row_bytes: 4096,
            retained_bytes: 4096,
            scratch_bytes: 4096,
            response_bytes: 4096,
        };
        let rows = [
            domain("alpha", "alice", 1),
            domain("bravo", "bob", 2),
            domain("charlie", "alice", 3),
        ];
        let query = ListQuery::new().limit(1);
        let mut current = query.clone();
        let mut visited = Vec::new();
        loop {
            let prepared = prepare(&DOMAINS, "tiny-world", &current, &limits).unwrap();
            let after = prepared.ordered_scan().unwrap().after;
            let page = prepared
                .execute_ordered(
                    rows.iter().map(|row| {
                        let id = row["id"].as_str().unwrap();
                        (after.is_none_or(|after| id > after), Some(row.clone()))
                    }),
                    &limits,
                )
                .unwrap();
            let page = prepared.project(page).unwrap();
            visited.extend(ids(&page));
            let next_cursor = page.next_cursor.clone();
            let public = Page {
                items: page.items,
                next_cursor: page.next_cursor,
                total: page.total,
            };
            norito::json::to_json_bounded_boxed(&public, limits.bytes.response_bytes).unwrap();
            match next_cursor {
                Some(cursor) => current = query.clone().cursor(cursor),
                None => break,
            }
        }
        assert_eq!(visited, ["alpha", "bravo", "charlie"]);
    }

    #[test]
    fn compiled_plan_and_retained_cursor_reduce_source_and_runtime_scratch() {
        let mut limits = LIMITS;
        limits.bytes = BytePolicy {
            source_frame_bytes: 4096,
            row_bytes: 4096,
            retained_bytes: 4096,
            scratch_bytes: 4096,
            response_bytes: 4096,
        };
        let query = ListQuery::new()
            .filter(field("owned_by").eq("alice"))
            .limit(1);
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        let plan_charge = admit_query_plan(&DOMAINS, &query, limits.bytes).unwrap();
        assert_eq!(prepared.runtime_bytes().scratch_bytes, 4096 - plan_charge);
        let cursor = prepared.cursor_after(&domain("alpha", "alice", 1)).unwrap();
        let resumed_query = query.clone().cursor(cursor);
        let resumed = prepare(&DOMAINS, "", &resumed_query, &limits).unwrap();
        let retained = memory::add(
            admit_query_plan(&DOMAINS, &resumed_query, limits.bytes).unwrap(),
            memory::add(
                row_key_bytes(resumed.after.as_ref().unwrap()).unwrap(),
                resumed.after_id.as_ref().unwrap().capacity(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(resumed.runtime_bytes().scratch_bytes, 4096 - retained);
        let text = "x".repeat(resumed.runtime_bytes().scratch_bytes);
        let row = domain(&text, "alice", 1);
        assert!(
            resumed.key_of(&row).is_err(),
            "container bytes must coexist with the retained plan and cursor"
        );
        assert!(SortValue::from_value(&Value::from(text), &resumed.sort[0], limits.bytes).is_ok());
    }

    #[test]
    fn ordered_continuation_copies_and_next_cursor_share_remaining_scratch() {
        let query = ListQuery::new().limit(3);
        let mut prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        prepared.bytes.scratch_bytes = 1500;
        let rows = [
            domain(&"a".repeat(1000), "alice", 1),
            domain(&"b".repeat(1000), "alice", 2),
        ];
        let error = prepared
            .execute_ordered(rows.into_iter().map(|row| (true, Some(row))), &LIMITS)
            .unwrap_err();
        assert_eq!(error.code, "query_capacity_exceeded");
        assert!(error.message.contains("overlapping continuation keys"));
        let query = ListQuery::new().select(["id"]);
        let mut prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        let row = domain("alpha", "alice", 1);
        let token = prepared.cursor_after(&row).unwrap();
        let projected_charge = memory::add(
            memory::slots::<Map>(1).unwrap(),
            memory::path_copy_bytes("id", row.get("id")).unwrap(),
        )
        .unwrap();
        prepared.bytes.scratch_bytes = projected_charge + token.capacity() - 1;
        assert!(
            prepared
                .project(RowPage {
                    items: vec![row.clone()],
                    next_cursor: None,
                    total: None,
                })
                .is_ok()
        );
        let page = RowPage {
            items: vec![row],
            next_cursor: Some(token),
            total: None,
        };
        assert_eq!(
            prepared.project(page).unwrap_err().code,
            "query_capacity_exceeded"
        );
    }

    #[test]
    fn ordered_page_checks_the_complete_retained_graph_at_exact_boundary() {
        let rows = vec![
            domain("alpha", "alice", 1),
            domain("bravo", "bob", 2),
            domain("charlie", "alice", 3),
        ];
        let charge = memory::slots::<Map>(2).unwrap()
            + memory::map_heap_bytes(&rows[0]).unwrap()
            + memory::map_heap_bytes(&rows[1]).unwrap();
        let query = ListQuery::new();
        let mut limits = LIMITS;
        limits.bytes.retained_bytes = charge;
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        let page = prepared
            .execute_ordered(
                rows.clone().into_iter().map(|row| (true, Some(row))),
                &limits,
            )
            .unwrap();
        assert_eq!(ids(&page), ["alpha", "bravo"]);
        assert!(page.next_cursor.is_some());
        limits.bytes.retained_bytes -= 1;
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        assert_eq!(
            prepared
                .execute_ordered(rows.into_iter().map(|row| (true, Some(row))), &limits)
                .unwrap_err()
                .code,
            "query_capacity_exceeded"
        );
    }

    #[test]
    fn custom_sort_cannot_retain_unadmitted_row_and_key_graphs() {
        let query = ListQuery::new()
            .limit(1)
            .sort_by(SortKey::asc("metadata.tier"));
        let mut limits = LIMITS;
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        let row = domain("alpha", "alice", 1);
        let single = memory::map_heap_bytes(&row).unwrap()
            + row_key_bytes(&prepared.key_of(&row).unwrap()).unwrap();
        limits.bytes.retained_bytes = memory::slots::<Entry>(3).unwrap() + single;
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        assert_eq!(
            prepared
                .execute(vec![row, domain("bravo", "bob", 2)], &limits)
                .unwrap_err()
                .code,
            "query_capacity_exceeded"
        );
    }

    #[test]
    fn projection_charges_each_row_shape_once_and_bounds_its_actual_heap() {
        let query = ListQuery::new().select(["id", "owned_by", "logo", "metadata.tier"]);
        let mut prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        let row = domain("alpha", "alice", 1);
        let select = query.select.clone().unwrap();
        let shape = memory::projection_shape_bytes(select.len(), |i| select[i].0.as_str()).unwrap();
        assert!(shape.is_some(), "a plain trie of paths has one shape");
        let charge = projected_row_bytes(&row, &select, shape).unwrap();
        let per_path = select
            .iter()
            .map(|field| memory::path_copy_bytes(&field.0, field_value(&row, &field.0)).unwrap())
            .sum::<usize>();
        assert!(charge < per_path, "{charge} >= {per_path}");

        // The exact charge is admitted and one byte less is refused.
        prepared.bytes.scratch_bytes = memory::slots::<Map>(1).unwrap() + charge;
        let page = || RowPage {
            items: vec![row.clone()],
            next_cursor: None,
            total: None,
        };
        let projected = prepared.project(page()).unwrap();
        let actual = memory::map_heap_bytes(&projected.items[0]).unwrap();
        assert!(
            actual <= charge,
            "the charge bounds the projected graph: {actual} > {charge}"
        );
        assert_eq!(projected.items[0]["metadata"]["tier"], Value::from(1_u64));
        assert_eq!(projected.items[0].len(), 4);
        prepared.bytes.scratch_bytes -= 1;
        assert_eq!(
            prepared.project(page()).unwrap_err().code,
            "query_capacity_exceeded"
        );
    }

    #[test]
    fn projected_block_pages_fit_a_scratch_phase_the_per_path_charge_refused() {
        // A full-width block row and the dashboard's five-field projection of it.
        let block = |height: u64| {
            let mut row = Map::new();
            let hash = format!("hash:{}#ABCD", "A".repeat(64));
            row.insert("hash".into(), Value::from(hash.as_str()));
            row.insert("height".into(), Value::from(height));
            row.insert("created_at".into(), Value::from("2026-11-26T23:21:06.284Z"));
            row.insert("prev_block_hash".into(), Value::from(hash.as_str()));
            row.insert("transactions_hash".into(), Value::from(hash.as_str()));
            row.insert("transactions_rejected".into(), Value::from(0_u64));
            row.insert("transactions_total".into(), Value::from(3_u64));
            row
        };
        let fields = [
            "height",
            "hash",
            "created_at",
            "transactions_total",
            "transactions_rejected",
        ];
        let select: Vec<FieldPath> = fields
            .iter()
            .map(|name| FieldPath((*name).to_owned()))
            .collect();
        let shape = memory::projection_shape_bytes(fields.len(), |i| fields[i]).unwrap();
        let row = block(1);
        let charge = projected_row_bytes(&row, &select, shape).unwrap();
        let per_path = projected_row_bytes(&row, &select, None).unwrap();
        // A thousand projected rows: the shape charge stays far below the per-path one.
        let page = 1_000 * charge + memory::slots::<Map>(1_000).unwrap();
        let old_page = 1_000 * per_path + memory::slots::<Map>(1_000).unwrap();
        assert!(
            old_page > 2 * page,
            "{old_page} vs {page} bytes for 1,000 projected rows"
        );
        let mut projected = Map::new();
        for field in &select {
            insert_path(
                &mut projected,
                &field.0,
                field_value(&row, &field.0).cloned().unwrap(),
            );
        }
        assert!(memory::map_heap_bytes(&projected).unwrap() <= charge);
    }

    #[test]
    fn overlapping_projection_is_admitted_before_copying_nested_metadata() {
        let query = ListQuery::new().select(["metadata", "metadata.payload"]);
        let mut prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        let row = domain_with_metadata("alpha", norito::json!({"payload": ("x".repeat(2048))}));
        prepared.bytes.scratch_bytes = 3 * 1024;
        let page = RowPage {
            items: vec![row],
            next_cursor: None,
            total: None,
        };
        assert_eq!(
            prepared.project(page).unwrap_err().code,
            "query_capacity_exceeded"
        );
    }

    #[test]
    fn aggregate_distinct_set_has_a_byte_bound_in_addition_to_its_count_bound() {
        let query = ListQuery::new().aggregate(AggregateSpec {
            group_by: Vec::new(),
            metrics: vec![AggregateMetric {
                alias: "owners".to_owned(),
                r#fn: AggregateFn::DistinctCount,
                field: Some(FieldPath("metadata.payload".to_owned())),
            }],
            having: None,
        });
        let mut limits = LIMITS;
        limits.bytes.retained_bytes = 16 * 1024;
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        let rows = (0..20).map(|index| {
            domain_with_metadata(
                "alpha",
                norito::json!({"payload": (format!("{index}{}", "x".repeat(1024)))}),
            )
        });
        assert_eq!(
            prepared.execute(rows, &limits).unwrap_err().code,
            "query_capacity_exceeded"
        );
    }

    #[test]
    fn cursor_walk_visits_every_row_once_in_order() {
        let query = ListQuery::new().sort_by(SortKey::desc("metadata.tier"));
        let mut seen = Vec::new();
        let mut current = query.clone();
        loop {
            let page = run(&current).expect("page");
            assert!(page.items.len() <= 2);
            seen.extend(ids(&page));
            match page.next_cursor {
                Some(cursor) => current = query.clone().cursor(cursor),
                None => break,
            }
        }
        assert_eq!(seen, ["echo", "bravo", "delta", "alpha", "charlie"]);
    }

    #[test]
    fn filters_select_and_totals() {
        let query = ListQuery::new()
            .filter(field("owned_by").eq("alice") & field("metadata.tier").gte(2))
            .select(["id", "metadata.tier"])
            .limit(10)
            .include_total();
        let page = run(&query).expect("page");
        assert_eq!(ids(&page), ["bravo", "echo"]);
        assert_eq!(page.total, Some(2));
        assert_eq!(page.next_cursor, None);
        assert_eq!(page.items[0]["metadata"]["tier"].as_u64(), Some(2));
        assert!(!page.items[0].contains_key("owned_by"));
    }

    #[test]
    fn rows_inserted_between_pages_do_not_shift_later_pages() {
        let query = ListQuery::new();
        let first = run(&query).expect("first page");
        assert_eq!(ids(&first), ["alpha", "bravo"]);
        let prepared_next = query.clone().cursor(first.next_cursor.clone().unwrap());
        let prepared = prepare(&DOMAINS, "", &prepared_next, &LIMITS).unwrap();
        let mut rows = domains();
        rows.push(domain("aardvark", "carol", 9));
        let second = prepared.execute(rows, &LIMITS).unwrap();
        assert_eq!(ids(&second), ["charlie", "delta"]);
    }

    #[test]
    fn rejects_unknown_fields_with_suggestions() {
        let err = run(&ListQuery::new().filter(field("ownd_by").eq("alice"))).unwrap_err();
        assert_eq!(err.code, "invalid_filter");
        assert_eq!(err.actual.as_deref(), Some("ownd_by"));
        assert_eq!(err.hint.as_deref(), Some("did you mean `owned_by`?"));
        let err = run(&ListQuery::new().filter(field("tier").eq(1))).unwrap_err();
        assert_eq!(
            err.hint.as_deref(),
            Some("metadata entries are addressed as `metadata.tier`")
        );
        let err = run(&ListQuery::new().sort_by(SortKey::asc("logo"))).unwrap_err();
        assert_eq!(err.code, "invalid_sort");
        let err = run(&ListQuery::new().select(["owner"])).unwrap_err();
        assert_eq!(err.code, "invalid_select");
    }

    #[test]
    fn rejects_type_mismatches_and_bad_limits() {
        let err = run(&ListQuery::new().filter(field("id").gt(3))).unwrap_err();
        assert_eq!(err.code, "invalid_filter");
        assert!(err.message.contains("range comparisons"), "{err}");
        let err = run(&ListQuery::new().filter(field("owned_by").eq(5))).unwrap_err();
        assert!(err.message.contains("string values"), "{err}");
        let err = run(&ListQuery::new().limit(11)).unwrap_err();
        assert_eq!(err.code, "invalid_limit");
        assert_eq!(err.expected.as_deref(), Some("1..=10"));
    }

    #[test]
    fn cursors_are_bound_to_their_query() {
        let first = run(&ListQuery::new()).unwrap();
        let cursor = first.next_cursor.unwrap();
        let err = run(&ListQuery::new()
            .filter(field("owned_by").eq("bob"))
            .cursor(cursor.clone()))
        .unwrap_err();
        assert_eq!(err.code, "invalid_cursor");
        let other = prepare(
            &ACCOUNT_ASSETS,
            "",
            &ListQuery::new().cursor(cursor),
            &LIMITS,
        )
        .err();
        assert_eq!(other.map(|err| err.code), Some("invalid_cursor"));
        let page = run(&ListQuery::new()
            .limit(5)
            .cursor(run(&ListQuery::new()).unwrap().next_cursor.unwrap()));
        assert_eq!(ids(&page.unwrap()), ["charlie", "delta", "echo"]);
    }

    #[test]
    fn numeric_comparisons_are_exact() {
        let mut rows = Vec::new();
        for (asset, quantity) in [("a", "10.50"), ("b", "2"), ("c", "10.5000001")] {
            let mut row = Map::new();
            row.insert("asset".into(), Value::from(asset));
            row.insert("scope".into(), Value::from("global"));
            row.insert("account_id".into(), Value::from("alice"));
            row.insert("quantity".into(), Value::from(quantity));
            rows.push(row);
        }
        let query = ListQuery::new()
            .filter(field("quantity").eq("10.5") | field("quantity").lt(3))
            .sort_by(SortKey::desc("quantity"));
        let prepared = prepare(&ACCOUNT_ASSETS, "", &query, &LIMITS).unwrap();
        let page = prepared.execute(rows, &LIMITS).unwrap();
        let assets: Vec<_> = page
            .items
            .iter()
            .map(|row| row["asset"].as_str().unwrap())
            .collect();
        assert_eq!(assets, ["a", "b"]);
    }

    #[test]
    fn numeric_membership_matches_individual_equalities() {
        let rows: Vec<Map> = norito::json::from_str(
            r#"[{},{"quantity":null},{"quantity":"10.500"},{"quantity":10.5},
                {"quantity":-3},{"quantity":"10.500000000000000001"},
                {"quantity":"bad"},{"quantity":true},{"quantity":{"amount":10.5}},
                {"quantity":[[null]]},{"quantity":[0,["10.50"]]}]"#,
        )
        .unwrap();
        let path = FieldPath("quantity".to_owned());
        // Membership lists accept only unique numeric literals for a number field.
        for refused in [
            vec![Value::Null],
            vec![Value::Null, Value::from(1)],
            vec![Value::from(1), Value::from(1)],
            vec![Value::from(true), Value::from(false)],
        ] {
            let query = ListQuery::new().filter(FilterExpr::In(path.clone(), refused));
            assert!(prepare(&ACCOUNT_ASSETS, "", &query, &LIMITS).is_err());
        }
        for literals in [
            vec![Value::from("10.5")],
            vec![Value::from("10.50"), Value::from(-3)],
            vec![Value::from("10.50"), Value::from("10.500")],
            vec![
                Value::from("10.500000000000000001"),
                Value::from(7),
                Value::from("0"),
            ],
            vec![Value::from(8), Value::from("9.25")],
        ] {
            let equalities = FilterExpr::Or(
                literals
                    .iter()
                    .map(|value| FilterExpr::Eq(path.clone(), value.clone()))
                    .collect(),
            );
            for (tested, reference) in [
                (
                    FilterExpr::In(path.clone(), literals.clone()),
                    equalities.clone(),
                ),
                (
                    FilterExpr::Nin(path.clone(), literals),
                    FilterExpr::Not(Box::new(equalities)),
                ),
            ] {
                let select_bytes = |filter| {
                    let query = ListQuery::new().filter(filter);
                    let prepared = prepare(&ACCOUNT_ASSETS, "", &query, &LIMITS).unwrap();
                    let selected: Vec<_> =
                        rows.iter().filter(|row| prepared.matches(row)).collect();
                    norito::json::to_vec(&selected).unwrap()
                };
                assert_eq!(select_bytes(tested), select_bytes(reference));
            }
        }
    }

    #[test]
    fn large_membership_matches_individual_equalities() {
        use super::super::specs::CONTRACT_EVENTS;

        let mut numbers: Vec<_> = (0..64).map(|i| Value::from((37 * i) % 64)).collect();
        numbers.extend([
            Value::from("3.00"),
            Value::from("-2.500"),
            Value::from(u128::MAX),
            Value::from("12345678901234567890123456789012345678901234567890.01"),
        ]);
        let texts: Vec<_> = (0..64)
            .map(|i| Value::from(format!("a{:02x}", (37 * i) % 64)))
            .collect();
        let mut metadata = texts.clone();
        metadata.extend([
            Value::Null,
            Value::from("3.0"),
            norito::json!({"a": 1}),
            norito::json!([100, 200]),
        ]);
        let rows = [
            Value::Null,
            Value::Bool(true),
            Value::from(3),
            Value::from("3.000"),
            Value::from("-2.5"),
            Value::from(-2.5),
            Value::from(u128::MAX.to_string()),
            Value::from("12345678901234567890123456789012345678901234567890.010"),
            Value::from("12345678901234567890123456789012345678901234567890.02"),
            Value::from("a0d"),
            Value::from("A0D"),
            Value::from("a40"),
            norito::json!([]),
            norito::json!({"a": 1}),
            norito::json!([100, 200]),
            norito::json!([[100, 200]]),
            norito::json!([false, ["bad", ["a22", 56]]]),
        ];
        for (spec, name, values) in [
            (&ACCOUNT_ASSETS, "quantity", numbers),
            (&ACCOUNT_TRANSACTIONS, "asset_ids", texts.clone()),
            (&CONTRACT_EVENTS, "block_hash_hex", texts),
            (&DOMAINS, "metadata.key", metadata),
        ] {
            let path = FieldPath::from(name);
            let schema = Schema::Collection(spec);
            let compile = |expr: FilterExpr| {
                expr.validate().unwrap();
                compile_filter("filter", &schema, &expr).unwrap()
            };
            let equalities = compile(FilterExpr::Or(
                values
                    .iter()
                    .map(|v| FilterExpr::Eq(path.clone(), v.clone()))
                    .collect(),
            ));
            let included = compile(FilterExpr::In(path.clone(), values.clone()));
            let excluded = compile(FilterExpr::Nin(path, values));
            let mut row = Map::new();
            assert!(!included.matches(&row));
            assert!(excluded.matches(&row));
            for actual in &rows {
                row.insert(name.to_owned(), actual.clone());
                let expected = equalities.matches(&row);
                assert_eq!(included.matches(&row), expected, "{row:?}");
                assert_eq!(excluded.matches(&row), !expected, "{row:?}");
            }
        }
    }

    #[test]
    fn compiled_membership_preserves_cursor_order_and_plan_charge() {
        let mut values: Vec<_> = (0..256).map(|i| Value::from(format!("id-{i}"))).collect();
        let query = ListQuery::new().filter(FilterExpr::In("id".into(), values.clone()));
        let charge = admit_query_plan(&DOMAINS, &query, LIMITS.bytes).unwrap();
        let plan = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        assert_eq!(
            plan.runtime_bytes().scratch_bytes,
            LIMITS.bytes.scratch_bytes - charge
        );
        let mut tight = LIMITS;
        tight.bytes.scratch_bytes = charge - 1;
        assert_eq!(
            prepare(&DOMAINS, "", &query, &tight).err(),
            Some(memory::capacity("query plan"))
        );

        let cursor = plan.cursor_after(&domain("id-0", "alice", 1)).unwrap();
        prepare(&DOMAINS, "", &query.clone().cursor(cursor.clone()), &LIMITS).unwrap();
        values.reverse();
        let reversed = ListQuery::new()
            .filter(FilterExpr::In("id".into(), values))
            .cursor(cursor);
        assert_eq!(
            prepare(&DOMAINS, "", &reversed, &LIMITS)
                .err()
                .unwrap()
                .code,
            "invalid_cursor"
        );
    }

    #[test]
    fn aggregates_group_filter_and_page() {
        let query = ListQuery::new()
            .aggregate(AggregateSpec {
                group_by: vec!["owned_by".into()],
                metrics: vec![
                    AggregateMetric {
                        alias: "domains".into(),
                        r#fn: AggregateFn::Count,
                        field: None,
                    },
                    AggregateMetric {
                        alias: "tiers".into(),
                        r#fn: AggregateFn::Sum,
                        field: Some("metadata.tier".into()),
                    },
                ],
                having: Some(FilterExpr::parse("domains >= 2").unwrap()),
            })
            .sort_by(SortKey::desc("tiers"))
            .limit(1);
        let first = run(&query).unwrap();
        assert_eq!(first.items[0]["owned_by"].as_str(), Some("alice"));
        assert_eq!(first.items[0]["tiers"].as_str(), Some("6"));
        let second = run(&query.clone().cursor(first.next_cursor.unwrap())).unwrap();
        assert_eq!(second.items[0]["owned_by"].as_str(), Some("bob"));
        assert_eq!(second.next_cursor, None);
        let err = run(&ListQuery::new().aggregate(AggregateSpec {
            group_by: vec![],
            metrics: vec![AggregateMetric {
                alias: "x".into(),
                r#fn: AggregateFn::Sum,
                field: Some("id".into()),
            }],
            having: None,
        }))
        .unwrap_err();
        assert!(err.message.contains("numeric field"), "{err}");
    }
    fn transaction(height: u64, index: u64, authority: &str) -> Map {
        let mut row = Map::new();
        row.insert(
            "entrypoint_hash".into(),
            Value::from(format!("{height}:{index}")),
        );
        row.insert("block_height".into(), Value::from(height));
        row.insert("block_index".into(), Value::from(index));
        row.insert("authority".into(), Value::from(authority));
        row
    }

    fn row_position(row: &Map) -> Option<Position> {
        Some((
            row.get(POSITION_FIELDS[0])?.as_u64()?,
            row.get(POSITION_FIELDS[1])?.as_u64()?,
        ))
    }

    fn hashes(rows: &[Map]) -> Vec<String> {
        rows.iter()
            .map(|row| row["entrypoint_hash"].as_str().unwrap().to_owned())
            .collect()
    }

    /// One route's history walk: newest first, strictly before the cursor,
    /// examining at most `budget` rows per page.
    fn walk(prepared: &Prepared<'_>, history: &[Map], budget: usize) -> RowPage {
        let resume = prepared.resume_position();
        let (mut items, mut last_kept, mut last_visited, mut visited) = (Vec::new(), None, None, 0);
        for row in history.iter().rev() {
            let position = row_position(row).unwrap();
            if resume.is_some_and(|resume| position >= resume) {
                continue;
            }
            if visited == budget {
                return prepared.positioned_page(items, last_visited).unwrap();
            }
            visited += 1;
            last_visited = Some(position);
            if !prepared.matches(row) {
                continue;
            }
            if items.len() == prepared.limit() {
                return prepared.positioned_page(items, last_kept).unwrap();
            }
            items.push(row.clone());
            last_kept = Some(position);
        }
        prepared.positioned_page(items, None).unwrap()
    }

    #[test]
    fn positioned_reads_page_by_block_coordinates() {
        let history: Vec<Map> = (1..=6)
            .flat_map(|height| {
                (0..3).map(move |index| {
                    let authority = if (height + index) % 2 == 0 {
                        "alice"
                    } else {
                        "bob"
                    };
                    transaction(height, index, authority)
                })
            })
            .collect();
        let expected: Vec<String> = hashes(&history)
            .into_iter()
            .rev()
            .zip(history.iter().rev())
            .filter(|(_, row)| row["authority"].as_str() == Some("alice"))
            .map(|(hash, _)| hash)
            .collect();
        let query = ListQuery::new()
            .filter(field("authority").eq("alice"))
            .limit(2);
        for budget in [1, 2, 5, 100] {
            let (mut seen, mut current) = (Vec::new(), query.clone());
            for _ in 0..100 {
                let prepared = prepare(&ACCOUNT_TRANSACTIONS, "", &current, &LIMITS).unwrap();
                let page = walk(&prepared, &history, budget);
                assert!(page.items.len() <= 2);
                seen.extend(hashes(&page.items));
                match page.next_cursor {
                    Some(cursor) => current = query.clone().cursor(cursor),
                    None => break,
                }
            }
            assert_eq!(seen, expected, "budget {budget}");
        }
        let single = prepare(&ACCOUNT_TRANSACTIONS, "", &query, &LIMITS).unwrap();
        let page = walk(&single, &history, 100);
        let next = query.clone().cursor(page.next_cursor.unwrap());
        let resumed = prepare(&ACCOUNT_TRANSACTIONS, "", &next, &LIMITS).unwrap();
        assert_eq!(resumed.resume_position(), row_position(&page.items[1]));
    }

    #[test]
    fn native_emission_cursors_keep_output_and_emission_coordinates() {
        let spec = &super::super::specs::CONTRACT_EVENTS;
        let query = ListQuery::new()
            .limit(1)
            .filter(FilterExpr::parse("block_height >= 1").unwrap());
        let prepared = prepare(spec, "", &query, &LIMITS).unwrap();
        let first = prepared.subrow_page(Vec::new(), Some((70, 4, 2))).unwrap();
        let next = query.clone().cursor(first.next_cursor.unwrap());
        let resumed = prepare(spec, "", &next, &LIMITS).unwrap();
        assert_eq!(resumed.resume_subrow_position(), Some((70, 4, 2)));
        // A previous emission in this same output must remain reachable.
        let tail = resumed.subrow_page(Vec::new(), Some((70, 4, 1))).unwrap();
        let after_tail = query.clone().cursor(tail.next_cursor.unwrap());
        assert_eq!(
            prepare(spec, "", &after_tail, &LIMITS)
                .unwrap()
                .resume_subrow_position(),
            Some((70, 4, 1))
        );
        assert!(prepare(&super::super::specs::ACCOUNT_HISTORY, "", &next, &LIMITS).is_err());
        for retired in ["module", "contract_alias", "tx_hash_hex", "block_index"] {
            let query = ListQuery::new().filter(FilterExpr::Eq(
                FieldPath(retired.into()),
                Value::from("forged"),
            ));
            assert!(
                prepare(spec, "", &query, &LIMITS).is_err(),
                "retired event field {retired}"
            );
        }
    }

    #[test]
    fn account_history_block_boundaries_preserve_query_scope_without_hidden_positions() {
        let spec = &super::super::specs::ACCOUNT_HISTORY;
        let query = ListQuery::new().filter(field("asset_definition_id").eq("coin"));
        let prepared = prepare(spec, "alice", &query, &LIMITS).unwrap();
        let page = prepared.block_boundary_page(Vec::new(), 70).unwrap();
        let token = page.next_cursor.unwrap();
        let values = cursor::decode(&token, spec.tag, &prepared.digest, 3, 16 * 1024).unwrap();
        assert_eq!(values, [Value::from(70_u64), Value::Null, Value::Null]);
        let next = query.clone().cursor(token.clone());
        let resumed = prepare(spec, "alice", &next, &LIMITS).unwrap();
        assert_eq!(resumed.resume_before_block(), Some(70));
        assert_eq!(resumed.resume_position(), None);
        assert_eq!(resumed.resume_subrow_position(), None);
        assert!(prepare(spec, "bob", &next, &LIMITS).is_err());
        assert!(
            prepare(
                spec,
                "alice",
                &ListQuery::new().cursor(token.clone()),
                &LIMITS
            )
            .is_err()
        );
        assert!(
            prepare(
                &ACCOUNT_TRANSACTIONS,
                "alice",
                &ListQuery::new().cursor(token),
                &LIMITS
            )
            .is_err()
        );
        assert!(prepared.block_boundary_page(Vec::new(), 0).is_err());
        for values in [
            vec![Value::from(0_u64), Value::Null, Value::Null],
            vec![Value::from(70_u64), Value::from(1_u64), Value::Null],
            vec![Value::from(70_u64), Value::Null, Value::from(1_u64)],
        ] {
            let token = cursor::encode(spec.tag, &prepared.digest, &values, 16 * 1024).unwrap();
            assert!(prepare(spec, "alice", &query.clone().cursor(token), &LIMITS).is_err());
        }
        let event_query = ListQuery::new();
        let events = prepare(
            &super::super::specs::CONTRACT_EVENTS,
            "",
            &event_query,
            &LIMITS,
        )
        .unwrap();
        assert!(events.block_boundary_page(Vec::new(), 70).is_err());
    }

    #[test]
    fn trigger_completion_pages_keep_subrow_and_block_boundary_continuations() {
        let spec = &super::super::specs::TRIGGER_COMPLETIONS;
        let query = ListQuery::new().limit(2).filter(
            field("trigger_id")
                .eq("clock")
                .and(field("block_height").gte(40)),
        );
        let prepared = prepare(spec, "", &query, &LIMITS).unwrap();
        assert_eq!(prepared.height_range(), (40, u64::MAX));
        // A page that filled up inside one output resumes after its last examined row.
        let token = prepared
            .subrow_page(Vec::new(), Some((70, 3, 1)))
            .unwrap()
            .next_cursor
            .unwrap();
        let next = query.clone().cursor(token);
        let resumed = prepare(spec, "", &next, &LIMITS).unwrap();
        assert_eq!(resumed.resume_subrow_position(), Some((70, 3, 1)));
        assert_eq!(resumed.resume_before_block(), None);
        // A sparse scan that spent its budget resumes strictly below a complete block.
        let token = prepared
            .block_boundary_page(Vec::new(), 64)
            .unwrap()
            .next_cursor
            .unwrap();
        let values = cursor::decode(&token, spec.tag, &prepared.digest, 3, 16 * 1024).unwrap();
        assert_eq!(values, [Value::from(64_u64), Value::Null, Value::Null]);
        let next = query.clone().cursor(token.clone());
        let resumed = prepare(spec, "", &next, &LIMITS).unwrap();
        assert_eq!(resumed.resume_before_block(), Some(64));
        assert_eq!(resumed.resume_subrow_position(), None);
        // Both continuations bind the filter and the collection that issued them.
        assert!(prepare(spec, "", &ListQuery::new().cursor(token.clone()), &LIMITS).is_err());
        assert!(
            prepare(
                &super::super::specs::CONTRACT_EVENTS,
                "",
                &query.clone().cursor(token),
                &LIMITS
            )
            .is_err()
        );
        assert!(prepared.block_boundary_page(Vec::new(), 0).is_err());
        // History order is fixed: sorting, totals and aggregates would scan every block.
        for (rejected, code) in [
            (
                ListQuery::new().sort_by(SortKey::asc("block_height")),
                "invalid_sort",
            ),
            (ListQuery::new().include_total(), "invalid_include_total"),
        ] {
            let error = prepare(spec, "", &rejected, &LIMITS)
                .err()
                .expect("fixed history order");
            assert_eq!(error.code, code);
        }
        // Retired request parameters are not fields of the collection.
        for retired in ["id", "entrypoint_hash", "from_height", "scan_limit_blocks"] {
            let query = ListQuery::new().filter(FilterExpr::Eq(
                FieldPath(retired.into()),
                Value::from("forged"),
            ));
            let error = prepare(spec, "", &query, &LIMITS)
                .err()
                .expect("retired control");
            assert_eq!(error.code, "invalid_filter", "{retired}");
        }
    }

    #[test]
    fn asset_movement_pages_continue_below_public_block_boundaries() {
        let spec = &super::super::specs::ASSET_MOVEMENTS;
        let query = ListQuery::new().filter(field("kind").eq("TRANSFER"));
        let prepared = prepare(spec, "coin", &query, &LIMITS).unwrap();
        let token = prepared
            .block_boundary_page(Vec::new(), 70)
            .unwrap()
            .next_cursor
            .unwrap();
        let next = query.clone().cursor(token);
        let resumed = prepare(spec, "coin", &next, &LIMITS).unwrap();
        assert_eq!(resumed.resume_before_block(), Some(70));
        assert_eq!(resumed.resume_subrow_position(), None);
        assert!(prepare(spec, "other", &next, &LIMITS).is_err());
        let page = prepared.subrow_page(Vec::new(), Some((70, 2, 8))).unwrap();
        let next = query.clone().cursor(page.next_cursor.unwrap());
        let resumed = prepare(spec, "coin", &next, &LIMITS).unwrap();
        assert_eq!(resumed.resume_subrow_position(), Some((70, 2, 8)));
    }

    #[test]
    fn movement_cursors_keep_the_intra_transaction_position_and_scope() {
        // Both collections accept the filter, so cross-collection replay reaches
        // cursor validation instead of stopping at an unknown field.
        let query = ListQuery::new().filter(FilterExpr::parse("block_height >= 1").unwrap());
        let prepared = prepare(
            &super::super::specs::ACCOUNT_HISTORY,
            "alice",
            &query,
            &LIMITS,
        )
        .unwrap();
        let page = prepared.subrow_page(Vec::new(), Some((70, 2, 8))).unwrap();
        let next = query.clone().cursor(page.next_cursor.unwrap());
        let resumed = prepare(
            &super::super::specs::ACCOUNT_HISTORY,
            "alice",
            &next,
            &LIMITS,
        )
        .unwrap();
        assert_eq!(resumed.resume_position(), Some((70, 2)));
        assert_eq!(resumed.resume_subrow_position(), Some((70, 2, 8)));
        assert_eq!(
            resumed.subrow_page(Vec::new(), None).unwrap().next_cursor,
            None
        );
        assert_eq!(
            prepare(&super::super::specs::ACCOUNT_HISTORY, "bob", &next, &LIMITS)
                .err()
                .unwrap()
                .code,
            "invalid_cursor"
        );
        assert_eq!(
            prepare(&ACCOUNT_TRANSACTIONS, "alice", &next, &LIMITS)
                .err()
                .unwrap()
                .code,
            "invalid_cursor"
        );
        let zero_height = query.clone().cursor(
            prepared
                .subrow_page(Vec::new(), Some((0, 2, 8)))
                .unwrap()
                .next_cursor
                .unwrap(),
        );
        assert_eq!(
            prepare(
                &super::super::specs::ACCOUNT_HISTORY,
                "alice",
                &zero_height,
                &LIMITS,
            )
            .err()
            .unwrap()
            .code,
            "invalid_cursor"
        );
    }

    #[test]
    fn height_range_follows_top_level_conjuncts() {
        let range = |text: &str| {
            let query = ListQuery::new().filter(FilterExpr::parse(text).unwrap());
            prepare(&ACCOUNT_TRANSACTIONS, "", &query, &LIMITS)
                .unwrap()
                .height_range()
        };
        assert_eq!(range("result_ok = true"), (0, u64::MAX));
        assert_eq!(range("block_height >= 10 and block_height < 20"), (10, 19));
        assert_eq!(
            range("block_height > 10 and block_height <= \"15\""),
            (11, 15)
        );
        assert_eq!(range("block_height = 7 and authority = \"a\""), (7, 7));
        assert_eq!(
            range("block_height >= 9 or block_height = 1"),
            (0, u64::MAX)
        );
        assert_eq!(range("not block_height < 5"), (0, u64::MAX));
        let (low, high) = range("block_height > 9 and block_height < 9");
        assert!(low > high, "contradictory bounds select nothing");
    }

    #[test]
    fn conjunctive_height_range_narrows_only_the_named_field() {
        let range = |text: &str, field: &str| {
            conjunctive_height_range(Some(&FilterExpr::parse(text).unwrap()), field)
        };
        assert_eq!(conjunctive_height_range(None, "height"), (0, u64::MAX));
        assert_eq!(
            range("height >= 901 and height <= 1000", "height"),
            (901, 1000)
        );
        assert_eq!(
            range("height >= 901 and height <= 1000", "block_height"),
            (0, u64::MAX),
            "another field's bounds never narrow this walk"
        );
        assert_eq!(
            range(
                "(height > 10 and transactions_total > 0) and height < 20",
                "height"
            ),
            (11, 19),
            "nested conjunctions still bound the walk"
        );
        assert_eq!(
            range("height = 5 or transactions_rejected > 0", "height"),
            (0, u64::MAX)
        );
        assert_eq!(range("height <= 3.5", "height"), (0, u64::MAX));
    }

    #[test]
    fn conjunctive_height_range_reads_quoted_and_extreme_bounds_like_the_row_filter() {
        let range = |filter: FilterExpr| conjunctive_height_range(Some(&filter), "height");
        assert_eq!(
            range(field("height").gte("51").and(field("height").lte("100"))),
            (51, 100),
            "canonical decimal text narrows like a number"
        );
        for spelling in ["051", "+51", " 51", "50.5", "-1"] {
            assert_eq!(
                range(field("height").gte(spelling)),
                (0, u64::MAX),
                "{spelling:?} is not a u64 height in the row filter's spelling"
            );
        }
        assert_eq!(range(field("height").gte(-1)), (0, u64::MAX));
        assert_eq!(
            range(field("height").gte(u128::from(u64::MAX) + 1)),
            (0, u64::MAX),
            "wider integers arrive as decimal text and never wrap into a bound"
        );
        assert_eq!(range(field("height").gt(u64::MAX)), (u64::MAX, u64::MAX));
        assert_eq!(range(field("height").lt(0_u64)), (0, 0));
        assert_eq!(range(field("height").eq(u64::MAX)), (u64::MAX, u64::MAX));
        assert_eq!(range(field("height").lte(u64::MAX)), (0, u64::MAX));
    }

    #[test]
    fn positioned_reads_reject_sort_totals_aggregates_and_keyset_cursors() {
        let count = AggregateSpec {
            group_by: vec![],
            metrics: vec![AggregateMetric {
                alias: "n".into(),
                r#fn: AggregateFn::Count,
                field: None,
            }],
            having: None,
        };
        for (query, code) in [
            (
                ListQuery::new().sort_by(SortKey::desc("block_height")),
                "invalid_sort",
            ),
            (ListQuery::new().include_total(), "invalid_include_total"),
            (ListQuery::new().aggregate(count), "invalid_aggregate"),
        ] {
            let err = prepare(&ACCOUNT_TRANSACTIONS, "", &query, &LIMITS)
                .err()
                .expect("rejected");
            assert_eq!(err.code, code);
        }
        let keyset = run(&ListQuery::new()).unwrap().next_cursor.unwrap();
        let err = prepare(
            &ACCOUNT_TRANSACTIONS,
            "",
            &ListQuery::new().cursor(keyset),
            &LIMITS,
        )
        .err();
        assert_eq!(err.map(|err| err.code), Some("invalid_cursor"));
        let page = prepare(&ACCOUNT_TRANSACTIONS, "", &ListQuery::new(), &LIMITS)
            .unwrap()
            .positioned_page(Vec::new(), Some((7, 1)))
            .unwrap();
        let err = prepare(
            &DOMAINS,
            "",
            &ListQuery::new().cursor(page.next_cursor.unwrap()),
            &LIMITS,
        )
        .err();
        assert_eq!(err.map(|err| err.code), Some("invalid_cursor"));
    }

    #[test]
    fn scan_budget_is_enforced() {
        let limits = Limits {
            max_scanned_rows: 3,
            ..LIMITS
        };
        let query = ListQuery::new();
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        let err = prepared.execute(domains(), &limits).unwrap_err();
        assert_eq!(err.code, "query_scan_limit_exceeded");
    }

    #[test]
    fn page_json_roundtrip() {
        let page = run(&ListQuery::new().include_total()).unwrap();
        let json = norito::json::to_value(&page.clone().into_page()).unwrap();
        let decoded: Page<Value> = norito::json::from_value(json).unwrap();
        assert_eq!(decoded.items.len(), page.items.len());
        assert_eq!(decoded.next_cursor, page.next_cursor);
        assert_eq!(decoded.total, page.total);
    }

    fn asset_row(account: &str, asset: &str, scope: &str) -> Map {
        let mut row = Map::new();
        row.insert("account_id".into(), Value::from(account));
        row.insert("asset".into(), Value::from(asset));
        row.insert("scope".into(), Value::from(scope));
        row.insert("quantity".into(), Value::from("1"));
        row
    }

    fn domain_with_metadata(id: &str, metadata: Value) -> Map {
        let mut row = domain(id, "alice", 1);
        row.insert("metadata".into(), metadata);
        row
    }

    fn count_metric(alias: &str) -> AggregateMetric {
        AggregateMetric {
            alias: alias.into(),
            r#fn: AggregateFn::Count,
            field: None,
        }
    }
    #[test]
    fn cursors_bind_the_collection_path() {
        let rows = || {
            vec![
                asset_row("alice", "a", "ds1"),
                asset_row("alice", "b", "ds1"),
            ]
        };
        let query = ListQuery::new().limit(1);
        let prepared = prepare(&ACCOUNT_ASSETS, "alice", &query, &LIMITS).unwrap();
        let cursor = prepared
            .execute(rows(), &LIMITS)
            .unwrap()
            .next_cursor
            .unwrap();
        let next = query.cursor(cursor);
        assert!(prepare(&ACCOUNT_ASSETS, "alice", &next, &LIMITS).is_ok());
        let err = prepare(&ACCOUNT_ASSETS, "bob", &next, &LIMITS)
            .err()
            .unwrap();
        assert_eq!(err.code, "invalid_cursor");
    }

    #[test]
    fn oversized_sort_values_are_refused_instead_of_issuing_unusable_cursors() {
        let mut long = Map::new();
        long.insert("note".into(), Value::from("x".repeat(CURSOR_MAX_BYTES)));
        let rows = vec![
            domain_with_metadata("alpha", Value::Object(long)),
            domain_with_metadata("bravo", norito::json!({"note": "short"})),
        ];
        let query = ListQuery::new()
            .sort_by(SortKey::desc("metadata.note"))
            .limit(1);
        let prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        let err = prepared.execute(rows.clone(), &LIMITS).unwrap_err();
        assert_eq!(err.code, "invalid_sort");
        let ascending = ListQuery::new()
            .sort_by(SortKey::asc("metadata.note"))
            .limit(1);
        let prepared = prepare(&DOMAINS, "", &ascending, &LIMITS).unwrap();
        let page = prepared.execute(rows, &LIMITS).unwrap();
        assert_eq!(ids(&page), ["bravo"]);
        assert!(page.next_cursor.is_some(), "short sort values still page");
    }

    #[test]
    fn metadata_matches_list_elements_and_fractional_numbers() {
        let rows = vec![
            domain_with_metadata(
                "alpha",
                norito::json!({"rating": 4.5, "tags": ["vip", "beta"]}),
            ),
            domain_with_metadata("bravo", norito::json!({"rating": 3, "tags": ["beta"]})),
        ];
        let matching = |filter: &str| {
            let query = ListQuery::new().filter(FilterExpr::parse(filter).unwrap());
            let prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
            ids(&prepared.execute(rows.clone(), &LIMITS).unwrap())
        };
        assert_eq!(matching("metadata.rating >= 4"), ["alpha"]);
        assert_eq!(matching("metadata.rating = 4.5"), ["alpha"]);
        assert_eq!(matching("metadata.tags = \"vip\""), ["alpha"]);
        assert_eq!(matching("metadata.tags in [\"beta\"]"), ["alpha", "bravo"]);
        assert_eq!(matching("metadata.tags != \"vip\""), ["bravo"]);
    }

    #[test]
    fn huge_decimal_text_compares_as_text() {
        let huge = "1".repeat(MAX_DECIMAL_TEXT_BYTES + 1);
        assert!(numeric(&Value::from(huge.clone())).is_none());
        assert!(numeric(&Value::from(huge[..MAX_DECIMAL_TEXT_BYTES / 2].to_owned())).is_some());
    }

    #[test]
    fn equal_numeric_metadata_sorts_by_row_id() {
        let rows = [
            domain_with_metadata("bravo", norito::json!({"tier": "9"})),
            domain_with_metadata("alpha", norito::json!({"tier": 9})),
        ];
        let query = ListQuery::new().sort_by(SortKey::asc("metadata.tier"));
        let prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        let page = prepared.execute(rows, &LIMITS).unwrap();
        assert_eq!(ids(&page), ["alpha", "bravo"]);
    }

    #[test]
    fn aggregate_groups_follow_equality_and_reject_alias_collisions() {
        let rows = vec![
            domain_with_metadata("alpha", norito::json!({"tier": 5})),
            domain_with_metadata("bravo", norito::json!({"tier": "5"})),
            domain_with_metadata("charlie", norito::json!({"tier": 6})),
        ];
        let query = ListQuery::new().aggregate(AggregateSpec {
            group_by: vec!["metadata.tier".into()],
            metrics: vec![count_metric("n")],
            having: None,
        });
        let prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        let page = prepared.execute(rows, &LIMITS).unwrap();
        let counts: Vec<u64> = page
            .items
            .iter()
            .map(|row| row["n"].as_u64().unwrap())
            .collect();
        assert_eq!(counts, [2, 1], "5 and \"5\" are one group");
        let colliding = ListQuery::new().aggregate(AggregateSpec {
            group_by: vec!["metadata.tier".into()],
            metrics: vec![count_metric("metadata")],
            having: None,
        });
        let err = prepare(&DOMAINS, "", &colliding, &LIMITS).err().unwrap();
        assert_eq!(err.code, "invalid_aggregate");
        assert!(err.message.contains("collides"), "{err}");
    }

    #[test]
    fn group_paths_cannot_overwrite_each_other() {
        let grouped = |fields: [&str; 2]| {
            ListQuery::new().aggregate(AggregateSpec {
                group_by: fields.into_iter().map(FieldPath::from).collect(),
                metrics: vec![count_metric("n")],
                having: None,
            })
        };
        for fields in [
            ["metadata.tier", "metadata.tier.rank"],
            ["metadata.tier.rank", "metadata.tier"],
        ] {
            let query = grouped(fields);
            let error = prepare(&DOMAINS, "", &query, &LIMITS)
                .err()
                .expect("overlapping fields");
            assert_eq!(error.code, "invalid_aggregate");
        }
        for fields in [
            ["metadata.tier", "metadata.tiers"],
            ["metadata.tier.rank", "metadata.tier.label"],
        ] {
            let query = grouped(fields);
            prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        }
    }

    #[test]
    fn range_comparisons_reject_lists_and_name_the_aggregate() {
        let list = ListQuery::new().filter(field("asset_ids").gt("x"));
        let err = prepare(&ACCOUNT_TRANSACTIONS, "", &list, &LIMITS)
            .err()
            .unwrap();
        assert_eq!(err.code, "invalid_filter");
        assert!(err.message.contains("list"), "{err}");
        let having = ListQuery::new().aggregate(AggregateSpec {
            group_by: vec!["owned_by".into()],
            metrics: vec![count_metric("n")],
            having: Some(FilterExpr::parse("n > \"x\"").unwrap()),
        });
        let err = prepare(&DOMAINS, "", &having, &LIMITS).err().unwrap();
        assert_eq!(err.code, "invalid_aggregate");
    }

    /// Rows in canonical order, strictly after `after` (or before it,
    /// descending): what an identity-ordered producer streams.
    fn seek(rows: &[Map], scan: OrderedScan<'_>) -> Vec<(bool, Option<Map>)> {
        let mut sorted = rows.to_vec();
        sorted.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        if scan.descending {
            sorted.reverse();
        }
        sorted
            .into_iter()
            .filter(|row| {
                scan.after.is_none_or(|after| {
                    let id = row["id"].as_str().unwrap();
                    if scan.descending {
                        id < after
                    } else {
                        id > after
                    }
                })
            })
            .map(|row| (true, Some(row)))
            .collect()
    }

    fn ordered_pages(query: &ListQuery, limits: &Limits) -> Vec<(Vec<String>, bool)> {
        let mut pages = Vec::new();
        let mut current = query.clone();
        for _ in 0..20 {
            let prepared = prepare(&DOMAINS, "", &current, limits).unwrap();
            let scan = prepared.ordered_scan().expect("identity-ordered read");
            let page = prepared
                .execute_ordered(seek(&domains(), scan), limits)
                .unwrap();
            let more = page.next_cursor.is_some();
            pages.push((ids(&page), more));
            match page.next_cursor {
                Some(cursor) => current = query.clone().cursor(cursor),
                None => break,
            }
        }
        pages
    }

    #[test]
    fn identity_ordered_reads_seek_from_the_cursor() {
        let pages = ordered_pages(&ListQuery::new(), &LIMITS);
        let all: Vec<String> = pages.iter().flat_map(|(ids, _)| ids.clone()).collect();
        assert_eq!(all, ["alpha", "bravo", "charlie", "delta", "echo"]);
        assert!(pages.iter().all(|(ids, _)| ids.len() <= 2));
        let descending = ordered_pages(&ListQuery::new().sort_by(SortKey::desc("id")), &LIMITS);
        let all: Vec<String> = descending.iter().flat_map(|(ids, _)| ids.clone()).collect();
        assert_eq!(all, ["echo", "delta", "charlie", "bravo", "alpha"]);
    }

    #[test]
    fn identity_ordered_pages_end_early_at_the_scan_budget() {
        let limits = Limits {
            ordered_page_scan_budget: 2,
            ..LIMITS
        };
        // Only `echo` (the last row in identifier order) matches.
        let query = ListQuery::new().filter(field("metadata.tier").eq(3));
        let pages = ordered_pages(&query, &limits);
        assert_eq!(
            pages,
            [
                (vec![], true),
                (vec![], true),
                (vec!["echo".to_owned()], false)
            ],
            "short pages carry a cursor at the last examined row"
        );
    }

    #[test]
    fn identity_ordered_totals_count_every_match() {
        let query = ListQuery::new()
            .filter(field("owned_by").eq("alice"))
            .include_total()
            .limit(1);
        let prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
        let scan = prepared.ordered_scan().unwrap();
        let page = prepared
            .execute_ordered(seek(&domains(), scan), &LIMITS)
            .unwrap();
        assert_eq!(ids(&page), ["alpha"]);
        assert_eq!(page.total, Some(3));
        assert!(page.next_cursor.is_some());
    }

    #[test]
    fn ordered_lookahead_stops_after_a_full_page_with_sparse_matches() {
        let limits = Limits {
            ordered_page_scan_budget: 2,
            ..LIMITS
        };
        let query = ListQuery::new().filter(field("id").eq("alpha")).limit(1);
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        let examined = std::cell::Cell::new(0);
        let rows = seek(&domains(), prepared.ordered_scan().unwrap())
            .into_iter()
            .inspect(|_| examined.set(examined.get() + 1));
        let page = prepared.execute_ordered(rows, &limits).unwrap();
        assert_eq!(ids(&page), ["alpha"]);
        assert_eq!(
            examined.get(),
            2,
            "a full page must not disable the scan budget"
        );
        assert!(page.next_cursor.is_some());
    }

    #[test]
    fn ordered_scans_charge_hidden_entries_without_exposing_their_keys() {
        let limits = Limits {
            ordered_page_scan_budget: 2,
            ..LIMITS
        };
        let query = ListQuery::new().filter(field("id").eq("echo"));
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        let visible = seek(&domains(), prepared.ordered_scan().unwrap())[0].clone();
        let page = prepared
            .execute_ordered([visible, (true, None)], &limits)
            .unwrap();
        assert!(page.items.is_empty());
        let continuation = query.clone().cursor(page.next_cursor.unwrap());
        let resumed = prepare(&DOMAINS, "", &continuation, &limits).unwrap();
        assert_eq!(resumed.ordered_scan().unwrap().after, Some("alpha"));
        let err = prepared
            .execute_ordered([(true, None), (true, None)], &limits)
            .unwrap_err();
        assert_eq!(err.code, "query_scan_limit_exceeded");
    }

    #[test]
    fn ordered_totals_include_matches_before_the_cursor() {
        for descending in [false, true] {
            let query = ListQuery::new()
                .include_total()
                .limit(1)
                .sort_by(if descending {
                    SortKey::desc("id")
                } else {
                    SortKey::asc("id")
                });
            let prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
            let rows = seek(&domains(), prepared.ordered_scan().unwrap());
            let first = prepared.execute_ordered(rows.clone(), &LIMITS).unwrap();
            let after = ids(&first)[0].clone();
            let query = query.cursor(first.next_cursor.unwrap());
            let prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
            let second = prepared
                .execute_ordered(
                    rows.into_iter().map(|(_, row)| {
                        let id = row.as_ref().unwrap()["id"].as_str().unwrap();
                        (
                            if descending {
                                id < after.as_str()
                            } else {
                                id > after.as_str()
                            },
                            row,
                        )
                    }),
                    &LIMITS,
                )
                .unwrap();
            assert_eq!(
                second.total,
                Some(5),
                "total describes the entire query on every page"
            );
            assert_eq!(ids(&second), if descending { ["delta"] } else { ["bravo"] });
        }
    }

    #[test]
    fn unordered_and_aggregate_scans_charge_hidden_entries() {
        let limits = Limits {
            max_scanned_rows: 1,
            ..LIMITS
        };
        for query in [
            ListQuery::new(),
            ListQuery::new().aggregate(AggregateSpec {
                group_by: vec![],
                metrics: vec![count_metric("n")],
                having: None,
            }),
        ] {
            let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
            let err = prepared.execute_entries([None, None], &limits).unwrap_err();
            assert_eq!(err.code, "query_scan_limit_exceeded");
        }
    }

    #[test]
    fn only_identity_orders_stream() {
        let ordered = |query: ListQuery| {
            prepare(&DOMAINS, "", &query, &LIMITS)
                .unwrap()
                .ordered_scan()
                .is_some()
        };
        assert!(ordered(ListQuery::new()));
        assert!(ordered(ListQuery::new().sort_by(SortKey::asc("id"))));
        assert!(ordered(ListQuery::new().sort_by(SortKey::desc("id"))));
        assert!(!ordered(ListQuery::new().sort_by(SortKey::asc("owned_by"))));
        assert!(!ordered(
            ListQuery::new()
                .sort_by(SortKey::asc("id"))
                .sort_by(SortKey::asc("owned_by"))
        ));
        let everything = ListQuery::new();
        let assets = prepare(&ACCOUNT_ASSETS, "alice", &everything, &LIMITS).unwrap();
        assert!(
            assets.ordered_scan().is_none(),
            "only id-keyed collections stream"
        );
    }
    #[test]
    fn partial_source_filter_defers_unknown_fields_through_boolean_operators() {
        use iroha_torii_shared::list_query::{FieldPath, FilterExpr};
        let known = FilterExpr::Eq(FieldPath::new("owned_by"), Value::from("alice"));
        let unknown = FilterExpr::Eq(FieldPath::new("metadata.tier"), Value::from("gold"));
        let row = Map::from_iter([("owned_by".to_owned(), Value::from("bob"))]);
        for (filter, could_match) in [
            (known.clone(), false),
            (FilterExpr::And(vec![known.clone(), unknown.clone()]), false),
            (FilterExpr::Or(vec![known.clone(), unknown.clone()]), true),
            (FilterExpr::Not(Box::new(unknown)), true),
            (FilterExpr::Not(Box::new(known)), true),
        ] {
            let query = ListQuery {
                filter: Some(filter),
                ..ListQuery::default()
            };
            let limits = Limits::from_page_limits(10, 100);
            let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
            assert_eq!(
                prepared
                    .rejected_source_prefix(|| Ok(row.clone()))
                    .unwrap()
                    .is_none(),
                could_match
            );
        }
        let query = ListQuery::default();
        let limits = Limits::from_page_limits(10, 100);
        let prepared = prepare(&DOMAINS, "", &query, &limits).unwrap();
        assert!(
            prepared
                .rejected_source_prefix(|| panic!("unfiltered read must not project a prefix"))
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn rejected_source_prefix_is_false_for_every_metadata_completion() {
        let path = FieldPath::new("metadata.tier");
        let leaves = [
            FilterExpr::Eq(path.clone(), Value::from("gold")),
            FilterExpr::Ne(path.clone(), Value::from("gold")),
            FilterExpr::Lt(path.clone(), Value::from(3)),
            FilterExpr::Lte(path.clone(), Value::from(3)),
            FilterExpr::Gt(path.clone(), Value::from(3)),
            FilterExpr::Gte(path.clone(), Value::from(3)),
            FilterExpr::In(path.clone(), vec![Value::from("gold"), Value::Null]),
            FilterExpr::Nin(path.clone(), vec![Value::from("gold"), Value::Null]),
            FilterExpr::Exists(path.clone()),
            FilterExpr::IsNull(path),
        ];
        let known_false = FilterExpr::Eq(FieldPath::new("owned_by"), Value::from("alice"));
        let known_true = FilterExpr::Eq(FieldPath::new("owned_by"), Value::from("bob"));
        let prefix = Map::from_iter([
            ("id".to_owned(), Value::from("test")),
            ("owned_by".to_owned(), Value::from("bob")),
        ]);
        let completions = [
            None,
            Some(Value::Null),
            Some(norito::json!({})),
            Some(norito::json!({"tier": null})),
            Some(norito::json!({"tier": "gold"})),
            Some(norito::json!({"tier": "silver"})),
            Some(norito::json!({"tier": 2})),
            Some(norito::json!({"tier": ["gold", "silver", 3]})),
        ];
        for leaf in leaves {
            let filters = [
                leaf.clone(),
                FilterExpr::Not(Box::new(leaf.clone())),
                FilterExpr::And(vec![known_false.clone(), leaf.clone()]),
                FilterExpr::And(vec![known_true.clone(), leaf.clone()]),
                FilterExpr::Or(vec![known_false.clone(), leaf.clone()]),
                FilterExpr::Or(vec![known_true.clone(), leaf.clone()]),
                FilterExpr::Not(Box::new(FilterExpr::Or(vec![known_true.clone(), leaf]))),
            ];
            for filter in filters {
                let query = ListQuery {
                    filter: Some(filter),
                    ..ListQuery::default()
                };
                let prepared = prepare(&DOMAINS, "", &query, &LIMITS).unwrap();
                if let Some(rejected) = prepared
                    .rejected_source_prefix(|| Ok(prefix.clone()))
                    .unwrap()
                {
                    assert!(
                        !prepared.matches(&rejected),
                        "rejected prefixes cannot enter the result or aggregate"
                    );
                    for metadata in &completions {
                        let mut complete = prefix.clone();
                        if let Some(metadata) = metadata {
                            complete.insert("metadata".to_owned(), metadata.clone());
                        }
                        assert!(
                            !prepared.matches(&complete),
                            "prefilter cannot discard a matching metadata completion"
                        );
                    }
                }
            }
        }
    }
}
