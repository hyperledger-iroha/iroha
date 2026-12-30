//! Typing, purity and placement rules of specification clauses.
//!
//! A specification is checked by the ordinary expression rules inside a [`SpecScope`]. The scope
//! decides which specification-only forms are available, and every typed node passes through
//! [`check_typed_expression`], so impure operations are rejected exactly where they are written.
//! Nothing produced here contributes effects, accesses or code: only a public `requires` clause
//! emits statements, and those are the `require(condition, error)` calls it names.
use super::*;
use kotodama_surface::builtins::BuiltinAccess;

/// One checked specification clause.
#[derive(Debug, Clone)]
pub struct TypedClause {
    /// Boolean condition.
    pub condition: TypedExpr,
    /// Nominal error raised by a public `requires`; absent everywhere else.
    pub error: Option<TypedExpr>,
    /// Exact source range of the condition, when source-backed.
    pub source: Option<SourceRange>,
    /// Exact source range of the executable error expression, when present.
    pub error_source: Option<SourceRange>,
    /// Condition source with comments removed and whitespace collapsed to single spaces; empty
    /// when the program was analyzed without its source text.
    pub text: String,
}
impl PartialEq for TypedClause {
    /// Provenance never participates in typed-HIR equality.
    fn eq(&self, other: &Self) -> bool {
        self.condition == other.condition && self.error == other.error && self.text == other.text
    }
}
/// Checked specification of one function.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TypedSpec {
    /// Whether the declaration carries `#[verified]`.
    pub verified: bool,
    /// `requires` clauses in source order.
    pub requires: Vec<TypedClause>,
    /// `ensures` clauses in source order.
    pub ensures: Vec<TypedClause>,
    /// Number of `require(condition, error)` statements at the start of the body, one for each
    /// `requires` clause of a public function and zero for a private function.
    pub entry_checks: usize,
}
impl TypedSpec {
    /// Whether the function carries no specification at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.verified && self.requires.is_empty() && self.ensures.is_empty()
    }
    /// Every contract clause in declaration order.
    pub fn clauses(&self) -> impl Iterator<Item = &TypedClause> {
        self.requires.iter().chain(&self.ensures)
    }
    /// Mutably view every contract clause in declaration order.
    pub fn clauses_mut(&mut self) -> impl Iterator<Item = &mut TypedClause> {
        self.requires.iter_mut().chain(&mut self.ensures)
    }
}
/// One checked seiyaku-level invariant.
#[derive(Debug, Clone, PartialEq)]
pub struct TypedInvariant {
    /// A transition is checked on each kotoage return and is never assumed.
    pub transition: bool,
    /// For a progress declaration the clause is the generated invariant `rank >= 0`.
    /// Only the designated entry must decrease the rank strictly on positive states.
    pub progress_driver: Option<String>,
    /// Declared invariant name.
    pub name: String,
    /// Checked condition over durable state and constants.
    pub clause: TypedClause,
}
/// Where a specification stands; decides which specification-only forms it may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SpecPosition {
    /// `requires` of a public entry, which also compiles to a runtime check.
    EntryRequires,
    /// `requires` of a private function.
    PrivateRequires,
    /// `ensures`.
    Ensures,
    /// Seiyaku-level `invariant`.
    StateInvariant,
    /// Two-state property over ordinary transactions.
    Transition,
    /// Loop `invariant`.
    LoopInvariant,
    /// `prove` statement.
    Prove,
}
impl SpecPosition {
    /// Source spelling used in diagnostics.
    const fn describe(self) -> &'static str {
        match self {
            Self::EntryRequires => "a public `requires`",
            Self::PrivateRequires => "`requires`",
            Self::Ensures => "`ensures`",
            Self::StateInvariant => "an `invariant` declaration",
            Self::Transition => "a `transition` declaration",
            Self::LoopInvariant => "a loop `invariant`",
            Self::Prove => "`prove`",
        }
    }
    /// Whether the position has an entry state to compare with.
    const fn has_entry_state(self) -> bool {
        matches!(
            self,
            Self::Ensures | Self::LoopInvariant | Self::Prove | Self::Transition
        )
    }
}
/// Specification being analyzed.
#[derive(Clone, Debug)]
pub(super) struct SpecScope {
    position: SpecPosition,
    /// Type of `result`, when the function returns a value.
    result: Option<Type>,
    /// Whether analysis is inside `old(...)`.
    in_old: bool,
}
/// First compiler-owned capture index used inside specifications.
///
/// Executable code numbers its captures from zero. A disjoint range keeps those names, and so the
/// compiled artifact, independent of any specification.
const FIRST_SPECIFICATION_CAPTURE: usize = usize::MAX / 2;

/// Checked clauses of one function before they are attached to its body.
#[derive(Default)]
pub(super) struct FunctionClauses {
    spec: TypedSpec,
    entry: Vec<(TypedStatement, Option<SourceRange>)>,
}
impl FunctionClauses {
    /// Prepend the public entry checks to `body` and return the typed specification.
    pub(super) fn install(self, body: &mut TypedBlock) -> TypedSpec {
        let Self { mut spec, entry } = self;
        spec.entry_checks = entry.len();
        body.prepend_sourced(entry);
        spec
    }
}

