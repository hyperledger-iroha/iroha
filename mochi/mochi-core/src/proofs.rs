//! Proof reports (`iroha.proof_report.v1`) as the desktop reads, opens and produces them.
//!
//! One format carries both the verification of a Kotodama contract and the catalog of theorems
//! about the Iroha Special Instructions (`specs/kotodama_verification.md`, section 7). Parsing is
//! strict and bounded: every known member is type-checked, every count is limited, and a report
//! whose totals disagree with its own obligations is refused. Nothing here re-checks a proof; a
//! report is what some checker said, and [`ProofOrigin`] keeps who said it visible.

use kotodama_lang::linker::{ModuleBuildGraph, SourceLinkRequest};
use norito::json::{self, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::Read as _,
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};

/// Schema every report must name.
pub const PROOF_REPORT_SCHEMA: &str = "iroha.proof_report.v1";
/// File-name suffix of report files.
pub const PROOF_REPORT_SUFFIX: &str = ".proof.json";
/// Largest report accepted, in bytes.
pub const MAX_REPORT_BYTES: usize = 32 * 1024 * 1024;
/// Most units in one report.
pub const MAX_UNITS: usize = 16_384;
/// Most obligations in one report.
pub const MAX_OBLIGATIONS: usize = 65_536;
/// Longest statement, detail or counterexample value, in bytes.
pub const MAX_STATEMENT_BYTES: usize = 64 * 1024;
/// Longest name, identifier, path or digest, in bytes.
pub const MAX_NAME_BYTES: usize = 2 * 1024;
/// Most checkers, assumptions, axioms, handler anchors or counterexample values in one list.
pub const MAX_LIST: usize = 1_024;
/// Largest source file shown beside its obligations, in bytes.
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
/// Most distinct source files shown for one report.
const MAX_SOURCE_FILES: usize = 64;
/// Longest tool message kept from a failed run, in bytes.
const MAX_TOOL_MESSAGE_BYTES: usize = 8 * 1024;

/// The source of the guided local contract, included even in a standalone desktop bundle.
pub const SAMPLE_SOURCE: &str = include_str!("../../fixtures/proofs/MochiShop.ko");

/// A private, per-session copy of the example. Dropping it removes only its temporary directory.
pub struct SampleContract(tempfile::TempDir);

impl SampleContract {
    /// Stage the example outside the user's project, including any existing file with the same name.
    ///
    /// # Errors
    /// The temporary directory or the new source file could not be created.
    pub fn create() -> std::io::Result<Self> {
        use std::io::Write as _;
        let sample = Self(tempfile::Builder::new().prefix("mochi-shop-").tempdir()?);
        std::fs::File::create_new(sample.path())?.write_all(SAMPLE_SOURCE.as_bytes())?;
        Ok(sample)
    }

    /// Absolute path to the editable sample for this session.
    #[must_use]
    pub fn path(&self) -> PathBuf {
        self.0.path().join("MochiShop.ko")
    }
}

/// The instruction catalog this build ships.
const INSTRUCTION_CATALOG: &str = include_str!("../../../formal/lean/report.json");

/// Why a report was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProofReportError {
    /// The document is larger than [`MAX_REPORT_BYTES`].
    #[error("the report is larger than {MAX_REPORT_BYTES} bytes")]
    TooLarge,
    /// The document is not well-formed JSON within the parser's limits.
    #[error("the report is not well-formed JSON: {0}")]
    Json(String),
    /// The document names another schema.
    #[error("this is not an {PROOF_REPORT_SCHEMA} report (schema: {0})")]
    Schema(String),
    /// A member is missing, has the wrong type or exceeds its limit.
    #[error("{path}: expected {expected}")]
    Field {
        /// JSON path of the member.
        path: String,
        /// What the format requires there.
        expected: String,
    },
    /// A total does not match the obligations listed.
    #[error("the report claims {claimed} {status} obligations but lists {listed}")]
    Totals {
        /// The disagreeing status.
        status: ProofStatus,
        /// Stated total.
        claimed: u64,
        /// Obligations actually listed with this status.
        listed: u64,
    },
    /// The file could not be read.
    #[error("cannot read {path}: {reason}")]
    Read {
        /// File name shown to the developer.
        path: String,
        /// Operating-system reason.
        reason: String,
    },
}

type Parsed<T> = Result<T, ProofReportError>;

fn field(path: impl Into<String>, expected: impl Into<String>) -> ProofReportError {
    ProofReportError::Field {
        path: path.into(),
        expected: expected.into(),
    }
}

/// Outcome of one obligation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProofStatus {
    /// A checker accepted a proof.
    Proved,
    /// A concrete counterexample was confirmed.
    Refuted,
    /// Neither a proof nor a counterexample was found.
    Unknown,
    /// The source uses a construct the verifier does not model.
    Unsupported,
}

impl ProofStatus {
    /// Every status, in the order the desktop lists them.
    pub const ALL: [Self; 4] = [
        Self::Proved,
        Self::Refuted,
        Self::Unknown,
        Self::Unsupported,
    ];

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

    /// Whether the obligation still stands between the subject and its seal.
    #[must_use]
    pub const fn is_open(self) -> bool {
        !matches!(self, Self::Proved)
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.name() == text)
    }
}

impl fmt::Display for ProofStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// What a report is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubjectKind {
    /// One Kotodama source unit.
    Seiyaku,
    /// The catalog of Iroha Special Instructions.
    IsiCatalog,
}

/// The subject of a report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofSubject {
    /// Contract or catalog.
    pub kind: SubjectKind,
    /// Display name.
    pub name: String,
    /// Source file the report names.
    pub source: Option<String>,
    /// Digest of that source as the report states it.
    pub source_hash: Option<String>,
    /// Registered instructions, for a catalog.
    pub registered: Option<u64>,
    /// Registered instructions with a catalog entry, for a catalog.
    pub covered: Option<u64>,
}

/// Whether a checker examined the proofs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckerStatus {
    /// It accepted every obligation reported as proved.
    Checked,
    /// It examined a part of its subject, for example some functions of the bytecode.
    Partial,
    /// It did not run.
    NotRun,
    /// It ran and rejected something.
    Failed,
}

impl CheckerStatus {
    /// Short label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Checked => "checked",
            Self::Partial => "partial",
            Self::NotRun => "not run",
            Self::Failed => "failed",
        }
    }
}

/// One proof checker listed by a report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checker {
    /// Stable name, for example `kotodama-kernel` or `lean`.
    pub name: String,
    /// Version the report names.
    pub version: String,
    /// What it did.
    pub status: CheckerStatus,
}

impl Checker {
    /// Whether this checker relates the compiled bytecode to the source (Level 3).
    #[must_use]
    pub fn covers_bytecode(&self) -> bool {
        [
            "bytecode",
            "translation-validation",
            "translation_validation",
        ]
        .iter()
        .any(|part| self.name.contains(part))
    }
}

