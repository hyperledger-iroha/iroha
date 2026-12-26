//! Verification reports (`iroha.proof_report.v1`).

use super::{
    builtins::renders_as_units,
    exec::{Machine, ObligationKind, Pending},
    value::Unsupported,
};
use crate::{
    ast::{FunctionKind, SourceUnitKind},
    diagnostic::{Diagnostic, DiagnosticBundle, DiagnosticPhase, SourceSpan},
    semantic::{TypedFunction, TypedItem, TypedProgram},
    source::SourceRange,
};
use kotodama_verify::rational::BigInt;
use kotodama_verify::{
    Verdict,
    kernel::{Certificate, Obligation},
    model::Model,
    rational::Rational,
    term::{Arena, MapNode, TermNode},
};
use norito::json::{self, Value};
use std::collections::BTreeMap;

/// Schema of the rendered report.
pub const PROOF_REPORT_SCHEMA: &str = "iroha.proof_report.v1";

/// Outcome of one obligation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ObligationStatus {
    /// The kernel accepted a certificate.
    Proved,
    /// A concrete counterexample was confirmed.
    Refuted,
    /// Neither a certificate nor a counterexample was found.
    Unknown,
    /// The source uses a construct the verifier does not model.
    Unsupported,
}

impl ObligationStatus {
    /// Stable spelling used in reports.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::Refuted => "refuted",
            Self::Unknown => "unknown",
            Self::Unsupported => "unsupported",
        }
    }

    /// Stable diagnostic code, if the status is a failure.
    #[must_use]
    pub const fn code(self) -> Option<&'static str> {
        match self {
            Self::Proved => None,
            Self::Refuted => Some("E_VERIFY_REFUTED"),
            Self::Unknown => Some("E_VERIFY_UNKNOWN"),
            Self::Unsupported => Some("E_VERIFY_UNSUPPORTED"),
        }
    }
}

/// Position in a source file, one-based.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePosition {
    /// Source file name.
    pub file: String,
    /// Line.
    pub line: usize,
    /// Column.
    pub column: usize,
    /// Exact range inside the compilation.
    pub range: SourceRange,
}

/// Size and identity of an accepted certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertificateSummary {
    /// Number of certificate nodes.
    pub nodes: usize,
    /// Iroha hash of the canonical rendering, in hexadecimal.
    pub digest: String,
}

/// One discharged or failed obligation.
#[derive(Clone, Debug)]
pub struct ObligationReport {
    /// Stable identity inside the report.
    pub id: String,
    /// Kind; `None` for an unsupported construct.
    pub kind: Option<ObligationKind>,
    /// Human-readable statement.
    pub title: String,
    /// Outcome.
    pub status: ObligationStatus,
    /// Where the obligation comes from.
    pub location: Option<SourcePosition>,
    /// Accepted certificate.
    pub certificate: Option<CertificateSummary>,
    /// Values of source names that refute the obligation.
    pub counterexample: Vec<(String, String)>,
    /// Why the obligation is not proved.
    pub detail: Option<String>,
    /// Rendered Lean theorem, when requested.
    pub lean: Option<String>,
}

/// Every obligation of one function.
#[derive(Clone, Debug)]
pub struct UnitReport {
    /// Function name.
    pub name: String,
    /// Function kind, `upgrade` for retained state without a hook, or `bytecode` for the
    /// comparison of one public function with its bytecode.
    pub kind: &'static str,
    /// Obligations in generation order.
    pub obligations: Vec<ObligationReport>,
}

impl UnitReport {
    pub(super) fn new(name: &str, kind: &'static str) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            obligations: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, obligation: ObligationReport) {
        self.obligations.push(obligation);
    }

    /// Whether every obligation is proved.
    pub(super) fn is_proved(&self) -> bool {
        self.obligations
            .iter()
            .all(|item| item.status == ObligationStatus::Proved)
    }
}

/// How much of the emitted bytecode was proved to implement its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BytecodeCoverage {
    /// Public functions whose bytecode implements their source.
    pub validated: usize,
    /// Public functions.
    pub total: usize,
}

