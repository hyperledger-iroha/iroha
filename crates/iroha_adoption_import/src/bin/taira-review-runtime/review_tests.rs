//! Tests of the input that the review takes from one State.
//!
//! The rules in `plan.rs` accept only the reviewed runtime of the original network, and no test
//! has its 1,241 definitions. So these tests end where `Draft::project` refuses. The rehearsal
//! on a copied State shows the rest.
use super::*;
use iroha_core::runtime::release_catalog;
use iroha_data_model::runtime::definition::{DefinitionId, RestrictionEntryV1};
use iroha_fs::PrivateDirectory;
use norito::json::JsonKeyCodec;
use std::path::PathBuf;

const LAST: u64 = 22_450;

fn state(selection: &str, definitions: &str) -> String {
    format!(
        r#"{{"other":[1, 2],"native_execution_tip":{{"revert":null,"blocks":{{"height":{LAST}}}}},"world":{{"runtime_selection":{{"revert":null,"blocks":{selection}}},"runtime_definitions":{{"revert":{{}},"blocks":{definitions}}}}}}}"#
    )
}

/// A selection as the draft makes it: two closed admissions and one disabled interface.
fn selection(height: u64) -> RootSelectionV1 {
    let id = |byte| DefinitionId([byte; 32]);
    let entry = |byte, restriction| RestrictionEntryV1 {
        definition: id(byte),
        restriction,
    };
    RootSelectionV1 {
        kernel: id(1),
        commitment_profile: id(2),
        services_profile: id(3),
        installed_storage: vec![id(4)],
        active: vec![id(5), id(6), id(7)],
        bindings: Vec::new(),
        restrictions: vec![
            entry(5, RestrictionV1::AdmissionClosed(height)),
            entry(6, RestrictionV1::AdmissionClosed(height)),
            entry(7, RestrictionV1::Disabled(height)),
        ],
        completion_closures: Vec::new(),
    }
}

/// A private folder with `local/source.snapshot`.
fn workspace(snapshot: &str) -> (tempfile::TempDir, PathBuf) {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let tmp = builder.prefix("runtime-review-").tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap();
    PrivateDirectory::open(&path)
        .unwrap()
        .publish_private_child("local", &[("source.snapshot", snapshot.as_bytes())])
        .unwrap();
    (tmp, path)
}

fn arguments(root: &Path, snapshot: &str) -> Vec<String> {
    vec![
        root.join("local/source.snapshot").display().to_string(),
        hex::encode(Sha256::digest(snapshot)),
        LAST.to_string(),
        root.join("draft").display().to_string(),
    ]
}

/// The reason, after a check that nothing was written.
fn refusal(root: &Path, args: &[String]) -> String {
    let reason = run(args).unwrap_err().to_string();
    assert!(!root.join("draft").exists(), "{reason}");
    reason
}