/// Number of obligations per status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProofTotals {
    /// Proved obligations.
    pub proved: usize,
    /// Refuted obligations.
    pub refuted: usize,
    /// Undecided obligations.
    pub unknown: usize,
    /// Obligations the verifier does not model.
    pub unsupported: usize,
}

impl ProofTotals {
    /// Obligations with one status.
    #[must_use]
    pub const fn of(&self, status: ProofStatus) -> usize {
        match status {
            ProofStatus::Proved => self.proved,
            ProofStatus::Refuted => self.refuted,
            ProofStatus::Unknown => self.unknown,
            ProofStatus::Unsupported => self.unsupported,
        }
    }

    /// All obligations.
    #[must_use]
    pub const fn all(&self) -> usize {
        self.proved + self.refuted + self.unknown + self.unsupported
    }

    /// Obligations that are not proved.
    #[must_use]
    pub const fn open(&self) -> usize {
        self.all() - self.proved
    }

    /// Count one more obligation.
    pub fn add(&mut self, status: ProofStatus) {
        match status {
            ProofStatus::Proved => self.proved += 1,
            ProofStatus::Refuted => self.refuted += 1,
            ProofStatus::Unknown => self.unknown += 1,
            ProofStatus::Unsupported => self.unsupported += 1,
        }
    }
}

/// A one-based source position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLocation {
    /// Source file as the report names it.
    pub file: String,
    /// Line, from 1.
    pub line: usize,
    /// Column in characters, from 1.
    pub column: usize,
}

impl fmt::Display for SourceLocation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}:{}", self.file, self.line, self.column)
    }
}

/// Size and identity of an accepted certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate {
    /// Iroha hash of the certificate in lowercase hexadecimal.
    pub digest: String,
    /// Number of certificate nodes.
    pub nodes: u64,
}

/// One obligation of a contract, or one theorem of the instruction catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Obligation {
    /// Obligation identity, or the theorem's full Lean name.
    pub id: String,
    /// What sort of obligation it is, for example `ensures` or `characterization`.
    pub kind: String,
    /// Outcome.
    pub status: ProofStatus,
    /// The statement.
    pub title: String,
    /// Where the source states it.
    pub location: Option<SourceLocation>,
    /// Accepted certificate; only a proved obligation has one.
    pub certificate: Option<Certificate>,
    /// Axioms the proof uses; `None` outside the catalog.
    pub axioms: Option<Vec<String>>,
    /// Values that make a refuted obligation false.
    pub counterexample: Vec<(String, String)>,
    /// Why the obligation is not proved.
    pub detail: Option<String>,
}

/// One function of a contract, or one instruction (or variant) of the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofUnit {
    /// Function name or instruction wire identifier.
    pub name: String,
    /// Function kind, or the instruction family.
    pub kind: String,
    /// Lean model of an instruction.
    pub model: Option<String>,
    /// Rust handler items the model was reviewed against.
    pub rust: Vec<String>,
    /// Obligations in report order.
    pub obligations: Vec<Obligation>,
}

impl ProofUnit {
    /// Obligations per status.
    #[must_use]
    pub fn totals(&self) -> ProofTotals {
        let mut totals = ProofTotals::default();
        for obligation in &self.obligations {
            totals.add(obligation.status);
        }
        totals
    }
}

/// A complete, internally consistent report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofReport {
    /// What the report is about.
    pub subject: ProofSubject,
    /// Whether the contract supplied a specification to prove.
    pub contract_specified: bool,
    /// Whether the contract verifier accepted the requested proof and release checks.
    pub contract_proved: bool,
    /// Checkers and what they did.
    pub checkers: Vec<Checker>,
    /// Obligations per status, counted from `units`.
    pub totals: ProofTotals,
    /// Functions or instructions.
    pub units: Vec<ProofUnit>,
    /// Conditions outside the proofs.
    pub assumptions: Vec<String>,
}

impl ProofReport {
    /// Parse one complete report. Members the format does not define are ignored.
    ///
    /// # Errors
    /// Oversized or malformed JSON, another schema, a wrongly typed or oversized member, evidence
    /// that contradicts its status, or totals that disagree with the obligations.
    pub fn parse(bytes: &[u8]) -> Result<Self, ProofReportError> {
        if bytes.len() > MAX_REPORT_BYTES {
            return Err(ProofReportError::TooLarge);
        }
        // Every obligation has at most a few dozen values; the typed limits below are tighter.
        let limits = json::JsonPreflightLimits::new(
            MAX_REPORT_BYTES,
            4 * 1024 * 1024,
            MAX_REPORT_BYTES,
            MAX_STATEMENT_BYTES,
            MAX_REPORT_BYTES,
            MAX_OBLIGATIONS,
            4 * 1024 * 1024,
            4 * 1024 * 1024,
            4 * 1024 * 1024,
            16,
        );
        json::preflight_slice(bytes, limits)
            .map_err(|error| ProofReportError::Json(error.to_string()))?;
        let document: Value =
            json::from_slice(bytes).map_err(|error| ProofReportError::Json(error.to_string()))?;
        Self::from_document(document)
    }

    /// Read one complete report from an already parsed document, as a library verifier returns it.
    ///
    /// # Errors
    /// The same as [`Self::parse`], except for malformed JSON.
    pub fn from_document(document: Value) -> Result<Self, ProofReportError> {
        let mut root = object(document, "report")?;
        match root.remove("schema") {
            Some(Value::String(schema)) if schema == PROOF_REPORT_SCHEMA => {}
            Some(Value::String(schema)) => {
                return Err(ProofReportError::Schema(clip(&schema, 120)));
            }
            _ => return Err(ProofReportError::Schema("missing".into())),
        }
        let subject = parse_subject(take(&mut root, "subject")?)?;
        let mut verdict = |name: &str| match root.remove(name) {
            Some(Value::Bool(value)) => Ok(value),
            None => Ok(false),
            Some(_) => Err(field(name, "a boolean")),
        };
        let specified = verdict("specified")?;
        let proved = verdict("proved")?;
        let contract_specified = subject.kind == SubjectKind::Seiyaku && specified;
        let contract_proved = contract_specified && proved;
        let mut checkers = Vec::new();
        for (index, value) in array(take(&mut root, "checkers")?, "checkers", MAX_LIST)?
            .into_iter()
            .enumerate()
        {
            checkers.push(parse_checker(value, &format!("checkers[{index}]"))?);
        }
        let mut units = Vec::new();
        let mut totals = ProofTotals::default();
        for (index, value) in array(take(&mut root, "units")?, "units", MAX_UNITS)?
            .into_iter()
            .enumerate()
        {
            let unit = parse_unit(value, &format!("units[{index}]"), subject.kind, &mut totals)?;
            units.push(unit);
        }
        check_totals(take(&mut root, "totals")?, &totals)?;
        let assumptions = strings(
            take(&mut root, "assumptions")?,
            "assumptions",
            MAX_STATEMENT_BYTES,
        )?;
        Ok(Self {
            subject,
            contract_specified,
            contract_proved,
            checkers,
            totals,
            units,
            assumptions,
        })
    }

