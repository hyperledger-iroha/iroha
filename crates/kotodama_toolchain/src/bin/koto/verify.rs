//! `koto verify`: prove the specification of a seiyaku.
//!
//! Every obligation is discharged by the proof kernel built into the toolchain; no external program
//! is needed. The optional Lean export lets an independent checker re-check the certificates.
use super::{
    CompileCapabilities, DiagnosticFormat, KotoError, SourceSelection, build_error, display_path,
    hex_lower, source_root_for_input,
};
use clap::{Args, ValueEnum};
use kotodama_lang::{
    compiler::CompilerOptions,
    driver::{
        BuildDriver, atomic_write_if_changed, conflicts_with_output_names,
        discover_source_link_request, normalize_output_path,
    },
    linker::SourceContractArtifact,
    session::CompilerSession,
    verify::{ObligationStatus, VerificationOptions, VerificationReport},
};
use norito::json::{self, Value};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

/// Output format of `koto verify`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum VerifyFormat {
    /// Terminal table.
    #[default]
    Human,
    /// The `iroha.proof_report.v1` document.
    Json,
}

/// Arguments of `koto verify`.
#[derive(Args, Debug)]
#[command(group(clap::ArgGroup::new("compares_bytecode")
    .args(["bytecode", "require_coverage", "upgrade_from", "max_ivm_gas", "max_ivm_return_gas"])
    .multiple(true)))]
pub struct VerifyArgs {
    /// Output format.
    #[arg(long, value_enum, default_value_t)]
    format: VerifyFormat,
    /// Also write the `iroha.proof_report.v1` document to this file.
    #[arg(long, value_name = "FILE.json")]
    report: Option<PathBuf>,
    /// Write every proved obligation with its certificate as a Lean file in this directory.
    #[arg(long, value_name = "DIR")]
    emit_lean: Option<PathBuf>,
    /// Also check every certificate with Lean: the directory of the `formal/lean` project, whose
    /// pinned `lake` is run. Implies an export.
    #[arg(long, value_name = "PROJECT")]
    lean: Option<PathBuf>,
    /// Check retained-state invariants and layout against a prior artifact. Implies --bytecode.
    #[arg(long, value_name = "PREVIOUS.to")]
    upgrade_from: Option<PathBuf>,
    /// Include the complete compared image and compiled imports as hex in the JSON report.
    #[arg(long, requires = "compares_bytecode")]
    include_artifacts: bool,
    #[command(flatten)]
    proof: ProofArgs,
    #[command(flatten)]
    target: super::HostProfileArgs,
    /// Trace cycle bound for a ZK-mode artifact.
    #[arg(long, value_name = "COUNT", requires = "zk")]
    zk_trace_cycles: Option<std::num::NonZeroU64>,
    #[command(flatten)]
    capabilities: CompileCapabilities,
    #[command(flatten)]
    selection: SourceSelection,
    /// Seiyaku source to verify.
    #[arg(value_name = "SOURCE")]
    source: PathBuf,
}

/// Proof inputs shared by verification and publication.
#[derive(Args, Debug)]
pub(super) struct ProofArgs {
    /// Bound execution gas for every public entry, including traps. Excludes input preparation.
    /// Implies --bytecode.
    #[arg(long, value_name = "N", conflicts_with = "max_ivm_return_gas")]
    max_ivm_gas: Option<u64>,
    /// Bound net gas only for normal returns (including Err). Excludes traps, peak
    /// reservations and input preparation. Implies --bytecode.
    #[arg(long, value_name = "N")]
    max_ivm_return_gas: Option<u64>,
    /// Also compile the seiyaku and compare the emitted bytecode with its source (Level 3).
    #[arg(long)]
    pub(super) bytecode: bool,
    /// Prove public methods also for arbitrary queued balances and totals at entry.
    /// Applies to the main source and every supplied callee.
    #[arg(long)]
    queued_ledger: bool,
    /// Source of a seiyaku this one imports. It is verified first; when it compiles to the
    /// imported artifact, calls to that artifact may rely on its proved `ensures` about the
    /// parameters, result and ledger. Supply dependencies before their callers.
    #[arg(long, value_name = "SOURCE")]
    callee: Vec<PathBuf>,
    /// Require postconditions, implicit-fault checking and a successful return model
    /// on each public entry, and compare the emitted bytecode.
    #[arg(long)]
    require_coverage: bool,
}

impl ProofArgs {
    pub(super) fn has_gas_limit(&self) -> bool {
        self.max_ivm_gas.is_some() || self.max_ivm_return_gas.is_some()
    }

    pub(super) fn gas_check(&self, image: Option<&[u8]>) -> Option<super::gas::GasReport> {
        if let Some(limit) = self.max_ivm_gas {
            return Some(super::gas::GasReport::check(image, limit));
        }
        self.max_ivm_return_gas
            .map(|limit| super::gas::GasReport::check_returned(image, limit))
    }

    pub(super) fn resolve(
        &self,
        driver: &BuildDriver,
        source_root: Option<&Path>,
        format: DiagnosticFormat,
    ) -> Result<VerificationOptions, KotoError> {
        let mut options = VerificationOptions {
            bytecode: self.bytecode || self.require_coverage || self.has_gas_limit(),
            queued_ledger: self.queued_ledger,
            require_coverage: self.require_coverage,
            ..VerificationOptions::default()
        };
        for callee in &self.callee {
            // A project-level source root also constrains the supplied dependencies.
            // A nested caller may import an artifact elsewhere in the same project.
            let root = source_root_for_input(callee, source_root).map_err(KotoError::Io)?;
            let graph = discover_source_link_request(callee, &root, Vec::new(), Vec::new())
                .map_err(|error| build_error(format, error))?;
            let specification = driver
                .verify_callee(graph, &options)
                .map_err(|error| build_error(format, error))?;
            options.callees.push(specification);
        }
        Ok(options)
    }
}

/// Run `koto verify`.
pub fn run(args: VerifyArgs) -> Result<(), KotoError> {
    let VerifyArgs {
        format,
        report: report_path,
        emit_lean,
        lean,
        upgrade_from,
        include_artifacts,
        mut proof,
        target,
        zk_trace_cycles,
        capabilities,
        selection,
        source,
    } = args;
    let root =
        source_root_for_input(&source, selection.source_root.as_deref()).map_err(KotoError::Io)?;
    let graph = discover_source_link_request(&source, &root, Vec::new(), Vec::new())
        .map_err(|error| build_error(DiagnosticFormat::Human, error))?;
    let source_hash = iroha_crypto::Hash::new(graph.root.source.as_bytes()).to_string();
    let graph_hash = kotodama_lang::linker::ModuleBuildGraph::fingerprint(&graph)
        .map_err(|error| {
            build_error(
                DiagnosticFormat::Human,
                kotodama_lang::driver::BuildError::SourceGraph(error),
            )
        })?
        .to_string();
    let mut compiler = CompilerOptions {
        force_zk: capabilities.zk,
        host_policy: target.profile().policy(),
        chain_discriminant: capabilities.chain_discriminant(),
        ..CompilerOptions::default()
    };
    if let Some(bound) = zk_trace_cycles {
        compiler.zk_trace_cycles = bound;
    }
    let session = CompilerSession::new(compiler);
    let policy = session.policy_fingerprint();
    let driver = BuildDriver::for_current_executable(session)
        .map_err(|error| build_error(DiagnosticFormat::Human, error))?;
    let previous = upgrade_from
        .as_deref()
        .map(|path| super::read_upgrade_base(path, DiagnosticFormat::Human))
        .transpose()?;
    // Compare the linked implementations too. Only the root is being replaced.
    proof.bytecode |= previous.is_some();
    let mut options = proof.resolve(
        &driver,
        selection.source_root.as_deref(),
        DiagnosticFormat::Human,
    )?;
    options.upgrade = previous.is_some();
    options.emit_lean = emit_lean.is_some() || lean.is_some();
    // The linker consumes these exact buffers. Reading their paths again
    // after verification could select a different compilation.
    let imports = include_artifacts.then(|| graph.artifacts.clone());
    let report = driver
        .verify_project(graph, &options)
        .map_err(|error| build_error(DiagnosticFormat::Human, error))?;
    let mut document = document(&report, &display_path(&source), &source_hash);
    if let Some(Value::Object(subject)) = document.get_mut("subject") {
        subject.insert("graph_hash".into(), Value::String(graph_hash));
        subject.insert("host_profile".into(), Value::String(target.host_profile));
        subject.insert("compiler_policy".into(), Value::String(policy.to_string()));
        subject.insert(
            "compiler".into(),
            Value::String(driver.toolchain_fingerprint().to_owned()),
        );
        subject.insert("queued_ledger".into(), Value::Bool(options.queued_ledger));
        subject.insert(
            "require_coverage".into(),
            Value::Bool(options.require_coverage),
        );
        let dependencies = options
            .callees
            .iter()
            .map(|callee| callee.identity())
            .collect();
        subject.insert("callees".into(), Value::Array(dependencies));
        if let Some(image) = &report.compared_artifact {
            subject.insert(
                "image_hash".into(),
                Value::String(iroha_crypto::Hash::new(image).to_string()),
            );
        }
    }
    if let Some(previous) = previous.as_ref() {
        note_upgrade(&mut document, &report, previous)?;
    }
    let gas = proof.gas_check(report.compared_artifact.as_deref());
    let passed = report.is_proved() && gas.as_ref().is_none_or(super::gas::GasReport::passed);
    if let Some(check) = &gas {
        check.attach(&mut document)?;
    }
    if let Some(imports) = imports.filter(|_| passed) {
        include_images(&mut document, &report, imports)?;
    }
    if let Some(directory) = &emit_lean {
        write_lean(directory, &report, report_path.as_deref())?;
    }
    let mut lean_version = None;
    if let Some(project) = &lean {
        let version = lean_version_of(project)?;
        let status = check_with_lean(project, &report)?;
        note_checker(&mut document, "lean", &version, status);
        if status == "checked" {
            lean_version = Some(version);
        } else if status != "not_run" {
            return Err(KotoError::Failed(format!(
                "Lean rejected a certificate of `{}`",
                report.subject
            )));
        }
    }
    let rendered = json::to_json_pretty(&document)
        .map_err(|error| KotoError::Internal(format!("render the proof report: {error}")))?;
    if let Some(path) = &report_path {
        write(path, &format!("{rendered}\n"))?;
    }
    match format {
        VerifyFormat::Human => {
            print!("{}", table(&report, &display_path(&source)));
            if let Some(check) = &gas {
                println!("{check}");
            }
            if let Some(version) = lean_version {
                println!("  Lean {version} accepted every certificate");
            }
        }
        VerifyFormat::Json => println!("{rendered}"),
    }
    if passed {
        Ok(())
    } else {
        Err(KotoError::Failed(format!(
            "`{}` is not verified",
            report.subject
        )))
    }
}

