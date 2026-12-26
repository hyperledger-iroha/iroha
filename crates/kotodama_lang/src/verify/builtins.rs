//! Meaning of literals, patterns and registry builtins.

use super::{
    exec::{Failure, Machine, ObligationKind},
    state::{Ledger, State},
    value::{
        Leaf, Modelled, SCALAR_SORT, Unsupported, Value, code_fact, max_int, min_int, units_per_one,
    },
};
use crate::{
    ast::SumVariant,
    semantic::{
        CallTarget, CompilerIntrinsic, ContractMethod, ExprKind, Type, TypedBlock, TypedExpr,
        TypedStatement, TypedSumPattern, resolve_struct_type, type_name,
    },
};
use ivm_abi::state_value::StateValueNodeV1;
use kotodama_surface::builtins::{Builtin, PointerConstructor};
use kotodama_verify::rational::BigInt;
use kotodama_verify::{
    rational::Rational,
    term::{Arena, FormulaId, MapId, Poly},
};
use std::collections::BTreeSet;

/// Integer code of text or bytes; distinct contents have distinct codes.
pub(super) fn content_code(bytes: &[u8]) -> Poly {
    let mut framed = vec![1_u8];
    framed.extend_from_slice(bytes);
    Poly::constant(Rational::from(BigInt::from_bytes_be(
        kotodama_verify::rational::Sign::Plus,
        &framed,
    )))
}

/// Exact units of a canonical decimal spelling.
pub(super) fn decimal_units(text: &str) -> Modelled<Rational> {
    let (digits, negative) = text
        .strip_prefix('-')
        .map_or((text, false), |rest| (rest, true));
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let mantissa: BigInt = format!("{whole}{fraction}")
        .parse()
        .map_err(|_| Unsupported::new(format!("numeric literal `{text}`")))?;
    let exponent = 28_usize
        .checked_sub(fraction.len())
        .ok_or_else(|| Unsupported::new(format!("numeric literal `{text}`")))?;
    let exponent =
        u32::try_from(exponent).map_err(|_| Unsupported::new("numeric literal scale"))?;
    let units = mantissa * BigInt::from(10).pow(exponent);
    Ok(Rational::from(if negative { -units } else { units }))
}

/// Value of a literal.
pub(super) fn literal(arena: &mut Arena, expr: &TypedExpr) -> Modelled<Value> {
    Ok(match expr.kind() {
        ExprKind::IntLiteral(value) => {
            let value: BigInt = value
                .to_string()
                .parse()
                .map_err(|_| Unsupported::new("integer literal"))?;
            let value = Rational::from(value);
            Value::Scalar(Poly::constant(match expr.ty {
                Type::Decimal | Type::Quantity => &value * &units_per_one(),
                _ => value,
            }))
        }
        ExprKind::DecimalLiteral { value, .. } => {
            Value::Scalar(Poly::constant(decimal_units(&value.to_string())?))
        }
        ExprKind::Bool(value) => Value::Bool(arena.boolean(*value)),
        ExprKind::String(text) => Value::Scalar(content_code(text.as_bytes())),
        ExprKind::Bytes(bytes) => Value::Scalar(content_code(bytes)),
        _ => return Err(Unsupported::new("not a literal")),
    })
}

/// Condition under which the pattern matches, and the active payload.
pub(super) fn match_pattern(
    arena: &mut Arena,
    pattern: &TypedSumPattern,
    value: &Value,
) -> Modelled<(FormulaId, Option<Value>)> {
    Ok(match (&pattern.pattern.variant, value) {
        (SumVariant::OptionSome, Value::Option { some, payload }) => {
            (*some, Some((**payload).clone()))
        }
        (SumVariant::OptionNone, Value::Option { some, .. }) => (arena.not(*some), None),
        (SumVariant::ResultOk, Value::Result { ok, value, .. }) => (*ok, Some((**value).clone())),
        (SumVariant::ResultErr, Value::Result { ok, error, .. }) => {
            (arena.not(*ok), Some((**error).clone()))
        }
        (SumVariant::Nominal { .. }, Value::Scalar(code)) => {
            let expected = pattern
                .variant_code
                .ok_or_else(|| Unsupported::new("a nominal pattern without its code"))?;
            (arena.eq(code, &Poly::int(i64::from(expected))), None)
        }
        _ => return Err(Unsupported::new("a pattern that does not fit its value")),
    })
}

/// Whether an imported method is a view.
pub(super) fn is_view_method(method: &ContractMethod) -> bool {
    matches!(
        method.descriptor().kind,
        iroha_data_model::smart_contract::manifest::EntryPointKind::View
    )
}

/// Only flat arguments and flat results are compared across an import boundary.
/// The binding identifies the exact imported artifact and public ordinal.
pub(super) struct CallSignature {
    pub(super) code_hash: iroha_crypto::Hash,
    pub(super) binding: Vec<u8>,
    pub(super) view: bool,
    pub(super) arguments: Vec<Type>,
    pub(super) result: Type,
}

pub(super) fn call_signature(method: &ContractMethod) -> Option<CallSignature> {
    use crate::semantic::contract_imports::schema_type;
    let scalar = |ty: &Type| {
        matches!(
            ty,
            Type::AccountId
                | Type::AssetDefinitionId
                | Type::Bytes
                | Type::Name
                | Type::Int
                | Type::Bool
                | Type::Quantity
                | Type::Decimal
        )
    };
    use iroha_data_model::smart_contract::manifest::EntryPointKind;
    let descriptor = method.descriptor();
    if !matches!(
        descriptor.kind,
        EntryPointKind::View | EntryPointKind::Kotoage
    ) {
        return None;
    }
    let mut arguments = Vec::new();
    if let Some(schema) = &descriptor.argument_schema {
        for field in &schema.fields {
            let ty = schema_type(&field.ty).ok()?;
            if !scalar(&ty) {
                return None;
            }
            arguments.push(ty);
        }
    }
    let result = schema_type(descriptor.return_schema.as_ref()?).ok()?;
    if !scalar(&result)
        && !matches!(&result, Type::Tuple(items) if !items.is_empty() && items.iter().all(scalar))
    {
        return None;
    }
    let binding = ivm_abi::contract_call::ContractCallBindingV1 {
        code_hash: method.contract.code_hash,
        entrypoint: method.entrypoint,
    }
    .to_bytes()
    .ok()?;
    Some(CallSignature {
        code_hash: method.contract.code_hash,
        binding,
        view: is_view_method(method),
        arguments,
        result,
    })
}