impl BytecodeCoverage {
    /// Stable spelling used in reports: `checked` only when nothing is left out.
    #[must_use]
    pub const fn status(&self) -> &'static str {
        if self.validated == self.total {
            "checked"
        } else {
            "partial"
        }
    }
}

/// Feasibility of an ordinary, non-rollback return in the source model.
/// A model is evidence about the generated formula only, never a settlement guarantee.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReturnFeasibility {
    /// The entry was outside the source proof.
    NotChecked,
    /// A model satisfies a successful return path.
    Model,
    /// An ordinary return is impossible. An outer error may still be returned.
    RollbackOnly,
    /// No return, including an outer error, is possible.
    Unreachable,
    /// Analysis was incomplete or exhausted its budget.
    Unknown,
}

impl ReturnFeasibility {
    /// Stable JSON spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::NotChecked => "not_checked",
            Self::Model => "model",
            Self::RollbackOnly => "rollback_only",
            Self::Unreachable => "unreachable",
            Self::Unknown => "unknown",
        }
    }
}

/// Source coverage of one public function, including unannotated functions.
#[derive(Clone, Debug)]
pub struct EntryCoverage {
    /// Source name.
    pub name: String,
    /// Kind of public entry.
    pub kind: &'static str,
    /// Number of entry guards.
    pub requires: usize,
    /// Number of explicit postconditions.
    pub ensures: usize,
    /// Explicit postconditions other than Boolean literals and reflexive equality.
    pub nontrivial_ensures: usize,
    /// Number of invariants to be established on exit.
    pub invariants: usize,
    /// Number of two-state properties that apply to this ordinary transaction.
    pub transitions: usize,
    /// Whether implicit faults are checked.
    pub no_faults: bool,
    /// Whether this entry can return in the symbolic model.
    pub success: ReturnFeasibility,
}

/// Activation paths covered by the source invariant obligations.
/// The scope describes the attempted proof. Its verdict is reported separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvariantScope {
    /// The source declares no seiyaku invariants.
    None,
    /// Only the first deployment establishes the invariants.
    FreshOnly,
    /// Replacement must establish the invariants for arbitrary typed retained state.
    RetainedState,
    /// Replacement must establish the invariants through its migration hook.
    Kaizen,
}

impl InvariantScope {
    /// Stable spelling in the proof report.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::FreshOnly => "fresh_only",
            Self::RetainedState => "retained_state",
            Self::Kaizen => "kaizen",
        }
    }
}

/// Every obligation of one source unit.
#[derive(Clone, Debug)]
pub struct VerificationReport {
    /// Name of the verified source unit.
    pub subject: String,
    /// Scope of the invariant obligations for fresh deployment and upgrades.
    pub invariant_scope: InvariantScope,
    /// Whether this unit carries a source specification.
    pub specified: bool,
    /// Every public entry, including entries with no source obligations.
    pub entries: Vec<EntryCoverage>,
    /// Functions in declaration order.
    pub units: Vec<UnitReport>,
    /// Conditions outside the proofs.
    pub assumptions: Vec<String>,
    /// Comparison with the emitted bytecode, when it was requested.
    pub bytecode: Option<BytecodeCoverage>,
    /// Complete image supplied by the compiler session to the bytecode checker.
    /// Kept outside the default JSON report for opt-in byte-for-byte comparison.
    pub compared_artifact: Option<Vec<u8>>,
}