    /// What prevents this report from being sealed. Source freshness is checked separately.
    #[must_use]
    pub fn seal_blocker(&self) -> Option<&'static str> {
        if self.totals.all() == 0 {
            return Some("No obligations");
        }
        if self.totals.open() > 0 {
            return Some("Open obligations");
        }
        if self.checkers.is_empty() {
            return Some("No checker listed");
        }
        if self
            .checkers
            .iter()
            .any(|checker| checker.status == CheckerStatus::Failed)
        {
            return Some("A checker failed");
        }
        if self.subject.kind == SubjectKind::Seiyaku {
            if !self
                .units
                .iter()
                .any(|unit| unit.kind != "bytecode" && !unit.obligations.is_empty())
            {
                return Some("No source obligations");
            }
            if !self.checkers.iter().any(|checker| {
                checker.name == "kotodama-kernel" && checker.status == CheckerStatus::Checked
            }) {
                return Some("Source kernel did not confirm the proof");
            }
            if !self.contract_specified {
                return Some("Missing contract specification");
            }
            if !self.contract_proved {
                return Some("No positive contract verdict");
            }
        }
        if !self
            .checkers
            .iter()
            .any(|checker| checker.status == CheckerStatus::Checked)
        {
            return Some("No completed check");
        }
        None
    }

    /// Whether every obligation was proved and the required checks accepted this report.
    #[must_use]
    pub fn is_sealed(&self) -> bool {
        self.seal_blocker().is_none()
    }

    /// Obligation at a unit and position, if it exists.
    #[must_use]
    pub fn obligation(&self, unit: usize, obligation: usize) -> Option<(&ProofUnit, &Obligation)> {
        let unit = self.units.get(unit)?;
        Some((unit, unit.obligations.get(obligation)?))
    }

    /// Distinct theorem names; instructions of one family share their family theorems.
    #[must_use]
    pub fn distinct_ids(&self) -> usize {
        self.units
            .iter()
            .flat_map(|unit| &unit.obligations)
            .map(|obligation| obligation.id.as_str())
            .collect::<BTreeSet<_>>()
            .len()
    }

    /// Groups of units in report order: instruction families, or the whole contract.
    #[must_use]
    pub fn groups(&self) -> Vec<(String, Vec<usize>)> {
        if self.subject.kind == SubjectKind::Seiyaku {
            return vec![(self.subject.name.clone(), (0..self.units.len()).collect())];
        }
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        let mut positions: BTreeMap<&str, usize> = BTreeMap::new();
        for (index, unit) in self.units.iter().enumerate() {
            let position = *positions.entry(unit.kind.as_str()).or_insert_with(|| {
                groups.push((unit.kind.clone(), Vec::new()));
                groups.len() - 1
            });
            groups[position].1.push(index);
        }
        groups
    }
}

fn clip(text: &str, limit: usize) -> String {
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if end == text.len() {
        text.to_owned()
    } else {
        format!("{}…", &text[..end])
    }
}

fn object(value: Value, path: &str) -> Parsed<Map> {
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(field(path, "an object")),
    }
}

fn take(map: &mut Map, key: &str) -> Parsed<Value> {
    map.remove(key).ok_or_else(|| field(key, "a value"))
}

fn member(map: &mut Map, key: &str, path: &str) -> Parsed<Value> {
    map.remove(key)
        .ok_or_else(|| field(format!("{path}.{key}"), "a value"))
}

/// A member that may be absent or `null`.
fn optional(map: &mut Map, key: &str) -> Option<Value> {
    map.remove(key).filter(|value| !value.is_null())
}

fn array(value: Value, path: &str, limit: usize) -> Parsed<Vec<Value>> {
    match value {
        Value::Array(items) if items.len() <= limit => Ok(items),
        Value::Array(_) => Err(field(path, format!("at most {limit} entries"))),
        _ => Err(field(path, "an array")),
    }
}

/// Text without control characters other than line breaks and tabs.
fn text(value: Value, path: &str, limit: usize) -> Parsed<String> {
    match value {
        Value::String(text) if text.len() > limit => {
            Err(field(path, format!("at most {limit} bytes of text")))
        }
        Value::String(text)
            if text
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\t')) =>
        {
            Err(field(path, "text without control characters"))
        }
        Value::String(text) => Ok(text),
        _ => Err(field(path, "text")),
    }
}

/// Nonempty single-line text.
fn name(value: Value, path: &str) -> Parsed<String> {
    let text = text(value, path, MAX_NAME_BYTES)?;
    if text.is_empty() || text.contains(['\n', '\t']) {
        return Err(field(path, "one line of text"));
    }
    Ok(text)
}

/// A short machine name such as `loop-entry`.
fn token(value: Value, path: &str) -> Parsed<String> {
    let text = name(value, path)?;
    if text.len() > 64
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
    {
        return Err(field(path, "a lowercase name"));
    }
    Ok(text)
}

fn count(value: &Value, path: &str) -> Parsed<u64> {
    value
        .as_u64()
        .ok_or_else(|| field(path, "a nonnegative integer"))
}

fn strings(value: Value, path: &str, limit: usize) -> Parsed<Vec<String>> {
    array(value, path, MAX_LIST)?
        .into_iter()
        .enumerate()
        .map(|(index, value)| text(value, &format!("{path}[{index}]"), limit))
        .collect()
}

fn parse_subject(value: Value) -> Parsed<ProofSubject> {
    let mut map = object(value, "subject")?;
    let kind = match name(member(&mut map, "kind", "subject")?, "subject.kind")?.as_str() {
        "seiyaku" => SubjectKind::Seiyaku,
        "isi_catalog" => SubjectKind::IsiCatalog,
        _ => return Err(field("subject.kind", "`seiyaku` or `isi_catalog`")),
    };
    let mut optional_name = |key: &str| {
        optional(&mut map, key)
            .map(|value| name(value, &format!("subject.{key}")))
            .transpose()
    };
    let source = optional_name("source")?;
    let source_hash = optional_name("source_hash")?;
    let display = optional_name("name")?.ok_or_else(|| field("subject.name", "text"))?;
    let mut optional_count = |key: &str| {
        optional(&mut map, key)
            .map(|value| count(&value, &format!("subject.{key}")))
            .transpose()
    };
    let registered = optional_count("registered")?;
    let covered = optional_count("covered")?;
    if let (Some(registered), Some(covered)) = (registered, covered)
        && covered > registered
    {
        return Err(field("subject.covered", "at most `registered`"));
    }
    Ok(ProofSubject {
        kind,
        name: display,
        source,
        source_hash,
        registered,
        covered,
    })
}

fn parse_checker(value: Value, path: &str) -> Parsed<Checker> {
    let mut map = object(value, path)?;
    let status = format!("{path}.status");
    Ok(Checker {
        name: name(member(&mut map, "name", path)?, &format!("{path}.name"))?,
        version: name(
            member(&mut map, "version", path)?,
            &format!("{path}.version"),
        )?,
        status: match name(member(&mut map, "status", path)?, &status)?.as_str() {
            "checked" => CheckerStatus::Checked,
            "partial" => CheckerStatus::Partial,
            "not_run" => CheckerStatus::NotRun,
            "failed" => CheckerStatus::Failed,
            _ => {
                return Err(field(status, "`checked`, `partial`, `not_run` or `failed`"));
            }
        },
    })
}