/// One deterministic imported call at a fixed context. The input includes
/// the complete ordered effect prefix, including on refusal. On
/// success the call is itself an effect, even if its result is discarded.
/// This is a comparison of the caller, never a summary of child balances.
pub(super) fn nested_call(
    machine: &mut Machine<'_>,
    state: &mut State,
    signature: &CallSignature,
    values: &[Value],
) -> Modelled<Value> {
    // Caller storage is checked at return. Its local updates are private to
    // the caller under contract address scoping and the host's active-address
    // guard. This abstraction does not apply to shared or reentrant storage.
    use super::state::Receiver;
    let receiver = Receiver::Only(
        signature.code_hash,
        values
            .first()
            .ok_or_else(|| Unsupported::new("missing receiver"))?
            .scalar()?
            .clone(),
    );
    let ledger = &state.durable.ledger;
    if !machine.is_exact() || (!ledger.dispatchable && ledger.receiver != receiver) {
        return Err(Unsupported::new(
            "a nested call outside the supported transfer, view or single-receiver prefix",
        ));
    }
    // The ordered prefix is an input even to refusals and ignored views.
    // Earlier mutations can affect provisional child state. Repeated calls
    // require the same address and code hash on every nonempty joined arm.
    machine.repeated_calls |= !ledger.dispatchable;
    let next_receiver = ledger.receiver.meet(&receiver);
    let label = format!("nested_call:{}", hex::encode(&signature.binding));
    let prefix = state.durable.ledger.queued.clone();
    let mut trace = vec![prefix.clone()];
    for value in values {
        value.leaves(&mut machine.arena, &mut trace)?;
    }
    let predicate = machine
        .arena
        .predicate(&format!("accepts:{label}/{}", trace.len()));
    let condition = machine.arena.pred(predicate, trace.clone());
    machine.condition(
        state,
        condition,
        Failure::NestedCall {
            binding: Some(signature.binding.clone()),
            inputs: trace.clone(),
        },
    );
    let mut inputs = vec![Value::Scalar(prefix.clone())];
    inputs.extend_from_slice(values);
    let result = machine.opaque(state, &label, &inputs, &signature.result)?;
    if !signature.view {
        // Post-call principal and NFT projections are unknown. Executable
        // host reads still use the invocation snapshot. The effect trace is
        // sufficient to replay the child under the same authorization.
        state.durable.ledger = Ledger::unrestricted(&mut machine.arena, &mut machine.fresh);
        state.durable.ledger.queued = prefix;
    }
    state.durable.ledger.receiver = next_receiver;
    // record_child already includes its predecessor as the first argument.
    state
        .durable
        .ledger
        .record_child(&mut machine.arena, &label, &trace[1..], signature.view);
    Ok(result)
}

// ----- syntactic effects ------------------------------------------------------------------------

/// Visit every expression of a block.
/// Whether the block calls an intrinsic that `wanted` accepts, directly or through one of the
/// functions in `through`.
pub(super) fn may_call_intrinsic(
    block: &TypedBlock,
    through: &BTreeSet<String>,
    wanted: &dyn Fn(CompilerIntrinsic) -> bool,
) -> bool {
    let mut found = false;
    for_each_expr(block, &mut |expr| {
        if let ExprKind::Call { target, .. } | ExprKind::NamedCall { target, .. } = expr.kind() {
            found |= match target {
                CallTarget::User(name) => through.contains(name),
                CallTarget::Intrinsic(intrinsic) => wanted(*intrinsic),
                CallTarget::Contract(_) | CallTarget::Builtin(_) => false,
            };
        }
    });
    found
}

/// Whether the expression calls an intrinsic that `wanted` accepts, directly or through one of
/// the functions in `through`.
pub(super) fn expr_may_call_intrinsic(
    expr: &TypedExpr,
    through: &BTreeSet<String>,
    wanted: &dyn Fn(CompilerIntrinsic) -> bool,
) -> bool {
    let mut found = false;
    for_each_in_expr(expr, &mut |expr| {
        if let ExprKind::Call { target, .. } | ExprKind::NamedCall { target, .. } = expr.kind() {
            found |= match target {
                CallTarget::User(name) => through.contains(name),
                CallTarget::Intrinsic(intrinsic) => wanted(*intrinsic),
                CallTarget::Contract(_) | CallTarget::Builtin(_) => false,
            };
        }
    });
    found
}

/// Visit every call of a block with its target and arguments.
/// Whether public entry checks may change durable state, lists or the ledger before the function's
/// `old` is taken: they call something other than the check itself and pure intrinsics, or contain
/// a block, whose statements may write.
pub(super) fn entry_checks_may_have_effects(statements: &[TypedStatement]) -> bool {
    let mut effects = false;
    for statement in statements {
        for_each_in_statement(statement, &mut |expr| {
            effects |= match expr.kind() {
                ExprKind::Call { target, .. } | ExprKind::NamedCall { target, .. } => !matches!(
                    target,
                    CallTarget::Builtin(Builtin::Require)
                        | CallTarget::Intrinsic(
                            CompilerIntrinsic::IsSome
                                | CompilerIntrinsic::IsOk
                                | CompilerIntrinsic::IsNone
                                | CompilerIntrinsic::IsErr
                                | CompilerIntrinsic::UnwrapOr
                                | CompilerIntrinsic::UnwrapErrOr
                                | CompilerIntrinsic::ListLen
                                | CompilerIntrinsic::ListGet
                                | CompilerIntrinsic::ListContains
                        )
                ),
                ExprKind::If { .. }
                | ExprKind::IfLet { .. }
                | ExprKind::Match { .. }
                | ExprKind::ListComprehension { .. } => true,
                _ => false,
            };
        });
    }
    effects
}

pub(super) fn visit_calls(block: &TypedBlock, visit: &mut dyn FnMut(&CallTarget, &[TypedExpr])) {
    for_each_expr(block, &mut |expr| {
        if let ExprKind::Call { target, args, .. } | ExprKind::NamedCall { target, args, .. } =
            expr.kind()
        {
            visit(target, args);
        }
    });
}

fn for_each_expr(block: &TypedBlock, visit: &mut dyn FnMut(&TypedExpr)) {
    for statement in &block.statements {
        for_each_in_statement(statement, visit);
    }
    if let Some(tail) = &block.tail {
        for_each_in_expr(tail, visit);
    }
}