fn write(path: &Path, contents: &str) -> Result<(), KotoError> {
    atomic_write_if_changed(path, contents.as_bytes())
        .map(|_| ())
        .map_err(|error| KotoError::Io(error.to_string()))
}

/// The report document with the identity of the verified source.
fn document(report: &VerificationReport, source: &str, source_hash: &str) -> Value {
    let mut document = report.to_json();
    if let Value::Object(fields) = &mut document
        && let Some(Value::Object(subject)) = fields.get_mut("subject")
    {
        subject.insert("source".to_owned(), Value::String(source.to_owned()));
        subject.insert(
            "source_hash".to_owned(),
            Value::String(source_hash.to_owned()),
        );
    }
    document
}

/// Bind the replacement proof to the same admitted predecessor used for the layout check.
fn note_upgrade(
    document: &mut Value,
    report: &VerificationReport,
    previous: &ivm::VerifiedContractArtifact,
) -> Result<(), KotoError> {
    let Some(Value::Object(subject)) = document.get_mut("subject") else {
        return Err(KotoError::Internal("missing proof subject".to_owned()));
    };
    subject.insert(
        "upgrade_from_code_hash".to_owned(),
        Value::String(previous.code_hash.to_string()),
    );
    // Keep proof diagnostics available even when a failed check withholds the image.
    if !report.is_proved() {
        return Ok(());
    }
    let replacement = report.compared_artifact.as_deref().ok_or_else(|| {
        KotoError::Internal("upgrade verification requires the compared replacement".to_owned())
    })?;
    let added = super::check_upgrade_layout(previous, replacement)
        .map_err(|error| build_error(DiagnosticFormat::Human, error))?;
    subject.insert(
        "upgrade_added_scalars".to_owned(),
        Value::Array(added.into_iter().map(Value::String).collect()),
    );
    Ok(())
}

/// Attach the exact comparison input and the root's captured binary dependencies.
fn include_images(
    document: &mut Value,
    report: &VerificationReport,
    mut imports: Vec<SourceContractArtifact>,
) -> Result<(), KotoError> {
    let image = report.compared_artifact.as_deref().ok_or_else(|| {
        KotoError::Internal("the bytecode comparison did not retain its image".to_owned())
    })?;
    let Some(Value::Object(subject)) = document.get_mut("subject") else {
        return Err(KotoError::Internal("missing proof subject".to_owned()));
    };
    imports.sort_unstable_by(|a, b| a.source_name.cmp(&b.source_name));
    let entries = imports
        .into_iter()
        .map(|input| {
            Value::Object(
                [
                    ("path".to_owned(), Value::String(input.source_name)),
                    (
                        "artifact_hex".to_owned(),
                        Value::String(hex_lower(&input.artifact)),
                    ),
                ]
                .into_iter()
                .collect(),
            )
        })
        .collect();
    subject.insert("artifact_hex".to_owned(), Value::String(hex_lower(image)));
    subject.insert("imports".to_owned(), Value::Array(entries));
    Ok(())
}

/// Assemble one file per unit. Validate every report row before any
/// file is written or Lake runs. Lean checks the generated terms.
fn lean_files(report: &VerificationReport) -> Result<Vec<(String, String)>, KotoError> {
    let mut files = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for (index, unit) in report.units.iter().enumerate() {
        let mut theorems = Vec::new();
        for goal in &unit.obligations {
            match (goal.status, &goal.certificate, goal.lean.as_deref()) {
                (ObligationStatus::Proved, Some(summary), Some(text))
                    if summary.nodes > 0 && !text.trim().is_empty() =>
                {
                    theorems.push(text);
                }
                (
                    ObligationStatus::Unknown
                    | ObligationStatus::Refuted
                    | ObligationStatus::Unsupported,
                    None,
                    None,
                ) => {}
                _ => {
                    return Err(KotoError::Internal(format!(
                        "missing or inconsistent Lean export for {}",
                        goal.id
                    )));
                }
            }
        }
        if theorems.is_empty() {
            continue;
        }
        let mut text = String::from(kotodama_lang::verify::LEAN_HEADER);
        for theorem in theorems {
            let _ = writeln!(text, "\n{theorem}");
        }
        // The bytecode of a function is compared in a unit of its own.
        let part = if unit.kind == "bytecode" {
            "_bytecode"
        } else {
            ""
        };
        let mut name: String = format!("{}_{}{part}", report.subject, unit.name)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        // ASCII folding covers every sanitized character on case-insensitive
        // filesystems. Reserve a disjoint prefix so a source name cannot claim
        // an indexed name. Report positions distinguish even identical units.
        let key = name.to_ascii_lowercase();
        if !name.starts_with(|c: char| c.is_ascii_alphabetic())
            || name.len() > 250
            || key.starts_with("kotounit_")
            || !names.insert(key)
        {
            // Leave room for the prefix, a usize in decimal and the extension.
            name.truncate(200);
            name = format!("KotoUnit_{index}_{name}");
        }
        files.push((format!("{name}.lean"), text));
    }
    Ok(files)
}

fn write_lean(
    directory: &Path,
    report: &VerificationReport,
    report_path: Option<&Path>,
) -> Result<(), KotoError> {
    let files = lean_files(report)?;
    // The JSON report is published last. Reject aliases before the first
    // export so that neither a proof nor a prior file can be overwritten.
    if let Some(path) = report_path {
        let resolve = |path: &Path| {
            normalize_output_path(path).map_err(|error| build_error(DiagnosticFormat::Human, error))
        };
        let output = resolve(path)?;
        let root = resolve(directory)?;
        let names = files.iter().map(|(name, _)| name.as_str());
        if names.clone().any(|name| {
            root.join(name)
                .as_os_str()
                .eq_ignore_ascii_case(output.as_os_str())
        }) || (!files.is_empty()
            && conflicts_with_output_names(directory, names, path)
                .map_err(|error| KotoError::Io(format!("compare proof outputs: {error}")))?)
        {
            return Err(KotoError::Usage(format!(
                "`--report` would overwrite a Lean export at `{}`",
                path.display()
            )));
        }
    }
    for (name, text) in files {
        write(&directory.join(name), &text)?;
    }
    Ok(())
}

/// The Lean version that the project pins.
fn lean_version_of(project: &Path) -> Result<String, KotoError> {
    let path = project.join("lean-toolchain");
    let pinned = std::fs::read_to_string(&path)
        .map_err(|error| KotoError::Io(format!("cannot read `{}`: {error}", path.display())))?;
    let pinned = pinned.trim();
    Ok(pinned
        .rsplit_once(":v")
        .map_or(pinned, |(_, version)| version)
        .to_owned())
}