fn parse_unit(
    value: Value,
    path: &str,
    subject: SubjectKind,
    totals: &mut ProofTotals,
) -> Parsed<ProofUnit> {
    let mut map = object(value, path)?;
    let listed = format!("{path}.obligations");
    let mut obligations = Vec::new();
    let remaining = MAX_OBLIGATIONS.saturating_sub(totals.all());
    for (index, value) in array(member(&mut map, "obligations", path)?, &listed, remaining)?
        .into_iter()
        .enumerate()
    {
        let obligation = parse_obligation(value, &format!("{listed}[{index}]"), subject)?;
        totals.add(obligation.status);
        obligations.push(obligation);
    }
    let rust = optional(&mut map, "rust")
        .map(|value| strings(value, &format!("{path}.rust"), MAX_NAME_BYTES))
        .transpose()?
        .unwrap_or_default();
    Ok(ProofUnit {
        name: name(member(&mut map, "name", path)?, &format!("{path}.name"))?,
        kind: name(member(&mut map, "kind", path)?, &format!("{path}.kind"))?,
        model: optional(&mut map, "model")
            .map(|value| name(value, &format!("{path}.model")))
            .transpose()?,
        rust,
        obligations,
    })
}

fn parse_obligation(value: Value, path: &str, subject: SubjectKind) -> Parsed<Obligation> {
    let mut map = object(value, path)?;
    let at = |key: &str| format!("{path}.{key}");
    let status = name(member(&mut map, "status", path)?, &at("status"))?;
    let status = ProofStatus::parse(&status).ok_or_else(|| {
        field(
            at("status"),
            "`proved`, `refuted`, `unknown` or `unsupported`",
        )
    })?;
    let location = optional(&mut map, "location")
        .map(|value| parse_location(value, &at("location")))
        .transpose()?;
    let certificate = optional(&mut map, "certificate")
        .map(|value| parse_certificate(value, &at("certificate")))
        .transpose()?;
    if certificate.is_some() && status != ProofStatus::Proved {
        return Err(field(at("certificate"), "no certificate unless proved"));
    }
    let axioms = optional(&mut map, "axioms")
        .map(|value| strings(value, &at("axioms"), MAX_NAME_BYTES))
        .transpose()?;
    if subject == SubjectKind::IsiCatalog && status == ProofStatus::Proved && axioms.is_none() {
        return Err(field(at("axioms"), "the axioms of a proved theorem"));
    }
    let counterexample = optional(&mut map, "counterexample")
        .map(|value| parse_counterexample(value, &at("counterexample")))
        .transpose()?
        .unwrap_or_default();
    if !counterexample.is_empty() && status != ProofStatus::Refuted {
        return Err(field(
            at("counterexample"),
            "no counterexample unless refuted",
        ));
    }
    Ok(Obligation {
        id: name(member(&mut map, "id", path)?, &at("id"))?,
        kind: token(member(&mut map, "kind", path)?, &at("kind"))?,
        status,
        title: text(
            member(&mut map, "title", path)?,
            &at("title"),
            MAX_STATEMENT_BYTES,
        )?,
        location,
        certificate,
        axioms,
        counterexample,
        detail: optional(&mut map, "detail")
            .map(|value| text(value, &at("detail"), MAX_STATEMENT_BYTES))
            .transpose()?,
    })
}

fn parse_location(value: Value, path: &str) -> Parsed<SourceLocation> {
    let mut map = object(value, path)?;
    let mut position = |key: &str| {
        let at = format!("{path}.{key}");
        let value = count(&member(&mut map, key, path)?, &at)?;
        usize::try_from(value)
            .ok()
            .filter(|value| (1..=MAX_REPORT_BYTES).contains(value))
            .ok_or_else(|| field(at, "a one-based position"))
    };
    let line = position("line")?;
    let column = position("column")?;
    Ok(SourceLocation {
        file: name(member(&mut map, "file", path)?, &format!("{path}.file"))?,
        line,
        column,
    })
}

fn parse_certificate(value: Value, path: &str) -> Parsed<Certificate> {
    let mut map = object(value, path)?;
    let at = format!("{path}.digest");
    let digest = name(member(&mut map, "digest", path)?, &at)?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(field(at, "64 lowercase hexadecimal digits"));
    }
    Ok(Certificate {
        digest,
        nodes: count(&member(&mut map, "nodes", path)?, &format!("{path}.nodes"))?,
    })
}

fn parse_counterexample(value: Value, path: &str) -> Parsed<Vec<(String, String)>> {
    let map = object(value, path)?;
    if map.len() > MAX_LIST {
        return Err(field(path, format!("at most {MAX_LIST} values")));
    }
    map.into_iter()
        .map(|(key, value)| {
            let at = format!("{path}.{}", clip(&key, 80));
            let value = match value {
                Value::Number(_) | Value::Bool(_) => json::to_string(&value)
                    .map_err(|error| ProofReportError::Json(error.to_string()))?,
                value => text(value, &at, MAX_STATEMENT_BYTES)?,
            };
            Ok((name(Value::String(key), &at)?, value))
        })
        .collect()
}

fn check_totals(value: Value, counted: &ProofTotals) -> Parsed<()> {
    let mut map = object(value, "totals")?;
    for status in ProofStatus::ALL {
        let claimed = count(
            &member(&mut map, status.name(), "totals")?,
            &format!("totals.{status}"),
        )?;
        let listed = u64::try_from(counted.of(status)).unwrap_or(u64::MAX);
        if claimed != listed {
            return Err(ProofReportError::Totals {
                status,
                claimed,
                listed,
            });
        }
    }
    Ok(())
}

/// The theorems about the Iroha Special Instructions shipped with this build.
///
/// # Errors
/// The embedded catalog does not satisfy the report format.
pub fn instruction_catalog() -> Result<&'static ProofReport, &'static ProofReportError> {
    static CATALOG: OnceLock<Result<ProofReport, ProofReportError>> = OnceLock::new();
    CATALOG
        .get_or_init(|| ProofReport::parse(INSTRUCTION_CATALOG.as_bytes()))
        .as_ref()
}

/// Who produced a loaded report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProofOrigin {
    /// Embedded in this build.
    Bundled,
    /// Read from a file; its proofs were checked elsewhere, if at all.
    File(PathBuf),
    /// Produced here by proving this source.
    Verified(PathBuf),
}

/// A report with the source text its locations refer to, where that text is available.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedProof {
    /// The report.
    pub report: ProofReport,
    /// Where it came from.
    pub origin: ProofOrigin,
    /// Source text by the file name the report uses.
    pub sources: BTreeMap<String, String>,
    /// Canonical graph identity captured from the exact inputs passed to the local verifier.
    /// A report opened from disk cannot supply this identity.
    pub graph_fingerprint: Option<String>,
}