fn for_each_in_statement(statement: &TypedStatement, visit: &mut dyn FnMut(&TypedExpr)) {
    match statement {
        TypedStatement::Let { value, .. }
        | TypedStatement::Expr(value)
        | TypedStatement::Return(Some(value)) => for_each_in_expr(value, visit),
        TypedStatement::Return(None)
        | TypedStatement::Break
        | TypedStatement::Continue
        | TypedStatement::Prove(_)
        | TypedStatement::Ghost { .. } => {}
        TypedStatement::If {
            cond,
            then_branch,
            else_branch,
        } => {
            for_each_in_expr(cond, visit);
            for_each_expr(then_branch, visit);
            if let Some(block) = else_branch {
                for_each_expr(block, visit);
            }
        }
        TypedStatement::IfLet {
            value,
            then_branch,
            else_branch,
            ..
        } => {
            for_each_in_expr(value, visit);
            for_each_expr(then_branch, visit);
            if let Some(block) = else_branch {
                for_each_expr(block, visit);
            }
        }
        TypedStatement::While { cond, body } => {
            for_each_in_expr(cond, visit);
            for_each_expr(body, visit);
        }
        TypedStatement::For {
            init,
            cond,
            step,
            body,
            ..
        } => {
            if let Some(init) = init {
                for_each_in_statement(init, visit);
            }
            if let Some(cond) = cond {
                for_each_in_expr(cond, visit);
            }
            if let Some(step) = step {
                for_each_in_statement(step, visit);
            }
            for_each_expr(body, visit);
        }
        TypedStatement::ForEachMap { map, body, .. } => {
            for_each_in_expr(map, visit);
            for_each_expr(body, visit);
        }
        TypedStatement::MapSet { map, key, value } => {
            for_each_in_expr(map, visit);
            for_each_in_expr(key, visit);
            for_each_in_expr(value, visit);
        }
    }
}

fn for_each_in_expr(expr: &TypedExpr, visit: &mut dyn FnMut(&TypedExpr)) {
    visit(expr);
    match expr.kind() {
        ExprKind::Binary { left, right, .. } => {
            for_each_in_expr(left, visit);
            for_each_in_expr(right, visit);
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::NumericCast { expr }
        | ExprKind::NumericTryCast { expr } => for_each_in_expr(expr, visit),
        ExprKind::Conditional {
            cond,
            then_expr,
            else_expr,
        } => {
            for_each_in_expr(cond, visit);
            for_each_in_expr(then_expr, visit);
            for_each_in_expr(else_expr, visit);
        }
        ExprKind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            for_each_in_expr(condition, visit);
            for_each_expr(then_branch, visit);
            for_each_expr(else_branch, visit);
        }
        ExprKind::IfLet {
            value,
            then_branch,
            else_branch,
            ..
        } => {
            for_each_in_expr(value, visit);
            for_each_expr(then_branch, visit);
            for_each_expr(else_branch, visit);
        }
        ExprKind::Match { value, arms } => {
            for_each_in_expr(value, visit);
            for arm in arms {
                for_each_expr(&arm.body, visit);
            }
        }
        ExprKind::OptionSome { value }
        | ExprKind::ResultOk { value }
        | ExprKind::ResultErr { error: value }
        | ExprKind::Propagate { value } => for_each_in_expr(value, visit),
        ExprKind::Call { args, .. }
        | ExprKind::NamedCall { args, .. }
        | ExprKind::Tuple(args)
        | ExprKind::List(args)
        | ExprKind::JsonArray(args) => {
            for arg in args {
                for_each_in_expr(arg, visit);
            }
        }
        ExprKind::StructLiteral { fields, .. } => {
            for (_, value) in fields {
                for_each_in_expr(value, visit);
            }
        }
        ExprKind::JsonObject(entries) => {
            for (_, value) in entries {
                for_each_in_expr(value, visit);
            }
        }
        ExprKind::ListComprehension {
            expression,
            source,
            condition,
            ..
        } => {
            for_each_in_expr(expression, visit);
            for_each_in_expr(source, visit);
            if let Some(condition) = condition {
                for_each_in_expr(condition, visit);
            }
        }
        ExprKind::Member { object, .. } => for_each_in_expr(object, visit),
        ExprKind::Index { target, index } => {
            for_each_in_expr(target, visit);
            for_each_in_expr(index, visit);
        }
        ExprKind::VariantCode(_)
        | ExprKind::OptionNone
        | ExprKind::IntLiteral(_)
        | ExprKind::DecimalLiteral { .. }
        | ExprKind::Bool(_)
        | ExprKind::String(_)
        | ExprKind::Bytes(_)
        | ExprKind::Ident(_)
        | ExprKind::Old(_)
        | ExprKind::SpecResult
        | ExprKind::Quantified { .. }
        | ExprKind::Spec { .. } => {}
    }
}

/// Visit every statement of a block, including nested ones.
fn for_each_statement(block: &TypedBlock, visit: &mut dyn FnMut(&TypedStatement)) {
    fn statement(item: &TypedStatement, visit: &mut dyn FnMut(&TypedStatement)) {
        visit(item);
        match item {
            TypedStatement::If {
                then_branch,
                else_branch,
                ..
            }
            | TypedStatement::IfLet {
                then_branch,
                else_branch,
                ..
            } => {
                for_each_statement(then_branch, visit);
                if let Some(block) = else_branch {
                    for_each_statement(block, visit);
                }
            }
            TypedStatement::While { body, .. } | TypedStatement::ForEachMap { body, .. } => {
                for_each_statement(body, visit);
            }
            TypedStatement::For {
                init, step, body, ..
            } => {
                if let Some(init) = init {
                    statement(init, visit);
                }
                if let Some(step) = step {
                    statement(step, visit);
                }
                for_each_statement(body, visit);
            }
            _ => {}
        }
    }
    for item in &block.statements {
        statement(item, visit);
    }
    // Blocks nested in expressions.
    for_each_expr(block, &mut |expr| match expr.kind() {
        ExprKind::If {
            then_branch,
            else_branch,
            ..
        }
        | ExprKind::IfLet {
            then_branch,
            else_branch,
            ..
        } => {
            for item in then_branch.statements.iter().chain(&else_branch.statements) {
                statement(item, visit);
            }
        }
        ExprKind::Match { arms, .. } => {
            for arm in arms {
                for item in &arm.body.statements {
                    statement(item, visit);
                }
            }
        }
        _ => {}
    });
}

/// Names a block assigns.
pub(super) fn assigned_names(block: &TypedBlock, out: &mut BTreeSet<String>) {
    for_each_statement(block, &mut |statement| {
        if let TypedStatement::Let { name, .. } = statement {
            out.insert(name.clone());
        }
    });
}

/// Whether the block may change durable state or queue ledger effects.
pub(super) fn may_change_state(block: &TypedBlock, effectful: &BTreeSet<String>) -> bool {
    let mut found = false;
    for_each_statement(block, &mut |statement| {
        found |= matches!(statement, TypedStatement::MapSet { .. });
    });
    found || calls_with_effects(block, effectful)
}

/// A plain field assignment or map write changes storage only. Still visit
/// every expression, including arguments and keys of such writes. Imports,
/// instructions and unmodelled host effects always invalidate a ledger frame.
pub(super) fn calls_with_effects(block: &TypedBlock, effectful: &BTreeSet<String>) -> bool {
    let mut found = false;
    for_each_expr(block, &mut |expr| {
        if let ExprKind::Call { target, .. } | ExprKind::NamedCall { target, .. } = expr.kind() {
            found |= match target {
                CallTarget::User(name) => effectful.contains(name),
                CallTarget::Contract(_) => true,
                CallTarget::Intrinsic(_) => false,
                CallTarget::Builtin(builtin) => {
                    matches!(builtin, Builtin::GetOrInsert | Builtin::StateMapRemove) || {
                        let effects = builtin.spec().effects;
                        effects.emits_instructions
                            || effects.host_side_effects
                            || effects.mutates_durable_state
                    }
                }
            };
        }
    });
    found
}

