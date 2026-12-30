//! Offline public-evidence replay for the two SORA Parliament economic exercises.
//!
//! Supply the independently provisioned genesis signer, hash and observed tip
//! (height and context). No peer, private key or local node storage is used.
//! The funded replay checks the result of each signed movement. The admission
//! replay checks signed requests and the recorded, uncertified queue replies.

use eyre::{Result, eyre};
use std::{env, path::Path};

#[path = "../tests/sora_parliament_replay.rs"]
mod evidence;

const USAGE: &str =
    "parliament_economic_replay funded|admission DIR SIGNER GENESIS_HASH HEIGHT CONTEXT [--ledger]";

fn replay(args: &[String]) -> Result<()> {
    let [
        case,
        directory,
        signer,
        genesis,
        height,
        context,
        options @ ..,
    ] = args
    else {
        return Err(eyre!(USAGE));
    };
    let kind = match case.as_str() {
        "funded" => evidence::Sample::Funded,
        "admission" => evidence::Sample::Admission,
        _ => return Err(eyre!(USAGE)),
    };
    let ledger = match options {
        [] => false,
        [flag] if flag == "--ledger" && kind == evidence::Sample::Funded => true,
        _ => return Err(eyre!(USAGE)),
    };
    let tip = height.parse()?;
    let rows = evidence::verify(kind, Path::new(directory), signer, genesis, tip, context)?;
    if ledger {
        let report = norito::json!({
            "genesis_hash": genesis, "tip": tip, "last_context": context,
            "scope": "Reconstructed sample units from certified instructions and outcomes. Separate network fees excluded.",
            "last_authenticated_publication": (tip - 1),
            "rows": (rows),
        });
        println!("{}", norito::json::to_json_pretty(&report)?);
    } else {
        println!(
            "{kind:?} verified on 4 validators through height {tip}. Last authenticated publication at {}. Queue replies are uncertified.",
            tip - 1
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    replay(&env::args().skip(1).collect::<Vec<_>>())
}

#[test]
fn replay_requires_external_pins_and_a_case_specific_tip() {
    assert!(replay(&[]).is_err());
    for (case, flag) in [("admission", "--ledger"), ("funded", "--ignore")] {
        let args = [case, ".", "", "", "4", "", flag].map(String::from);
        assert_eq!(replay(&args).unwrap_err().to_string(), USAGE);
    }
    // Genesis and the 19 exercise blocks alone omit the signed fee funding.
    for (case, tip) in [("admission", "5"), ("funded", "4"), ("funded", "20")] {
        let err = replay(&[
            case.into(),
            ".".into(),
            "".into(),
            "".into(),
            tip.into(),
            "".into(),
        ])
        .unwrap_err();
        assert!(err.to_string().contains("unexpected case"));
    }
}