/// Whether the analyzed expression is a specification with mathematical arithmetic.
///
/// A public `requires` is also executed, so it keeps the checked arithmetic of the language.
pub(super) fn is_mathematical(context: &SemanticContext) -> bool {
    context
        .specification
        .borrow()
        .as_ref()
        .is_some_and(|scope| scope.position != SpecPosition::EntryRequires)
}
fn current_position(context: &SemanticContext) -> Option<SpecPosition> {
    context
        .specification
        .borrow()
        .as_ref()
        .map(|scope| scope.position)
}
fn impure(message: impl Into<String>) -> SemanticError {
    sem_err("E_SPEC_IMPURE", message.into())
}
fn misplaced(message: impl Into<String>) -> SemanticError {
    sem_err("E_SPEC_POSITION", message.into())
}
fn ill_typed(message: impl Into<String>) -> SemanticError {
    sem_err("E_SPEC_TYPE", message.into())
}
/// Run `analyze` with one specification scope installed.
fn within<T>(
    context: &SemanticContext,
    scope: SpecScope,
    analyze: impl FnOnce() -> Result<T, SemanticError>,
) -> Result<T, SemanticError> {
    // A public `requires` is executed, so it numbers its captures exactly like the `require` call
    // it stands for.
    let captures = (scope.position != SpecPosition::EntryRequires).then(|| {
        context
            .next_synthetic_binding
            .replace(FIRST_SPECIFICATION_CAPTURE)
    });
    let previous = context.specification.replace(Some(scope));
    let result = analyze();
    context.specification.replace(previous);
    if let Some(captures) = captures {
        context.next_synthetic_binding.set(captures);
    }
    result
}
/// Collapse one condition to a single line of significant source tokens.
fn normalized_text(text: &str) -> String {
    let file = crate::source::SourceFile::new(SourceId(0), "specification", text);
    let mut normalized = String::with_capacity(text.len());
    let mut separated = false;
    for token in crate::syntax::lexer::lex(&file, crate::source::FrontendBudget::v1()).tokens {
        if token.kind.is_trivia() {
            separated = true;
            continue;
        }
        let Some(text) = file.slice(token.range).filter(|text| !text.is_empty()) else {
            continue;
        };
        if std::mem::take(&mut separated) && !normalized.is_empty() {
            normalized.push(' ');
        }
        normalized.push_str(text);
    }
    normalized
}
fn clause(
    context: &SemanticContext,
    expression: &Expr,
    condition: TypedExpr,
    error: Option<(&Expr, TypedExpr)>,
) -> TypedClause {
    let source = context.expression_source(expression);
    let text = source
        .and_then(|range| {
            let files = context.source_files.borrow();
            files
                .get(&range.source)
                .and_then(|file| file.slice(range.range))
                .map(normalized_text)
        })
        .unwrap_or_default();
    TypedClause {
        condition,
        error_source: error
            .as_ref()
            .and_then(|(expr, _)| context.expression_source(expr)),
        error: error.map(|(_, typed)| typed),
        source,
        text,
    }
}
fn analyze_condition(
    context: &SemanticContext,
    expression: &Expr,
    vars: &HashMap<String, Type>,
    scope: SpecScope,
) -> Result<TypedExpr, SemanticError> {
    let position = scope.position;
    within(context, scope, || {
        let typed = analyze_expr_expected(context, expression, &mut proof_locals(vars), None)?;
        require_bool(context, expression, &typed, position.describe())?;
        Ok(typed)
    })
}
fn require_bool(
    context: &SemanticContext,
    expression: &Expr,
    typed: &TypedExpr,
    what: &str,
) -> Result<(), SemanticError> {
    if resolve_struct_type(&typed.ty) == Type::Bool {
        return Ok(());
    }
    context.capture_expression_diagnostic(expression, None);
    Err(ill_typed(format!(
        "the condition of {what} must be `bool`, found {}",
        type_help::quoted(&typed.ty)
    )))
}
/// Reject specifications in test code, which is never verified.
fn reject_in_tests(context: &SemanticContext, what: &str) -> Result<(), SemanticError> {
    if current_function_is_test(context) || context.standalone_test_module.get() {
        return Err(misplaced(format!(
            "{what} belongs to production code; a test function is never verified, so assert in the test instead"
        )));
    }
    Ok(())
}
/// Elaborate a lemma into the ordinary strongest fault policy and an unconditional
/// postcondition. No clause from the author is assumed, including on an unused lemma.
fn lemma_clauses(
    context: &SemanticContext,
    function: &Function,
    return_type: &Type,
) -> Result<FunctionClauses, SemanticError> {
    reject_in_tests(context, "a lemma")?;
    if !function.spec.is_empty() {
        return Err(misplaced(
            "a lemma cannot declare preconditions or other clauses",
        ));
    }
    let Some(predicate) = function.body.tail.as_deref() else {
        return Err(ill_typed(
            "a lemma needs a single boolean expression as its body",
        ));
    };
    if return_type != &Type::Bool || !function.body.statements.is_empty() {
        return Err(ill_typed(
            "a lemma must declare `-> bool` and contain only its predicate",
        ));
    }
    let mut clauses = FunctionClauses::default();
    clauses.spec.verified = true;
    clauses.spec.ensures.push(clause(
        context,
        predicate,
        typed_expr(ExprKind::SpecResult, Type::Bool),
        None,
    ));
    Ok(clauses)
}

/// Recheck the typed predicate after linking too. Its only inputs are the declared
/// scalar arguments. The prover unfolds this expression again at each application.
pub(super) fn validate_lemma(function: &TypedFunction) -> Result<(), SemanticError> {
    let spec = &function.spec;
    if function.modifiers.kind != FunctionKind::Private
        || function.modifiers.is_test
        || function.modifiers.authorization.is_some()
        || function.modifiers.effects.is_some()
        || !spec.verified
        || !spec.requires.is_empty()
        || spec.entry_checks != 0
        || !matches!(&spec.ensures[..], [goal] if matches!(goal.condition.kind(), ExprKind::SpecResult) && goal.error.is_none())
        || function.ret_ty != Some(Type::Bool)
        || !function.body.statements.is_empty()
    {
        return Err(misplaced(
            "a lemma is a private predicate with no preconditions or executable statements",
        ));
    }
    let Some(tail) = function.body.tail.as_deref() else {
        return Err(ill_typed("a lemma needs a predicate"));
    };
    if function.param_types.iter().any(|param| {
        param.is_state
            || !matches!(
                param.ty,
                Type::Bool | Type::Int | Type::Decimal | Type::Quantity
            )
    }) {
        return Err(ill_typed(
            "lemma parameters must be `bool`, `int`, `decimal` or `quantity`",
        ));
    }
    let parameters = function.params.iter().collect::<HashSet<_>>();
    let mut pending = vec![tail];
    while let Some(expression) = pending.pop() {
        match expression.kind() {
            ExprKind::Bool(_) | ExprKind::IntLiteral(_) | ExprKind::DecimalLiteral { .. } => {}
            ExprKind::Ident(name) if parameters.contains(name) => {}
            ExprKind::Unary { expr, .. } => pending.push(expr),
            ExprKind::Binary {
                op: op @ (BinaryOp::Div | BinaryOp::Mod),
                ..
            } => return Err(division_unavailable(type_help::binary_symbol(*op))),
            ExprKind::Binary { left, right, .. } => {
                pending.push(right);
                pending.push(left);
            }
            _ => {
                return Err(impure(
                    "a lemma may use only scalar parameters, literals, comparisons, logic and arithmetic without division or remainder",
                ));
            }
        }
    }
    Ok(())
}