/// Whether the block calls a source function that satisfies the predicate.
pub(super) fn calls(block: &TypedBlock, wanted: &dyn Fn(&str) -> bool) -> bool {
    let mut found = false;
    for_each_expr(block, &mut |expr| {
        if let ExprKind::Call {
            target: CallTarget::User(name),
            ..
        }
        | ExprKind::NamedCall {
            target: CallTarget::User(name),
            ..
        } = expr.kind()
        {
            found |= wanted(name);
        }
    });
    found
}

/// Whether the expression is an account constructor that the host may resolve through the alias
/// registry, whose contents change between invocations.
pub(super) fn may_resolve_alias(expr: &TypedExpr) -> bool {
    let (ExprKind::Call { target, args } | ExprKind::NamedCall { target, args, .. }) = expr.kind()
    else {
        return false;
    };
    matches!(
        target,
        CallTarget::Builtin(Builtin::PointerConstructor(PointerConstructor::AccountId))
    ) && !matches!(
        args.first().map(TypedExpr::kind),
        Some(ExprKind::String(text)) if !text.contains('@')
    )
}

/// Visit every expression of a function body.
pub(super) fn for_each_in_body(body: &TypedBlock, visit: &mut dyn FnMut(&TypedExpr)) {
    for_each_expr(body, visit);
}

/// Whether the block contains a `prove` statement or a loop invariant.
pub(super) fn has_local_specification(block: &TypedBlock) -> bool {
    let mut found = false;
    for_each_statement(block, &mut |statement| {
        found |= match statement {
            TypedStatement::Prove(_) | TypedStatement::Ghost { .. } => true,
            TypedStatement::For { invariants, .. }
            | TypedStatement::ForEachMap { invariants, .. } => !invariants.is_empty(),
            _ => false,
        };
    });
    found
}

// ----- builtins ---------------------------------------------------------------------------------

/// Deterministic functions of their arguments.
const fn is_function(builtin: Builtin) -> bool {
    matches!(
        builtin,
        Builtin::PointerConstructor(_)
            | Builtin::Sm3Hash
            | Builtin::Sha256Hash
            | Builtin::Sha3Hash
            | Builtin::Blake2b256Hash
            | Builtin::Keccak256Hash
            | Builtin::IrohaHash
            | Builtin::Sm2Verify
            | Builtin::VerifySignature
            | Builtin::VrfVerify
            | Builtin::BytesLen
            | Builtin::BytesConcat
            | Builtin::StringConcat
            | Builtin::StringLen
            | Builtin::StringAsBytes
            | Builtin::StringFromBytes
            | Builtin::StringFrom
            | Builtin::ValueEncode
            | Builtin::JsonObject
            | Builtin::JsonSetInt
            | Builtin::JsonSetAccountId
            | Builtin::EncodeJson
            | Builtin::DecodeJson
            | Builtin::GetInt
            | Builtin::GetDecimal
            | Builtin::GetQuantity
            | Builtin::GetJson
            | Builtin::GetName
            | Builtin::GetAccountId
            | Builtin::GetAssetDefinitionId
            | Builtin::GetNftId
            | Builtin::GetBytesHex
            | Builtin::GetString
            | Builtin::GetBool
            | Builtin::Isqrt
            | Builtin::Gcd
            | Builtin::Valcom
            | Builtin::Pubkgen
            | Builtin::NameDecode
    )
}

/// Functions that trap on some arguments.
const fn is_partial(builtin: Builtin) -> bool {
    !matches!(
        builtin,
        Builtin::Sm3Hash
            | Builtin::Sha256Hash
            | Builtin::Sha3Hash
            | Builtin::Blake2b256Hash
            | Builtin::Keccak256Hash
            | Builtin::IrohaHash
            | Builtin::BytesLen
            | Builtin::StringLen
            | Builtin::StringAsBytes
            | Builtin::StringFromBytes
    )
}

/// Values that are fixed for the whole invocation.
const fn is_context(builtin: Builtin) -> bool {
    matches!(
        builtin,
        Builtin::Authority
            | Builtin::ContractSubject
            | Builtin::TransactionTimeMs
            | Builtin::BlockHeight
            | Builtin::BlockTimeMs
            | Builtin::ChainId
            | Builtin::ContractAddress
            | Builtin::Entrypoint
            | Builtin::SysvarAuthority
            | Builtin::TriggerEvent
    )
}

/// Ledger operations that change no balance, definition total or NFT owner. The corresponding
/// instruction models prove this in `formal/lean/Iroha/Isi` (their effect class has no value part).
const fn moves_no_value(builtin: Builtin) -> bool {
    matches!(
        builtin,
        Builtin::SetAccountMetadata
            | Builtin::NftSetMetadata
            | Builtin::SetAssetTransferAvailability
            | Builtin::SetAssetTransferDailyLimit
            | Builtin::SetAssetHoldingLimit
            | Builtin::GrantRole
            | Builtin::RevokeRole
            | Builtin::RegisterRole
            | Builtin::GrantPermission
            | Builtin::RevokePermission
            | Builtin::GrantContractPermission
            | Builtin::RevokeContractPermission
            | Builtin::SetTriggerEnabled
    )
}

const fn is_diagnostic(builtin: Builtin) -> bool {
    matches!(
        builtin,
        Builtin::DebugPrint | Builtin::DebugLog | Builtin::Info
    )
}

/// `cond ? a : b` for the smaller or larger of two numbers.
pub(super) fn select(machine: &mut Machine<'_>, a: &Poly, b: &Poly, smaller: bool) -> Poly {
    let ordered = machine.arena.le(a, b);
    if smaller {
        machine.arena.ite(ordered, a.clone(), b.clone())
    } else {
        machine.arena.ite(ordered, b.clone(), a.clone())
    }
}

/// An identifier literal: one fixed but otherwise unknown value per spelling.
fn identifier(machine: &mut Machine<'_>, constructor: PointerConstructor, text: &str) -> Value {
    if constructor == PointerConstructor::Name && text.is_ascii() {
        return Value::Scalar(content_code(text.as_bytes()));
    }
    let name = format!("{}(\"{text}\")", constructor.name());
    Value::Scalar(Poly::term(machine.arena.var(&name, SCALAR_SORT)))
}

