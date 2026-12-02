//! `koto verify`: prove the specification of a seiyaku.
//!
//! Every obligation is discharged by the proof kernel built into the toolchain; no external program
//! is needed. The optional Lean export lets an independent checker re-check the certificates.
use super::{
    CompileCapabilities, DiagnosticFormat, KotoError, SourceSelection, build_error, display_path,
    source_root_for_input,
};
use clap::{Args, ValueEnum};
use kotodama_lang::{
    compiler::CompilerOptions,
    driver::{BuildDriver, atomic_write_if_changed, discover_source_link_request},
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
    /// Also compile the seiyaku and compare the emitted bytecode with its source (Level 3).
    #[arg(long)]
    bytecode: bool,
    /// Source of a seiyaku this one imports. It is verified first; when it compiles to the
    /// imported artifact, calls to that artifact may rely on its proved `ensures` about the
    /// parameters and the result. Repeat for several callees.
    #[arg(long, value_name = "SOURCE")]
    callee: Vec<PathBuf>,
    #[command(flatten)]
    capabilities: CompileCapabilities,
    #[command(flatten)]
    selection: SourceSelection,
    /// Seiyaku source to verify.
    #[arg(value_name = "SOURCE")]
    source: PathBuf,
}

/// Run `koto verify`.
pub fn run(args: VerifyArgs) -> Result<(), KotoError> {
    let VerifyArgs {
        format,
        report: report_path,
        emit_lean,
        lean,
        bytecode,
        callee,
        capabilities,
        selection,
        source,
    } = args;
    let root =
        source_root_for_input(&source, selection.source_root.as_deref()).map_err(KotoError::Io)?;
    let graph = discover_source_link_request(&source, &root, Vec::new(), Vec::new())
        .map_err(|error| build_error(DiagnosticFormat::Human, error))?;
    let source_hash = iroha_crypto::Hash::new(graph.root.source.as_bytes()).to_string();
    let session = CompilerSession::new(CompilerOptions {
        force_zk: capabilities.zk,
        chain_discriminant: capabilities.chain_discriminant(),
        ..CompilerOptions::default()
    });
    let driver = BuildDriver::new(session, "koto-verify");
    let mut options = VerificationOptions {
        emit_lean: emit_lean.is_some() || lean.is_some(),
        bytecode,
        ..VerificationOptions::default()
    };
    for callee in &callee {
        let root = source_root_for_input(callee, None).map_err(KotoError::Io)?;
        let graph = discover_source_link_request(callee, &root, Vec::new(), Vec::new())
            .map_err(|error| build_error(DiagnosticFormat::Human, error))?;
        let specification = driver
            .verify_callee(graph, &options)
            .map_err(|error| build_error(DiagnosticFormat::Human, error))?;
        options.callees.push(specification);
    }
    let report = driver
        .verify_project(graph, &options)
        .map_err(|error| build_error(DiagnosticFormat::Human, error))?;
    let mut document = document(&report, &display_path(&source), &source_hash);
    if let Some(directory) = &emit_lean {
        write_lean(directory, &report)?;
    }
    let mut lean_version = None;
    if let Some(project) = &lean {
        let version = lean_version_of(project)?;
        let status = check_with_lean(project, &report)?;
        note_checker(&mut document, "lean", &version, status);
        lean_version = Some(version);
        if status != "checked" {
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
            if let Some(version) = lean_version {
                println!("  Lean {version} accepted every certificate");
            }
        }
        VerifyFormat::Json => println!("{rendered}"),
    }
    if report.is_proved() {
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

/// One Lean file per function: its name and text.
fn lean_files(report: &VerificationReport) -> Vec<(String, String)> {
    let mut files = Vec::new();
    for unit in &report.units {
        let theorems: Vec<&String> = unit
            .obligations
            .iter()
            .filter_map(|obligation| obligation.lean.as_ref())
            .collect();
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
        let name: String = format!("{}_{}{part}", report.subject, unit.name)
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        files.push((format!("{name}.lean"), text));
    }
    files
}

fn write_lean(directory: &Path, report: &VerificationReport) -> Result<(), KotoError> {
    for (name, text) in lean_files(report) {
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

/// Check every exported certificate with the project's pinned Lean.
fn check_with_lean(project: &Path, report: &VerificationReport) -> Result<&'static str, KotoError> {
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
    for (name, text) in lean_files(report) {
        let path = directory.join(name);
        std::fs::write(&path, text).map_err(|error| {
            KotoError::Io(format!("cannot write `{}`: {error}", path.display()))
        })?;
        let checked = lake(&["env".as_ref(), "lean".as_ref(), path.as_os_str()])?;
        if !checked.status.success() {
            eprintln!("{}", String::from_utf8_lossy(&checked.stdout));
            status = "failed";
        }
    }
    let _ = std::fs::remove_dir_all(&directory);
    Ok(status)
}

/// A fresh private directory for one Lean run.
fn tempfile_directory() -> Result<PathBuf, KotoError> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let prefix = format!("koto-verify-{}-{nanos}", std::process::id());
    create_private_directory(&std::env::temp_dir(), &prefix)
}

// Calls can see the same clock tick. Claim each name atomically so concurrent
// verifiers and entries left by an earlier run keep their own files.
fn create_private_directory(parent: &Path, prefix: &str) -> Result<PathBuf, KotoError> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(false); // An existing directory must report a collision.
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    for suffix in 0..=u32::MAX {
        let path = parent.join(format!("{prefix}-{suffix}"));
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(KotoError::Io(format!(
                    "cannot create `{}`: {error}",
                    path.display()
                )));
            }
        }
    }
    Err(KotoError::Io(format!(
        "all temporary names for {prefix} are occupied"
    )))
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
    if total == 0 {
        let _ = writeln!(
            out,
            "`{}` ({source}) states no specification",
            report.subject
        );
        return out;
    }
    let _ = writeln!(
        out,
        "{} ({source}): {proved} of {total} obligations proved",
        report.subject
    );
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
        std::fs::write(
            &caller,
            r#"seiyaku Caller {
    import seiyaku "./pool.to" as Pool;
    view fn quad(bytes address, int amount) authorize(anyone) -> int
        ensures(result == amount * 4)
    {
        let pool = Pool::at(address: address);
        let doubled = pool.double(amount: amount);
        doubled * 2
    }
}
"#,
        )
        .expect("write the caller");
        (directory, pool, caller)
    }

    const POOL: &str = "seiyaku Pool { error enum PoolError { Bad = 1 } view fn double(int amount) authorize(anyone) -> int requires(amount >= 0 && amount <= 1000, PoolError::Bad) ensures(result == amount * 2) { amount * 2 } }";

    fn verify_with_callees(caller: &Path, callees: &[&Path]) -> VerificationReport {
        let driver = BuildDriver::new(CompilerSession::default(), "koto-verify-test");
        let graph = |source: &Path| {
            let root = source_root_for_input(source, None).expect("a source root");
            discover_source_link_request(source, &root, Vec::new(), Vec::new())
                .expect("the sources link")
        };
        let mut options = VerificationOptions::default();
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
    fn simultaneous_verifiers_claim_distinct_private_directories() {
        let root = tempfile_directory().expect("private test root");
        let occupied = root.join("same-tick-0");
        std::fs::create_dir(&occupied).unwrap();
        std::fs::write(occupied.join("existing"), b"kept").unwrap();
        let barrier = std::sync::Barrier::new(4);
        let paths = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        create_private_directory(&root, "same-tick")
                            .expect("own verifier directory")
                    })
                })
                .collect();
            threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect::<std::collections::BTreeSet<_>>()
        });
        assert_eq!(paths.len(), 4);
        assert!(!paths.contains(&occupied));
        assert_eq!(std::fs::read(occupied.join("existing")).unwrap(), b"kept");
        #[cfg(unix)]
        for path in &paths {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        assert!(create_private_directory(&root.join("missing"), "same-tick").is_err());
        std::fs::remove_dir_all(root).unwrap();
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
    fn an_unspecified_unit_says_so() {
        let source = "seiyaku Plain { view fn one() authorize(anyone) -> int { 1 } }";
        assert!(table(&report(source), "plain.ko").contains("states no specification"));
    }
}
