//! Filter expression AST and its canonical JSON form.
//!
//! The JSON form is the structured wire spelling used by SDK builders:
//! `{"op": "<operator>", "args": [...]}`. The same tree also has a human
//! text form (see [`super::text`]); both decode into the same
//! [`FilterExpr`] and are subject to the same structural limits.
use norito::json::{self, FastJsonWrite, JsonDeserialize, JsonSerialize, Map, Value};
use std::fmt;

/// Maximum nesting depth of a filter expression (root is depth 0).
pub const FILTER_MAX_DEPTH: usize = 10;
/// Maximum operator nodes in one filter expression.
pub const FILTER_MAX_NODES: usize = 1_024;
/// Maximum literals accepted by one `in` / `not in` operator.
pub const FILTER_MAX_MEMBERSHIP_VALUES: usize = 1_024;
/// Maximum membership literals across one filter expression.
pub const FILTER_MAX_TOTAL_MEMBERSHIP_VALUES: usize = 4_096;
/// Maximum UTF-8 length of one field path.
pub const FIELD_PATH_MAX_BYTES: usize = 256;

/// A dotted field path such as `owned_by`, `quantity` or `metadata.tier`.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::list_query::FieldPath")]
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FieldPath(pub String);

impl FieldPath {
    /// Construct a field path from its dotted spelling.
    pub fn new(path: impl Into<String>) -> Self {
        Self(path.into())
    }

    /// The dotted spelling of this path.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Iterate over the dot-separated segments of the path.
    pub fn segments(&self) -> impl Iterator<Item = &str> {
        self.0.split('.')
    }

    /// Check the path syntax: non-empty segments, bounded length, no
    /// whitespace or control characters.
    ///
    /// Whether a resource actually exposes the field is decided by the
    /// resource that executes the query, not here.
    ///
    /// # Errors
    /// Returns [`FilterError::InvalidField`] describing the first violation.
    pub fn validate(&self) -> Result<(), FilterError> {
        let invalid = |reason: &'static str| FilterError::InvalidField {
            field: self.0.clone(),
            reason,
        };
        if self.0.is_empty() {
            return Err(invalid("field paths must not be empty"));
        }
        if self.0.len() > FIELD_PATH_MAX_BYTES {
            return Err(invalid("field paths must not exceed 256 bytes"));
        }
        if self
            .0
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(invalid(
                "field paths must not contain whitespace or control characters",
            ));
        }
        if self.segments().any(str::is_empty) {
            return Err(invalid("field path segments must not be empty"));
        }
        // The text form quotes segments with backticks and has no escape.
        if self.0.contains('`') {
            return Err(invalid("field paths must not contain backticks"));
        }
        Ok(())
    }
}

impl fmt::Display for FieldPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        super::text::write_field_path(self, f)
    }
}

impl From<&str> for FieldPath {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for FieldPath {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl JsonSerialize for FieldPath {
    fn json_serialize(&self, out: &mut String) {
        self.0.json_serialize(out);
    }

    fn json_serialize_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        self.0.json_serialize_to(out)
    }
}

impl JsonDeserialize for FieldPath {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        String::json_deserialize(parser).map(FieldPath)
    }
}

/// Filter expression evaluated against each item of a collection.
///
/// Comparison operators take a field path on the left and a JSON literal on
/// the right. Decimal amounts and integers larger than `u64` are carried as
/// exact decimal strings.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_torii_shared::list_query::FilterExpr")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterExpr {
    /// All nested expressions match (`a and b`).
    And(Vec<FilterExpr>),
    /// At least one nested expression matches (`a or b`).
    Or(Vec<FilterExpr>),
    /// The nested expression does not match (`not a`).
    Not(Box<FilterExpr>),
    /// Field equals the literal (`field = value`).
    Eq(FieldPath, Value),
    /// Field differs from the literal or is absent (`field != value`).
    Ne(FieldPath, Value),
    /// Field is less than the literal (`field < value`).
    Lt(FieldPath, Value),
    /// Field is less than or equal to the literal (`field <= value`).
    Lte(FieldPath, Value),
    /// Field is greater than the literal (`field > value`).
    Gt(FieldPath, Value),
    /// Field is greater than or equal to the literal (`field >= value`).
    Gte(FieldPath, Value),
    /// Field equals one of the literals (`field in [a, b]`).
    In(FieldPath, Vec<Value>),
    /// Field equals none of the literals or is absent (`field not in [a, b]`).
    Nin(FieldPath, Vec<Value>),
    /// Field is present (`exists(field)`).
    Exists(FieldPath),
    /// Field is absent or null (`field is null`).
    IsNull(FieldPath),
}