fn pure(
    machine: &mut Machine<'_>,
    builtin: Builtin,
    args: &[TypedExpr],
    values: &[Value],
) -> Modelled<Option<Value>> {
    Ok(match builtin {
        Builtin::PointerConstructor(constructor) => match args.first().map(TypedExpr::kind) {
            Some(ExprKind::String(text)) => Some(identifier(machine, constructor, text)),
            _ => None,
        },
        // Text is the bytes of its encoding.
        Builtin::StringAsBytes => values.first().cloned(),
        Builtin::Min | Builtin::Max => {
            let (a, b) = (values[0].scalar()?, values[1].scalar()?);
            let value = select(machine, a, b, builtin == Builtin::Min);
            Some(Value::Scalar(value))
        }
        Builtin::Abs => {
            let a = values[0].scalar()?;
            let value = select(machine, a, &a.neg(), false);
            Some(Value::Scalar(value))
        }
        _ => None,
    })
}

/// Evaluate a builtin whose arguments are already values.
pub(super) fn apply(
    machine: &mut Machine<'_>,
    mut state: State,
    builtin: Builtin,
    args: &[TypedExpr],
    values: &[Value],
    expr: &TypedExpr,
) -> Modelled<(State, Value)> {
    if let Some(value) = pure(machine, builtin, args, values)? {
        state
            .path
            .extend(code_fact(&mut machine.arena, &expr.ty, &value));
        if builtin == Builtin::Abs {
            let result = value.scalar()?.clone();
            machine.domain(&mut state, &expr.ty, &result, "absolute value");
        }
        return Ok((state, value));
    }
    if machine.is_exact() && builtin == Builtin::TriggerEvent {
        // The reserved input is absent outside a trigger execution. Unlike
        // ordinary context fields this read may fault before any JSON access.
        let value = function(machine, &mut state, builtin, values, &expr.ty)?;
        return Ok((state, value));
    }
    if is_context(builtin) {
        let label = builtin.source_name();
        let value = machine.opaque(&mut state, label, &[], &expr.ty)?;
        if expr.ty == Type::Int {
            let nonnegative = machine.arena.le(&Poly::zero(), value.scalar()?);
            state.path.push(nonnegative);
        }
        return Ok((state, value));
    }
    if machine.is_exact() && builtin == Builtin::QueryGetAssetDefinition {
        if expr.ty != asset_definition_result() || values.len() != 1 {
            return Err(Unsupported::new(
                "unexpected asset-definition query signature",
            ));
        }
        let value = function(machine, &mut state, builtin, values, &expr.ty)?;
        return Ok((state, value));
    }
    if is_function(builtin) {
        let label = function_label(builtin, args);
        let value = labelled_function(machine, &mut state, builtin, &label, values, &expr.ty)?;
        return Ok((state, value));
    }
    if is_diagnostic(builtin) {
        return Ok((state, Value::Unit));
    }
    if machine.is_exact()
        && matches!(
            builtin,
            Builtin::GrantPermission | Builtin::RevokePermission
        )
    {
        // Expressions can appear in named-argument order. The evaluated
        // values already follow the declaration (account, permission).
        let kind = args
            .iter()
            .find(|arg| matches!(arg.ty, Type::Name | Type::Json))
            .ok_or_else(|| Unsupported::new("a permission without a name or JSON token"))?;
        if expr.ty != Type::Unit {
            return Err(Unsupported::new("a permission call with a result"));
        }
        queue_permission(machine, &mut state, builtin, &kind.ty, values)?;
        return Ok((state, Value::Unit));
    }
    if moves_no_value(builtin) && machine.is_exact() {
        return queue(machine, state, builtin, values, expr);
    }
    if moves_no_value(builtin) {
        let value = machine.unknown(&mut state, &expr.ty, builtin.source_name())?;
        return Ok((state, value));
    }
    match builtin {
        Builtin::WrappingAdd
        | Builtin::WrappingSub
        | Builtin::WrappingMul
        | Builtin::WrappingNeg => {
            let exact = match builtin {
                Builtin::WrappingAdd => values[0].scalar()?.add(values[1].scalar()?),
                Builtin::WrappingSub => values[0].scalar()?.sub(values[1].scalar()?),
                Builtin::WrappingMul => values[0].scalar()?.mul(values[1].scalar()?),
                _ => values[0].scalar()?.neg(),
            };
            let value = wrap(machine, &mut state, exact);
            Ok((state, value))
        }
        Builtin::Mean => {
            let sum = values[0].scalar()?.add(values[1].scalar()?);
            let half = machine.arena.div(sum, Poly::int(2));
            Ok((state, Value::Scalar(Poly::term(half))))
        }
        Builtin::DivCeil => {
            let divisor = values[1].scalar()?.clone();
            nonzero(machine, &mut state, &divisor);
            if !machine.is_exact() {
                // Only the smallest `int` by -1 has an unrepresentable ceiling, like its quotient.
                let dividend = values[0].scalar()?.clone();
                let quotient = Poly::term(machine.arena.div(dividend, divisor));
                machine.domain(&mut state, &expr.ty, &quotient, "division");
            }
            let value = machine.opaque(&mut state, "div_ceil", values, &expr.ty)?;
            Ok((state, value))
        }
        Builtin::GetAccountBalance => {
            let value = account_balance(machine, &mut state, values, &expr.ty)?;
            Ok((state, value))
        }
        Builtin::TransferAsset => {
            transfer(machine, &mut state, values)?;
            Ok((state, Value::Unit))
        }
        Builtin::MintAsset | Builtin::BurnAsset => {
            supply(machine, &mut state, values, builtin == Builtin::MintAsset)?;
            Ok((state, Value::Unit))
        }
        Builtin::RegisterAsset if !machine.is_exact() => {
            // LifecycleDefinition.{ordinary,direct}_conserves: registration
            // itself neither issues principal nor changes existing holdings.
            // CoreHost's SYSCALL_REGISTER_ASSET always requests Global. Only
            // a committed registration establishes that policy, and only for
            // the registered id. Do not assume freshness or a zero argument
            // balance in this projection (which excludes network charges).
            let partitioned = state
                .durable
                .ledger
                .restricted(&mut machine.arena, values[0].scalar()?);
            state.commit.push(machine.arena.not(partitioned));
            // The frontend folds the two words and checks string literals
            // with the same validator as the registration decoder.
            if !matches!(args[1].kind(), ExprKind::String(name)
                if iroha_data_model::asset::definition::validate_asset_name(name).is_ok())
            {
                machine.may_fault(
                    &state,
                    ObligationKind::Presence,
                    "the asset display name is valid",
                );
            }
            queue(machine, state, builtin, values, expr)
        }
        Builtin::UnregisterAsset if !machine.is_exact() => {
            // Unregistration can retire a whole incarnation. Keep only the
            // synchronous absence that CoreHost sees in the pending queue.
            let definition = values[0].scalar()?.clone();
            let mut ledger = Ledger::unrestricted(&mut machine.arena, &mut machine.fresh);
            ledger.transfer_scope = machine.arena.store(
                state.durable.ledger.transfer_scope,
                vec![definition],
                Poly::zero(),
            );
            state.durable.ledger = ledger;
            Ok((state, Value::Unit))
        }
        Builtin::NftTransferAsset => {
            nft_transfer(machine, &mut state, values)?;
            Ok((state, Value::Unit))
        }
        Builtin::NftMintAsset => {
            nft_mint(machine, &mut state, values)?;
            Ok((state, Value::Unit))
        }
        _ => {
            let effects = builtin.spec().effects;
            if effects.mutates_durable_state {
                return Err(Unsupported::new(format!(
                    "`{}` writes durable state through a path the verifier cannot name",
                    builtin.source_name()
                )));
            }
            if (effects.emits_instructions || effects.host_side_effects) && machine.is_exact() {
                return queue(machine, state, builtin, values, expr);
            }
            if effects.emits_instructions || effects.host_side_effects {
                state.durable.ledger = Ledger::unrestricted(&mut machine.arena, &mut machine.fresh);
            }
            let value = machine.unknown(&mut state, &expr.ty, builtin.source_name())?;
            Ok((state, value))
        }
    }
}