impl LoadedProof {
    /// The bundled instruction catalog.
    ///
    /// # Errors
    /// The embedded catalog does not satisfy the report format.
    pub fn bundled() -> Result<Self, ProofReportError> {
        Ok(Self {
            report: instruction_catalog().map_err(Clone::clone)?.clone(),
            origin: ProofOrigin::Bundled,
            sources: BTreeMap::new(),
            graph_fingerprint: None,
        })
    }

    /// Read a `*.proof.json` file and the sources it names beside it.
    ///
    /// # Errors
    /// An unreadable, oversized or malformed report.
    pub fn open(path: &Path) -> Result<Self, ProofReportError> {
        let bytes = read_bounded(path, MAX_REPORT_BYTES).map_err(|reason| match reason {
            ReadError::TooLarge => ProofReportError::TooLarge,
            ReadError::Failed(reason) => ProofReportError::Read {
                path: path.display().to_string(),
                reason,
            },
        })?;
        let report = ProofReport::parse(&bytes)?;
        let sources = load_sources(&report, path.parent().unwrap_or(Path::new("")), None);
        Ok(Self {
            report,
            origin: ProofOrigin::File(path.to_path_buf()),
            sources,
            graph_fingerprint: None,
        })
    }

    /// Present a local run in tests and design previews. Real runs retain the compiler's inputs.
    #[cfg(any(test, feature = "test"))]
    #[must_use]
    pub fn verified(report: ProofReport, source: &Path) -> Self {
        let base = source.parent().unwrap_or(Path::new(""));
        let sources = load_sources(&report, base, Some(source));
        Self {
            report,
            origin: ProofOrigin::Verified(source.to_path_buf()),
            sources,
            graph_fingerprint: None,
        }
    }

    /// Whether the main source at hand is the one this report was made from; `None` when the
    /// report names no digest or the source is not available.
    #[must_use]
    pub fn source_matches(&self) -> Option<bool> {
        let subject = &self.report.subject;
        let stated = subject.source_hash.as_deref()?;
        let text = match &subject.source {
            Some(source) => self.sources.get(source)?,
            None if self.sources.len() == 1 => self.sources.values().next()?,
            None => return None,
        };
        let digest = iroha_crypto::Hash::new(text.as_bytes()).to_string();
        Some(digest.eq_ignore_ascii_case(stated))
    }

    /// Short name of where the report came from.
    #[must_use]
    pub fn origin_label(&self) -> String {
        match &self.origin {
            ProofOrigin::Bundled => "bundled with this Mochi".to_owned(),
            ProofOrigin::File(path) | ProofOrigin::Verified(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
        }
    }
}

enum ReadError {
    TooLarge,
    Failed(String),
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, ReadError> {
    let failed = |error: std::io::Error| ReadError::Failed(error.to_string());
    let file = std::fs::File::open(path).map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(ReadError::Failed("not a regular file".into()));
    }
    let mut bytes = Vec::new();
    file.take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() > limit {
        return Err(ReadError::TooLarge);
    }
    Ok(bytes)
}

/// Whether a report's file name stays inside the report's own directory.
fn is_contained(name: &str) -> bool {
    !name.is_empty()
        && Path::new(name)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// Read the source files a report's locations name, as text beside the report. A file that is
/// missing, oversized, not UTF-8 or outside `base` is left out and the desktop says so.
fn load_sources(
    report: &ProofReport,
    base: &Path,
    verified: Option<&Path>,
) -> BTreeMap<String, String> {
    let names = report
        .units
        .iter()
        .flat_map(|unit| &unit.obligations)
        .filter_map(|obligation| obligation.location.as_ref())
        .map(|location| location.file.as_str())
        .chain(report.subject.source.as_deref())
        .collect::<BTreeSet<_>>();
    names
        .into_iter()
        .take(MAX_SOURCE_FILES)
        .filter_map(|name| {
            // The verified file itself is known exactly; its logical name may differ. A report
            // that names its main source by a longer path still stands beside it.
            let main = report.subject.source.as_deref() == Some(name);
            let path = match (verified, Path::new(name).file_name()) {
                (Some(source), Some(file)) if source.file_name() == Some(file) => {
                    source.to_path_buf()
                }
                _ if is_contained(name) && base.join(name).is_file() => base.join(name),
                (None, Some(file)) if main => base.join(file),
                _ => return None,
            };
            let bytes = read_bounded(&path, MAX_SOURCE_BYTES).ok()?;
            Some((name.to_owned(), String::from_utf8(bytes).ok()?))
        })
        .collect()
}

/// Why a verification run produced no report. An obligation that is not proved is not an error;
/// it is part of the report.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProofRunError {
    /// Proving is not available here.
    #[error("{0}")]
    Unavailable(String),
    /// The source cannot be read or does not check.
    #[error("{0}")]
    Failed(String),
    /// The verifier produced a report this build does not accept.
    #[error("the verifier produced a report Mochi cannot read: {0}")]
    Report(#[from] ProofReportError),
}

/// Proves every obligation of one Kotodama source.
pub trait ProofRunner: Send + Sync {
    /// Discharge every obligation of `source` and return the complete report. Called off the UI
    /// thread; a superseded run's result is discarded by its caller.
    ///
    /// # Errors
    /// No toolchain, a source that does not compile, or an unreadable report.
    fn verify(&self, source: &Path) -> Result<LoadedProof, ProofRunError>;
}

/// Proves in-process with the proof kernel of the Kotodama compiler Mochi is built with.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeRunner;

fn diagnostics(error: kotodama_lang::driver::BuildError) -> ProofRunError {
    let message = match error.into_diagnostics() {
        Ok(diagnostics) => diagnostics.render_human(),
        Err(error) => error.to_string(),
    };
    ProofRunError::Failed(clip(&message, MAX_TOOL_MESSAGE_BYTES))
}

fn local_graph(source: &Path) -> Result<(SourceLinkRequest, String), ProofRunError> {
    let root = source
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let graph =
        kotodama_lang::driver::discover_source_link_request(source, root, Vec::new(), Vec::new())
            .map_err(diagnostics)?;
    let fingerprint = ModuleBuildGraph::fingerprint(&graph)
        .map_err(|error| ProofRunError::Failed(clip(&error.to_string(), MAX_TOOL_MESSAGE_BYTES)))?;
    Ok((graph, fingerprint.to_string()))
}

/// Compare a fresh compiler discovery of the root, companions and artifacts to a proved graph.
/// Runs on a worker because discovery reads the source files.
///
/// # Errors
/// A missing input or an invalid source graph prevents the comparison.
pub fn source_graph_matches(source: &Path, fingerprint: &str) -> Result<bool, ProofRunError> {
    local_graph(source).map(|(_, current)| current == fingerprint)
}

impl ProofRunner for NativeRunner {
    fn verify(&self, source: &Path) -> Result<LoadedProof, ProofRunError> {
        let (graph, fingerprint) = local_graph(source)?;
        // Preserve the input snapshot. Reopening a file after a long proof could show different
        // text beneath the verdict, including a changed companion whose root still matches.
        let source_hash = iroha_crypto::Hash::new(graph.root.source.as_bytes()).to_string();
        let source_name = graph.root.source_name.clone();
        let sources = std::iter::once(&graph.root)
            .chain(&graph.sources)
            .filter(|unit| unit.source.len() <= MAX_SOURCE_BYTES)
            .take(MAX_SOURCE_FILES)
            .map(|unit| (unit.source_name.clone(), unit.source.clone()))
            .collect::<BTreeMap<_, _>>();
        let driver = kotodama_lang::driver::BuildDriver::new(
            kotodama_lang::session::CompilerSession::default(),
            "mochi-proofs",
        );
        let report = driver
            .verify_project(
                graph,
                &kotodama_lang::verify::VerificationOptions::default(),
            )
            .map_err(diagnostics)?;
        let mut document = report.to_json();
        if let Value::Object(fields) = &mut document
            && let Some(Value::Object(subject)) = fields.get_mut("subject")
        {
            subject.insert("source".to_owned(), Value::String(source_name));
            subject.insert("source_hash".to_owned(), Value::String(source_hash));
        }
        Ok(LoadedProof {
            report: ProofReport::from_document(document)?,
            origin: ProofOrigin::Verified(source.to_path_buf()),
            sources,
            graph_fingerprint: Some(fingerprint),
        })
    }
}

/// Whether a file name is one the Proofs view opens as a report.
#[must_use]
pub fn is_proof_report(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(PROOF_REPORT_SUFFIX) && name != PROOF_REPORT_SUFFIX)
}

/// Whether a file name is a Kotodama source.
#[must_use]
pub fn is_kotodama_source(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "ko")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVINGS: &str = include_str!("../../fixtures/proofs/savings.proof.json");
    const AUCTION: &str = include_str!("../../fixtures/proofs/auction.proof.json");