/// Borrow the operands without copying a subtree or materializing JSON.
/// Negation is a one-element group on the wire.
enum Arguments<'a> {
    Nested(&'a [FilterExpr]),
    Comparison(&'a FieldPath, &'a Value),
    Membership(&'a FieldPath, &'a Vec<Value>),
    Field(&'a FieldPath),
}

impl FilterExpr {
    /// Operator name used by the JSON form.
    pub const fn op_name(&self) -> &'static str {
        match self {
            Self::And(_) => "and",
            Self::Or(_) => "or",
            Self::Not(_) => "not",
            Self::Eq(..) => "eq",
            Self::Ne(..) => "ne",
            Self::Lt(..) => "lt",
            Self::Lte(..) => "lte",
            Self::Gt(..) => "gt",
            Self::Gte(..) => "gte",
            Self::In(..) => "in",
            Self::Nin(..) => "nin",
            Self::Exists(_) => "exists",
            Self::IsNull(_) => "is_null",
        }
    }

    const fn arguments(&self) -> Arguments<'_> {
        match self {
            Self::And(nodes) | Self::Or(nodes) => Arguments::Nested(nodes.as_slice()),
            Self::Not(node) => Arguments::Nested(std::slice::from_ref(&**node)),
            Self::Eq(field, value)
            | Self::Ne(field, value)
            | Self::Lt(field, value)
            | Self::Lte(field, value)
            | Self::Gt(field, value)
            | Self::Gte(field, value) => Arguments::Comparison(field, value),
            Self::In(field, values) | Self::Nin(field, values) => {
                Arguments::Membership(field, values)
            }
            Self::Exists(field) | Self::IsNull(field) => Arguments::Field(field),
        }
    }

    /// The field referenced by a leaf predicate, or `None` for `and`/`or`/`not`.
    pub const fn field(&self) -> Option<&FieldPath> {
        match self.arguments() {
            Arguments::Nested(_) => None,
            Arguments::Comparison(field, _)
            | Arguments::Membership(field, _)
            | Arguments::Field(field) => Some(field),
        }
    }

    /// Object and array literals can be sent only in a JSON filter tree.
    pub(super) fn has_structured_literal(&self) -> bool {
        let structured = |v: &Value| matches!(v, Value::Object(_) | Value::Array(_));
        match self.arguments() {
            Arguments::Nested(nodes) => nodes.iter().any(Self::has_structured_literal),
            Arguments::Comparison(_, value) => structured(value),
            Arguments::Membership(_, values) => values.iter().any(structured),
            Arguments::Field(_) => false,
        }
    }

    /// Visit every leaf predicate in evaluation order.
    pub fn for_each_leaf<'a>(&'a self, visit: &mut impl FnMut(&'a FilterExpr)) {
        if let Arguments::Nested(nodes) = self.arguments() {
            for node in nodes {
                node.for_each_leaf(visit);
            }
        } else {
            visit(self);
        }
    }

    /// Nesting depth of the tree (a single leaf has depth 0).
    pub fn depth(&self) -> usize {
        if let Arguments::Nested(nodes) = self.arguments() {
            1 + nodes.iter().map(Self::depth).max().unwrap_or_default()
        } else {
            0
        }
    }

    /// Check structural limits and operand shapes.
    ///
    /// This accepts every tree that the JSON and text parsers produce and
    /// rejects programmatically built trees that they would refuse.
    ///
    /// # Errors
    /// Returns the first [`FilterError`] found in evaluation order.
    pub fn validate(&self) -> Result<(), FilterError> {
        let mut budget = FilterBudget::default();
        budget.enter(0)?;
        validate_operands(self, 0, &mut budget)
    }

    /// Canonical JSON form (`{"op": ..., "args": [...]}`).
    pub fn to_json_value(&self) -> Value {
        let args = match self.arguments() {
            Arguments::Nested(nodes) => nodes.iter().map(Self::to_json_value).collect(),
            Arguments::Comparison(field, value) => {
                vec![Value::from(field.0.clone()), value.clone()]
            }
            Arguments::Membership(field, values) => {
                vec![Value::from(field.0.clone()), Value::Array(values.clone())]
            }
            Arguments::Field(field) => vec![Value::from(field.0.clone())],
        };
        let mut map = Map::new();
        map.insert("op".into(), Value::from(self.op_name()));
        map.insert("args".into(), Value::Array(args));
        Value::Object(map)
    }

    /// Decode the canonical JSON form.
    ///
    /// # Errors
    /// Returns a [`FilterError`] naming the offending node with a
    /// JSON-pointer-like location such as `args[1].args[0]`.
    pub fn from_json_value(value: Value) -> Result<Self, FilterError> {
        from_value_rec(value, 0, &mut FilterBudget::default())
    }
}

/// Structural or operand error in a filter expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterError {
    /// The JSON form is malformed at `location`.
    Malformed {
        /// JSON-pointer-like location of the offending node (`""` for the root).
        location: String,
        /// What was wrong.
        reason: String,
    },
    /// A field path is syntactically invalid.
    InvalidField {
        /// The rejected field path.
        field: String,
        /// What was wrong.
        reason: &'static str,
    },
    /// An operand does not fit its operator.
    InvalidOperand {
        /// Field the operand belongs to.
        field: String,
        /// What was wrong.
        reason: &'static str,
    },
    /// A deterministic size bound was exceeded.
    LimitExceeded {
        /// Which bound was exceeded.
        limit: &'static str,
        /// The configured maximum.
        max: usize,
    },
}

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { location, reason } if location.is_empty() => f.write_str(reason),
            Self::Malformed { location, reason } => write!(f, "{reason} (at `{location}`)"),
            Self::InvalidField { field, reason } => write!(f, "invalid field `{field}`: {reason}"),
            Self::InvalidOperand { field, reason } => {
                write!(f, "invalid operand for `{field}`: {reason}")
            }
            Self::LimitExceeded { limit, max } => {
                write!(f, "filter exceeds the {limit} limit of {max}")
            }
        }
    }
}