#[test]
fn the_state_gives_the_exact_text_of_both_tables() {
    // The texts keep their spaces: nothing is written again before it is reviewed.
    let (selection, definitions) = (r#"{"b":1, "a":[ ]}"#, r#"{"0A":{"x":"}"}}"#);
    let state = state(selection, definitions);
    let runtime = Runtime::read(&state, LAST).unwrap();
    assert_eq!(
        runtime,
        Runtime {
            selection,
            definitions
        }
    );
}

#[test]
fn a_state_of_another_form_or_height_is_refused() {
    let good = state("{}", "{}");
    Runtime::read(&good, LAST).unwrap();
    let error = Runtime::read(&good, LAST + 1).unwrap_err().to_string();
    assert_eq!(error, "the State stands at 22450 and not at 22451");
    for (from, to, reason) in [
        // Block A itself must not have changed the runtime.
        (
            r#""runtime_selection":{"revert":null"#,
            r#""runtime_selection":{"revert":{"value":{}}"#,
            "changed runtime_selection",
        ),
        (
            r#""runtime_definitions":{"revert":{}"#,
            r#""runtime_definitions":{"revert":{"0A":null}"#,
            "changed runtime_definitions",
        ),
        (
            r#""runtime_definitions":{"revert":{},"#,
            r#""runtime_definitions":{"revert":{},"more":0,"#,
            "another form",
        ),
        (
            r#""world":{"#,
            r#""world":{"parliament_anonymous_runtime_enactments":{},"#,
            "a table of the new release",
        ),
        (r#""world""#, r#""World""#, "no world"),
        (r#""height""#, r#""heights""#, "no height"),
        ("runtime_selection", "selection", "no runtime_selection"),
        (r#""other":[1, 2],"#, r#""world":{},"#, "world twice"),
        (r#""other""#, r#""oth\u0065r""#, "escaped name"),
    ] {
        let changed = good.replacen(from, to, 1);
        assert_ne!(changed, good, "{from}");
        let error = Runtime::read(&changed, LAST).unwrap_err().to_string();
        assert!(error.contains(reason), "{from}: {error}");
    }
    assert!(Runtime::read(&format!("{good} 1"), LAST).is_err());
}

#[test]
fn only_the_pinned_state_is_read() {
    let state = state("{}", "{}");
    let (_tmp, root) = workspace(&state);
    let mut args = arguments(&root, &state);
    args[1] = "11".repeat(32);
    assert!(refusal(&root, &args).contains("differs from its independent pin"));
    // The height is bound to the State, not only to the draft.
    let mut args = arguments(&root, &state);
    args[2] = (LAST - 1).to_string();
    assert!(refusal(&root, &args).contains("stands at 22450"));
    for changed in [&args[..3], &[&args[..], &args[..2]].concat()] {
        assert_eq!(refusal(&root, changed), USAGE);
    }
}

#[test]
fn a_runtime_that_nobody_reviewed_is_refused() {
    // A newly founded World publishes exactly the baseline definitions. The catalog also
    // compiles later activations that this World has never published.
    let catalog = release_catalog().unwrap();
    let baseline: BTreeMap<_, _> = catalog
        .baseline_definitions
        .iter()
        .map(|id| (*id, catalog.definitions[id].clone()))
        .collect();
    catalog.baseline.check_closure(&baseline).unwrap();
    let definitions: BTreeMap<String, _> = baseline
        .into_iter()
        .map(|(id, descriptor)| {
            let mut key = String::new();
            id.encode_json_key(&mut key);
            (json::from_str(&key).unwrap(), descriptor)
        })
        .collect();
    let selection = json::to_json(&catalog.baseline).unwrap();
    let definitions = json::to_json_bounded(&definitions, DEFINITIONS_LIMIT).unwrap();
    for (selection, definitions, code) in [
        (selection.as_str(), definitions.as_str(), 1253),
        // Other spaces are another text.
        (&selection.replacen(':', ": ", 1), &definitions, 1251),
        ("{}", &definitions, 1251),
        (&selection, r#"{"0A":{}}"#, 1251),
    ] {
        let state = state(selection, definitions);
        let (_tmp, root) = workspace(&state);
        let said = refusal(&root, &arguments(&root, &state));
        assert_eq!(said, format!("donor projection refused ({code})"));
    }
}

#[test]
fn a_trial_may_differ_only_in_the_height() {
    let last = selection(501);
    assert_eq!(trial_height(selection(301), &last, 501).unwrap(), 301);
    assert_eq!(trial_height(last.clone(), &last, 501).unwrap(), 501);

    let refused = |change: &dyn Fn(&mut RootSelectionV1)| {
        let mut trial = selection(301);
        change(&mut trial);
        trial_height(trial, &last, 501).unwrap_err().to_string()
    };
    let more = "the trial selection differs in more than the height";
    assert_eq!(refused(&|trial| trial.kernel.0[0] ^= 1), more);
    assert_eq!(refused(&|trial| trial.active.truncate(2)), more);
    assert_eq!(refused(&|trial| trial.restrictions.truncate(2)), more);
    // A closed admission is not the same as a disabled interface.
    let closed = RestrictionV1::AdmissionClosed(301);
    assert_eq!(
        refused(&|trial| trial.restrictions[2].restriction = closed),
        more
    );
    let other = RestrictionV1::Disabled(302);
    assert!(refused(&|trial| trial.restrictions[2].restriction = other).contains("different"));
    let kind = RestrictionV1::Deprecated(301);
    assert!(refused(&|trial| trial.restrictions[0].restriction = kind).contains("another kind"));
    assert!(refused(&|trial| trial.restrictions.clear()).contains("no restriction"));

    // The final selection must carry the height of A+1 everywhere.
    assert!(trial_height(selection(301), &selection(502), 501).is_err());
}

#[test]
fn a_trial_file_is_read_completely_before_the_state() {
    let bytes = norito::encode_canonical(&selection(301)).unwrap();
    assert_eq!(decode_selection(&bytes).unwrap(), selection(301));
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(decode_selection(&longer).is_err());
    assert!(decode_selection(&bytes[..bytes.len() - 1]).is_err());

    let state = state("{}", "{}");
    let (_tmp, root) = workspace(&state);
    let mut args = arguments(&root, &state);
    args.push(root.join("local/none.norito").display().to_string());
    refusal(&root, &args);
}