/// Ledger operations that queue exactly one instruction and return nothing.
const fn queues_one_instruction(builtin: Builtin) -> bool {
    matches!(
        builtin,
        Builtin::SetAccountMetadata
            | Builtin::NftSetMetadata
            | Builtin::NftBurnAsset
            | Builtin::RegisterAsset
            | Builtin::RegisterDomain
            | Builtin::UnregisterDomain
            | Builtin::GrantRole
            | Builtin::RevokeRole
            | Builtin::SetTriggerEnabled
    )
}

/// A ledger operation that exact execution knows only as a queued instruction.
fn queue(
    machine: &mut Machine<'_>,
    mut state: State,
    builtin: Builtin,
    values: &[Value],
    expr: &TypedExpr,
) -> Modelled<(State, Value)> {
    if expr.ty != Type::Unit || !queues_one_instruction(builtin) {
        return Err(Unsupported::new(format!(
            "the effect of `{}` is not compared with bytecode",
            builtin.source_name()
        )));
    }
    queue_instruction(machine, &mut state, builtin, values)?;
    Ok((state, Value::Unit))
}

/// Record one queued instruction.
pub(super) fn queue_instruction(
    machine: &mut Machine<'_>,
    state: &mut State,
    builtin: Builtin,
    values: &[Value],
) -> Modelled<()> {
    if builtin == Builtin::RegisterAsset {
        let [definition, name, _, _, _] = values else {
            return Err(Unsupported::new("an incomplete asset registration"));
        };
        // Spec and mintability are folded by semantic analysis. A dynamic
        // display name may still be refused by the host's UTF-8/name check.
        accepted(
            machine,
            state,
            "asset_display_name",
            std::slice::from_ref(name),
            "the asset display name is valid".to_owned(),
        )?;
        // CoreHost::transfer_balance_policy scans this queue in reverse.
        // Even before settlement it can find the new global definition.
        state.durable.ledger.transfer_scope = machine.arena.store(
            state.durable.ledger.transfer_scope,
            vec![definition.scalar()?.clone()],
            Poly::int(1),
        );
    }
    let mut leaves = Vec::new();
    for value in values {
        value.leaves(&mut machine.arena, &mut leaves)?;
    }
    state
        .durable
        .ledger
        .queue(&mut machine.arena, builtin.source_name(), &leaves);
    Ok(())
}

/// Keep both the operation and the token encoding in the instruction label.
/// A Name always denotes a permission. A JSON token may fail to decode.
/// Comparing the exact input is conservative even when distinct encodings
/// happen to produce the same permission.
pub(super) fn queue_permission(
    machine: &mut Machine<'_>,
    state: &mut State,
    builtin: Builtin,
    kind: &Type,
    values: &[Value],
) -> Modelled<()> {
    let [account, token] = values else {
        return Err(Unsupported::new(
            "a permission call needs an account and a token",
        ));
    };
    let encoding = match kind {
        Type::Name => "Name",
        Type::Json => {
            accepted(
                machine,
                state,
                "decode_permission_json",
                std::slice::from_ref(token),
                "the permission JSON decodes".to_owned(),
            )?;
            "Json"
        }
        _ => return Err(Unsupported::new("an unknown permission token encoding")),
    };
    state.durable.ledger.queue(
        &mut machine.arena,
        &format!("{}<{encoding}>", builtin.source_name()),
        &[account.scalar()?.clone(), token.scalar()?.clone()],
    );
    Ok(())
}

/// The seven words in Iroha's prepare_asset_definition_view, including both
/// nested option handles. Check the typed source against this ABI independently
/// of the compiler's layout. During a comparison the host query snapshot and
/// authority are fixed. Refusal, absence and the contents of each field are
/// otherwise unconstrained functions of the queried ID.
pub(super) fn asset_definition_result() -> Type {
    Type::Option(Box::new(Type::Struct {
        name: "kotodama::AssetDefinitionView".into(),
        fields: vec![
            ("id".into(), Type::AssetDefinitionId),
            ("name".into(), Type::String),
            ("description".into(), Type::Option(Box::new(Type::String))),
            ("owned_by".into(), Type::AccountId),
            ("total_quantity".into(), Type::Quantity),
            ("numeric_scale".into(), Type::Option(Box::new(Type::Int))),
            ("metadata".into(), Type::Json),
        ]
        .into(),
    }))
}

/// A deterministic function of its arguments, refused on the arguments it does not accept.
pub(super) fn function(
    machine: &mut Machine<'_>,
    state: &mut State,
    builtin: Builtin,
    values: &[Value],
    ty: &Type,
) -> Modelled<Value> {
    labelled_function(machine, state, builtin, builtin.source_name(), values, ty)
}

/// Symbol of a deterministic builtin. A builtin that accepts several types is one function for each
/// of them: values of different types can have the same numeric leaves.
fn function_label(builtin: Builtin, args: &[TypedExpr]) -> String {
    match builtin {
        // Both lengths count the bytes of one payload.
        Builtin::StringLen => Builtin::BytesLen.source_name().to_owned(),
        Builtin::StringFrom | Builtin::ValueEncode => {
            typed_label(builtin.source_name(), args.iter())
        }
        _ => builtin.source_name().to_owned(),
    }
}

/// Symbol of an operation that accepts values of several types.
pub(super) fn typed_label<'a>(
    label: &str,
    args: impl IntoIterator<Item = &'a TypedExpr>,
) -> String {
    let types: Vec<String> = args.into_iter().map(|arg| type_label(&arg.ty)).collect();
    with_types(label, &types)
}

/// Symbol of an operation on values of these types.
pub(super) fn with_types(label: &str, types: &[String]) -> String {
    format!("{label}<{}>", types.join(", "))
}