impl VerificationReport {
    pub(super) fn new(program: &TypedProgram, upgrade: bool) -> Self {
        let invariant_scope = if !program.invariants.iter().any(|i| !i.transition)
            || program.unit.kind != SourceUnitKind::Seiyaku
        {
            InvariantScope::None
        } else if program.items.iter().any(|TypedItem::Function(function)| {
            !function.modifiers.is_test && function.modifiers.kind == FunctionKind::Kaizen
        }) {
            InvariantScope::Kaizen
        } else if upgrade {
            InvariantScope::RetainedState
        } else {
            InvariantScope::FreshOnly
        };
        Self {
            subject: program.unit.name.clone(),
            invariant_scope,
            specified: super::is_specified(program),
            entries: super::production_functions(program)
                .filter(|f| f.modifiers.kind != FunctionKind::Private)
                .map(|f| EntryCoverage {
                    name: f.name.clone(),
                    kind: kind_name(f.modifiers.kind),
                    requires: f.spec.requires.len(),
                    ensures: f.spec.ensures.len(),
                    nontrivial_ensures: f
                        .spec
                        .ensures
                        .iter()
                        .filter(|clause| {
                            use crate::{ast::BinaryOp, semantic::ExprKind};
                            match clause.condition.kind() {
                                ExprKind::Bool(_) => false,
                                ExprKind::Binary {
                                    op: BinaryOp::Eq,
                                    left,
                                    right,
                                } => left != right,
                                _ => true,
                            }
                        })
                        .count(),
                    invariants: if f.modifiers.kind == FunctionKind::View {
                        0
                    } else {
                        program.invariants.iter().filter(|i| !i.transition).count()
                    },
                    transitions: if f.modifiers.kind == FunctionKind::Kotoage {
                        program.invariants.iter().filter(|i| i.transition).count()
                    } else {
                        0
                    },
                    no_faults: f.spec.verified,
                    success: ReturnFeasibility::NotChecked,
                })
                .collect(),
            units: Vec::new(),
            assumptions: Vec::new(),
            bytecode: None,
            compared_artifact: None,
        }
    }

    pub(super) fn push(&mut self, mut unit: UnitReport) {
        for (index, obligation) in unit.obligations.iter_mut().enumerate() {
            let kind = obligation.kind.map_or("unsupported", ObligationKind::name);
            obligation.id = format!("{}::{}/{kind}/{index}", self.subject, unit.name);
        }
        self.units.push(unit);
    }

    pub(super) fn note_assumptions(&mut self) {
        if self.invariant_scope == InvariantScope::FreshOnly {
            self.assumptions.push(
                "invariants cover fresh deployment only. For replacement, supply --upgrade-from \
                 to check retained state or define a kaizen that establishes the invariants"
                    .to_owned(),
            );
        }
        self.assumptions.push(
            "executable ledger reads use the invocation snapshot. Ledger postconditions project \
             queued principal effects conditional on successful settlement. Host authorization, \
             admission fees, network fees, triggers and final settlement need separate checks"
                .to_owned(),
        );
    }

    /// Conditions outside the comparison with bytecode.
    pub(super) fn note_bytecode(&mut self) {
        self.assumptions.push(
            "the bytecode comparison covers executions that do not run out of gas, memory, stack \
             or state size, and assumes that every durable scalar exists at the entries other than \
             `hajimari`"
                .to_owned(),
        );
    }

    /// All obligations with their functions.
    pub fn obligations(&self) -> impl Iterator<Item = (&UnitReport, &ObligationReport)> {
        self.units
            .iter()
            .flat_map(|unit| unit.obligations.iter().map(move |item| (unit, item)))
    }

    /// Number of obligations with the status.
    #[must_use]
    pub fn count(&self, status: ObligationStatus) -> usize {
        self.obligations()
            .filter(|(_, item)| item.status == status)
            .count()
    }

    /// Whether every obligation is proved.
    #[must_use]
    pub fn is_proved(&self) -> bool {
        self.specified
            && self.obligations().any(|(unit, _)| unit.kind != "bytecode")
            && self
                .obligations()
                .all(|(_, item)| item.status == ObligationStatus::Proved)
    }

    /// The checker that relates the bytecode to the source. It is listed even when it did not run.
    fn bytecode_checker(&self) -> Value {
        let status = self
            .bytecode
            .as_ref()
            .map_or("not_run", BytecodeCoverage::status);
        let mut checker = object([
            ("name", text("ivm-bytecode")),
            ("version", text("1")),
            ("status", text(status)),
        ]);
        if let (Value::Object(fields), Some(coverage)) = (&mut checker, &self.bytecode) {
            fields.insert(
                "functions".to_owned(),
                object([
                    ("validated", number(coverage.validated)),
                    ("total", number(coverage.total)),
                ]),
            );
        }
        checker
    }