impl std::error::Error for FilterError {}

impl FilterError {
    fn malformed(location: &str, reason: impl Into<String>) -> Self {
        Self::Malformed {
            location: location.to_owned(),
            reason: reason.into(),
        }
    }

    // Build a path only for malformed nodes. Field, operand and budget
    // errors carry their own diagnostics regardless of their position.
    fn in_argument(mut self, index: usize) -> Self {
        if let Self::Malformed { location, .. } = &mut self {
            let separator = if location.is_empty() { "" } else { "." };
            location.insert_str(0, &format!("args[{index}]{separator}"));
        }
        self
    }

    /// Field associated with the error, when there is one.
    pub fn field(&self) -> Option<&str> {
        match self {
            Self::InvalidField { field, .. } | Self::InvalidOperand { field, .. } => Some(field),
            Self::Malformed { .. } | Self::LimitExceeded { .. } => None,
        }
    }
}

#[derive(Default)]
struct FilterBudget {
    nodes: usize,
    membership_values: usize,
}

impl FilterBudget {
    fn enter(&mut self, depth: usize) -> Result<(), FilterError> {
        if depth > FILTER_MAX_DEPTH {
            return Err(FilterError::LimitExceeded {
                limit: "nesting depth",
                max: FILTER_MAX_DEPTH,
            });
        }
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > FILTER_MAX_NODES {
            return Err(FilterError::LimitExceeded {
                limit: "node count",
                max: FILTER_MAX_NODES,
            });
        }
        Ok(())
    }

    fn membership(&mut self, field: &FieldPath, values: &[Value]) -> Result<(), FilterError> {
        field.validate()?;
        for value in values {
            reject_inexact_numbers(field, value)?;
        }
        if values.is_empty() {
            return Err(FilterError::InvalidOperand {
                field: field.0.clone(),
                reason: "membership lists must not be empty",
            });
        }
        if values.len() > FILTER_MAX_MEMBERSHIP_VALUES {
            return Err(FilterError::LimitExceeded {
                limit: "membership list size",
                max: FILTER_MAX_MEMBERSHIP_VALUES,
            });
        }
        self.membership_values = self.membership_values.saturating_add(values.len());
        if self.membership_values > FILTER_MAX_TOTAL_MEMBERSHIP_VALUES {
            return Err(FilterError::LimitExceeded {
                limit: "total membership values",
                max: FILTER_MAX_TOTAL_MEMBERSHIP_VALUES,
            });
        }
        if has_duplicate_members(values) {
            return Err(FilterError::InvalidOperand {
                field: field.0.clone(),
                reason: "membership list values must be unique",
            });
        }
        let homogeneous = values.iter().all(Value::is_string)
            || values.iter().all(is_numeric_literal)
            || values.iter().all(Value::is_bool);
        if !homogeneous && !field.0.starts_with("metadata.") {
            return Err(FilterError::InvalidOperand {
                field: field.0.clone(),
                reason: "membership list values must all be strings, numbers or booleans",
            });
        }
        Ok(())
    }
}

/// Called after rejecting floats and charging the list. Keep the original order
/// for serialization, and use at most 2 KiB of indices for a full list.
fn has_duplicate_members(values: &[Value]) -> bool {
    if values.len() < 16 || values.iter().any(|v| v.is_array() || v.is_object()) {
        return values
            .iter()
            .enumerate()
            .any(|(index, value)| values[index + 1..].contains(value));
    }

    // Norito compares integers across signed and unsigned representations.
    // A decimal string, even "1", is distinct from every JSON number here.
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    enum Key<'a> {
        Null,
        Bool(bool),
        Integer(i64),
        Wide(u128),
        Text(&'a str),
    }
    const { assert!(FILTER_MAX_MEMBERSHIP_VALUES <= u16::MAX as usize) };
    let mut indices = [0u16; FILTER_MAX_MEMBERSHIP_VALUES];
    let order = &mut indices[..values.len()];
    for (slot, index) in order.iter_mut().zip(0u16..) {
        *slot = index;
    }
    order.sort_unstable_by_key(|&index| match &values[usize::from(index)] {
        Value::Null => Key::Null,
        Value::Bool(flag) => Key::Bool(*flag),
        Value::Number(n) => n.as_i64().map_or_else(
            || Key::Wide(n.as_u128().expect("validated integer")),
            Key::Integer,
        ),
        Value::String(text) => Key::Text(text),
        Value::Array(_) | Value::Object(_) => unreachable!("structured list checked above"),
    });
    order
        .windows(2)
        .any(|pair| values[usize::from(pair[0])] == values[usize::from(pair[1])])
}