/// Check the clauses of one function, reporting every failing clause.
///
/// `parameters` is the function environment before its body: durable state and parameters.
pub(super) fn analyze_function_spec(
    context: &SemanticContext,
    function: &Function,
    parameters: &HashMap<String, Type>,
    return_type: &Type,
) -> Result<FunctionClauses, Vec<RecoveredFailure>> {
    if function.modifiers.is_lemma {
        return lemma_clauses(context, function, return_type)
            .map_err(|error| vec![(error, context.declaration_diagnostic(&function.name))]);
    }
    let mut clauses = FunctionClauses::default();
    if function.spec.is_empty() {
        return Ok(clauses);
    }
    let mut failures = Vec::new();
    if let Err(error) = reject_in_tests(context, "a specification") {
        context.capture_structured(
            match function
                .spec
                .expressions()
                .next()
                .and_then(|expression| context.expression_source(expression))
            {
                Some(primary) => crate::semantic_diagnostics::SemanticDiagnostic::at(primary, None),
                None => match context.declaration_diagnostic(&function.name) {
                    Some(diagnostic) => diagnostic,
                    None => return Err(vec![(error, None)]),
                },
            },
        );
        return Err(vec![(error, context.take_diagnostic())]);
    }
    let mut record = |error: SemanticError| {
        failures.push((error, context.take_diagnostic()));
    };
    clauses.spec.verified = function.spec.verified;
    for requires in &function.spec.requires {
        match analyze_requires(context, function, requires, parameters) {
            Ok((clause, entry)) => {
                clauses.entry.extend(entry);
                clauses.spec.requires.push(clause);
            }
            Err(error) => record(error),
        }
    }
    for ensures in &function.spec.ensures {
        let scope = SpecScope {
            position: SpecPosition::Ensures,
            result: (*return_type != Type::Unit).then(|| return_type.clone()),
            in_old: false,
        };
        match analyze_condition(context, &ensures.condition, parameters, scope) {
            Ok(condition) => {
                clauses
                    .spec
                    .ensures
                    .push(clause(context, &ensures.condition, condition, None));
            }
            Err(error) => record(error),
        }
    }
    if failures.is_empty() {
        Ok(clauses)
    } else {
        Err(failures)
    }
}
/// One executable entry check and its source.
type EntryCheck = (TypedStatement, Option<SourceRange>);
fn analyze_requires(
    context: &SemanticContext,
    function: &Function,
    requires: &RequiresClause,
    parameters: &HashMap<String, Type>,
) -> Result<(TypedClause, Option<EntryCheck>), SemanticError> {
    let public = function.modifiers.kind != FunctionKind::Private;
    let scope = |position| SpecScope {
        position,
        result: None,
        in_old: false,
    };
    if !public {
        if let Some(error) = &requires.error {
            context.capture_help(
                context.expression_source(error),
                "Remove the error value. The body of a private function assumes its `requires`, \
                 and every call must prove it, so there is no rejection to name."
                    .to_owned(),
            );
            return Err(sem_err(
                "E_REQUIRES_ERROR_PRIVATE",
                format!(
                    "`requires` of private function `{}` takes a condition only",
                    function.name
                ),
            ));
        }
        let condition = analyze_condition(
            context,
            &requires.condition,
            parameters,
            scope(SpecPosition::PrivateRequires),
        )?;
        return Ok((clause(context, &requires.condition, condition, None), None));
    }
    let condition = analyze_condition(
        context,
        &requires.condition,
        parameters,
        scope(SpecPosition::EntryRequires),
    )?;
    let Some(error) = &requires.error else {
        context.capture_help(
            context.expression_source(&requires.condition),
            "Name the nominal error the entry rejects with, for example \
             `requires(amount > 0, VaultError::AmountMustBePositive)`."
                .to_owned(),
        );
        return Err(sem_err(
            "E_REQUIRES_ERROR_MISSING",
            format!(
                "`requires` of public function `{}` must name the error it rejects with",
                function.name
            ),
        ));
    };
    let source = context.expression_source(&requires.condition).map(|range| {
        let end = context
            .expression_source(error)
            .filter(|error| error.source == range.source)
            .map_or(range.range.end, |error| error.range.end);
        SourceRange::new(
            range.source,
            crate::source::TextRange::new(range.range.start, end.max(range.range.start)),
        )
    });
    let error_expression = error;
    // Both arguments of the generated require call execute, including on a
    // successful entry. Apply the same purity and control-flow rules to both.
    let error = within(context, scope(SpecPosition::EntryRequires), || {
        analyze_expr(context, error_expression, &mut parameters.clone())
    })?;
    let arguments = [requires.condition.clone(), error_expression.clone()];
    let types = [condition.ty.clone(), error.ty.clone()];
    let check = canonicalize_builtin_result(
        Builtin::Require,
        analyze_surface_builtin_call(
            context,
            Builtin::Require,
            vec![condition.clone(), error.clone()],
            None,
        ),
    )
    .inspect_err(|failure| {
        capture_builtin_argument_help(context, Builtin::Require, failure, &arguments, &types);
        context.capture_expression_diagnostic(error_expression, None);
    })?;
    Ok((
        clause(
            context,
            &requires.condition,
            condition,
            Some((error_expression, error)),
        ),
        Some((TypedStatement::Expr(check), source)),
    ))
}
/// Check one seiyaku-level invariant.
pub(super) fn analyze_invariant(
    context: &SemanticContext,
    declaration: &InvariantDecl,
    unit: SourceUnitKind,
) -> Result<TypedInvariant, SemanticError> {
    if unit == SourceUnitKind::Module {
        return Err(misplaced(format!(
            "module units cannot declare invariant `{}`: durable state belongs to the seiyaku that owns it",
            declaration.name
        )));
    }
    if context.standalone_test_module.get() {
        return Err(misplaced(format!(
            "invariant `{}` belongs to the seiyaku under test; a `koto_test` module is never verified",
            declaration.name
        )));
    }
    let states = context
        .states
        .borrow()
        .iter()
        .map(|(name, ty)| (name.clone(), ty.clone()))
        .collect::<HashMap<_, _>>();
    let scope = SpecScope {
        position: if declaration.transition {
            SpecPosition::Transition
        } else {
            SpecPosition::StateInvariant
        },
        result: None,
        in_old: false,
    };
    let condition = if declaration.progress_driver.is_some() {
        let rank = within(context, scope, || {
            analyze_expr_expected(
                context,
                &declaration.condition,
                &mut proof_locals(&states),
                None,
            )
        })?;
        if rank.ty != Type::Int {
            context.capture_expression_diagnostic(&declaration.condition, None);
            return Err(ill_typed("a progress rank must have type `int`"));
        }
        typed_expr(
            ExprKind::Binary {
                op: BinaryOp::Ge,
                left: Box::new(rank),
                right: Box::new(typed_int_literal(&BigInt::zero())?),
            },
            Type::Bool,
        )
    } else {
        analyze_condition(context, &declaration.condition, &states, scope)?
    };
    Ok(TypedInvariant {
        transition: declaration.transition,
        progress_driver: declaration.progress_driver.clone(),
        name: declaration.name.clone(),
        clause: clause(context, &declaration.condition, condition, None),
    })
}
/// Check the invariants of one loop in the environment they may mention.
pub(super) fn analyze_loop_invariants(
    context: &SemanticContext,
    invariants: &[Expr],
    vars: &HashMap<String, Type>,
) -> Result<Vec<TypedClause>, SemanticError> {
    invariants
        .iter()
        .map(|invariant| analyze_body_clause(context, invariant, vars, SpecPosition::LoopInvariant))
        .collect()
}
/// Check one `prove` statement.
pub(super) fn analyze_prove(
    context: &SemanticContext,
    condition: &Expr,
    vars: &HashMap<String, Type>,
) -> Result<TypedClause, SemanticError> {
    analyze_body_clause(context, condition, vars, SpecPosition::Prove)
}
/// Namespace inaccessible to source identifiers and runtime local lookup.
pub(super) fn ghost_key(name: &str) -> String {
    format!("$ghost:{name}")
}