/// Distinguishes types whose values have the same numeric leaves.
fn type_label(ty: &Type) -> String {
    let ty = resolve_struct_type(ty);
    crate::abi_schema::state_value_schema(&ty)
        .map_or_else(|| type_name(&ty), |schema| schema_label(&schema.nodes))
}

/// The same label, from the schema of a type.
pub(super) fn schema_label(nodes: &[StateValueNodeV1]) -> String {
    format!("{nodes:?}")
}

/// A JSON construction: a function of its values.
pub(super) fn json(
    machine: &mut Machine<'_>,
    state: &mut State,
    label: &str,
    values: &[Value],
) -> Modelled<Value> {
    if machine.is_exact() {
        let title = "the JSON value is in its bounds".to_owned();
        accepted(machine, state, label, values, title)?;
    }
    machine.opaque(state, label, values, &Type::Json)
}

fn labelled_function(
    machine: &mut Machine<'_>,
    state: &mut State,
    builtin: Builtin,
    label: &str,
    values: &[Value],
    ty: &Type,
) -> Modelled<Value> {
    if is_partial(builtin) {
        let title = format!("`{label}` accepts its argument");
        machine.may_fault(state, ObligationKind::Arithmetic, &title);
        if machine.is_exact() {
            accepted(machine, state, label, values, title)?;
        }
    }
    machine.opaque(state, label, values, ty)
}

/// The host accepts these arguments: an unknown predicate of them.
fn accepted(
    machine: &mut Machine<'_>,
    state: &mut State,
    label: &str,
    values: &[Value],
    title: String,
) -> Modelled<()> {
    let mut leaves = Vec::new();
    for value in values {
        Machine::contents(state, value)?.leaves(&mut machine.arena, &mut leaves)?;
    }
    let predicate = machine
        .arena
        .predicate(&format!("accepts:{label}/{}", leaves.len()));
    let condition = machine.arena.pred(predicate, leaves);
    machine.condition(state, condition, Failure::Fault(title));
    Ok(())
}

/// Reduction into the `int` domain modulo `2^512`.
pub(super) fn wrap(machine: &mut Machine<'_>, state: &mut State, exact: Poly) -> Value {
    let wraps = machine.determined("wraps", core::slice::from_ref(&exact));
    let modulus = Rational::from(BigInt::from(2).pow(512));
    let result = exact.sub(&wraps.scale(&modulus));
    let low = machine
        .arena
        .le(&Poly::constant(Rational::from(min_int())), &result);
    let high = machine
        .arena
        .le(&result, &Poly::constant(Rational::from(max_int())));
    state.path.extend([low, high]);
    Value::Scalar(result)
}

/// The balance a ledger read returns during execution.
pub(super) fn account_balance(
    machine: &mut Machine<'_>,
    state: &mut State,
    values: &[Value],
    ty: &Type,
) -> Modelled<Value> {
    let title = "the balance can be read from the invocation snapshot";
    if machine.is_exact() {
        accepted(machine, state, "account_balance", values, title.to_owned())?;
    } else {
        // A missing account or definition, or a denied query, can trap.
        // A registration in the queue cannot satisfy a snapshot query.
        machine.may_fault(state, ObligationKind::Presence, title);
    }
    let account = values[0].scalar()?.clone();
    let definition = values[1].scalar()?.clone();
    let observed = machine.observed.balance;
    let read = machine
        .arena
        .select(observed, vec![account, definition.clone()]);
    let nonnegative = machine.arena.le(&Poly::zero(), &read);
    state.path.push(nonnegative);
    let restricted = machine.observed.restricted(&mut machine.arena, &definition);
    // Constant while the invocation runs, like every ledger read.
    let other = machine.opaque(state, "restricted_balance", values, ty)?;
    let value = machine.arena.ite(restricted, other.scalar()?.clone(), read);
    Ok(Value::Scalar(value))
}

/// Transfer of an NFT: source, nft, destination.
pub(super) fn nft_transfer(
    machine: &mut Machine<'_>,
    state: &mut State,
    values: &[Value],
) -> Modelled<()> {
    let source = values[0].scalar()?.clone();
    let nft = values[1].scalar()?.clone();
    let destination = values[2].scalar()?.clone();
    queue_instruction(machine, state, Builtin::NftTransferAsset, values)?;
    let owners = state.durable.ledger.nft_owner;
    let current = machine.arena.select(owners, vec![nft.clone()]);
    let owned = machine.arena.eq(&current, &source);
    state.commit.push(owned);
    state.durable.ledger.nft_owner = machine.arena.store(owners, vec![nft], destination);
    Ok(())
}

/// Creation of an NFT: nft, owner.
pub(super) fn nft_mint(
    machine: &mut Machine<'_>,
    state: &mut State,
    values: &[Value],
) -> Modelled<()> {
    let nft = values[0].scalar()?.clone();
    let owner = values[1].scalar()?.clone();
    queue_instruction(machine, state, Builtin::NftMintAsset, values)?;
    let owners = state.durable.ledger.nft_owner;
    state.durable.ledger.nft_owner = machine.arena.store(owners, vec![nft], owner);
    Ok(())
}

pub(super) fn nonzero(machine: &mut Machine<'_>, state: &mut State, divisor: &Poly) {
    let zero = machine.arena.eq_zero(divisor);
    let condition = machine.arena.not(zero);
    machine.fault(
        state,
        ObligationKind::Division,
        "the divisor is not zero",
        condition,
        None,
    );
}

/// The handler can infer a partition from ambient state or account bindings.
/// Each such choice is unconstrained. A proof must cover every routing choice.
fn routed_space(machine: &mut Machine<'_>) -> Poly {
    let mark = machine.fresh.mark();
    let name = machine.fresh.name("ledger.routed_space");
    machine.fresh.abstracted_since(mark);
    Poly::term(machine.arena.var(&name, SCALAR_SORT))
}

/// Debit before reading the destination, including when the two keys alias.
fn move_principal(
    arena: &mut Arena,
    before: MapId,
    from: Vec<Poly>,
    to: Vec<Poly>,
    amount: &Poly,
) -> MapId {
    let held = arena.select(before, from.clone());
    let debited = arena.store(before, from, held.sub(amount));
    let received = arena.select(debited, to.clone());
    arena.store(debited, to, received.add(amount))
}