/// Whether a literal can take part in a numeric range comparison.
///
/// Integers are JSON numbers; decimals and integers wider than `u64` are
/// exact decimal strings.
pub fn is_numeric_literal(value: &Value) -> bool {
    match value {
        Value::Number(number) => number.as_f64().is_some_and(f64::is_finite),
        Value::String(text) => is_decimal_text(text),
        _ => false,
    }
}

/// Whether `text` is a canonical decimal literal: `-?(0|[1-9][0-9]*)(\.[0-9]+)?`.
pub fn is_decimal_text(text: &str) -> bool {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (integer, fraction) = match unsigned.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (unsigned, None),
    };
    let integer_ok = integer == "0"
        || integer
            .as_bytes()
            .split_first()
            .is_some_and(|(first, rest)| {
                matches!(first, b'1'..=b'9') && rest.iter().all(u8::is_ascii_digit)
            });
    let fraction_ok = fraction.is_none_or(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    integer_ok && fraction_ok
}

// The caller charges each node before inspecting its arguments. JSON parsing
// charges nested nodes as it decodes them, before collapsing singleton groups.
fn validate_operands(
    expr: &FilterExpr,
    depth: usize,
    budget: &mut FilterBudget,
) -> Result<(), FilterError> {
    match expr.arguments() {
        Arguments::Nested(list) => {
            if list.is_empty() {
                return Err(FilterError::malformed(
                    "",
                    format!("`{}` needs at least one operand", expr.op_name()),
                ));
            }
            for nested in list {
                budget.enter(depth + 1)?;
                validate_operands(nested, depth + 1, budget)?;
            }
            Ok(())
        }
        Arguments::Comparison(field, value) => {
            field.validate()?;
            reject_inexact_numbers(field, value)?;
            if matches!(expr, FilterExpr::Eq(..) | FilterExpr::Ne(..)) {
                // Only dynamic metadata accepts structured comparison literals.
                if matches!(value, Value::Array(_) | Value::Object(_))
                    && !field.0.starts_with("metadata.")
                {
                    return Err(FilterError::InvalidOperand {
                        field: field.0.clone(),
                        reason: "comparison literals must be strings, numbers, booleans or null",
                    });
                }
            } else if !is_numeric_literal(value) && !value.is_string() {
                return Err(FilterError::InvalidOperand {
                    field: field.0.clone(),
                    reason: "range comparisons need a number, decimal or string literal",
                });
            }
            Ok(())
        }
        Arguments::Membership(field, values) => budget.membership(field, values),
        Arguments::Field(field) => field.validate(),
    }
}

fn reject_inexact_numbers(field: &FieldPath, value: &Value) -> Result<(), FilterError> {
    let inexact = match value {
        Value::Number(number) => {
            number.as_u64().is_none() && number.as_i64().is_none() && number.as_u128().is_none()
        }
        Value::Array(items) => {
            return items
                .iter()
                .try_for_each(|item| reject_inexact_numbers(field, item));
        }
        Value::Object(members) => {
            return members
                .values()
                .try_for_each(|member| reject_inexact_numbers(field, member));
        }
        _ => false,
    };
    if inexact {
        return Err(FilterError::InvalidOperand {
            field: field.0.clone(),
            reason: "fractional JSON numbers are not exact; write decimals as strings such as \"1.5\"",
        });
    }
    Ok(())
}

const OPERATORS: &str = "and, or, not, eq, ne, lt, lte, gt, gte, in, nin, exists, is_null";