    /// The `iroha.proof_report.v1` document.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let units = self.units.iter().map(UnitReport::to_json).collect();
        let entries = self
            .entries
            .iter()
            .map(|entry| {
                let checks = |bytecode| {
                    self.units
                        .iter()
                        .filter(|u| (u.kind == "bytecode") == bytecode && u.name == entry.name)
                        .map(|u| u.obligations.len())
                        .sum()
                };
                object([
                    ("name", text(&entry.name)),
                    ("kind", text(entry.kind)),
                    ("requires", number(entry.requires)),
                    ("ensures", number(entry.ensures)),
                    ("nontrivial_ensures", number(entry.nontrivial_ensures)),
                    ("invariants", number(entry.invariants)),
                    ("transitions", number(entry.transitions)),
                    ("implicit_faults", Value::Bool(entry.no_faults)),
                    ("success", text(entry.success.name())),
                    ("source_obligations", number(checks(false))),
                    ("bytecode_obligations", number(checks(true))),
                ])
            })
            .collect();
        let kernel = if self
            .obligations()
            .any(|(unit, item)| unit.kind != "bytecode" && item.certificate.is_some())
        {
            "checked"
        } else {
            "not_run"
        };
        let count = |status| json::to_value(&(self.count(status) as u64)).unwrap_or(Value::Null);
        object([
            ("schema", text(PROOF_REPORT_SCHEMA)),
            (
                "subject",
                object([
                    ("kind", text("seiyaku")),
                    ("name", text(&self.subject)),
                    ("invariant_scope", text(self.invariant_scope.name())),
                ]),
            ),
            (
                "checkers",
                Value::Array(vec![
                    object([
                        ("name", text("kotodama-kernel")),
                        ("version", text("1")),
                        ("status", text(kernel)),
                    ]),
                    self.bytecode_checker(),
                ]),
            ),
            (
                "totals",
                object([
                    ("proved", count(ObligationStatus::Proved)),
                    ("refuted", count(ObligationStatus::Refuted)),
                    ("unknown", count(ObligationStatus::Unknown)),
                    ("unsupported", count(ObligationStatus::Unsupported)),
                ]),
            ),
            ("specified", Value::Bool(self.specified)),
            ("proved", Value::Bool(self.is_proved())),
            ("entries", Value::Array(entries)),
            ("units", Value::Array(units)),
            (
                "assumptions",
                Value::Array(self.assumptions.iter().map(|item| text(item)).collect()),
            ),
        ])
    }
}

impl UnitReport {
    fn to_json(&self) -> Value {
        object([
            ("name", text(&self.name)),
            ("kind", text(self.kind)),
            (
                "obligations",
                Value::Array(
                    self.obligations
                        .iter()
                        .map(ObligationReport::to_json)
                        .collect(),
                ),
            ),
        ])
    }
}

impl ObligationReport {
    fn to_json(&self) -> Value {
        let location = self.location.as_ref().map_or(Value::Null, |location| {
            object([
                ("file", text(&location.file)),
                ("line", number(location.line)),
                ("column", number(location.column)),
            ])
        });
        let certificate = self
            .certificate
            .as_ref()
            .map_or(Value::Null, |certificate| {
                object([
                    ("nodes", number(certificate.nodes)),
                    ("digest", text(&certificate.digest)),
                ])
            });
        let counterexample = if self.counterexample.is_empty() {
            Value::Null
        } else {
            Value::Object(
                self.counterexample
                    .iter()
                    .map(|(name, value)| (name.clone(), text(value)))
                    .collect(),
            )
        };
        object([
            ("id", text(&self.id)),
            (
                "kind",
                text(self.kind.map_or("unsupported", ObligationKind::name)),
            ),
            ("status", text(self.status.name())),
            ("title", text(&self.title)),
            ("location", location),
            ("certificate", certificate),
            ("counterexample", counterexample),
            (
                "detail",
                self.detail
                    .as_ref()
                    .map_or(Value::Null, |detail| text(detail)),
            ),
        ])
    }
}

fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

fn number(value: usize) -> Value {
    json::to_value(&(value as u64)).unwrap_or(Value::Null)
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// Diagnostics for every obligation that is not proved.
pub(crate) fn diagnostics(
    program: &TypedProgram,
    report: &VerificationReport,
) -> Option<DiagnosticBundle> {
    let mut out = Vec::new();
    for (unit, obligation) in report.obligations() {
        let Some(code) = obligation.status.code() else {
            continue;
        };
        let span = obligation.location.as_ref().and_then(|location| {
            let file = program.source_files.get(&location.range.source)?;
            Some(SourceSpan::from_range(file, location.range.range))
        });
        let kind = obligation.kind.map_or("", ObligationKind::describe);
        let message = match obligation.status {
            ObligationStatus::Refuted => {
                format!(
                    "`{}`: {kind} does not hold: {}",
                    unit.name, obligation.title
                )
            }
            ObligationStatus::Unknown => {
                format!(
                    "`{}`: {kind} is not proved: {}",
                    unit.name, obligation.title
                )
            }
            _ => format!("`{}` cannot be verified: {}", unit.name, obligation.title),
        };
        let mut diagnostic = Diagnostic::error(code, DiagnosticPhase::Semantic, message, span);
        if !obligation.counterexample.is_empty() {
            let values = obligation
                .counterexample
                .iter()
                .map(|(name, value)| format!("{name} = {value}"))
                .collect::<Vec<_>>()
                .join(", ");
            diagnostic = diagnostic.with_help(format!("for example when {values}"));
        } else if let Some(detail) = &obligation.detail {
            diagnostic = diagnostic.with_help(detail.clone());
        }
        out.push(diagnostic);
    }
    if out.is_empty() {
        return None;
    }
    let mut bundle = DiagnosticBundle::new(out);
    for file in program.source_files.values() {
        bundle.capture_source(file);
    }
    Some(bundle)
}

pub(super) const fn kind_name(kind: FunctionKind) -> &'static str {
    match kind {
        FunctionKind::Private => "fn",
        FunctionKind::Kotoage => "kotoage",
        FunctionKind::Hajimari => "hajimari",
        FunctionKind::Kaizen => "kaizen",
        FunctionKind::View => "view",
    }
}

fn locate(program: &TypedProgram, range: Option<SourceRange>) -> Option<SourcePosition> {
    let range = range?;
    let file = program.source_files.get(&range.source)?;
    let position = file.line_column(range.range.start);
    Some(SourcePosition {
        file: file.name().to_owned(),
        line: position.line,
        column: position.column,
        range,
    })
}

pub(super) fn unsupported(reason: &Unsupported) -> ObligationReport {
    ObligationReport {
        id: String::new(),
        kind: None,
        title: reason.0.clone(),
        status: ObligationStatus::Unsupported,
        location: None,
        certificate: None,
        counterexample: Vec::new(),
        detail: None,
        lean: None,
    }
}

/// An obligation about the bytecode of one function, not yet discharged.
pub(super) fn bytecode(
    program: &TypedProgram,
    function: &TypedFunction,
    title: String,
) -> ObligationReport {
    ObligationReport {
        id: String::new(),
        kind: Some(ObligationKind::Bytecode),
        title,
        status: ObligationStatus::Unknown,
        location: locate(program, function.name_source),
        certificate: None,
        counterexample: Vec::new(),
        detail: None,
        lean: None,
    }
}