    fn fixtures() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../fixtures/proofs")
    }

    fn parse(text: &str) -> Result<ProofReport, ProofReportError> {
        ProofReport::parse(text.as_bytes())
    }

    /// Replace one occurrence and expect the named member to be refused.
    fn refused(text: &str, old: &str, new: &str) -> ProofReportError {
        assert!(text.contains(old), "fixture holds {old}");
        parse(&text.replacen(old, new, 1)).expect_err(new)
    }

    #[test]
    fn translation_checks_alone_do_not_seal_an_unspecified_contract() {
        let mut report = parse(SAVINGS).unwrap();
        for unit in &mut report.units {
            unit.kind = "bytecode".to_owned();
        }
        assert!(!report.is_sealed());
    }

    #[test]
    fn contract_seal_requires_the_verdict_and_source_checker() {
        for name in ["proved", "specified"] {
            let key = format!(r#""{name}": true"#);
            assert!(SAVINGS.contains(&key));
            let failed = SAVINGS.replacen(&key, &format!(r#""{name}": false"#), 1);
            assert!(!parse(&failed).unwrap().is_sealed());
            assert!(
                refused(SAVINGS, &key, &format!(r#""{name}": 1"#))
                    .to_string()
                    .contains(name)
            );
        }
        let mut report = parse(SAVINGS).unwrap();
        report.checkers[0].status = CheckerStatus::NotRun;
        report.checkers[1].status = CheckerStatus::Checked;
        assert!(!report.is_sealed());
    }

    // The fixtures are unedited reports of `koto verify` about the sources beside them.
    #[test]
    fn fixtures_parse_with_consistent_totals() {
        let savings = parse(SAVINGS).unwrap();
        assert_eq!(savings.subject.kind, SubjectKind::Seiyaku);
        assert_eq!(savings.subject.name, "Savings");
        assert_eq!((savings.totals.proved, savings.totals.open()), (14, 0));
        assert!(savings.is_sealed());
        let deposit = &savings.units[1];
        assert_eq!(
            (deposit.name.as_str(), deposit.kind.as_str()),
            ("deposit", "kotoage")
        );
        let invariant = &deposit.obligations[2];
        assert_eq!(invariant.kind, "invariant");
        assert_eq!(
            invariant.location.as_ref().unwrap().to_string(),
            "savings.ko:11:22"
        );
        let certificate = invariant.certificate.as_ref().unwrap();
        assert!(certificate.nodes > 1);
        assert_eq!(certificate.digest.len(), 64);
        assert_eq!(savings.checkers[1].status, CheckerStatus::NotRun);

        let auction = parse(AUCTION).unwrap();
        assert!(!auction.is_sealed());
        assert_eq!(auction.totals.all(), 21);
        for (status, expected) in ProofStatus::ALL.into_iter().zip([17, 2, 1, 1]) {
            assert_eq!(auction.totals.of(status), expected, "{status}");
            assert_eq!(status.is_open(), status != ProofStatus::Proved);
        }
        let (_, refuted) = auction.obligation(1, 2).unwrap();
        assert_eq!(refuted.status, ProofStatus::Refuted);
        assert!(
            refuted
                .counterexample
                .contains(&("closed".into(), "false".into()))
        );
        assert!(refuted.certificate.is_none());
        let (_, unsupported) = auction.obligation(6, 0).unwrap();
        assert_eq!(unsupported.kind, "unsupported");
        assert!(unsupported.location.is_none());
        assert_eq!(auction.units[1].totals().open(), 1);
        assert_eq!(auction.groups().len(), 1);
        assert!(auction.obligation(1, 99).is_none());
        assert!(auction.obligation(99, 0).is_none());
        assert_eq!(auction.distinct_ids(), 21);
    }

    #[test]
    fn the_bundled_catalog_satisfies_the_format() {
        let catalog = instruction_catalog().unwrap();
        assert_eq!(catalog.subject.kind, SubjectKind::IsiCatalog);
        let proof = LoadedProof::bundled().unwrap();
        assert_eq!(proof.origin, ProofOrigin::Bundled);
        assert_eq!(proof.source_matches(), None);
        assert_eq!(proof.origin_label(), "bundled with this Mochi");
    }

    #[test]
    fn catalog_units_group_by_family_and_share_theorems() {
        let catalog = r#"{"schema":"iroha.proof_report.v1",
            "subject":{"kind":"isi_catalog","name":"Iroha Special Instructions","registered":3,"covered":2},
            "checkers":[{"name":"lean","version":"4.30.0","status":"checked"}],
            "totals":{"proved":3,"refuted":0,"unknown":0,"unsupported":0},
            "units":[
              {"name":"iroha.a","kind":"Asset","model":"M.exec","rust":["p.rs::impl X"],"obligations":[
                {"id":"T.shared","kind":"invariant","status":"proved","title":"∀ s","location":null,"axioms":["propext"],"counterexample":null,"detail":null}]},
              {"name":"iroha.l","kind":"Kernel","obligations":[]},
              {"name":"iroha.b","kind":"Asset","obligations":[
                {"id":"T.shared","kind":"invariant","status":"proved","title":"∀ s","axioms":[]},
                {"id":"T.own","kind":"characterization","status":"proved","title":"∀ t","axioms":[]}]}],
            "assumptions":["models"]}"#;
        let report = parse(catalog).unwrap();
        assert_eq!(
            report.groups(),
            [
                ("Asset".to_owned(), vec![0, 2]),
                ("Kernel".to_owned(), vec![1])
            ]
        );
        assert_eq!(report.distinct_ids(), 2);
        assert_eq!(report.units[0].model.as_deref(), Some("M.exec"));
        assert_eq!(report.units[0].rust, ["p.rs::impl X"]);
        assert_eq!(report.subject.covered, Some(2));
        assert!(report.is_sealed());
        let error = refused(catalog, r#","axioms":["propext"]"#, "");
        assert!(error.to_string().contains("axioms"), "{error}");
        let error = refused(catalog, r#""covered":2"#, r#""covered":4"#);
        assert!(error.to_string().contains("covered"), "{error}");
        // Without a checker the claims stand, but nothing is sealed.
        let unchecked = catalog.replace(r#""status":"checked""#, r#""status":"not_run""#);
        assert!(!parse(&unchecked).unwrap().is_sealed());
        let failed = catalog.replace(r#""status":"checked""#, r#""status":"failed""#);
        assert!(!parse(&failed).unwrap().is_sealed());
    }

    #[test]
    fn unknown_members_are_ignored_and_known_ones_are_checked() {
        let extended = SAVINGS.replacen(
            "\"schema\"",
            "\"future\": {\"deep\": [1, null]}, \"schema\"",
            1,
        );
        assert_eq!(parse(&extended).unwrap(), parse(SAVINGS).unwrap());
        for (old, new, expected) in [
            ("iroha.proof_report.v1", "iroha.proof_report.v2", "schema"),
            ("\"seiyaku\"", "\"contract\"", "subject.kind"),
            ("\"proved\": 14", "\"proved\": 15", "claims 15 proved"),
            ("\"refuted\": 0", "\"refuted\": \"0\"", "totals.refuted"),
            ("\"status\": \"proved\"", "\"status\": \"true\"", "status"),
            (
                "\"kind\": \"invariant\"",
                "\"kind\": \"In variant\"",
                "kind",
            ),
            ("\"nodes\": 1", "\"nodes\": -1", "nodes"),
            ("\"digest\": \"", "\"digest\": \"Z", "digest"),
            ("\"digest\"", "\"md5\"", "certificate.digest"),
            ("\"line\": 11", "\"line\": 0", "location.line"),
            ("\"column\": 22", "\"column\": null", "location.column"),
            (
                "\"status\": \"checked\"",
                "\"status\": \"yes\"",
                "checkers[0].status",
            ),
            ("\"units\"", "\"unitz\"", "units"),
            ("\"assumptions\"", "\"assumed\"", "assumptions"),
            ("sum(balances) == total", "sum\\u0007", "title"),
        ] {
            let error = refused(SAVINGS, old, new).to_string();
            assert!(error.contains(expected), "{new}: {error}");
        }
    }

    #[test]
    fn evidence_must_agree_with_the_status() {
        let error = refused(
            SAVINGS,
            "\"counterexample\": null",
            "\"counterexample\": {\"x\": \"1\"}",
        );
        assert!(error.to_string().contains("counterexample"), "{error}");
        let error = refused(
            AUCTION,
            "\"certificate\": null",
            &format!(
                "\"certificate\": {{\"digest\": \"{}\", \"nodes\": 1}}",
                "0".repeat(64)
            ),
        );
        assert!(error.to_string().contains("certificate"), "{error}");
    }

    #[test]
    fn counterexamples_take_scalar_values_only() {
        let scalars = AUCTION.replacen(
            "\"closed\": \"false\"",
            "\"amount\": 8, \"closed\": true",
            1,
        );
        // The genuine value of the replaced name would be a duplicate.
        let scalars = scalars.replacen("\"amount\": \"0.0", "\"bid\": \"0.0", 1);
        let report = parse(&scalars).unwrap();
        let values = &report.units[1].obligations[2].counterexample;
        assert!(values.contains(&("amount".into(), "8".into())));
        assert!(values.contains(&("closed".into(), "true".into())));
        let error = refused(AUCTION, "\"closed\": \"false\"", "\"closed\": [false]");
        assert!(
            error.to_string().contains("counterexample.closed"),
            "{error}"
        );
    }

    #[test]
    fn malformed_duplicated_and_oversized_documents_are_refused() {
        for text in ["", "{", "[]", "null", "\"x\"", "{}"] {
            assert!(parse(text).is_err(), "{text}");
        }
        let duplicate = SAVINGS.replacen("\"schema\"", "\"schema\": \"x\", \"schema\"", 1);
        assert!(matches!(parse(&duplicate), Err(ProofReportError::Json(_))));
        let deep = format!("{}{}", "[".repeat(64), "]".repeat(64));
        assert!(matches!(parse(&deep), Err(ProofReportError::Json(_))));
        assert_eq!(
            ProofReport::parse(&vec![b' '; MAX_REPORT_BYTES + 1]),
            Err(ProofReportError::TooLarge)
        );
        let long = "x".repeat(MAX_NAME_BYTES + 1);
        let error = refused(SAVINGS, "\"Savings\"", &format!("\"{long}\""));
        assert!(error.to_string().contains("subject.name"), "{error}");
        assert!(clip(&"ｱ".repeat(40), 10).ends_with('…'));
    }

    #[test]
    fn opened_reports_carry_the_sources_beside_them() {
        let proof = LoadedProof::open(&fixtures().join("savings.proof.json")).unwrap();
        assert_eq!(proof.sources.keys().collect::<Vec<_>>(), ["savings.ko"]);
        assert_eq!(proof.source_matches(), Some(true));
        assert!(matches!(proof.origin, ProofOrigin::File(_)));
        assert_eq!(proof.origin_label(), "savings.proof.json");

        let temporary = tempfile::tempdir().unwrap();
        let copy = temporary.path().join("copy.proof.json");
        std::fs::write(&copy, SAVINGS).unwrap();
        let lonely = LoadedProof::open(&copy).unwrap();
        assert!(lonely.sources.is_empty());
        assert_eq!(lonely.source_matches(), None);
        std::fs::write(temporary.path().join("savings.ko"), "seiyaku Savings {}").unwrap();
        assert_eq!(
            LoadedProof::open(&copy).unwrap().source_matches(),
            Some(false)
        );

        // A report never reaches outside its own directory.
        let escaping = SAVINGS.replace("\"savings.ko\"", "\"../savings.ko\"");
        let nested = temporary.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        let path = nested.join("x.proof.json");
        std::fs::write(&path, escaping).unwrap();
        assert!(LoadedProof::open(&path).unwrap().sources.is_empty());
        for name in ["", "/etc/hosts", "../x", "a/../x", "./x"] {
            assert!(!is_contained(name), "{name}");
        }
        assert!(is_contained("contracts/savings.ko"));
    }

    #[test]
    fn unreadable_reports_name_their_file() {
        let temporary = tempfile::tempdir().unwrap();
        let missing = temporary.path().join("missing.proof.json");
        let error = LoadedProof::open(&missing).unwrap_err().to_string();
        assert!(error.contains("missing.proof.json"), "{error}");
        let error = LoadedProof::open(temporary.path()).unwrap_err().to_string();
        assert!(
            error.contains("regular file") || error.contains("cannot read"),
            "{error}"
        );
    }

    #[test]
    fn verified_reports_show_the_exact_source_that_was_proved() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("auction.ko");
        std::fs::copy(fixtures().join("auction.ko"), &source).unwrap();
        let proof = LoadedProof::verified(parse(AUCTION).unwrap(), &source);
        assert_eq!(proof.origin, ProofOrigin::Verified(source));
        assert_eq!(proof.source_matches(), Some(true));
        assert_eq!(proof.origin_label(), "auction.ko");
        // A toolchain may name the source by the path it was given.
        let mut report = parse(AUCTION).unwrap();
        report.subject.source = Some("/somewhere/else/auction.ko".into());
        let proof = LoadedProof::verified(report, &temporary.path().join("auction.ko"));
        assert_eq!(proof.source_matches(), Some(true));
    }

    #[test]
    fn the_native_runner_proves_and_refutes_in_process() {
        let proved = NativeRunner.verify(&fixtures().join("savings.ko")).unwrap();
        assert!(proved.report.totals.proved > 0);
        assert_eq!(proved.report.totals.refuted, 0);
        let open = NativeRunner.verify(&fixtures().join("auction.ko")).unwrap();
        assert!(open.report.totals.refuted > 0);
    }

    #[test]
    fn unsealed_reports_explain_which_required_evidence_is_missing() {
        let mut report = parse(SAVINGS).unwrap();
        assert_eq!(report.seal_blocker(), None);
        report.contract_proved = false;
        assert_eq!(report.seal_blocker(), Some("No positive contract verdict"));
        report.contract_specified = false;
        assert_eq!(
            report.seal_blocker(),
            Some("Missing contract specification")
        );
        report.checkers[0].status = CheckerStatus::Failed;
        assert_eq!(report.seal_blocker(), Some("A checker failed"));
        report.checkers[0].status = CheckerStatus::NotRun;
        assert_eq!(
            report.seal_blocker(),
            Some("Source kernel did not confirm the proof")
        );
        report.checkers.clear();
        assert_eq!(report.seal_blocker(), Some("No checker listed"));
        assert_eq!(
            parse(AUCTION).unwrap().seal_blocker(),
            Some("Open obligations")
        );
    }

    #[test]
    fn a_companion_edit_changes_the_graph_without_changing_the_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("shop.ko");
        let companion = temp.path().join("price.ko");
        std::fs::write(&root, r#"seiyaku Shop { include "price.ko"; }"#).unwrap();
        std::fs::write(
            &companion,
            "view fn price() authorize(anyone) -> int { return 10; }",
        )
        .unwrap();
        let (_, fingerprint) = local_graph(&root).unwrap();
        assert!(source_graph_matches(&root, &fingerprint).unwrap());
        std::fs::write(
            &companion,
            "view fn price() authorize(anyone) -> int { return 20; }",
        )
        .unwrap();
        assert!(!source_graph_matches(&root, &fingerprint).unwrap());
    }

    #[test]
    fn sample_compiles_and_proves_from_an_isolated_snapshot() {
        let sample = SampleContract::create().unwrap();
        let path = sample.path();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SAMPLE_SOURCE);
        let proof = NativeRunner.verify(&path).unwrap();
        assert!(proof.report.is_sealed(), "{:?}", proof.report);
        for name in ["hajimari", "quote"] {
            let unit = proof
                .report
                .units
                .iter()
                .find(|unit| unit.name == name)
                .unwrap();
            assert!(unit.totals().proved > 0);
            let source = &unit.obligations[0].location.as_ref().unwrap().file;
            assert_eq!(proof.sources[source], SAMPLE_SOURCE);
        }
        assert!(
            !kotodama_lang::compiler::Compiler::new()
                .compile_file(&path)
                .unwrap()
                .is_empty()
        );
        let fingerprint = proof.graph_fingerprint.as_ref().unwrap();
        assert!(source_graph_matches(&path, fingerprint).unwrap());
        std::fs::write(&path, SAMPLE_SOURCE.replace("* 10", "* 12")).unwrap();
        assert!(!source_graph_matches(&path, fingerprint).unwrap());
        assert_eq!(
            proof.source_matches(),
            Some(true),
            "excerpt retains the original snapshot"
        );
        let other = SampleContract::create().unwrap();
        assert_ne!(other.path(), path);
        assert_ne!(std::fs::read_to_string(&path).unwrap(), SAMPLE_SOURCE);
        drop(sample);
        assert!(!path.exists());
        assert!(source_graph_matches(&path, fingerprint).is_err());
    }

    #[test]
    fn a_source_that_does_not_check_reports_its_diagnostics() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("broken.ko");
        std::fs::write(&source, "seiyaku Broken { state Nothing value; }").unwrap();
        assert!(matches!(
            NativeRunner.verify(&source),
            Err(ProofRunError::Failed(text)) if text.contains("error")
        ));
        assert!(matches!(
            NativeRunner.verify(&temporary.path().join("absent.ko")),
            Err(ProofRunError::Failed(_))
        ));
    }

    #[test]
    fn file_names_decide_what_the_view_does_with_them() {
        assert!(is_proof_report(Path::new("a/savings.proof.json")));
        assert!(!is_proof_report(Path::new("savings.json")));
        assert!(!is_proof_report(Path::new(".proof.json")));
        assert!(is_kotodama_source(Path::new("savings.ko")));
        assert!(!is_kotodama_source(Path::new("savings.to")));
        assert!(!is_kotodama_source(Path::new("ko")));
    }

    #[test]
    fn bytecode_is_covered_only_by_a_checker_that_says_so() {
        let checker = |name: &str| Checker {
            name: name.into(),
            version: "1".into(),
            status: CheckerStatus::Checked,
        };
        assert!(!checker("kotodama-kernel").covers_bytecode());
        assert!(!checker("lean").covers_bytecode());
        assert!(checker("ivm-bytecode").covers_bytecode());
        assert!(checker("translation-validation").covers_bytecode());
        assert_eq!(CheckerStatus::NotRun.label(), "not run");
        assert_eq!(CheckerStatus::Partial.label(), "partial");
        let partial: Value = json::from_slice(
            br#"{"name":"ivm-bytecode","version":"1","status":"partial","functions":{"validated":2,"total":3}}"#,
        )
        .expect("checker JSON");
        let partial = parse_checker(partial, "checkers[0]").expect("a partial checker");
        assert_eq!(partial.status, CheckerStatus::Partial);
        assert!(partial.covers_bytecode());
    }
}