fn proof_locals(vars: &HashMap<String, Type>) -> HashMap<String, Type> {
    vars.iter()
        .map(|(name, ty)| {
            (
                name.strip_prefix("$ghost:").unwrap_or(name).to_owned(),
                ty.clone(),
            )
        })
        .collect()
}

/// Type an immutable proof snapshot with the same restrictions as a proof assertion.
pub(super) fn analyze_ghost(
    context: &SemanticContext,
    expression: &Expr,
    vars: &HashMap<String, Type>,
) -> Result<TypedClause, SemanticError> {
    reject_in_tests(context, "ghost let")?;
    let scope = SpecScope {
        position: SpecPosition::Prove,
        result: None,
        in_old: false,
    };
    let typed = within(context, scope, || {
        analyze_expr(context, expression, &mut proof_locals(vars))
    })?;
    if !is_eq_comparable_type(&typed.ty) || crate::secret::type_contains_secret(&typed.ty) {
        return Err(ill_typed("ghost bindings capture comparable values only"));
    }
    Ok(clause(context, expression, typed, None))
}

fn analyze_body_clause(
    context: &SemanticContext,
    expression: &Expr,
    vars: &HashMap<String, Type>,
    position: SpecPosition,
) -> Result<TypedClause, SemanticError> {
    reject_in_tests(context, position.describe())
        .inspect_err(|_| context.capture_expression_diagnostic(expression, None))?;
    let condition = analyze_condition(
        context,
        expression,
        vars,
        SpecScope {
            position,
            result: None,
            in_old: false,
        },
    )?;
    Ok(clause(context, expression, condition, None))
}
/// Admit only immutable bindings in blocks nested inside a specification.
pub(super) fn check_statement(
    context: &SemanticContext,
    statement: &Statement,
) -> Result<(), SemanticError> {
    let Some(position) = current_position(context) else {
        return Ok(());
    };
    if matches!(statement.kind(), Statement::Let { mutable: false, .. }) {
        return Ok(());
    }
    Err(impure(format!(
        "{} is a pure expression; a block inside it may only bind immutable `let` locals",
        position.describe()
    )))
}
/// Reject source forms that a specification never admits.
pub(super) fn check_source_expression(
    context: &SemanticContext,
    expression: &Expr,
) -> Result<(), SemanticError> {
    let Some(position) = current_position(context) else {
        return Ok(());
    };
    match expression.kind() {
        Expr::Propagate(_) => Err(impure(format!(
            "postfix `?` leaves the function and is not available in {}; inspect the value with `match`, `is_some`, `is_ok` or `unwrap_or`",
            position.describe()
        ))),
        Expr::Binary {
            op: op @ (BinaryOp::Div | BinaryOp::Mod),
            ..
        } => Err(division_unavailable(type_help::binary_symbol(*op))),
        _ => Ok(()),
    }
}
fn division_unavailable(operation: &str) -> SemanticError {
    ill_typed(format!(
        "`{operation}` is not available in a specification: specification arithmetic never faults; state the property by multiplication instead"
    ))
}
/// Reject typed operations that a specification never admits.
pub(super) fn check_typed_expression(
    context: &SemanticContext,
    typed: &TypedExpr,
) -> Result<(), SemanticError> {
    let Some(position) = current_position(context) else {
        return Ok(());
    };
    if crate::secret::type_contains_secret(&typed.ty) {
        return Err(impure(format!(
            "{} cannot mention a `Secret<T>` value",
            position.describe()
        )));
    }
    let (ExprKind::Call { target, .. } | ExprKind::NamedCall { target, .. }) = typed.kind() else {
        return Ok(());
    };
    match target {
        // Effects of source functions are known once every body is summarized; see `enforce`.
        CallTarget::User(_) => {}
        CallTarget::Contract(method) => {
            return Err(impure(format!(
                "{} cannot call another seiyaku (`{}`)",
                position.describe(),
                method.descriptor().name
            )));
        }
        CallTarget::Builtin(builtin) => {
            let effects = builtin.effects();
            let source_name = builtin.source_name();
            if effects != kotodama_surface::builtins::BuiltinEffects::NONE
                || matches!(
                    builtin.access(),
                    BuiltinAccess::StateWrite | BuiltinAccess::LedgerWrite
                )
                || typed.ty == Type::Unit
            {
                return Err(impure(format!(
                    "`{source_name}` has an effect and cannot be used in {}",
                    position.describe()
                )));
            }
            if matches!(
                position,
                SpecPosition::StateInvariant | SpecPosition::Transition
            ) && observes_environment(*builtin)
            {
                return Err(misplaced(format!(
                    "an `invariant` declaration holds between invocations and may mention durable state and constants only; `{source_name}` reads the current invocation"
                )));
            }
        }
        CallTarget::Intrinsic(intrinsic) => match intrinsic {
            CompilerIntrinsic::ListSet
            | CompilerIntrinsic::ListPush
            | CompilerIntrinsic::ListTrySet
            | CompilerIntrinsic::ListTryPush
            | CompilerIntrinsic::ListPop
            | CompilerIntrinsic::EmitEvent
            | CompilerIntrinsic::ContractAt => {
                return Err(impure(format!(
                    "this operation has an effect and cannot be used in {}",
                    position.describe()
                )));
            }
            CompilerIntrinsic::Expect => {
                return Err(impure(format!(
                    "`expect` rejects the invocation and cannot be used in {}; inspect the value with `match`, `is_some`, `is_ok` or `unwrap_or`",
                    position.describe()
                )));
            }
            CompilerIntrinsic::DecimalMulDivRound
            | CompilerIntrinsic::QuantityMulDivRound
            | CompilerIntrinsic::DecimalDivRound
            | CompilerIntrinsic::QuantityDivRound
            | CompilerIntrinsic::QuantityRatioRound => {
                return Err(division_unavailable("division"));
            }
            CompilerIntrinsic::StateMapGet
            | CompilerIntrinsic::StatePage
            | CompilerIntrinsic::StateTake
            | CompilerIntrinsic::ListLen
            | CompilerIntrinsic::ListGet
            | CompilerIntrinsic::ListContains
            | CompilerIntrinsic::ListTake
            | CompilerIntrinsic::ListEnumerate
            | CompilerIntrinsic::ListWiden
            | CompilerIntrinsic::DecimalToIntTrunc
            | CompilerIntrinsic::DecimalToIntRound
            | CompilerIntrinsic::OptionOkOr
            | CompilerIntrinsic::ResultOrErr
            | CompilerIntrinsic::IsSome
            | CompilerIntrinsic::IsNone
            | CompilerIntrinsic::IsOk
            | CompilerIntrinsic::IsErr
            | CompilerIntrinsic::UnwrapOr
            | CompilerIntrinsic::UnwrapErrOr => {}
        },
    }
    Ok(())
}
/// Whether a builtin reads the invocation, the block or the ledger rather than its arguments.
fn observes_environment(builtin: Builtin) -> bool {
    if matches!(builtin, Builtin::PointerConstructor(_)) {
        return false;
    }
    builtin.source_name().starts_with("context::")
        || matches!(
            builtin.access(),
            BuiltinAccess::LedgerRead | BuiltinAccess::Dynamic
        )
}
/// `old(e)`.
pub(super) fn analyze_old(
    context: &SemanticContext,
    inner: &Expr,
    vars: &mut HashMap<String, Type>,
    expected: Option<&Type>,
) -> Result<TypedExpr, SemanticError> {
    let Some(position) = current_position(context) else {
        return Err(misplaced("`old` is available only in a specification"));
    };
    if !position.has_entry_state() {
        return Err(sem_err(
            "E_OLD_OUTSIDE_POST",
            format!(
                "`old` is not available in {}: only `ensures`, loop `invariant` and `prove` compare with the entry state",
                position.describe()
            ),
        ));
    }
    let outer = set_in_old(context, true);
    let typed = analyze_expr_expected(context, inner, vars, expected);
    set_in_old(context, outer);
    let typed = typed?;
    if matches!(resolve_struct_type(&typed.ty), Type::StateMap(..)) {
        context.capture_help(
            context.expression_source(inner),
            "Read the map inside `old`, for example `old(balances.get(owner))` or \
             `old(sum(balances))`."
                .to_owned(),
        );
        return Err(ill_typed("`old` takes a value, not a whole `StateMap`"));
    }
    let ty = typed.ty.clone();
    Ok(typed_expr(ExprKind::Old(Box::new(typed)), ty))
}
fn set_in_old(context: &SemanticContext, in_old: bool) -> bool {
    context
        .specification
        .borrow_mut()
        .as_mut()
        .is_some_and(|scope| std::mem::replace(&mut scope.in_old, in_old))
}
/// `result`.
pub(super) fn analyze_result(context: &SemanticContext) -> Result<TypedExpr, SemanticError> {
    let scope = context.specification.borrow();
    let Some(scope) = scope.as_ref() else {
        return Err(misplaced("`result` is available only in a specification"));
    };
    if scope.position != SpecPosition::Ensures {
        return Err(sem_err(
            "E_RESULT_OUTSIDE_ENSURES",
            format!(
                "`result` names the returned value and is not available in {}; a binding of the same name must be renamed to be mentioned in a specification",
                scope.position.describe()
            ),
        ));
    }
    if scope.in_old {
        return Err(sem_err(
            "E_RESULT_OUTSIDE_ENSURES",
            "`result` has no value in the entry state, so it cannot appear inside `old`".to_owned(),
        ));
    }
    let Some(ty) = scope.result.clone() else {
        return Err(sem_err(
            "E_RESULT_OUTSIDE_ENSURES",
            "`result` is not available: this function returns Unit".to_owned(),
        ));
    };
    Ok(typed_expr(ExprKind::SpecResult, ty))
}
fn require_specification_only(
    context: &SemanticContext,
    form: &str,
) -> Result<SpecPosition, SemanticError> {
    match current_position(context) {
        None => Err(misplaced(format!(
            "`{form}` is available only in a specification"
        ))),
        Some(SpecPosition::EntryRequires) => Err(misplaced(format!(
            "`{form}` cannot be executed, and a public `requires` compiles to a runtime check; state this property in `ensures`, `invariant` or `prove`"
        ))),
        Some(position) => Ok(position),
    }
}
/// `forall(T x, ...: p)` and `exists(T x, ...: p)`.
pub(super) fn analyze_quantified(
    context: &SemanticContext,
    universal: bool,
    binders: &[QuantifierBinder],
    body: &Expr,
    vars: &HashMap<String, Type>,
) -> Result<TypedExpr, SemanticError> {
    let form = if universal { "forall" } else { "exists" };
    require_specification_only(context, form)?;
    if binders.is_empty() {
        return Err(ill_typed(format!(
            "`{form}` binds at least one variable: `{form}(Type name: condition)`"
        )));
    }
    let mut inner = vars.clone();
    let mut typed_binders = Vec::with_capacity(binders.len());
    for binder in binders {
        let ty =
            resolve_struct_type_with_context(context, &convert_type_expr(context, &binder.ty)?)?;
        if crate::secret::type_contains_secret(&ty) || !is_eq_comparable_type(&ty) {
            context.capture_diagnostic(context.type_source(&binder.ty), None);
            return Err(ill_typed(format!(
                "`{form}` cannot range over {}; quantified variables have a value type with equality",
                type_help::quoted(&ty)
            )));
        }
        ensure_new_local_binding(context, &binder.name, &inner)?;
        inner.insert(binder.name.clone(), ty.clone());
        typed_binders.push((binder.name.clone(), ty));
    }
    let typed = analyze_expr(context, body, &mut inner)?;
    require_bool(context, body, &typed, &format!("`{form}`"))?;
    Ok(typed_expr(
        ExprKind::Quantified {
            universal,
            binders: typed_binders,
            body: Box::new(typed),
        },
        Type::Bool,
    ))
}
/// Declared parameters of one specification operation and whether each must be supplied.
pub(crate) const fn operation_parameters(
    operation: SpecOp,
) -> (&'static [&'static str], &'static [bool]) {
    match operation {
        SpecOp::Implies => (&["antecedent", "consequent"], &[true, true]),
        SpecOp::Unchanged => (&["state"], &[true]),
        SpecOp::UnchangedExcept => (&["map", "key", "other"], &[true, true, false]),
        SpecOp::Sum => (&["map"], &[true]),
        SpecOp::LedgerBalance => (
            &["account", "asset_definition", "dataspace"],
            &[true, true, false],
        ),
        SpecOp::LedgerTotalSupply => (&["asset_definition"], &[true]),
        SpecOp::LedgerNftOwner => (&["nft"], &[true]),
        SpecOp::SettlementBalance => (
            &[
                "account",
                "payer",
                "asset_definition",
                "fee_asset",
                "applied",
                "charge",
            ],
            &[true; 6],
        ),
        SpecOp::SettlementSupply => (
            &["asset_definition", "fee_asset", "applied", "charge"],
            &[true; 4],
        ),
    }
}
/// Labels of one operation's source arguments under the ledger builtin label rule.
fn operation_labels(
    operation: SpecOp,
    args: &[Expr],
    argument_names: Option<&[Option<String>]>,
    parameters: &[String],
) -> Result<Vec<Option<String>>, SemanticError> {
    let labels_required = !matches!(
        operation,
        SpecOp::Implies | SpecOp::Sum | SpecOp::Unchanged | SpecOp::UnchangedExcept
    );
    args.iter()
        .enumerate()
        .map(|(index, argument)| {
            let written = argument_names.and_then(|names| names.get(index).cloned().flatten());
            let parameter = parameters.get(index);
            match (written, parameter) {
                (Some(label), _) => Ok(Some(label)),
                (None, None) => Ok(None),
                (None, Some(parameter)) => {
                    if labels_required
                        && !matches!(argument.kind(), Expr::Ident(name) if name == parameter)
                    {
                        return Err(sem_err(
                            "E_NAMED_ARGUMENTS_REQUIRED",
                            misplaced_label_message(
                                operation.source_name(),
                                parameter,
                                argument,
                                parameters,
                            ),
                        ));
                    }
                    Ok(Some(parameter.clone()))
                }
            }
        })
        .collect()
}
/// Expand a frame into the same typed equality or quantified Option equality that
/// a contract can spell out. The compiler-only binder cannot capture a source name.
fn frame_condition(operation: SpecOp, args: &[TypedExpr]) -> Result<TypedExpr, SemanticError> {
    let binary = |op, left, right| {
        typed_expr(
            ExprKind::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            },
            Type::Bool,
        )
    };
    let preserved = |read: TypedExpr| {
        let ty = read.ty.clone();
        let old = typed_expr(ExprKind::Old(Box::new(read.clone())), ty);
        binary(BinaryOp::Eq, read, old)
    };
    let state = &args[0];
    let Type::StateMap(key, value) = resolve_struct_type(&state.ty) else {
        if operation != SpecOp::Unchanged
            || !is_eq_comparable_type(&state.ty)
            || crate::secret::type_contains_secret(&state.ty)
        {
            return Err(ill_typed(
                "a frame requires comparable state, and exceptions require a StateMap",
            ));
        }
        return Ok(preserved(state.clone()));
    };
    if !is_eq_comparable_type(&key)
        || !is_eq_comparable_type(&value)
        || crate::secret::type_contains_secret(&key)
        || crate::secret::type_contains_secret(&value)
    {
        return Err(ill_typed("a map frame needs comparable keys and values"));
    }
    let name = "$frame_key".to_owned();
    let index = typed_expr(ExprKind::Ident(name.clone()), (*key).clone());
    let read = typed_expr(
        ExprKind::Call {
            target: CallTarget::Intrinsic(CompilerIntrinsic::StateMapGet),
            args: vec![state.clone(), index.clone()],
        },
        Type::Option(value),
    );
    let mut body = preserved(read);
    for exception in &args[1..] {
        if resolve_struct_type(&exception.ty) != resolve_struct_type(&key) {
            return Err(ill_typed(format!(
                "frame exception must have the map key type {}",
                type_help::quoted(&key)
            )));
        }
        let excluded = binary(BinaryOp::Eq, index.clone(), exception.clone());
        body = binary(BinaryOp::Or, excluded, body);
    }
    Ok(typed_expr(
        ExprKind::Quantified {
            universal: true,
            binders: vec![(name, *key)],
            body: Box::new(body),
        },
        Type::Bool,
    ))
}

