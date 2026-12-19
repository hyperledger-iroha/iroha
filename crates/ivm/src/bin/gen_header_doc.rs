//! Generate or check header policy sections in `specs/ivm_header*.md`. Usage:
//!   cargo run -p ivm --features dev-tools --bin gen_header_doc -- --write
//!   cargo run -p ivm --features dev-tools --bin gen_header_doc -- --check
//!   cargo run -p ivm --features dev-tools --bin gen_header_doc -- --write --root /tmp/ivm-doc-stage
use std::path::{Path, PathBuf};
mod support;
use support::{GeneratedOutput, parse_generation_options, sync_generated_outputs};
const LAYOUT_BEGIN: &str = "<!-- BEGIN GENERATED HEADER LAYOUT -->";
const LAYOUT_END: &str = "<!-- END GENERATED HEADER LAYOUT -->";
const POLICY_BEGIN: &str = "<!-- BEGIN GENERATED HEADER POLICY -->";
const POLICY_END: &str = "<!-- END GENERATED HEADER POLICY -->";
fn render_header_layout_markdown() -> String {
    let layout = ivm::HEADER_LAYOUT;
    format!(
        "Every ABI V1 host profile uses a {}-byte header. Byte ranges exclude the end offset.\n\n\
         | Bytes | Field | Encoding |\n\
         |---|---|---|\n\
         | 0..4 | Magic | `IVM\\0` |\n\
         | 4 | `version_major` | `u8` |\n\
         | 5 | `version_minor` | `u8` |\n\
         | 6 | `mode` | `u8` feature bits |\n\
         | {}..{} | `max_cycles` | Little-endian `u64` ZK trace bound |\n\
         | {} | `abi_version` | `u8` |\n\
         | {}..{} | `abi_hash` | Iroha Hash v1 of the canonical host profile descriptor |\n",
        layout.size,
        layout.budget_offset,
        layout.abi_version_offset,
        layout.abi_version_offset,
        layout.abi_hash_offset,
        layout.size,
    )
}
fn render_header_policy_markdown() -> String {
    let zk = ivm::ivm_mode::ZK;
    format!(
        "| Field | ABI V1 |\n\
         |---|---|\n\
         | version_major | 1 |\n\
         | version_minor | 1 |\n\
         | mode (known bits) | ZK=0x{zk:02x} |\n\
         | max_cycles | Nonzero with ZK, zero otherwise. The caller supplies gas. |\n\
         | abi_version | 1 |\n"
    )
}
fn header_doc_paths(source_dir: &Path) -> Vec<PathBuf> {
    vec![source_dir.join("ivm_header.md")]
}
fn replace_generated_section(
    text: &str,
    begin_marker: &str,
    end_marker: &str,
    expected: &str,
) -> Result<String, String> {
    let begin_matches = text.match_indices(begin_marker).collect::<Vec<_>>();
    if begin_matches.len() != 1 {
        return Err(format!(
            "expected exactly one begin marker `{begin_marker}`, found {}",
            begin_matches.len()
        ));
    }
    let end_matches = text.match_indices(end_marker).collect::<Vec<_>>();
    if end_matches.len() != 1 {
        return Err(format!(
            "expected exactly one end marker `{end_marker}`, found {}",
            end_matches.len()
        ));
    }
    let begin = begin_matches[0].0;
    let end_start = end_matches[0].0;
    if end_start <= begin {
        return Err(format!(
            "end marker `{end_marker}` precedes begin marker `{begin_marker}`"
        ));
    }
    let end = end_start + end_marker.len();
    let mut rendered = text.to_owned();
    rendered.replace_range(begin..end, expected);
    Ok(rendered)
}
fn render_header_document(
    text: &str,
    include_layout: bool,
    expected_layout: &str,
    expected_policy: &str,
) -> Result<String, String> {
    let rendered = if include_layout {
        replace_generated_section(text, LAYOUT_BEGIN, LAYOUT_END, expected_layout)?
    } else {
        text.to_owned()
    };
    replace_generated_section(&rendered, POLICY_BEGIN, POLICY_END, expected_policy)
}
fn prepare_header_outputs(
    paths: &[PathBuf],
    expected_layout: &str,
    expected_policy: &str,
) -> Result<Vec<GeneratedOutput>, String> {
    paths
        .iter()
        .map(|path| {
            let include_layout =
                path.file_name().and_then(|name| name.to_str()) == Some("ivm_header.md");
            GeneratedOutput::render(path, |text| {
                render_header_document(text, include_layout, expected_layout, expected_policy)
            })
        })
        .collect()
}
fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|path| path.parent())
        .expect("workspace root")
        .to_path_buf()
}
fn main() {
    let options = match parse_generation_options(std::env::args().skip(1), workspace_root()) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    let source_dir = options.root.join("specs");
    let layout = render_header_layout_markdown();
    let expected_layout = format!("{LAYOUT_BEGIN}\n{layout}{LAYOUT_END}");
    let table = render_header_policy_markdown();
    let expected_policy = format!("{POLICY_BEGIN}\n{table}{POLICY_END}");
    let paths = header_doc_paths(&source_dir);
    let outputs = prepare_header_outputs(&paths, &expected_layout, &expected_policy)
        .unwrap_or_else(|error| panic!("render IVM header documents: {error}"));
    let regenerate_command =
        "cargo run --locked -p ivm --features dev-tools --bin gen_header_doc -- --write";
    let updated = sync_generated_outputs(&outputs, options.mode, regenerate_command)
        .unwrap_or_else(|error| panic!("{error}"));
    for path in updated {
        eprintln!("updated: {}", path.display());
    }
}
#[cfg(test)]
mod tests {
    use super::{
        LAYOUT_BEGIN, LAYOUT_END, POLICY_BEGIN, POLICY_END, prepare_header_outputs,
        render_header_document,
    };
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT_TEMP_DIRECTORY: AtomicU64 = AtomicU64::new(0);
    #[test]
    fn header_layout_uses_one_abi_v1_geometry() {
        let layout = super::render_header_layout_markdown();
        assert!(layout.contains("48-byte header"));
        assert!(layout.contains("| 7..15 | `max_cycles`"));
        assert!(layout.contains("| 16..48 | `abi_hash`"));
        let policy = super::render_header_policy_markdown();
        assert!(policy.contains("| mode (known bits) | ZK=0x01 |"));
        assert!(policy.contains("Nonzero with ZK, zero otherwise."));
    }
    #[test]
    fn english_header_replaces_layout_and_policy() {
        let current = format!(
            "intro\n{LAYOUT_BEGIN}\nstale-layout\n{LAYOUT_END}\nmiddle\n{POLICY_BEGIN}\nstale-policy\n{POLICY_END}\ntail\n"
        );
        let expected_layout = format!("{LAYOUT_BEGIN}\nlayout\n{LAYOUT_END}");
        let expected_policy = format!("{POLICY_BEGIN}\npolicy\n{POLICY_END}");
        let expected = format!("intro\n{expected_layout}\nmiddle\n{expected_policy}\ntail\n");
        assert_eq!(
            render_header_document(&current, true, &expected_layout, &expected_policy)
                .expect("replace English generated sections"),
            expected
        );
        assert!(
            render_header_document(
                &format!("{LAYOUT_END}\n{LAYOUT_BEGIN}\n{POLICY_BEGIN}\nstale\n{POLICY_END}"),
                true,
                &expected_layout,
                &expected_policy,
            )
            .is_err()
        );
        assert!(
            render_header_document(
                &format!(
                    "{LAYOUT_BEGIN}\none\n{LAYOUT_END}\n{LAYOUT_BEGIN}\ntwo\n{LAYOUT_END}\n{POLICY_BEGIN}\nstale\n{POLICY_END}"
                ),
                true,
                &expected_layout,
                &expected_policy,
            )
            .is_err()
        );
    }
    #[test]
    fn late_marker_failure_does_not_publish_earlier_document() {
        let unique = NEXT_TEMP_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let source_dir = std::env::temp_dir().join(format!(
            "ivm-header-doc-late-failure-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&source_dir).expect("create source directory");
        let first = source_dir.join("first.md");
        let second = source_dir.join("second.md");
        fs::write(&first, format!("{POLICY_BEGIN}\nstale\n{POLICY_END}\n"))
            .expect("write first document");
        fs::write(&second, "missing policy markers\n").expect("write malformed later document");
        let before = fs::read(&first).expect("snapshot first document");
        let expected_policy = format!("{POLICY_BEGIN}\ncurrent\n{POLICY_END}");
        assert!(
            prepare_header_outputs(&[first.clone(), second], "unused", &expected_policy,).is_err()
        );
        assert_eq!(
            fs::read(&first).expect("read first after late failure"),
            before
        );
        fs::remove_dir_all(source_dir).expect("remove temporary directory");
    }
}