fn from_value_rec(
    value: Value,
    depth: usize,
    budget: &mut FilterBudget,
) -> Result<FilterExpr, FilterError> {
    budget.enter(depth)?;
    let Value::Object(mut object) = value else {
        return Err(FilterError::malformed(
            "",
            "a filter node must be an object such as {\"op\": \"eq\", \"args\": [\"field\", value]}",
        ));
    };
    let op = match object.remove("op") {
        Some(Value::String(op)) => op,
        Some(_) => return Err(FilterError::malformed("", "`op` must be a string")),
        None => {
            return Err(FilterError::malformed(
                "",
                "a filter node needs an `op` member",
            ));
        }
    };
    let args = object.remove("args").unwrap_or(Value::Null);
    if let Some(unknown) = object.keys().next() {
        return Err(FilterError::malformed(
            "",
            format!("unknown member `{unknown}`; a filter node has only `op` and `args`"),
        ));
    }
    let expr = match op.as_str() {
        "and" | "or" => {
            let Value::Array(values) = args else {
                return Err(FilterError::malformed(
                    "args",
                    format!("`{op}` takes an array of filter nodes"),
                ));
            };
            if values.is_empty() {
                return Err(FilterError::malformed(
                    "args",
                    format!("`{op}` needs at least one operand"),
                ));
            }
            if values.len() > FILTER_MAX_NODES.saturating_sub(budget.nodes) {
                return Err(FilterError::LimitExceeded {
                    limit: "node count",
                    max: FILTER_MAX_NODES,
                });
            }
            let mut out = Vec::with_capacity(values.len());
            for (index, nested) in values.into_iter().enumerate() {
                out.push(
                    from_value_rec(nested, depth + 1, budget)
                        .map_err(|err| err.in_argument(index))?,
                );
            }
            // A one-operand `and`/`or` is its operand: the text form cannot
            // spell it, and both forms must decode to the same tree.
            return Ok(match (out.len(), op.as_str()) {
                (1, _) => out.remove(0),
                (_, "and") => FilterExpr::And(out),
                _ => FilterExpr::Or(out),
            });
        }
        "not" => match fixed_args(args) {
            Some([node]) => {
                let inner =
                    from_value_rec(node, depth + 1, budget).map_err(|err| err.in_argument(0))?;
                return Ok(FilterExpr::Not(Box::new(inner)));
            }
            _ => {
                return Err(FilterError::malformed(
                    "args",
                    "`not` takes an array with exactly one filter node",
                ));
            }
        },
        "eq" | "ne" | "lt" | "lte" | "gt" | "gte" => {
            let (field, operand) = binary_args(args, &op)?;
            match op.as_str() {
                "eq" => FilterExpr::Eq(field, operand),
                "ne" => FilterExpr::Ne(field, operand),
                "lt" => FilterExpr::Lt(field, operand),
                "lte" => FilterExpr::Lte(field, operand),
                "gt" => FilterExpr::Gt(field, operand),
                _ => FilterExpr::Gte(field, operand),
            }
        }
        "in" | "nin" => {
            let (field, operand) = binary_args(args, &op)?;
            let Value::Array(values) = operand else {
                return Err(FilterError::malformed(
                    "args",
                    format!("`{op}` takes [\"field\", [value, ...]]"),
                ));
            };
            if op == "in" {
                FilterExpr::In(field, values)
            } else {
                FilterExpr::Nin(field, values)
            }
        }
        "exists" | "is_null" => {
            let field = match fixed_args(args) {
                Some([Value::String(field)]) => FieldPath(field),
                Some([_]) => {
                    return Err(FilterError::malformed("args", "the field must be a string"));
                }
                _ => {
                    return Err(FilterError::malformed(
                        "args",
                        format!("`{op}` takes [\"field\"]"),
                    ));
                }
            };
            if op == "exists" {
                FilterExpr::Exists(field)
            } else {
                FilterExpr::IsNull(field)
            }
        }
        other => {
            return Err(FilterError::malformed(
                "",
                format!("unknown operator `{other}`; expected one of: {OPERATORS}"),
            ));
        }
    };
    validate_operands(&expr, depth, budget)?;
    Ok(expr)
}

fn fixed_args<const N: usize>(args: Value) -> Option<[Value; N]> {
    let Value::Array(args) = args else {
        return None;
    };
    args.try_into().ok()
}

fn binary_args(args: Value, op: &str) -> Result<(FieldPath, Value), FilterError> {
    match fixed_args(args) {
        Some([Value::String(field), operand]) => Ok((FieldPath(field), operand)),
        Some(_) => Err(FilterError::malformed(
            "args",
            "the first argument must be the field name",
        )),
        None => Err(FilterError::malformed(
            "args",
            format!("`{op}` takes [\"field\", value]"),
        )),
    }
}

// `JsonSerialize` comes from norito's blanket impl over `FastJsonWrite`.
impl FastJsonWrite for FilterExpr {
    fn write_json(&self, out: &mut String) {
        json::write_json_unbounded(self, out);
    }

    fn write_json_to(
        &self,
        out: &mut dyn json::JsonWriteSink,
    ) -> Result<(), json::BoundedJsonError> {
        json::write_json_container(out, '{', '}', |out| {
            out.push_str("\"args\":")?;
            json::write_json_container(out, '[', ']', |out| {
                match self.arguments() {
                    Arguments::Nested(nodes) => {
                        for (index, node) in nodes.iter().enumerate() {
                            if index != 0 {
                                out.push(',')?;
                            }
                            node.json_serialize_to(out)?;
                        }
                    }
                    Arguments::Comparison(field, value) => {
                        field.json_serialize_to(out)?;
                        out.push(',')?;
                        json::write_json_field_value(value, out)?;
                    }
                    Arguments::Membership(field, values) => {
                        field.json_serialize_to(out)?;
                        out.push(',')?;
                        json::write_json_field_value(values, out)?;
                    }
                    Arguments::Field(field) => field.json_serialize_to(out)?,
                }
                Ok(())
            })?;
            out.push_str(",\"op\":")?;
            self.op_name().json_serialize_to(out)
        })
    }
}

impl JsonDeserialize for FilterExpr {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = Value::json_deserialize(parser)?;
        filter_from_json_or_text(value).map_err(|err| json::Error::Message(err.to_string()))
    }
}

/// Decode a filter given either as text (a JSON string) or as the JSON form.
///
/// # Errors
/// Returns [`FilterParseError`] carrying the text position or JSON location.
pub fn filter_from_json_or_text(value: Value) -> Result<FilterExpr, FilterParseError> {
    match value {
        Value::String(text) => FilterExpr::parse(&text).map_err(FilterParseError::Syntax),
        other => FilterExpr::from_json_value(other).map_err(FilterParseError::Structure),
    }
}