/// Specification-only operation call.
pub(super) fn analyze_operation(
    context: &SemanticContext,
    operation: SpecOp,
    args: &[Expr],
    argument_names: Option<&[Option<String>]>,
    vars: &mut HashMap<String, Type>,
) -> Result<TypedExpr, SemanticError> {
    let name = operation.source_name();
    let position = require_specification_only(context, name)?;
    let (names, required) = operation_parameters(operation);
    let parameters = names
        .iter()
        .map(|name| (*name).to_owned())
        .collect::<Vec<_>>();
    let labels = operation_labels(operation, args, argument_names, &parameters)?;
    let plan = reorder_call_arguments(name, args, Some(&labels), false, &parameters, required, 0)?;
    let typed = plan
        .ordered
        .iter()
        .map(|argument| analyze_expr(context, argument, vars))
        .collect::<Result<Vec<_>, _>>()?;
    let check = |index: usize, expected: &Type| -> Result<(), SemanticError> {
        let Some(argument) = typed.get(index) else {
            return Ok(());
        };
        if resolve_struct_type(&argument.ty) == *expected {
            return Ok(());
        }
        if let Some(expression) = plan.ordered.get(index) {
            context.capture_expression_diagnostic(expression, None);
        }
        Err(ill_typed(format!(
            "`{}` of `{name}` must be `{}`, found {}",
            names[index],
            render_type_name(expected),
            type_help::quoted(&argument.ty)
        )))
    };
    let ty = match operation {
        SpecOp::Unchanged | SpecOp::UnchangedExcept => {
            if !position.has_entry_state()
                || context
                    .specification
                    .borrow()
                    .as_ref()
                    .is_some_and(|scope| scope.in_old)
            {
                return Err(misplaced(format!(
                    "`{name}` needs a current and an entry state"
                )));
            }
            if !is_state_handle_expr(context, &typed[0]) {
                return Err(ill_typed(format!(
                    "`{name}` requires a durable state binding"
                )));
            }
            return frame_condition(operation, &typed);
        }
        SpecOp::Implies => {
            check(0, &Type::Bool)?;
            check(1, &Type::Bool)?;
            Type::Bool
        }
        SpecOp::Sum => {
            let value = match resolve_struct_type(&typed[0].ty) {
                Type::StateMap(_, value) => Some(resolve_struct_type(&value)),
                _ => None,
            };
            let Some(value) =
                value.filter(|value| matches!(value, Type::Int | Type::Decimal | Type::Quantity))
            else {
                context.capture_expression_diagnostic(&plan.ordered[0], None);
                return Err(ill_typed(format!(
                    "`sum` takes a `StateMap` whose values are `int`, `decimal` or `quantity`, found {}",
                    type_help::quoted(&typed[0].ty)
                )));
            };
            value
        }
        SpecOp::LedgerBalance => {
            check(0, &Type::AccountId)?;
            check(1, &Type::AssetDefinitionId)?;
            check(2, &Type::DataSpaceId)?;
            Type::Quantity
        }
        SpecOp::SettlementBalance | SpecOp::SettlementSupply => {
            if position != SpecPosition::Ensures
                || context
                    .specification
                    .borrow()
                    .as_ref()
                    .is_some_and(|scope| scope.in_old)
            {
                return Err(misplaced(format!(
                    "`{name}` models an outcome in `ensures` only"
                )));
            }
            let first = if operation == SpecOp::SettlementBalance {
                check(0, &Type::AccountId)?;
                check(1, &Type::AccountId)?;
                2
            } else {
                0
            };
            check(first, &Type::AssetDefinitionId)?;
            check(first + 1, &Type::AssetDefinitionId)?;
            check(first + 2, &Type::Bool)?;
            check(first + 3, &Type::Quantity)?;
            Type::Quantity
        }
        SpecOp::LedgerTotalSupply => {
            check(0, &Type::AssetDefinitionId)?;
            Type::Quantity
        }
        SpecOp::LedgerNftOwner => {
            check(0, &Type::NftId)?;
            Type::AccountId
        }
    };
    if matches!(
        position,
        SpecPosition::StateInvariant | SpecPosition::Transition
    ) && !matches!(
        operation,
        SpecOp::Implies | SpecOp::Sum | SpecOp::Unchanged | SpecOp::UnchangedExcept
    ) {
        return Err(misplaced(format!(
            "an `invariant` declaration holds between invocations and may mention durable state and constants only; `{name}` describes the ledger, which changes outside this seiyaku"
        )));
    }
    Ok(typed_expr(
        ExprKind::Spec {
            op: operation,
            args: typed,
        },
        ty,
    ))
}