/// Lean retains a snapshot for each command. Traversing the snapshots
/// of a large bytecode comparison can exhaust its stack even though each
/// individual proof fits. The exporter starts each independent certificate
/// with a module doc comment. Its symbol comments escape delimiters and
/// newlines, and references to reused schemas are line comments.
///
/// Only split at an export boundary after reaching the target. An oversized
/// theorem stays intact. These slices partition the original body without
/// parsing, rewriting or discarding any bytes, including the last suffix.
fn lean_batches(body: &str, target: usize) -> Vec<&str> {
    let mut batches = Vec::new();
    let mut start = 0;
    if body.len() > target {
        for (next, _) in body.match_indices("\n/-! `") {
            if next > start && next - start >= target {
                batches.push(&body[start..next]);
                start = next;
            }
        }
    }
    batches.push(&body[start..]);
    batches
}

/// Check every exported certificate with the project's pinned Lean.
fn check_with_lean(project: &Path, report: &VerificationReport) -> Result<&'static str, KotoError> {
    let files = lean_files(report)?;
    if files.is_empty() {
        return Ok("not_run");
    }
    let lake = |arguments: &[&std::ffi::OsStr]| {
        std::process::Command::new("lake")
            .current_dir(project)
            .args(arguments)
            .output()
            .map_err(|error| KotoError::Io(format!("cannot run `lake`: {error}")))
    };
    let built = lake(&["build".as_ref(), "Kotodama".as_ref()])?;
    if !built.status.success() {
        return Err(KotoError::Io(format!(
            "the Lean project `{}` does not build: {}",
            project.display(),
            String::from_utf8_lossy(&built.stderr)
        )));
    }
    let directory = tempfile_directory()?;
    let mut status = "checked";
    for (name, text) in files {
        let path = directory.join(name);
        let header = kotodama_lang::verify::LEAN_HEADER;
        let body = text
            .strip_prefix(header)
            .ok_or_else(|| KotoError::Internal("missing Lean certificate header".to_owned()))?;
        for (index, batch) in lean_batches(body, 8 * 1024 * 1024).into_iter().enumerate() {
            std::fs::write(&path, [header, batch].concat()).map_err(|error| {
                KotoError::Io(format!("cannot write `{}`: {error}", path.display()))
            })?;
            let checked = lake(&["env".as_ref(), "lean".as_ref(), path.as_os_str()])?;
            if !checked.status.success() {
                eprintln!(
                    "Lean failed for {} batch {} ({}):\n{}{}",
                    path.display(),
                    index + 1,
                    checked.status,
                    String::from_utf8_lossy(&checked.stdout),
                    String::from_utf8_lossy(&checked.stderr),
                );
                status = "failed";
            }
        }
    }
    let _ = std::fs::remove_dir_all(&directory);
    Ok(status)
}

/// A fresh private directory for one Lean run.
fn tempfile_directory() -> Result<PathBuf, KotoError> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Parallel checks in this process can observe the same clock tick.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let path = std::env::temp_dir().join(format!(
        "koto-verify-{}-{nanos}-{serial}",
        std::process::id()
    ));
    std::fs::create_dir(&path)
        .map_err(|error| KotoError::Io(format!("cannot create `{}`: {error}", path.display())))?;
    Ok(path)
}

/// Add an independent checker's result to the document.
fn note_checker(document: &mut Value, name: &str, version: &str, status: &str) {
    if let Value::Object(fields) = document
        && let Some(Value::Array(checkers)) = fields.get_mut("checkers")
    {
        checkers.push(Value::Object(
            [("name", name), ("version", version), ("status", status)]
                .into_iter()
                .map(|(key, value)| (key.to_owned(), Value::String(value.to_owned())))
                .collect(),
        ));
    }
}