/// Error produced while decoding a filter from text or JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterParseError {
    /// The text form did not parse.
    Syntax(super::text::FilterSyntaxError),
    /// The JSON form or the parsed tree is structurally invalid.
    Structure(FilterError),
}

impl fmt::Display for FilterParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(err) => err.fmt(f),
            Self::Structure(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for FilterParseError {}

impl norito::core::SerializePayload for FieldPath {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        <String as norito::core::SerializePayload>::serialize(&self.0, writer)
    }
}

impl<'de> norito::core::DeserializePayload<'de> for FieldPath {
    fn try_deserialize(
        archived: &'de norito::core::Archived<FieldPath>,
    ) -> Result<Self, norito::core::Error> {
        let archived_str: &norito::core::Archived<String> = archived.cast();
        <String as norito::core::DeserializePayload>::try_deserialize(archived_str).map(FieldPath)
    }

    fn deserialize(archived: &'de norito::core::Archived<FieldPath>) -> Self {
        Self::try_deserialize(archived)
            .expect("FieldPath should deserialize from a valid Norito string")
    }
}

impl norito::core::SerializePayload for FilterExpr {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::core::Error> {
        self.validate()
            .map_err(|err| norito::core::Error::Message(format!("invalid FilterExpr: {err}")))?;
        let json =
            json::to_string(self).map_err(|err| norito::core::Error::Message(err.to_string()))?;
        <String as norito::core::SerializePayload>::serialize(&json, writer)
    }
}

impl<'de> norito::core::DeserializePayload<'de> for FilterExpr {
    fn try_deserialize(
        archived: &'de norito::core::Archived<FilterExpr>,
    ) -> Result<Self, norito::core::Error> {
        let archived_str: &norito::core::Archived<String> = archived.cast();
        let raw = <String as norito::core::DeserializePayload>::try_deserialize(archived_str)?;
        let value =
            json::parse_value(&raw).map_err(|err| norito::core::Error::Message(err.to_string()))?;
        let expr = FilterExpr::from_json_value(value)
            .map_err(|err| norito::core::Error::Message(format!("invalid FilterExpr: {err}")))?;
        let canonical =
            json::to_string(&expr).map_err(|err| norito::core::Error::Message(err.to_string()))?;
        if raw != canonical {
            return Err(norito::core::Error::Message(
                "FilterExpr binary payload must contain canonical JSON".into(),
            ));
        }
        Ok(expr)
    }