/// One node met while walking typed executable code.
pub(crate) enum Node<'a> {
    /// Expression evaluated by the function.
    Expression(&'a TypedExpr),
    /// Logical clause stated by the function.
    Clause(&'a TypedClause),
    /// Pattern introducing typed payload bindings.
    Pattern(&'a TypedSumPattern),
}
/// Visit every expression and every clause below `block` or `root` in unspecified order.
///
/// Clauses are reported without being entered.
fn walk<'a>(
    block: Option<&'a TypedBlock>,
    root: Option<&'a TypedExpr>,
    visit: &mut dyn FnMut(Node<'a>),
) {
    enum Work<'a> {
        Block(&'a TypedBlock),
        Statement(&'a TypedStatement),
        Expression(&'a TypedExpr),
    }
    let mut pending = Vec::new();
    pending.extend(block.map(Work::Block));
    pending.extend(root.map(Work::Expression));
    while let Some(work) = pending.pop() {
        match work {
            Work::Block(block) => {
                pending.extend(block.statements.iter().map(Work::Statement));
                pending.extend(block.tail.as_deref().map(Work::Expression));
            }
            Work::Statement(statement) => match statement {
                TypedStatement::Let { value, .. }
                | TypedStatement::Expr(value)
                | TypedStatement::Return(Some(value)) => pending.push(Work::Expression(value)),
                TypedStatement::Return(None) | TypedStatement::Break | TypedStatement::Continue => {
                }
                TypedStatement::Prove(clause) | TypedStatement::Ghost { value: clause, .. } => {
                    visit(Node::Clause(clause))
                }
                TypedStatement::If {
                    cond: value,
                    then_branch,
                    else_branch,
                }
                | TypedStatement::IfLet {
                    value,
                    then_branch,
                    else_branch,
                    ..
                } => {
                    if let TypedStatement::IfLet { pattern, .. } = statement {
                        visit(Node::Pattern(pattern));
                    }
                    pending.push(Work::Expression(value));
                    pending.push(Work::Block(then_branch));
                    pending.extend(else_branch.as_ref().map(Work::Block));
                }
                TypedStatement::While { cond, body } => {
                    pending.push(Work::Expression(cond));
                    pending.push(Work::Block(body));
                }
                TypedStatement::For {
                    init,
                    cond,
                    step,
                    invariants,
                    body,
                    ..
                } => {
                    for invariant in invariants {
                        visit(Node::Clause(invariant));
                    }
                    pending.extend(init.as_deref().map(Work::Statement));
                    pending.extend(cond.as_ref().map(Work::Expression));
                    pending.extend(step.as_deref().map(Work::Statement));
                    pending.push(Work::Block(body));
                }
                TypedStatement::ForEachMap {
                    map,
                    invariants,
                    body,
                    ..
                } => {
                    for invariant in invariants {
                        visit(Node::Clause(invariant));
                    }
                    pending.push(Work::Expression(map));
                    pending.push(Work::Block(body));
                }
                TypedStatement::MapSet { map, key, value } => {
                    pending.push(Work::Expression(map));
                    pending.push(Work::Expression(key));
                    pending.push(Work::Expression(value));
                }
            },
            Work::Expression(expression) => {
                visit(Node::Expression(expression));
                match expression.kind() {
                    ExprKind::Call { args, .. }
                    | ExprKind::NamedCall { args, .. }
                    | ExprKind::Tuple(args)
                    | ExprKind::List(args)
                    | ExprKind::JsonArray(args)
                    | ExprKind::Spec { args, .. } => {
                        pending.extend(args.iter().map(Work::Expression));
                    }
                    ExprKind::Binary { left, right, .. }
                    | ExprKind::Index {
                        target: left,
                        index: right,
                    } => {
                        pending.push(Work::Expression(left));
                        pending.push(Work::Expression(right));
                    }
                    ExprKind::Unary { expr, .. }
                    | ExprKind::NumericCast { expr }
                    | ExprKind::NumericTryCast { expr }
                    | ExprKind::OptionSome { value: expr }
                    | ExprKind::ResultOk { value: expr }
                    | ExprKind::ResultErr { error: expr }
                    | ExprKind::Propagate { value: expr }
                    | ExprKind::Member { object: expr, .. }
                    | ExprKind::Old(expr)
                    | ExprKind::Quantified { body: expr, .. } => {
                        pending.push(Work::Expression(expr));
                    }
                    ExprKind::Conditional {
                        cond,
                        then_expr,
                        else_expr,
                    } => {
                        pending.push(Work::Expression(cond));
                        pending.push(Work::Expression(then_expr));
                        pending.push(Work::Expression(else_expr));
                    }
                    ExprKind::If {
                        condition: value,
                        then_branch,
                        else_branch,
                    }
                    | ExprKind::IfLet {
                        value,
                        then_branch,
                        else_branch,
                        ..
                    } => {
                        if let ExprKind::IfLet { pattern, .. } = expression.kind() {
                            visit(Node::Pattern(pattern));
                        }
                        pending.push(Work::Expression(value));
                        pending.push(Work::Block(then_branch));
                        pending.push(Work::Block(else_branch));
                    }
                    ExprKind::Match { value, arms } => {
                        pending.push(Work::Expression(value));
                        for arm in arms {
                            visit(Node::Pattern(&arm.pattern));
                            pending.push(Work::Block(&arm.body));
                        }
                    }
                    ExprKind::ListComprehension {
                        expression,
                        source,
                        condition,
                        ..
                    } => {
                        pending.push(Work::Expression(expression));
                        pending.push(Work::Expression(source));
                        pending.extend(condition.as_deref().map(Work::Expression));
                    }
                    ExprKind::StructLiteral { fields, .. } | ExprKind::JsonObject(fields) => {
                        pending.extend(fields.iter().map(|(_, value)| Work::Expression(value)));
                    }
                    ExprKind::VariantCode(_)
                    | ExprKind::IntLiteral(_)
                    | ExprKind::DecimalLiteral { .. }
                    | ExprKind::OptionNone
                    | ExprKind::Bool(_)
                    | ExprKind::String(_)
                    | ExprKind::Bytes(_)
                    | ExprKind::SpecResult
                    | ExprKind::Ident(_) => {}
                }
            }
        }
    }
}
/// Visit each expression, pattern and clause in executable code. Clauses are opaque.
pub(crate) fn visit_body_nodes<'a>(body: &'a TypedBlock, visit: &mut dyn FnMut(Node<'a>)) {
    walk(Some(body), None, visit);
}
/// Visit `root` and every expression below it in unspecified order.
pub(crate) fn visit_expressions<'a>(root: &'a TypedExpr, visit: &mut dyn FnMut(&'a TypedExpr)) {
    walk(None, Some(root), &mut |node| {
        if let Node::Expression(expression) = node {
            visit(expression);
        }
    });
}
/// Every clause written in one function body, in source order.
pub(crate) fn body_clauses(body: &TypedBlock) -> Vec<&TypedClause> {
    let mut clauses = Vec::new();
    walk(Some(body), None, &mut |node| {
        if let Node::Clause(clause) = node {
            clauses.push(clause);
        }
    });
    clauses.sort_by_key(|clause| {
        clause
            .source
            .map(|source| (source.source, source.range.start))
    });
    clauses
}
/// Every clause of one function: contract clauses, then the clauses of its body.
fn function_clauses(function: &TypedFunction) -> impl Iterator<Item = &TypedClause> {
    function.spec.clauses().chain(body_clauses(&function.body))
}
/// Source functions called by the condition or error, with their first argument site.
fn clause_calls(
    context: &SemanticContext,
    clause: &TypedClause,
) -> IndexMap<String, Option<SourceRange>> {
    let mut calls = IndexMap::new();
    for (expression, source) in std::iter::once((&clause.condition, clause.source)).chain(
        clause
            .error
            .as_ref()
            .map(|error| (error, clause.error_source)),
    ) {
        let mut callees = IndexSet::new();
        collect_calls_in_expr(context, expression, &mut callees);
        for callee in callees {
            calls.entry(callee).or_insert(source);
        }
    }
    calls
}
/// Source functions called only by the specification of `function`.
pub(super) fn called_functions(
    context: &SemanticContext,
    function: &TypedFunction,
) -> IndexSet<String> {
    function_clauses(function)
        .flat_map(|clause| clause_calls(context, clause).into_keys())
        .collect()
}
/// Whether a function, or anything it calls, reads the invocation, the block or the ledger.
fn environment_reader<'a>(
    root: &'a TypedExpr,
    functions: &HashMap<&'a str, &'a TypedFunction>,
) -> Option<String> {
    let mut visited = HashSet::new();
    let mut blocks = Vec::new();
    let mut expression = Some(root);
    loop {
        let mut reader = None;
        let mut callees = Vec::new();
        walk(blocks.pop(), expression.take(), &mut |node| {
            let Node::Expression(expression) = node else {
                return;
            };
            let (ExprKind::Call { target, .. } | ExprKind::NamedCall { target, .. }) =
                expression.kind()
            else {
                return;
            };
            match target {
                CallTarget::User(name) => callees.push(name.as_str()),
                CallTarget::Contract(method) => {
                    reader.get_or_insert_with(|| method.descriptor().name.clone());
                }
                CallTarget::Builtin(builtin) if observes_environment(*builtin) => {
                    reader.get_or_insert_with(|| builtin.source_name().to_owned());
                }
                CallTarget::Builtin(_) | CallTarget::Intrinsic(_) => {}
            }
        });
        if reader.is_some() {
            return reader;
        }
        for callee in callees {
            if let Some(function) = functions.get(callee)
                && visited.insert(callee)
            {
                blocks.push(&function.body);
            }
        }
        if blocks.is_empty() {
            return None;
        }
    }
}
/// Check the whole-program rules of every specification: called functions are effect-free, and
/// seiyaku invariants depend on nothing outside durable state and constants.
pub(super) fn enforce(
    context: &SemanticContext,
    items: &[TypedItem],
    invariants: &[TypedInvariant],
) -> Result<(), SemanticFailures> {
    let summaries = context.function_summaries.borrow();
    let effects = std::cell::OnceCell::new();
    let mut failures = Vec::new();
    let mut check = |clause: &TypedClause, owner: &str, location: Option<SourceLocation>| {
        for (callee, source) in clause_calls(context, clause) {
            let Some(effect) = effects
                .get_or_init(|| compute_transitive_effects(&summaries))
                .get(&callee)
                .copied()
                .and_then(FunctionEffects::specification_violation)
            else {
                continue;
            };
            failures.push(SemanticFailure {
                error: impure(format!(
                    "the specification of `{owner}` calls `{callee}`, which performs {effect}. A specification may call effect-free functions only"
                )),
                location,
                diagnostic: source
                    .map(|source| crate::semantic_diagnostics::SemanticDiagnostic::at(source, None)),
            });
        }
    };
    let mut functions = HashMap::new();
    for TypedItem::Function(function) in items {
        if !invariants.is_empty() {
            functions.insert(function.name.as_str(), function);
        }
        // This rule can fail only at a user-function call. The complete summary
        // already covers the signature, proof statements, and loop invariants.
        if summaries
            .get(&function.name)
            .is_some_and(|summary| summary.specification_calls.is_empty())
        {
            continue;
        }
        for clause in function_clauses(function) {
            check(clause, &function.name, Some(function.location));
        }
    }
    for invariant in invariants {
        check(&invariant.clause, &invariant.name, None);
    }
    for invariant in invariants {
        if let Some(driver) = &invariant.progress_driver
            && !functions.get(driver.as_str()).is_some_and(|function| {
                function.modifiers.kind == FunctionKind::Kotoage
                    && !function.modifiers.is_test
                    && function.spec.verified
                    && function.param_types.is_empty()
            })
        {
            failures.push(SemanticFailure {
                error: misplaced(format!(
                    "progress `{}` requires `{driver}` to be a parameterless `#[verified] kotoage`",
                    invariant.name
                )),
                location: None,
                diagnostic: invariant.clause.source.map(|source| {
                    crate::semantic_diagnostics::SemanticDiagnostic::at(source, None)
                }),
            });
        }
        if let Some(reader) = environment_reader(&invariant.clause.condition, &functions) {
            failures.push(SemanticFailure {
                error: misplaced(format!(
                    "invariant `{}` depends on `{reader}`; an `invariant` declaration holds between invocations and may mention durable state and constants only",
                    invariant.name
                )),
                location: None,
                diagnostic: invariant
                    .clause
                    .source
                    .map(|source| crate::semantic_diagnostics::SemanticDiagnostic::at(source, None)),
            });
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(SemanticFailures { failures })
    }
}