/// Terminal rendering of a report.
fn table(report: &VerificationReport, source: &str) -> String {
    let proved = report.count(ObligationStatus::Proved);
    let total = report.obligations().count();
    let mut out = String::new();
    if !report.specified {
        let _ = writeln!(
            out,
            "`{}` ({source}) states no specification",
            report.subject
        );
    }
    let _ = writeln!(
        out,
        "{} ({source}): {proved} of {total} obligations proved",
        report.subject
    );
    if !report
        .obligations()
        .any(|(unit, _)| unit.kind != "bytecode")
    {
        let _ = writeln!(out, "  No source obligations were checked.");
    }
    for entry in &report.entries {
        let _ = writeln!(
            out,
            "  {} {}  guards {}  postconditions {}  invariants {}  transitions {}  implicit faults {}  return {}",
            entry.kind,
            entry.name,
            entry.requires,
            entry.ensures,
            entry.invariants,
            entry.transitions,
            entry.no_faults,
            entry.success.name()
        );
    }
    for unit in &report.units {
        let done = unit
            .obligations
            .iter()
            .filter(|item| item.status == ObligationStatus::Proved)
            .count();
        let _ = writeln!(
            out,
            "  {} {}  {done}/{}",
            unit.kind,
            unit.name,
            unit.obligations.len()
        );
        for item in &unit.obligations {
            if item.status == ObligationStatus::Proved {
                continue;
            }
            let place = item.location.as_ref().map_or_else(String::new, |place| {
                format!(" ({}:{}:{})", place.file, place.line, place.column)
            });
            let _ = writeln!(
                out,
                "    {}{}: {}{place}",
                item.status.name(),
                item.kind
                    .map_or_else(String::new, |kind| format!(" {}", kind.name())),
                item.title
            );
            for (name, value) in &item.counterexample {
                let _ = writeln!(out, "      {name} = {value}");
            }
            if let Some(detail) = &item.detail {
                let _ = writeln!(out, "      {detail}");
            }
        }
    }
    if let Some(coverage) = report.bytecode {
        let _ = writeln!(
            out,
            "  bytecode {}: {} of {} public functions implement their source",
            coverage.status(),
            coverage.validated,
            coverage.total
        );
    }
    for assumption in &report.assumptions {
        let _ = writeln!(out, "  assumes {assumption}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use kotodama_lang::session::CompileRequest;

    const SOURCE: &str = "seiyaku Gate { permission Operator; state int level; hajimari() { level = 1; } kotoage fn raise(int by) authorize(Operator) ensures(level > old(level)) { level = level + by; } }";

    fn report(source: &str) -> VerificationReport {
        CompilerSession::default()
            .verify(
                CompileRequest {
                    source,
                    source_name: Some("gate.ko"),
                },
                &VerificationOptions::default(),
            )
            .expect("the source checks")
    }

    fn lean_example() -> VerificationReport {
        let report = CompilerSession::default()
            .verify(
                CompileRequest {
                    source: "seiyaku Gate { view fn zero() authorize(anyone) -> int ensures(result == 0) { 0 } }",
                    source_name: Some("gate.ko"),
                },
                &VerificationOptions {
                    bytecode: true,
                    emit_lean: true,
                    ..VerificationOptions::default()
                },
            )
            .expect("the source checks");
        assert!(report.is_proved());
        report
    }

    fn rejected_export(report: &VerificationReport) {
        let directory = tempfile_directory().unwrap();
        let outcome = write_lean(&directory, report, None);
        let empty = directory.read_dir().unwrap().next().is_none();
        std::fs::remove_dir_all(&directory).unwrap();
        assert!(
            matches!(outcome, Err(KotoError::Internal(_))),
            "{outcome:?}"
        );
        assert!(empty, "no files before the complete inventory is checked");
    }

    #[test]
    fn lean_report_checks_directory_and_filename_aliases_on_the_output_volume() {
        let root = tempfile_directory().unwrap();
        // Discover the volume's behavior without assuming an OS, locale, or
        // normalization policy. Remove the probe before checking missing paths.
        let aliases = |name: &str, other: &str| {
            std::fs::create_dir(root.join(name)).unwrap();
            let same = root.join(other).is_dir();
            std::fs::remove_dir(root.join(name)).unwrap();
            same
        };
        let mut report = lean_example();
        report.subject = "Koto".to_owned();
        let cases = [
            ("Café", "CAFÉ", "Koto_zero.lean", aliases("Café", "CAFÉ")),
            (
                "Café",
                "Cafe\u{301}",
                "Koto_zero_bytecode.lean",
                aliases("Café", "Cafe\u{301}"),
            ),
            (
                "proofs",
                "proofs",
                "\u{212a}oto_zero.lean",
                aliases("Koto_zero.lean", "\u{212a}oto_zero.lean"),
            ),
            ("Café", "Cafés", "Koto_zero.lean", false),
            ("proofs", "proofs", "検証.json", false),
        ];
        for (index, (lean, parent, name, collision)) in cases.into_iter().enumerate() {
            let base = root.join(index.to_string());
            let directory = base.join(lean);
            let output = base.join(parent).join(name);
            let result = write_lean(&directory, &report, Some(&output));
            if collision {
                assert!(
                    matches!(result, Err(KotoError::Usage(_))),
                    "{output:?}: {result:?}"
                );
                assert!(!directory.exists() || directory.read_dir().unwrap().next().is_none());
            } else {
                result.unwrap();
                assert_eq!(directory.read_dir().unwrap().count(), 2);
                assert!(!output.exists());
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lean_report_cannot_replace_an_export() {
        let root = tempfile_directory().unwrap();
        let source = root.join("gate.ko");
        std::fs::write(
            &source,
            "seiyaku Gate { view fn zero() authorize(anyone) -> int ensures(result == 0) { 0 } }",
        )
        .unwrap();
        let directory = root.join("proofs");
        let check = |output: &Path| {
            let cli = crate::Cli::try_parse_from([
                "koto".as_ref(),
                "verify".as_ref(),
                "--bytecode".as_ref(),
                "--emit-lean".as_ref(),
                directory.as_os_str(),
                "--report".as_ref(),
                output.as_os_str(),
                source.as_os_str(),
            ])
            .unwrap();
            let crate::KotoCommand::Verify(args) = cli.command else {
                unreachable!()
            };
            run(args)
        };

        // Preflight every name, including the last export and absent directories.
        let output = directory.join("Gate_zero_bytecode.lean");
        let result = check(&output);
        assert!(matches!(result, Err(KotoError::Usage(_))), "{result:?}");
        assert!(!directory.exists());
        std::fs::create_dir(&directory).unwrap();
        let sentinel = directory.join("Gate_zero.lean");
        std::fs::write(&sentinel, b"keep").unwrap();
        for name in [
            "Gate_zero.lean",
            "gATE_Zero.LEAN",
            "GATE_ZERO_BYTECODE.lean",
        ] {
            let result = check(&directory.join(".").join(name));
            assert!(matches!(result, Err(KotoError::Usage(_))), "{result:?}");
            assert_eq!(std::fs::read(&sentinel).unwrap(), b"keep");
            assert_eq!(directory.read_dir().unwrap().count(), 1);
        }

        let report = directory.join("proof.json");
        check(&report).unwrap();
        assert!(json::from_slice::<Value>(&std::fs::read(&report).unwrap()).is_ok());
        for file in [&sentinel, &output] {
            assert!(std::fs::read_to_string(file).unwrap().contains("theorem "));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lean_requires_a_term_for_every_proved_goal() {
        let report = lean_example();
        let mut lost = report.clone();
        for unit in &mut lost.units {
            for goal in &mut unit.obligations {
                goal.lean = None;
            }
        }
        assert!(lost.is_proved());
        assert!(matches!(
            check_with_lean(Path::new("."), &lost),
            Err(KotoError::Internal(_))
        ));
        for kind in ["view", "bytecode"] {
            let mut partial = report.clone();
            let index = partial.units.iter().position(|u| u.kind == kind).unwrap();
            for text in [None, Some(""), Some("  \n"), Some(" \t\u{2003}")] {
                partial.units[index].obligations[0].lean = text.map(str::to_owned);
                rejected_export(&partial);
            }
            let mut missing = report.clone();
            missing.units[index].obligations[0]
                .certificate
                .as_mut()
                .unwrap()
                .nodes = 0;
            rejected_export(&missing);
            missing.units[index].obligations[0].certificate = None;
            rejected_export(&missing);
        }
    }

    #[test]
    fn lean_exports_only_certified_goals_of_partial_reports() {
        let report = lean_example();
        let index = report.units.iter().position(|u| u.kind == "view").unwrap();
        for status in [
            ObligationStatus::Refuted,
            ObligationStatus::Unknown,
            ObligationStatus::Unsupported,
        ] {
            let mut partial = report.clone();
            partial.units[index].obligations[0].status = status;
            assert!(!partial.is_proved());
            rejected_export(&partial);
            partial.units[index].obligations[0].certificate = None;
            rejected_export(&partial);
            partial.units[index].obligations[0].lean = None;
            let directory = tempfile_directory().unwrap();
            let outcome = write_lean(&directory, &partial, None);
            let count = directory.read_dir().unwrap().count();
            let bytecode = directory.join("Gate_zero_bytecode.lean").is_file();
            std::fs::remove_dir_all(&directory).unwrap();
            outcome.unwrap();
            assert_eq!(count, 1);
            assert!(bytecode);
        }
    }

    #[test]
    fn lean_source_and_bytecode_with_the_same_stem_both_survive() {
        let report = CompilerSession::default()
            .verify(
                CompileRequest {
                    source: r"seiyaku Gate {
    view fn value_a() authorize(anyone) -> int
        ensures(result == 7)
    {
        7
    }

    view fn value_a_bytecode() authorize(anyone) -> int
        ensures(result == 8)
    {
        8
    }
}
",
                    source_name: Some("collision.ko"),
                },
                &VerificationOptions {
                    bytecode: true,
                    emit_lean: true,
                    ..VerificationOptions::default()
                },
            )
            .expect("the source checks");
        assert!(report.is_proved());
        let files = lean_files(&report).unwrap();
        assert_eq!(files.len(), 4);
        let directory = tempfile_directory().unwrap();
        let outcome = write_lean(&directory, &report, None);
        let count = directory.read_dir().unwrap().count();
        let intact = files.iter().all(|(name, text)| {
            std::fs::read_to_string(directory.join(name)).is_ok_and(|bytes| bytes == *text)
        });
        std::fs::remove_dir_all(&directory).unwrap();
        outcome.unwrap();
        assert_eq!(count, 4);
        assert!(intact, "a theorem file was overwritten");
    }

    #[test]
    fn lean_names_are_unique_after_sanitization_and_case_folding() {
        let mut report = lean_example();
        let sample = report
            .units
            .iter()
            .find(|u| u.kind == "view")
            .unwrap()
            .clone();
        // Exercise the allocator even for names outside the source grammar.
        report.units.clear();
        for name in ["a", "A", "a", "a/b", "a_b", "a-b", "a.b", "a:b", "aλb"] {
            let mut unit = sample.clone();
            unit.name = name.to_owned();
            report.units.push(unit);
        }
        for subject in [
            "Gate".to_owned(),
            "KotoUnit".to_owned(),
            "kotounit".to_owned(),
            "3_gate".to_owned(),
            "契約".to_owned(),
            "G".repeat(300),
        ] {
            report.subject = subject;
            let files = lean_files(&report).unwrap();
            assert_eq!(files, lean_files(&report).unwrap());
            assert_eq!(files.len(), report.units.len());
            let mut seen = std::collections::BTreeSet::new();
            for (name, _) in files {
                let stem = name.strip_suffix(".lean").unwrap();
                assert!(name.len() <= 255 && stem.starts_with(|c: char| c.is_ascii_alphabetic()));
                assert!(stem.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'));
                assert!(seen.insert(stem.to_ascii_lowercase()), "{name}");
            }
        }
    }

    #[test]
    fn lean_replay_partitions_only_between_complete_exports() {
        let report = CompilerSession::default()
            .verify(
                CompileRequest {
                    source: "seiyaku Gate { view fn zero() authorize(anyone) -> int { 0 } }",
                    source_name: Some("gate.ko"),
                },
                &VerificationOptions {
                    bytecode: true,
                    emit_lean: true,
                    ..VerificationOptions::default()
                },
            )
            .expect("bytecode comparison");
        let files = lean_files(&report).unwrap();
        let text = &files
            .iter()
            .find(|(name, _)| name.ends_with("_bytecode.lean"))
            .unwrap()
            .1;
        let body = text
            .strip_prefix(kotodama_lang::verify::LEAN_HEADER)
            .unwrap();
        let proofs = body.matches("\ntheorem ").count();
        assert!(proofs > 1);
        for target in [16, body.len() / 2, body.len(), usize::MAX] {
            let groups = lean_batches(body, target);
            assert_eq!(groups.concat(), body);
            for group in &groups {
                assert!(group.trim_start().starts_with("/-! `"));
                assert!(group.contains("\ntheorem "));
                assert_eq!(
                    group.matches("\ntheorem ").count(),
                    group.matches("(by decide +kernel)").count()
                );
            }
            if target == 16 {
                assert_eq!(groups.len(), proofs);
            } else if target >= body.len() {
                assert_eq!(groups, [body]);
            }
        }
    }

    #[test]
    fn oversized_certificate_and_final_suffix_are_never_lost() {
        let first =
            "\n/-! `One` -/\nnoncomputable def x := 1\ntheorem One : x = 1 := rfl\n-- reused λ\n";
        let tail = "\n/-! `Two` -/\ntheorem Two : False := by decide +kernel\n";
        let text = [first, tail].concat();
        assert_eq!(lean_batches(&text, 4), [first, tail]);
        assert_eq!(lean_batches(first, 1), [first]);
        assert_eq!(lean_batches("", 1), [""]);
    }

    #[test]
    fn the_table_names_the_failure_and_its_counterexample() {
        let text = table(&report(SOURCE), "gate.ko");
        assert!(text.contains("0 of 1 obligations proved"), "{text}");
        assert!(
            text.contains("refuted ensures: level > old(level)"),
            "{text}"
        );
        assert!(text.contains("by = "), "{text}");
    }

    #[test]
    fn the_document_identifies_the_source() {
        let value = document(&report(SOURCE), "gate.ko", "abc");
        let text = json::to_json(&value).expect("serializes");
        assert!(text.contains("\"source\":\"gate.ko\""), "{text}");
        assert!(text.contains("\"source_hash\":\"abc\""), "{text}");
    }

    #[test]
    fn include_artifacts_requires_a_bytecode_comparison() {
        let err = crate::Cli::try_parse_from(["koto", "verify", "--include-artifacts", "gate.ko"])
            .expect_err("no comparison requested");
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
        let source_only = report(SOURCE);
        assert!(source_only.compared_artifact.is_none());
        let mut value = document(&source_only, "gate.ko", "abc");
        assert!(include_images(&mut value, &source_only, Vec::new()).is_err());
        crate::Cli::try_parse_from([
            "koto",
            "verify",
            "--include-artifacts",
            "--require-coverage",
            "gate.ko",
        ])
        .expect("strict coverage implies a comparison");
    }

    #[test]
    fn gas_bound_gates_verification_and_publication_on_the_same_image() {
        let root = tempfile_directory().unwrap();
        let source = root.join("flags.ko");
        let report = root.join("proof.json");
        let artifact = root.join("flags.to");
        std::fs::write(
            &source,
            "seiyaku Flags {
                #[verified]
                view fn active() authorize(anyone) -> bool ensures(result) { true }
            }",
        )
        .unwrap();
        let check = |profile: &str, limit: &str| {
            let cli = crate::Cli::try_parse_from([
                "koto",
                "verify",
                "--host-profile",
                profile,
                "--max-ivm-gas",
                limit,
                "--include-artifacts",
                "--report",
                report.to_str().unwrap(),
                source.to_str().unwrap(),
            ])
            .unwrap();
            let crate::KotoCommand::Verify(options) = cli.command else {
                unreachable!()
            };
            let outcome = run(options);
            let json: Value = json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
            (outcome, json)
        };
        let build = |limit: &str| {
            let cli = crate::Cli::try_parse_from([
                "koto",
                "build",
                "--max-ivm-gas",
                limit,
                "--require-coverage",
                "--out",
                artifact.to_str().unwrap(),
                source.to_str().unwrap(),
            ])
            .unwrap();
            let crate::KotoCommand::Build(options) = cli.command else {
                unreachable!()
            };
            crate::build(options)
        };
        let (outcome, success) = check(crate::C10_HOST_PROFILE, "1000");
        outcome.unwrap();
        let gas = success["checkers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"].as_str() == Some("ivm-gas"))
            .unwrap();
        assert_eq!(gas["status"].as_str(), Some("checked"));
        assert_eq!(
            gas["schedule_hash"],
            Value::String(ivm::gas::schedule_hash().to_string())
        );
        let entry = &gas["entries"].as_array().unwrap()[0];
        assert_eq!(entry["name"].as_str(), Some("active"));
        let upper = entry["upper_bound"].as_u64().unwrap();
        let lower = (upper - 1).to_string();
        let (outcome, failure) = check(crate::C10_HOST_PROFILE, &lower);
        outcome.expect_err("a tighter cap requires a new check");
        assert_eq!(failure["proved"], Value::Bool(false));
        assert!(failure["subject"].get("artifact_hex").is_none());
        assert!(
            build(&lower)
                .unwrap_err()
                .to_string()
                .contains("E_GAS_BOUND")
        );
        assert!(!artifact.exists());
        build(&upper.to_string()).unwrap();
        let bytes = std::fs::read(&artifact).unwrap();
        assert_eq!(
            success["subject"]["artifact_hex"],
            Value::String(hex_lower(&bytes))
        );
        assert!(
            build(&lower)
                .unwrap_err()
                .to_string()
                .contains("E_GAS_BOUND")
        );
        assert_eq!(bytes, std::fs::read(&artifact).unwrap());
        let pair = ivm::syscalls::AXT_PAIR_HOST_PROFILE;
        let (outcome, paired) = check(pair, "1000");
        outcome.unwrap();
        assert_eq!(paired["subject"]["host_profile"].as_str(), Some(pair));
        let gas = paired["checkers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"].as_str() == Some("ivm-gas"))
            .unwrap();
        let schedule = ivm::gas::schedule_hash_for_policy(ivm::SyscallPolicy::AbiV1AxtPair)
            .expect("the paired host has a gas schedule");
        assert_ne!(schedule, ivm::gas::schedule_hash());
        assert_eq!(gas["schedule_hash"], Value::String(schedule.to_string()));
        assert_eq!(gas["status"].as_str(), Some("checked"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn gas_limits_distinguish_normal_return_from_traps_in_verify_and_build() {
        let root = tempfile_directory().unwrap();
        let source = root.join("drain.ko");
        let report = root.join("proof.json");
        let artifact = root.join("drain.to");
        std::fs::write(
            &source,
            r"seiyaku Drain {
            state int pending;
            error enum E { Empty = 1 }
            progress finishes(pending, tick);
            #[verified] hajimari() ensures(pending == 2) { pending = 2; }
            #[verified] kotoage fn tick() authorize(anyone)
                requires(pending > 0, E::Empty)
                ensures(pending == old(pending) - 1)
            { pending -= 1; }
        }",
        )
        .unwrap();
        for command in ["verify", "build"] {
            let err = crate::Cli::try_parse_from([
                "koto",
                command,
                "--max-ivm-gas",
                "1",
                "--max-ivm-return-gas",
                "2",
                source.to_str().unwrap(),
            ])
            .unwrap_err();
            assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
        }
        let verify = |flag| {
            let cli = crate::Cli::try_parse_from([
                "koto",
                "verify",
                flag,
                "10000000",
                "--include-artifacts",
                "--report",
                report.to_str().unwrap(),
                source.to_str().unwrap(),
            ])
            .unwrap();
            let crate::KotoCommand::Verify(args) = cli.command else {
                unreachable!()
            };
            let outcome = run(args);
            let json: Value = json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
            (outcome, json)
        };
        let (rejected, strict) = verify("--max-ivm-gas");
        rejected.expect_err("a trap during a read can consume the entire reserve");
        assert_eq!(strict["proved"], Value::Bool(false));
        assert!(strict["subject"].get("artifact_hex").is_none());
        let (accepted, conditional) = verify("--max-ivm-return-gas");
        accepted.unwrap();
        let check = conditional["checkers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"].as_str() == Some("ivm-return-gas"))
            .unwrap();
        assert_eq!(check["scope"].as_str(), Some("prepared_root_return"));
        let upper = check["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["upper_bound"].as_u64().unwrap())
            .max()
            .unwrap();
        let build = |limit: u64| {
            let cli = crate::Cli::try_parse_from([
                "koto",
                "build",
                "--max-ivm-return-gas",
                &limit.to_string(),
                "--out",
                artifact.to_str().unwrap(),
                source.to_str().unwrap(),
            ])
            .unwrap();
            let crate::KotoCommand::Build(args) = cli.command else {
                unreachable!()
            };
            crate::build(args)
        };
        assert!(
            build(upper - 1)
                .unwrap_err()
                .to_string()
                .contains("E_GAS_BOUND")
        );
        assert!(!artifact.exists());
        build(upper).unwrap();
        assert_eq!(
            conditional["subject"]["artifact_hex"],
            Value::String(hex_lower(&std::fs::read(&artifact).unwrap()))
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn upgrade_reports_bind_the_predecessor_and_the_compared_replacement() {
        let root = tempfile_directory().unwrap();
        let previous = root.join("prior.to");
        let source = root.join("settings.ko");
        let output = root.join("proof.json");
        let session = CompilerSession::default();
        let prior = session
            .build(CompileRequest {
                source: "seiyaku Settings {
                state bool enabled;
                hajimari() { enabled = false; }
                view fn active() authorize(anyone) -> bool { enabled }
            }",
                source_name: Some("old_rule.ko"),
            })
            .unwrap();
        let prior_code_hash = crate::verify_build_contract_artifact(&prior.artifact)
            .unwrap()
            .code_hash
            .to_string();
        std::fs::write(&previous, prior.artifact).unwrap();
        let check = || {
            let cli = crate::Cli::try_parse_from([
                "koto",
                "verify",
                "--upgrade-from",
                previous.to_str().unwrap(),
                "--include-artifacts",
                "--report",
                output.to_str().unwrap(),
                source.to_str().unwrap(),
            ])
            .unwrap();
            let crate::KotoCommand::Verify(options) = cli.command else {
                unreachable!()
            };
            run(options)
        };
        let document =
            || -> Value { json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap() };
        let rule = "seiyaku Settings {
            state bool enabled;
            invariant live(enabled);
            hajimari() { enabled = true; }
            view fn active() authorize(anyone) -> bool ensures(result) { enabled }
        }";
        std::fs::write(&source, rule).unwrap();
        check().expect_err("the old value may be false");
        let failed = document();
        let subject = &failed["subject"];
        assert_eq!(failed["proved"], Value::Bool(false));
        assert_eq!(subject["invariant_scope"].as_str(), Some("retained_state"));
        assert_eq!(
            subject["upgrade_from_code_hash"].as_str(),
            Some(prior_code_hash.as_str())
        );
        assert!(subject.get("artifact_hex").is_none());
        assert!(subject.get("upgrade_added_scalars").is_none());

        let migration = rule.replace("view fn", "kaizen() { enabled = true; } view fn");
        std::fs::write(&source, &migration).unwrap();
        check().expect("a verified migration establishes the replacement invariant");
        let replacement = session
            .build(CompileRequest {
                source: &migration,
                source_name: Some("settings.ko"),
            })
            .unwrap();
        let accepted = document();
        let subject = &accepted["subject"];
        assert_eq!(accepted["proved"], Value::Bool(true));
        assert_eq!(subject["invariant_scope"].as_str(), Some("kaizen"));
        assert_eq!(
            subject["upgrade_from_code_hash"].as_str(),
            Some(prior_code_hash.as_str())
        );
        assert_eq!(subject["upgrade_added_scalars"], Value::Array(vec![]));
        assert_eq!(
            subject["artifact_hex"],
            Value::String(hex_lower(&replacement.artifact))
        );

        std::fs::write(&previous, replacement.artifact).unwrap();
        let error = check().expect_err("identical code cannot trigger kaizen");
        assert!(
            error.to_string().contains("E_UPGRADE_INCOMPATIBLE"),
            "{error}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    fn checked_subject(root: &Path, source: &Path, flags: &[&str]) -> Value {
        let output = root.join("proof.json");
        let cli = crate::Cli::try_parse_from(
            ["koto", "verify", "--bytecode"]
                .iter()
                .chain(flags)
                .map(std::ffi::OsStr::new)
                .chain([
                    std::ffi::OsStr::new("--source-root"),
                    root.as_os_str(),
                    std::ffi::OsStr::new("--report"),
                    output.as_os_str(),
                    source.as_os_str(),
                ]),
        )
        .expect("valid verification arguments");
        let crate::KotoCommand::Verify(options) = cli.command else {
            panic!("expected verify");
        };
        run(options).expect("successful comparison");
        let text = std::fs::read_to_string(output).expect("proof report");
        let value: Value = json::from_str(&text).expect("valid JSON");
        value["subject"].clone()
    }

    #[test]
    fn include_artifacts_reports_complete_images_in_logical_path_order_only_on_request() {
        let root = tempfile_directory().expect("a private directory");
        let contracts = root.join("contracts/app");
        let compiled = root.join("artifacts/compiled/dlmm");
        std::fs::create_dir_all(&contracts).unwrap();
        std::fs::create_dir_all(&compiled).unwrap();
        let session = CompilerSession::default();
        let mut expected = Vec::new();
        for (name, answer) in [("pool", 1), ("router", 2)] {
            let source = format!(
                "seiyaku {name} {{ view fn quote() authorize(anyone) -> int {{ {answer} }} }}"
            );
            let image = session
                .build(CompileRequest {
                    source: &source,
                    source_name: Some("dependency.ko"),
                })
                .unwrap()
                .artifact;
            std::fs::write(compiled.join(format!("{name}.to")), &image).unwrap();
            expected.push((
                format!("artifacts/compiled/dlmm/{name}.to"),
                hex_lower(&image),
            ));
        }
        let app = contracts.join("app.ko");
        std::fs::write(
            &app,
            r#"seiyaku App {
                import seiyaku "../../artifacts/compiled/dlmm/router.to" as Router;
                import seiyaku "../../artifacts/compiled/dlmm/pool.to" as Pool;
                view fn answer() authorize(anyone) -> int ensures(result == 42) { 42 }
            }"#,
        )
        .unwrap();
        let graph = discover_source_link_request(&app, &root, vec![], vec![]).unwrap();
        let built = session.build_source_bundle(graph).unwrap().artifact;
        let ordinary = checked_subject(&root, &app, &[]);
        assert!(ordinary.get("artifact_hex").is_none());
        assert!(ordinary.get("imports").is_none());
        let subject = checked_subject(&root, &app, &["--include-artifacts"]);
        assert_eq!(subject["artifact_hex"], Value::String(hex_lower(&built)));
        let imports = subject["imports"].as_array().expect("import inventory");
        assert_eq!(imports.len(), expected.len());
        for (row, (name, image)) in imports.iter().zip(expected) {
            assert_eq!(row["path"], Value::String(name));
            assert_eq!(row["artifact_hex"], Value::String(image));
        }
        std::fs::write(
            &app,
            "seiyaku Solo { view fn one() authorize(anyone) -> int ensures(result == 1) { 1 } }",
        )
        .unwrap();
        let solo = checked_subject(&root, &app, &["--include-artifacts"]);
        assert_eq!(solo["imports"], Value::Array(vec![]));
        assert_ne!(solo["artifact_hex"], subject["artifact_hex"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_independent_checker_is_listed_with_its_version() {
        let project = tempfile_directory().expect("a private directory");
        std::fs::write(project.join("lean-toolchain"), "leanprover/lean4:v4.30.0\n")
            .expect("a toolchain pin");
        let version = lean_version_of(&project).expect("a pinned version");
        std::fs::remove_dir_all(&project).expect("remove the directory");
        assert_eq!(version, "4.30.0");
        assert!(lean_version_of(&project).is_err());
        let mut value = document(&report(SOURCE), "gate.ko", "abc");
        note_checker(&mut value, "lean", &version, "checked");
        let text = json::to_json(&value).expect("serializes");
        assert!(
            text.contains("{\"name\":\"lean\",\"status\":\"checked\",\"version\":\"4.30.0\"}"),
            "{text}"
        );
    }

    #[test]
    fn the_table_states_how_much_bytecode_was_compared() {
        let report = CompilerSession::default()
            .verify(
                CompileRequest {
                    source: SOURCE,
                    source_name: Some("gate.ko"),
                },
                &VerificationOptions {
                    bytecode: true,
                    ..VerificationOptions::default()
                },
            )
            .expect("the source checks");
        let text = table(&report, "gate.ko");
        assert!(
            text.contains("bytecode checked: 2 of 2 public functions implement their source"),
            "{text}"
        );
        assert!(text.contains("  bytecode raise"), "{text}");
        assert!(!table(&self::report(SOURCE), "gate.ko").contains("bytecode checked"));
    }

    #[test]
    fn lean_files_of_bytecode_do_not_replace_those_of_the_source() {
        let report = CompilerSession::default()
            .verify(
                CompileRequest {
                    source: "seiyaku Gate { permission Operator; state int level; hajimari() { level = 1; } kotoage fn raise(int by) authorize(Operator) ensures(level == old(level) + by) { level = level + by; } }",
                    source_name: Some("gate.ko"),
                },
                &VerificationOptions {
                    bytecode: true,
                    emit_lean: true,
                    ..VerificationOptions::default()
                },
            )
            .expect("the source checks");
        let names: Vec<String> = lean_files(&report)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert!(names.contains(&"Gate_raise.lean".to_owned()), "{names:?}");
        assert!(
            names.contains(&"Gate_raise_bytecode.lean".to_owned()),
            "{names:?}"
        );
    }

    /// A verified callee, its artifact and a caller that imports it, in a private directory.
    fn callee_project(callee: &str) -> (PathBuf, PathBuf, PathBuf) {
        callee_project_with(callee, QUAD_CALLER)
    }

    const QUAD_CALLER: &str = r#"seiyaku Caller {
    import seiyaku "./pool.to" as Pool;
    view fn quad(bytes address, int amount) authorize(anyone) -> int
        ensures(result == amount * 4)
    {
        let pool = Pool::at(address: address);
        let doubled = pool.double(amount: amount);
        doubled * 2
    }
}
"#;

    /// [`callee_project`] with another caller.
    fn callee_project_with(callee: &str, caller_source: &str) -> (PathBuf, PathBuf, PathBuf) {
        let directory = tempfile_directory().expect("a private directory");
        let pool = directory.join("pool.ko");
        std::fs::write(&pool, callee).expect("write the callee");
        let artifact = CompilerSession::default()
            .build(CompileRequest {
                source: callee,
                source_name: Some("pool.ko"),
            })
            .expect("the callee builds")
            .artifact;
        std::fs::write(directory.join("pool.to"), artifact).expect("write the artifact");
        let caller = directory.join("caller.ko");
        std::fs::write(&caller, caller_source).expect("write the caller");
        (directory, pool, caller)
    }

    const POOL: &str = "seiyaku Pool { error enum PoolError { Bad = 1 } view fn double(int amount) authorize(anyone) -> int requires(amount >= 0 && amount <= 1000, PoolError::Bad) ensures(result == amount * 2) { amount * 2 } }";

    fn verify_with_callees(caller: &Path, callees: &[&Path]) -> VerificationReport {
        verify_calls(caller, callees, false)
    }

    fn verify_calls(caller: &Path, callees: &[&Path], queued_ledger: bool) -> VerificationReport {
        let driver = BuildDriver::new(CompilerSession::default(), "koto-verify-test");
        let graph = |source: &Path| {
            let root = source_root_for_input(source, None).expect("a source root");
            discover_source_link_request(source, &root, Vec::new(), Vec::new())
                .expect("the sources link")
        };
        let mut options = VerificationOptions {
            queued_ledger,
            ..VerificationOptions::default()
        };
        for callee in callees {
            let specification = driver
                .verify_callee(graph(callee), &options)
                .expect("the callee checks");
            options.callees.push(specification);
        }
        driver
            .verify_project(graph(caller), &options)
            .expect("the caller checks")
    }

    #[test]
    fn queued_method_proof_cannot_assume_entry_balances_are_nonnegative() {
        let source = r"seiyaku Opening {
    kotoage fn check(AccountId who, AssetDefinitionId asset) authorize(anyone)
        ensures(ledger::asset::balance(account: who, asset_definition: asset) >= 0)
        ensures(ledger::asset::total_supply(asset_definition: asset) >= 0)
    {}
}";
        let (directory, _, caller) = callee_project_with(POOL, source);
        assert!(verify_with_callees(&caller, &[]).is_proved());
        let report = verify_calls(&caller, &[], true);
        assert!(!report.is_proved(), "{}", table(&report, "caller.ko"));
        assert_eq!(report.obligations().count(), 2);
        assert_eq!(report.count(ObligationStatus::Proved), 0);
        std::fs::remove_dir_all(&directory).expect("remove the directory");
    }

    fn nested_ledger_project() -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let pool = r"seiyaku Pool {
    kotoage fn pay(AccountId src, AccountId dst, AssetDefinitionId asset) authorize(anyone)
        ensures(ledger::asset::total_supply(asset_definition: asset) == old(ledger::asset::total_supply(asset_definition: asset)))
    {
        ledger::asset::transfer(source: src, destination: dst, asset_definition: asset, amount: 1);
    }
}";
        let middle = r#"seiyaku Middle {
    import seiyaku "./pool.to" as Pool;
    kotoage fn relay(bytes target, AccountId src, AccountId dst, AssetDefinitionId asset) authorize(anyone)
        ensures(ledger::asset::total_supply(asset_definition: asset) == old(ledger::asset::total_supply(asset_definition: asset)))
    {
        ledger::asset::transfer(source: src, destination: dst, asset_definition: asset, amount: 1);
        Pool::at(address: target).pay(src: src, dst: dst, asset: asset);
    }
}"#;
        let outer = r#"seiyaku Outer {
    import seiyaku "./middle.to" as Middle;
    kotoage fn send(bytes venue, bytes target, AccountId src, AccountId dst, AssetDefinitionId asset) authorize(anyone)
        ensures(ledger::asset::total_supply(asset_definition: asset) == old(ledger::asset::total_supply(asset_definition: asset)))
    {
        Middle::at(address: venue).relay(target: target, src: src, dst: dst, asset: asset);
    }
}"#;
        let (directory, leaf, caller) = callee_project_with(pool, outer);
        let relay = directory.join("middle.ko");
        std::fs::write(&relay, middle).expect("write the middle source");
        let graph = discover_source_link_request(&relay, &directory, Vec::new(), Vec::new())
            .expect("the middle source links");
        let driver = BuildDriver::new(CompilerSession::default(), "koto-verify-test");
        let mut options = VerificationOptions {
            queued_ledger: true,
            ..VerificationOptions::default()
        };
        let dependency =
            discover_source_link_request(&leaf, &directory, Vec::new(), Vec::new()).unwrap();
        let proof = driver.verify_callee(dependency, &options).unwrap();
        options.callees.push(proof);
        let driver = driver.with_verification(options);
        let image = driver
            .compile_project(graph, "middle.ko")
            .expect("the middle source builds");
        std::fs::write(directory.join("middle.to"), image.artifact).expect("write middle artifact");
        (directory, leaf, relay, caller)
    }

    #[test]
    fn nested_ledger_clauses_need_the_complete_proved_chain() {
        let (directory, leaf, relay, caller) = nested_ledger_project();
        let full = verify_calls(&caller, &[&leaf, &relay], true);
        let text = table(&full, "caller.ko");
        assert!(full.is_proved(), "{text}");
        for name in ["Pool", "Middle"] {
            assert!(
                text.contains(&format!("calls enter `{name}` only as the artifact")),
                "{text}"
            );
        }
        // An ordinary callee has an entry premise the queued debit cannot establish.
        assert!(!verify_with_callees(&caller, &[&leaf, &relay]).is_proved());
        assert!(!verify_calls(&caller, &[&relay], true).is_proved());
        assert!(!verify_calls(&caller, &[&relay, &leaf], true).is_proved());
        let pool = std::fs::read_to_string(&leaf).expect("read the leaf");
        std::fs::write(&leaf, pool.replace("amount: 1", "amount: 2")).expect("replace leaf");
        assert!(!verify_calls(&caller, &[&leaf, &relay], true).is_proved());
        std::fs::remove_dir_all(&directory).expect("remove the directory");
    }

    #[test]
    fn reused_middle_proof_requires_its_exact_ledger_dependencies() {
        let (directory, leaf, relay, caller) = nested_ledger_project();
        let driver = BuildDriver::new(CompilerSession::default(), "koto-verify-test");
        let graph = |source: &Path| {
            discover_source_link_request(source, &directory, Vec::new(), Vec::new())
                .expect("the sources link")
        };
        let prove = |source: &Path, options: &VerificationOptions| {
            driver
                .verify_callee(graph(source), options)
                .expect("the callee checks")
        };
        let check = |options: &VerificationOptions| {
            driver
                .verify_project(graph(&caller), options)
                .expect("the caller checks")
        };
        let queued = VerificationOptions {
            queued_ledger: true,
            ..VerificationOptions::default()
        };
        let pool = prove(&leaf, &queued);
        let mut chain = queued.clone();
        chain.callees.push(pool.clone());
        let middle = prove(&relay, &chain);
        assert!(middle.is_proved());
        chain.callees.push(middle.clone());
        assert!(check(&chain.clone()).is_proved());

        let mut detached = queued.clone();
        detached.callees.push(middle.clone());
        assert!(!check(&detached).is_proved());
        assert!(!prove(&caller, &detached).is_proved());
        detached.callees.push(pool.clone());
        assert!(!check(&detached).is_proved());

        let mut ordinary = chain.clone();
        ordinary.queued_ledger = false;
        let report = check(&ordinary);
        assert!(!report.is_proved());
        assert!(table(&report, "caller.ko").contains("different ledger entry rule"));

        // Re-proving the pair makes another valid chain. Its middle proof must
        // remain paired with the leaf that justified it.
        let mut fresh = queued.clone();
        fresh.callees.push(prove(&leaf, &queued));
        let replacement = prove(&relay, &fresh);
        assert_eq!(replacement.code_hash(), middle.code_hash());
        fresh.callees.push(replacement.clone());
        assert!(check(&fresh).is_proved());
        chain.callees[1] = replacement;
        assert!(!check(&chain).is_proved());

        // Weakening the supply clause leaves an identical executable and a
        // proved source. The old middle proof still needs the original clause.
        let source = std::fs::read_to_string(&leaf).expect("read the leaf");
        let plain = source
            .lines()
            .map(|line| {
                if line.contains("ensures(") {
                    "        ensures(true)"
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&leaf, plain).expect("remove the supply clause");
        let weaker = prove(&leaf, &queued);
        assert!(weaker.is_proved());
        assert_eq!(weaker.code_hash(), pool.code_hash());
        let mut substituted = queued;
        substituted.callees.push(weaker);
        assert!(!prove(&relay, &substituted).is_proved());
        substituted.callees.push(middle);
        let report = check(&substituted);
        assert!(!report.is_proved());
        assert!(table(&report, "caller.ko").contains("original proof dependencies in order"));
        std::fs::remove_dir_all(&directory).expect("remove the directory");
    }

    #[test]
    fn a_verified_callee_states_what_a_call_returns() {
        let (directory, pool, caller) = callee_project(POOL);
        let without = verify_with_callees(&caller, &[]);
        assert!(!without.is_proved(), "{}", table(&without, "caller.ko"));
        let with = verify_with_callees(&caller, &[&pool]);
        let text = table(&with, "caller.ko");
        assert!(with.is_proved(), "{text}");
        assert!(
            text.contains("calls enter `Pool` only as the artifact"),
            "{text}"
        );
        assert!(text.contains("its bytecode was not compared"), "{text}");
        std::fs::remove_dir_all(&directory).expect("remove the directory");
    }

    const PAYER: &str = r"seiyaku Payer {
    error enum PayError { Same = 1 }
    kotoage fn pay(AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount) authorize(anyone)
        requires(source != destination, PayError::Same)
        ensures(ledger::asset::balance(account: destination, asset_definition: asset) == old(ledger::asset::balance(account: destination, asset_definition: asset)) + amount)
    {
        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
    }
    kotoage fn try_pay(AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount, bool refuse) authorize(anyone) -> Result<int, PayError>
        requires(source != destination, PayError::Same)
        ensures(implies(result.is_ok(), ledger::asset::balance(account: destination, asset_definition: asset) == old(ledger::asset::balance(account: destination, asset_definition: asset)) + amount))
    {
        ledger::asset::transfer(source: source, destination: destination, asset_definition: asset, amount: amount);
        if refuse { return Result::err(PayError::Same); }
        Result::ok(1)
    }
}";

    const ROUTER: &str = r#"seiyaku Router {
    import seiyaku "./pool.to" as Payer;
    kotoage fn route(bytes address, AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount) authorize(anyone)
        ensures(ledger::asset::balance(account: destination, asset_definition: asset) == old(ledger::asset::balance(account: destination, asset_definition: asset)) + amount)
    {
        let payer = Payer::at(address: address);
        payer.pay(source: source, destination: destination, asset: asset, amount: amount);
    }
    kotoage fn try_route(bytes address, AccountId source, AccountId destination, AssetDefinitionId asset, quantity amount, bool refuse) authorize(anyone) -> bool
        ensures(implies(result, ledger::asset::balance(account: destination, asset_definition: asset) == old(ledger::asset::balance(account: destination, asset_definition: asset)) + amount))
    {
        let payer = Payer::at(address: address);
        let paid = payer.try_pay(source: source, destination: destination, asset: asset, amount: amount, refuse: refuse);
        paid.is_ok()
    }
}
"#;

    #[test]
    fn a_callee_ledger_clause_holds_after_a_call_that_returned() {
        let (directory, payer, caller) = callee_project_with(PAYER, ROUTER);
        let without = verify_with_callees(&caller, &[]);
        assert!(!without.is_proved(), "{}", table(&without, "caller.ko"));
        let with = verify_with_callees(&caller, &[&payer]);
        assert!(with.is_proved(), "{}", table(&with, "caller.ko"));
        std::fs::remove_dir_all(&directory).expect("remove the directory");
        // The callee queues the transfer and may still return `Err`, which rolls it back: the
        // caller cannot claim the payment without checking the result.
        let unchecked = ROUTER.replace(
            "ensures(implies(result, ledger::asset::balance",
            "ensures(implies(true, ledger::asset::balance",
        );
        let (directory, payer, caller) = callee_project_with(PAYER, &unchecked);
        let report = verify_with_callees(&caller, &[&payer]);
        assert!(!report.is_proved(), "{}", table(&report, "caller.ko"));
        std::fs::remove_dir_all(&directory).expect("remove the directory");
    }

    const MINTER: &str = r"seiyaku Minter {
    error enum MintError { Bad = 1 }
    fn noisy(AccountId account, AssetDefinitionId asset) -> MintError {
        ledger::asset::mint(account: account, asset_definition: asset, amount: 1);
        MintError::Bad
    }
    kotoage fn touch(AccountId account, AssetDefinitionId asset) authorize(anyone)
        requires(true, noisy(account, asset))
        ensures(ledger::asset::total_supply(asset_definition: asset) == old(ledger::asset::total_supply(asset_definition: asset)))
    {
    }
}";

    #[test]
    fn an_effectful_entry_check_is_rejected_before_a_callee_proof_can_be_used() {
        let directory = tempfile_directory().expect("a private directory");
        let minter = directory.join("minter.ko");
        std::fs::write(&minter, MINTER).expect("write the callee");
        let graph = discover_source_link_request(&minter, &directory, Vec::new(), Vec::new())
            .expect("discover the callee source");
        let driver = BuildDriver::new(CompilerSession::default(), "koto-verify-test");
        let errors = driver
            .verify_callee(graph, &VerificationOptions::default())
            .err()
            .expect("a mint in a requires error violates purity")
            .into_diagnostics()
            .expect("callee diagnostics");
        assert!(
            errors.diagnostics.iter().any(|d| d.code == "E_SPEC_IMPURE"),
            "{}",
            errors.render_human()
        );
        std::fs::remove_dir_all(&directory).expect("remove the directory");
    }

    const LISTER: &str = "seiyaku Lister { view fn first(List<int, 4> items) authorize(anyone) -> int ensures(implies(old(items).len() > 0, result == old(items).get(0).unwrap_or(0))) { items.get(0).unwrap_or(0) } view fn pair(int a) authorize(anyone) -> List<int, 4> ensures(result.len() == 2) ensures(result.get(1).unwrap_or(0) == a) { [a, a] } }";

    const LIST_CALLER: &str = r#"seiyaku Caller {
    import seiyaku "./pool.to" as Lister;
    view fn head(bytes address) authorize(anyone) -> int
        ensures(result == 7)
    {
        let lister = Lister::at(address: address);
        let List<int, 4> items = [7, 8];
        lister.first(items: items)
    }
    view fn second(bytes address, int a) authorize(anyone) -> int
        ensures(result == a)
    {
        let lister = Lister::at(address: address);
        let pair = lister.pair(a: a);
        pair.get(1).unwrap_or(0)
    }
}
"#;

    #[test]
    fn a_callee_clause_about_lists_uses_the_caller_argument_and_the_result() {
        let (directory, lister, caller) = callee_project_with(LISTER, LIST_CALLER);
        let without = verify_with_callees(&caller, &[]);
        assert!(!without.is_proved(), "{}", table(&without, "caller.ko"));
        let with = verify_with_callees(&caller, &[&lister]);
        assert!(with.is_proved(), "{}", table(&with, "caller.ko"));
        std::fs::remove_dir_all(&directory).expect("remove the directory");
        // Without `old` the clause is about the callee's copy, which it may have changed.
        let current = LISTER.replace(
            "implies(old(items).len() > 0, result == old(items).get(0).unwrap_or(0))",
            "implies(items.len() > 0, result == items.get(0).unwrap_or(0))",
        );
        let (directory, lister, caller) = callee_project_with(&current, LIST_CALLER);
        let report = verify_with_callees(&caller, &[&lister]);
        assert!(!report.is_proved(), "{}", table(&report, "caller.ko"));
        std::fs::remove_dir_all(&directory).expect("remove the directory");
    }

    #[test]
    fn a_callee_of_other_code_or_without_proof_is_not_used() {
        let (directory, _, caller) = callee_project(POOL);
        // The same interface with another body compiles to another artifact.
        let other = directory.join("other.ko");
        std::fs::write(
            &other,
            POOL.replace("{ amount * 2 }", "{ amount + amount }"),
        )
        .expect("write another callee");
        let report = verify_with_callees(&caller, &[&other]);
        let text = table(&report, "caller.ko");
        assert!(!report.is_proved(), "{text}");
        assert!(
            text.contains("does not compile to an artifact this seiyaku calls"),
            "{text}"
        );
        // The same code with a postcondition that is not proved.
        let (directory_b, _, caller_b) = callee_project(POOL);
        let unproved = directory_b.join("unproved.ko");
        std::fs::write(
            &unproved,
            POOL.replace(
                "ensures(result == amount * 2)",
                "ensures(result == amount * 4)",
            ),
        )
        .expect("write an unproved callee");
        let report = verify_with_callees(&caller_b, &[&unproved]);
        let text = table(&report, "caller.ko");
        assert!(!report.is_proved(), "{text}");
        assert!(
            text.contains("is not proved, so its clauses are not used"),
            "{text}"
        );
        std::fs::remove_dir_all(&directory).expect("remove the directory");
        std::fs::remove_dir_all(&directory_b).expect("remove the directory");
    }

    #[test]
    fn strict_coverage_does_not_silently_trust_an_unsupplied_import() {
        let (directory, _, caller) = callee_project(POOL);
        let graph = discover_source_link_request(&caller, &directory, vec![], vec![]).unwrap();
        let driver = BuildDriver::new(CompilerSession::default(), "check-imports");
        let report = driver
            .verify_project(
                graph,
                &VerificationOptions {
                    require_coverage: true,
                    bytecode: true,
                    ..VerificationOptions::default()
                },
            )
            .unwrap();
        assert!(!report.is_proved());
        assert!(
            report
                .obligations()
                .any(|(unit, item)| unit.kind == "callee"
                    && item.title.contains("every called artifact"))
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn an_unspecified_unit_says_so() {
        let source = "seiyaku Plain { view fn one() authorize(anyone) -> int { 1 } }";
        let report = report(source);
        assert!(!report.is_proved());
        assert!(table(&report, "plain.ko").contains("states no specification"));
        assert_eq!(check_with_lean(Path::new("."), &report).unwrap(), "not_run");
    }
}