/// Transfer of an asset: source, destination, definition, amount and, if named, data space.
pub(super) fn transfer(
    machine: &mut Machine<'_>,
    state: &mut State,
    values: &[Value],
) -> Modelled<()> {
    let source = values[0].scalar()?.clone();
    let destination = values[1].scalar()?.clone();
    let definition = values[2].scalar()?.clone();
    let amount = values[3].scalar()?.clone();
    // CoreHost resolves the definition policy and transfer scope before
    // enqueueing. An unavailable definition, or a restricted definition
    // with no explicit dataspace, traps even on a path that later rejects.
    // Prior registrations and successful children can change this lookup.
    let title = "the asset definition has an available transfer scope";
    if machine.is_exact() {
        let mut lookup = vec![
            Value::Scalar(state.durable.ledger.queued.clone()),
            Value::Scalar(definition.clone()),
        ];
        lookup.extend_from_slice(&values[4..]);
        accepted(machine, state, "transfer_scope", &lookup, title.to_owned())?;
    } else {
        let scope = machine.arena.select(
            state.durable.ledger.transfer_scope,
            vec![definition.clone()],
        );
        let available = if values.len() == 4 {
            machine.arena.eq(&scope, &Poly::int(1))
        } else {
            machine.arena.lt(&Poly::zero(), &scope)
        };
        machine.may_fault_unless(state, ObligationKind::Presence, title, available);
        // Synchronous success is known before settlement, including on
        // paths that will return an outer Err and drop the queued effect.
        state.path.push(available);
    }
    queue_instruction(machine, state, Builtin::TransferAsset, values)?;
    let ledger = &mut state.durable.ledger;
    let restricted = ledger.restricted(&mut machine.arena, &definition);
    let positive = machine.arena.lt(&Poly::zero(), &amount);
    state.commit.push(positive);
    let from = vec![source, definition.clone()];
    let to = vec![destination, definition];
    // Whether the source held enough depends on charges outside the modelled effects, so it is not
    // a fact about them.
    if let Some(space) = values.get(4) {
        let global = move_principal(
            &mut machine.arena,
            ledger.balance,
            from.clone(),
            to.clone(),
            &amount,
        );
        ledger.balance = machine.arena.map_ite(restricted, ledger.balance, global);
        // The syscall fixes only the source scope. The destination of a
        // Transfer<Asset, Quantity, Account> is a bare account. On a
        // universal route the handler may resolve a different partition.
        let mut from = from;
        let mut to = to;
        from.push(space.scalar()?.clone());
        to.push(routed_space(machine));
        let moved = move_principal(&mut machine.arena, ledger.partition, from, to, &amount);
        ledger.partition = machine.arena.map_ite(restricted, moved, ledger.partition);
    } else {
        state.commit.push(machine.arena.not(restricted));
        ledger.balance = move_principal(&mut machine.arena, ledger.balance, from, to, &amount);
    }
    Ok(())
}

/// Mint or burn: account, definition, amount.
pub(super) fn supply(
    machine: &mut Machine<'_>,
    state: &mut State,
    values: &[Value],
    mint: bool,
) -> Modelled<()> {
    let account = values[0].scalar()?.clone();
    let definition = values[1].scalar()?.clone();
    let amount = values[2].scalar()?.clone();
    let builtin = if mint {
        Builtin::MintAsset
    } else {
        Builtin::BurnAsset
    };
    queue_instruction(machine, state, builtin, values)?;
    let ledger = state.durable.ledger.clone();
    let restricted = ledger.restricted(&mut machine.arena, &definition);
    let mut key = vec![account, definition.clone()];
    let held = machine.arena.select(ledger.balance, key.clone());
    let total = machine
        .arena
        .select(ledger.supply, vec![definition.clone()]);
    let delta = if mint {
        let positive = machine.arena.lt(&Poly::zero(), &amount);
        state.commit.push(positive);
        amount
    } else {
        amount.neg()
    };
    let balance = machine
        .arena
        .store(ledger.balance, key.clone(), held.add(&delta));
    state.durable.ledger.balance = machine.arena.map_ite(restricted, ledger.balance, balance);
    key.push(routed_space(machine));
    let held = machine.arena.select(ledger.partition, key.clone());
    let partition = machine.arena.store(ledger.partition, key, held.add(&delta));
    state.durable.ledger.partition = machine
        .arena
        .map_ite(restricted, partition, ledger.partition);
    state.durable.ledger.supply =
        machine
            .arena
            .store(ledger.supply, vec![definition], total.add(&delta));
    Ok(())
}

/// Rounded numeric operations: the result is some admitted value of its type, determined by the
/// arguments.
pub(super) fn rounded(
    machine: &mut Machine<'_>,
    state: &mut State,
    intrinsic: CompilerIntrinsic,
    values: &[Value],
    ty: &Type,
) -> Modelled<Value> {
    use CompilerIntrinsic as I;
    let divisor = match intrinsic {
        I::DecimalMulDivRound | I::QuantityMulDivRound => values.get(2),
        I::DecimalDivRound | I::QuantityDivRound | I::QuantityRatioRound => values.get(1),
        _ => None,
    };
    let divides = divisor.is_some();
    if let Some(divisor) = divisor {
        let divisor = divisor.scalar()?.clone();
        nonzero(machine, state, &divisor);
    }
    let label = intrinsic.name();
    let title = "the rounded result is in its domain".to_owned();
    if divides {
        // The scale and the size of the result are outside the logic.
        machine.may_fault(state, ObligationKind::Arithmetic, &title);
    }
    // Converting a canonical decimal to a whole number cannot overflow.
    // Scale zero returns the signed mantissa and at positive scale even
    // rounding away from zero never increases its magnitude.
    if divides && machine.is_exact() {
        accepted(machine, state, label, values, title)?;
    }
    machine.opaque(state, label, values, ty)
}

/// Builtins that may be used in specifications.
pub(super) fn pure_in_spec(
    machine: &mut Machine<'_>,
    builtin: Builtin,
    args: &[TypedExpr],
    values: &[Value],
    ty: &Type,
    facts: &mut Vec<FormulaId>,
) -> Modelled<Value> {
    if let Some(value) = pure(machine, builtin, args, values)? {
        facts.extend(code_fact(&mut machine.arena, ty, &value));
        return Ok(value);
    }
    if is_context(builtin) || is_function(builtin) {
        let mut leaves = Vec::new();
        for value in values {
            value.leaves(&mut machine.arena, &mut leaves)?;
        }
        let label = if is_context(builtin) {
            builtin.source_name().to_owned()
        } else {
            function_label(builtin, args)
        };
        let mut index = 0_usize;
        let value = super::value::Shaper {
            arena: &mut machine.arena,
            facts,
        }
        .build(ty, &mut |arena, _| {
            let symbol = arena.function(&format!("{label}.{index}/{}", leaves.len()), SCALAR_SORT);
            index += 1;
            arena.app(symbol, leaves.clone())
        })?;
        if is_context(builtin) && *ty == Type::Int {
            let nonnegative = machine.arena.le(&Poly::zero(), value.scalar()?);
            facts.push(nonnegative);
        }
        return Ok(value);
    }
    Err(Unsupported::new(format!(
        "`{}` is not available in specifications",
        builtin.source_name()
    )))
}

/// Leaf kind of a named free constant, for rendering counterexamples.
pub(super) const fn renders_as_units(kind: Leaf) -> bool {
    matches!(kind, Leaf::Decimal | Leaf::Quantity)
}