pub(super) fn summarize(
    program: &TypedProgram,
    machine: &Machine<'_>,
    pending: &Pending,
    verdict: Verdict,
    lean: Option<(String, Obligation, Certificate)>,
) -> ObligationReport {
    let mut report = ObligationReport {
        id: String::new(),
        kind: Some(pending.kind),
        title: pending.title.clone(),
        status: ObligationStatus::Unknown,
        location: locate(program, pending.source),
        certificate: None,
        counterexample: Vec::new(),
        detail: None,
        lean: lean.map(|(name, obligation, certificate)| {
            kotodama_verify::lean::export(&machine.arena, &name, &obligation, &certificate)
        }),
    };
    match verdict {
        Verdict::Proved(certificate) => {
            report.status = ObligationStatus::Proved;
            let rendered = format!("{certificate:?}");
            report.certificate = Some(CertificateSummary {
                nodes: certificate.nodes(),
                digest: hex::encode(iroha_crypto::Hash::new(rendered.as_bytes()).as_ref()),
            });
        }
        Verdict::Refuted(model) => {
            report.status = ObligationStatus::Refuted;
            report.counterexample = counterexample(&machine.arena, machine, &model);
        }
        Verdict::Unknown(reason) => {
            report.detail = Some(reason);
        }
    }
    report
}

/// Exact decimal rendering of a number of `10^-28` units.
fn render_units(value: &Rational) -> String {
    if !value.is_integer() {
        return value.to_string();
    }
    let negative = value.is_negative();
    let digits = if negative {
        (-value.numer()).to_string()
    } else {
        value.numer().to_string()
    };
    let padded = format!("{digits:0>29}");
    let (whole, fraction) = padded.split_at(padded.len() - 28);
    let fraction = fraction.trim_end_matches('0');
    let sign = if negative { "-" } else { "" };
    if fraction.is_empty() {
        format!("{sign}{whole}")
    } else {
        format!("{sign}{whole}.{fraction}")
    }
}

/// Values of source names in a model.
pub(super) fn counterexample(
    arena: &Arena,
    machine: &Machine<'_>,
    model: &Model,
) -> Vec<(String, String)> {
    let mut opaque: BTreeMap<BigInt, usize> = BTreeMap::new();
    let mut label = |value: &Rational| {
        let next = opaque.len() + 1;
        let index = *opaque.entry(value.numer().clone()).or_insert(next);
        format!("value #{index}")
    };
    let mut render = |kind: super::value::Leaf, value: &Rational| {
        use super::value::Leaf;
        match kind {
            Leaf::Bool => (if value.is_zero() { "false" } else { "true" }).to_owned(),
            Leaf::Opaque => label(value),
            Leaf::Int => value.to_string(),
            kind if renders_as_units(kind) => render_units(value),
            _ => value.to_string(),
        }
    };
    let source_name = |name: &str| name.split('!').next().unwrap_or(name).to_owned();
    let mut out = Vec::new();
    for (term, value) in &model.constants {
        if let TermNode::Var { name, .. } = arena.term(*term)
            && let Some(kind) = machine.fresh.kind(name)
        {
            out.push((source_name(name), render(kind, value)));
        }
    }
    for (map, contents) in &model.maps {
        if let MapNode::Var { name, .. } = arena.map(*map)
            && let Some(kind) = machine.fresh.kind(name)
        {
            let base = source_name(name);
            let base = base.strip_suffix(".0").unwrap_or(&base).to_owned();
            for (key, value) in &contents.entries {
                let key = key
                    .iter()
                    .map(|part| render(super::value::Leaf::Opaque, part))
                    .collect::<Vec<_>>()
                    .join(", ");
                let value = render(kind, value);
                out.push((format!("{base}[{key}]"), value));
            }
            if !contents.elsewhere.0.is_zero() {
                let value = render(kind, &contents.elsewhere.0);
                out.push((format!("{base}[other keys, in sum]"), value));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_render_as_exact_decimals() {
        let units = |text: &str| Rational::parse(text).expect("integer");
        assert_eq!(render_units(&units("0")), "0");
        assert_eq!(render_units(&units("10000000000000000000000000000")), "1");
        assert_eq!(render_units(&units("15000000000000000000000000000")), "1.5");
        assert_eq!(
            render_units(&units("-1")),
            "-0.0000000000000000000000000001"
        );
    }
}