    fn deserialize(archived: &'de norito::core::Archived<FilterExpr>) -> Self {
        Self::try_deserialize(archived)
            .expect("FilterExpr should deserialize from canonical JSON form")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(value: Value) -> Result<FilterExpr, FilterError> {
        FilterExpr::from_json_value(value)
    }

    #[test]
    fn json_form_roundtrips() {
        let expr = FilterExpr::And(vec![
            FilterExpr::Eq("owned_by".into(), Value::from("alice")),
            FilterExpr::Gte("quantity".into(), Value::from("10.5")),
            FilterExpr::Not(Box::new(FilterExpr::IsNull("metadata.tier".into()))),
            FilterExpr::In("status".into(), vec![Value::from("A"), Value::from("B")]),
        ]);
        let value = expr.to_json_value();
        assert_eq!(decode(value).expect("roundtrip"), expr);
        assert_eq!(expr.depth(), 2);
        let mut fields = Vec::new();
        expr.for_each_leaf(&mut |leaf| fields.push(leaf.field().unwrap().as_str()));
        assert_eq!(fields, ["owned_by", "quantity", "metadata.tier", "status"]);
    }

    #[test]
    fn json_errors_name_the_offending_node() {
        let value = norito::json!({
            "op": "and",
            "args": [
                {"op": "eq", "args": ["a", 1]},
                {"op": "between", "args": ["b", 1, 2]}
            ]
        });
        let err = decode(value).expect_err("unknown operator");
        let message = err.to_string();
        assert!(message.contains("unknown operator `between`"), "{message}");
        assert!(message.contains("args[1]"), "{message}");

        let nested = norito::json!({
            "op": "not", "args": [{"op": "and", "args": [
                {"op": "exists", "args": ["id"]},
                {"op": "eq", "args": [false, 2]}
            ]}]
        });
        assert_eq!(
            decode(nested).unwrap_err(),
            FilterError::Malformed {
                location: "args[0].args[1].args".into(),
                reason: "the first argument must be the field name".into(),
            }
        );
    }

    #[test]
    fn json_rejects_malformed_nodes() {
        for (value, needle) in [
            (
                norito::json!({"op": "eq", "args": ["a", true], "extra": 1}),
                "unknown member `extra`",
            ),
            (
                norito::json!({"op": "and", "args": []}),
                "at least one operand",
            ),
            (
                norito::json!({"op": "not", "args": []}),
                "exactly one filter node",
            ),
            (
                norito::json!({"op": "in", "args": ["a", []]}),
                "must not be empty",
            ),
            (
                norito::json!({"op": "nin", "args": ["a", [true, true]]}),
                "must be unique",
            ),
            (
                norito::json!({"op": "exists", "args": "a"}),
                "takes [\"field\"]",
            ),
            (norito::json!({"args": []}), "needs an `op`"),
            (norito::json!(["eq"]), "must be an object"),
            (
                norito::json!({"op": "eq", "args": ["a b", 1]}),
                "whitespace",
            ),
            (
                norito::json!({"op": "lt", "args": ["a", true]}),
                "range comparisons",
            ),
            (
                norito::json!({"op": "eq", "args": ["a", [1]]}),
                "comparison literals",
            ),
        ] {
            let err = decode(value).expect_err("malformed");
            assert!(
                err.to_string().contains(needle),
                "{err} should mention {needle}"
            );
        }
    }

    #[test]
    fn fractional_json_numbers_are_rejected() {
        for value in [
            norito::json!({"op": "eq", "args": ["a", 1.5]}),
            norito::json!({"op": "gte", "args": ["a", 0.25]}),
            norito::json!({"op": "in", "args": ["a", [1, 2.5]]}),
            norito::json!({"op": "eq", "args": ["metadata.x", {"a": [1, {"b": 1.5}]}]}),
        ] {
            let err = decode(value).expect_err("fractional number");
            assert!(
                err.to_string().contains("write decimals as strings"),
                "{err}"
            );
        }
        assert!(decode(norito::json!({"op": "eq", "args": ["a", "1.5"]})).is_ok());
    }

    #[test]
    fn single_operand_connectives_decode_to_their_operand() {
        for op in ["and", "or"] {
            let value = norito::json!({"op": op, "args": [{"op": "eq", "args": ["a", 1]}]});
            let expr = decode(value).expect("single operand");
            assert_eq!(expr, FilterExpr::Eq("a".into(), Value::from(1u64)));
            assert_eq!(FilterExpr::parse(&expr.to_string()).expect("text"), expr);
        }
    }

    #[test]
    fn metadata_fields_accept_structured_literals() {
        let value = norito::json!({"op": "eq", "args": ["metadata.tags", ["a", "b"]]});
        assert!(decode(value).is_ok());
    }

    #[test]
    fn limits_are_enforced() {
        let mut deep = norito::json!({"op": "eq", "args": ["a", true]});
        for _ in 0..=FILTER_MAX_DEPTH {
            deep = norito::json!({"op": "not", "args": [deep]});
        }
        assert!(matches!(
            decode(deep),
            Err(FilterError::LimitExceeded {
                limit: "nesting depth",
                ..
            })
        ));
        let wide = Value::Array(
            (0..FILTER_MAX_NODES)
                .map(|_| norito::json!({"op": "eq", "args": ["a", true]}))
                .collect(),
        );
        let mut root = Map::new();
        root.insert("op".into(), Value::from("and"));
        root.insert("args".into(), wide);
        assert!(matches!(
            decode(Value::Object(root)),
            Err(FilterError::LimitExceeded {
                limit: "node count",
                ..
            })
        ));
        let oversized: Vec<Value> = (0..=FILTER_MAX_MEMBERSHIP_VALUES as u64)
            .map(Value::from)
            .collect();
        let expr = FilterExpr::In("a".into(), oversized);
        assert!(matches!(
            expr.validate(),
            Err(FilterError::LimitExceeded {
                limit: "membership list size",
                ..
            })
        ));
    }

    #[test]
    fn singleton_groups_count_towards_depth_before_folding() {
        let leaf = FilterExpr::Exists("a".into());
        let mut nested = leaf.clone();
        for _ in 0..FILTER_MAX_DEPTH {
            nested = FilterExpr::And(vec![nested]);
        }
        assert_eq!(decode(nested.to_json_value()).unwrap(), leaf);
        let too_deep = FilterExpr::Or(vec![nested]);
        let error = too_deep.validate().unwrap_err();
        assert_eq!(decode(too_deep.to_json_value()).unwrap_err(), error);
    }

    #[test]
    fn membership_duplicates_follow_norito_equality() {
        let special = [
            Value::from(i64::MIN),
            Value::from(-1),
            Value::from(1i64),
            Value::from(1u64),
            Value::from(1u128),
            Value::from("1"),
            Value::from("1.0"),
            Value::from(u64::MAX),
            Value::from(u128::from(u64::MAX)),
            Value::from(u128::MAX - 1),
            Value::from(u128::MAX),
            Value::Null,
            Value::Bool(true),
            norito::json!([1, null]),
            norito::json!({"a": [1]}),
        ];
        for a in &special {
            for b in &special {
                let mut values: Vec<_> = (10..42).rev().map(Value::from).collect();
                values.insert(3, a.clone());
                values.push(b.clone());
                let duplicate = values
                    .iter()
                    .enumerate()
                    .any(|(i, v)| values[i + 1..].contains(v));
                let expr = FilterExpr::Nin("metadata.key".into(), values);
                assert_eq!(expr.validate().is_err(), duplicate, "{a:?}, {b:?}");
            }
        }
        let texts: Vec<_> = (0..FILTER_MAX_MEMBERSHIP_VALUES)
            .map(|i| Value::from(format!("名-{}", i * 17 % FILTER_MAX_MEMBERSHIP_VALUES)))
            .collect();
        let expr = FilterExpr::In("id".into(), texts);
        assert_eq!(decode(expr.to_json_value()).unwrap(), expr);
    }

    #[test]
    fn membership_errors_keep_their_precedence() {
        let mut values = vec![Value::Null; FILTER_MAX_MEMBERSHIP_VALUES + 1];
        values[0] = Value::from(1.5);
        let field = FieldPath::from("id");
        let mut budget = FilterBudget::default();
        assert!(matches!(
            budget.membership(&FieldPath::from(""), &values),
            Err(FilterError::InvalidField { .. })
        ));
        assert_eq!(
            budget.membership(&field, &values),
            reject_inexact_numbers(&field, &values[0])
        );
        values[0] = Value::Bool(true);
        assert!(matches!(
            budget.membership(&field, &values),
            Err(FilterError::LimitExceeded {
                limit: "membership list size",
                ..
            })
        ));
        assert_eq!(budget.membership_values, 0);
        values.pop();
        assert!(matches!(
            budget.membership(&field, &values),
            Err(FilterError::InvalidOperand {
                reason: "membership list values must be unique",
                ..
            })
        ));
        assert_eq!(budget.membership_values, values.len());
        budget.membership_values = FILTER_MAX_TOTAL_MEMBERSHIP_VALUES;
        assert!(matches!(
            budget.membership(&field, &values),
            Err(FilterError::LimitExceeded {
                limit: "total membership values",
                ..
            })
        ));
    }

    #[test]
    fn membership_budget_is_shared_and_each_leaf_is_charged_once() {
        let values: Vec<_> = (0..FILTER_MAX_MEMBERSHIP_VALUES as u64)
            .map(Value::from)
            .collect();
        let count = FILTER_MAX_TOTAL_MEMBERSHIP_VALUES / values.len();
        let group = FilterExpr::And(vec![FilterExpr::In("a".into(), values); count]);
        group.validate().unwrap();
        assert_eq!(decode(group.to_json_value()).unwrap(), group);
        let over = FilterExpr::Or(vec![
            group,
            FilterExpr::Nin("b".into(), vec![Value::Bool(true)]),
        ]);
        let error = FilterError::LimitExceeded {
            limit: "total membership values",
            max: FILTER_MAX_TOTAL_MEMBERSHIP_VALUES,
        };
        assert_eq!(over.validate().unwrap_err(), error);
        assert_eq!(decode(over.to_json_value()).unwrap_err(), error);
    }

    #[test]
    fn decimal_text_grammar() {
        for good in [
            "0",
            "10",
            "-3",
            "10.5",
            "-0.25",
            "340282366920938463463374607431768211455",
        ] {
            assert!(is_decimal_text(good), "{good}");
        }
        for bad in ["", "-", "01", "1.", ".5", "1e3", "+1", "1.2.3", " 1"] {
            assert!(!is_decimal_text(bad), "{bad}");
        }
    }

    #[test]
    fn binary_payload_carries_canonical_json() {
        let expr = FilterExpr::Eq("result_ok".into(), Value::Bool(true));
        let bytes = norito::codec::encode_adaptive(&expr);
        let decoded: FilterExpr = norito::codec::decode_adaptive(&bytes).expect("decode");
        assert_eq!(decoded, expr);
        let canonical = json::to_string(&expr.to_json_value()).expect("canonical");
        let payload = norito::codec::encode_adaptive(&format!(" {canonical}"));
        assert!(norito::codec::decode_adaptive::<FilterExpr>(&payload).is_err());
    }
}

#[cfg(test)]
mod service_depth_tests {
    //! Owning checked service writers keep the caller depth on exact refusals.
    use super::*;
    use crate::service_checked_writer_test_support::audit;
    use norito::json::FastJsonWrite;

    #[test]
    fn original_filter_all_variants_keep_nested_args_and_exact_refusal_depth() {
        let field = || FieldPath::from("metadata.tier");
        let literal = || Value::from("é");
        let values = [
            FilterExpr::And(vec![FilterExpr::Exists(field())]),
            FilterExpr::Or(vec![FilterExpr::IsNull(field())]),
            FilterExpr::Not(Box::new(FilterExpr::Eq(field(), literal()))),
            FilterExpr::Eq(field(), literal()),
            FilterExpr::Ne(field(), literal()),
            FilterExpr::Lt(field(), Value::from(7_u64)),
            FilterExpr::Lte(field(), Value::from(7_u64)),
            FilterExpr::Gt(field(), Value::from(7_u64)),
            FilterExpr::Gte(field(), Value::from(7_u64)),
            FilterExpr::In(field(), vec![literal()]),
            FilterExpr::Nin(field(), vec![literal()]),
            FilterExpr::Exists(field()),
            FilterExpr::IsNull(field()),
        ];
        for source in &values {
            source
                .validate()
                .expect("original supported filter grammar");
            let expected = norito::json::to_json(&source.to_json_value()).unwrap();
            audit(&expected, |sink| source.write_json_to(sink));
        }
    }
}
