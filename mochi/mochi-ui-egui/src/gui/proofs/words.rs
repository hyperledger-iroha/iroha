//! What the Proofs view says: who checked what, which levels are covered and what that means.
//!
//! A file's claims are never presented as checked here, the Rust handlers are never called
//! verified, and bytecode is mentioned only when the report lists a checker for it.

use super::Volume;
use mochi_core::proofs::{CheckerStatus, Obligation, ProofOrigin, ProofStatus};

/// Level 1 safety: the implicit faults `#[verified]` rules out.
pub(super) fn is_safety(kind: &str) -> bool {
    matches!(kind, "arithmetic" | "division" | "bounds" | "presence")
}

/// What a kind of obligation says, for tooltips.
pub(super) fn kind_meaning(kind: &str) -> &'static str {
    match kind {
        "ensures" => "holds at every normal return",
        "invariant" => "is established and preserved",
        "precondition" => "a callee's requires holds at the call",
        "loop-entry" => "a loop invariant holds when the loop starts",
        "loop-step" => "a loop invariant holds after every iteration",
        "prove" => "holds whenever execution reaches it",
        "arithmetic" => "a checked operation stays in its domain",
        "division" => "a divisor is nonzero and the quotient is exact",
        "bounds" => "a list operation is in range",
        "presence" => "a durable scalar has been initialized",
        "characterization" => "the exact success condition and successor state",
        "refusal" => "the instruction never succeeds",
        "effects" => "the smallest class of state it may change",
        "authority" => "who may submit it",
        "conservation" => "what each balance and total becomes",
        "property" => "a further property of the model",
        "witness" => "a concrete input on which it succeeds",
        _ => "an obligation of this report",
    }
}

/// One line of evidence for a tooltip.
pub(super) fn evidence_line(volume: &Volume, obligation: &Obligation) -> String {
    let mut parts = Vec::new();
    for checker in &volume.report().checkers {
        parts.push(format!(
            "{} {} {}",
            checker.name,
            checker.version,
            checker.status.label()
        ));
    }
    if let Some(certificate) = &obligation.certificate {
        parts.push(format!("certificate of {}", nodes(certificate.nodes)));
    }
    if let Some(axioms) = &obligation.axioms {
        parts.push(if axioms.is_empty() {
            "no axioms".to_owned()
        } else {
            format!("axioms {}", axioms.join(", "))
        });
    }
    if parts.is_empty() {
        "No checker listed".to_owned()
    } else {
        parts.join(" · ")
    }
}

pub(super) fn status_word(status: ProofStatus) -> &'static str {
    match status {
        ProofStatus::Proved => "Proved",
        ProofStatus::Refuted => "Refuted",
        ProofStatus::Unknown => "Unknown",
        ProofStatus::Unsupported => "Unsupported",
    }
}

/// What the selected outcome means and how to investigate it.
pub(super) fn guidance(status: ProofStatus) -> &'static str {
    match status {
        ProofStatus::Proved => {
            "This condition holds under the listed assumptions. Check that it describes the behavior you need."
        }
        ProofStatus::Refuted => {
            "A counterexample breaks this condition. Compare the inputs with the highlighted code and check the implementation and the stated condition."
        }
        ProofStatus::Unknown => {
            "The checker could not decide this condition. Check the reason below and try a more specific condition or an intermediate step."
        }
        ProofStatus::Unsupported => {
            "The checker cannot analyze this construct. Review the reason below and isolate the unsupported expression before trying again."
        }
    }
}

/// What the count says and who says it. A file's claims are never presented as checked here.
pub(super) fn provenance(volume: &Volume) -> (String, String) {
    let report = volume.report();
    let noun = volume.noun(report.totals.all());
    let checked = report
        .checkers
        .iter()
        .filter(|checker| checker.status == CheckerStatus::Checked)
        .map(|checker| format!("{} {}", checker.name, checker.version))
        .collect::<Vec<_>>();
    if report.totals.all() == 0 {
        return (format!("No {noun} yet"), volume.proof.origin_label());
    }
    let by = if checked.is_empty() {
        if report.checkers.is_empty() {
            "no checker listed"
        } else {
            "no completed check"
        }
        .to_owned()
    } else {
        checked.join(" and ")
    };
    match &volume.proof.origin {
        ProofOrigin::Bundled => {
            (
                if report.checkers.iter().any(|checker| {
                    checker.name == "lean" && checker.status == CheckerStatus::Checked
                }) {
                    format!("{noun} accepted by Lean's kernel")
                } else {
                    format!("{noun} in the bundled catalog")
                },
                format!("Checked by {by} when this catalog was exported"),
            )
        }
        ProofOrigin::Verified(path) => (
            if checked.is_empty() {
                format!("{noun} reported proved · {by}")
            } else {
                format!("{noun} proved here by {by}")
            },
            path.display().to_string(),
        ),
        ProofOrigin::File(path) => (
            format!("{noun} reported proved"),
            format!(
                "{} says so ({by}); Mochi did not re-check it",
                path.display()
            ),
        ),
    }
}

pub(super) fn origin_line(volume: &Volume) -> String {
    match &volume.proof.origin {
        ProofOrigin::Bundled => {
            "formal/lean/report.json, bundled with this Mochi; checked when it was exported"
                .to_owned()
        }
        ProofOrigin::File(_) => format!(
            "{}, opened; not re-checked here",
            volume.proof.origin_label()
        ),
        ProofOrigin::Verified(_) => {
            format!("Mochi checked {} locally", volume.proof.origin_label())
        }
    }
}

/// Levels this report covers. Bytecode appears only when the report lists such a checker.
pub(super) fn levels(volume: &Volume) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    if volume.catalog() {
        return out;
    }
    if volume.pledges.all() > 0 {
        out.push((
            format!("Pledges {}/{}", volume.pledges.proved, volume.pledges.all()),
            volume.pledges.open() == 0,
        ));
    }
    if volume.safety.all() > 0 {
        out.push((
            format!(
                "Level 1 safety {}/{}",
                volume.safety.proved,
                volume.safety.all()
            ),
            volume.safety.open() == 0,
        ));
    }
    for checker in &volume.report().checkers {
        if checker.covers_bytecode() {
            out.push((
                format!("Level 3 bytecode {}", checker.status.label()),
                checker.status == CheckerStatus::Checked,
            ));
        }
    }
    out
}

/// What a report read from a file is worth.
const NOT_RECHECKED: &str = "Mochi shows what this report states. It did not re-check these \
                             proofs; prove the source here, or build the Lean project, to do so.";

/// The honest reading of this report, in the words of the trust boundary.
pub(super) fn meaning(volume: &Volume) -> Vec<String> {
    let report = volume.report();
    let mut out = Vec::new();
    if volume.catalog() {
        if report.totals.all() == 0 {
            out.push("This build carries no instruction theorems.".to_owned());
            return out;
        }
        let checked = report
            .checkers
            .iter()
            .any(|checker| checker.name == "lean" && checker.status == CheckerStatus::Checked);
        if !volume.vouched() {
            out.push(NOT_RECHECKED.to_owned());
        }
        out.push(format!(
            "Each theorem is about a Lean model of an instruction in formal/lean{}. The models \
             are tied to the Rust handlers by reviewed source digests: a changed handler makes its \
             entry stale until somebody re-reads it. The Rust code itself is not verified.",
            match (checked, volume.vouched()) {
                (true, true) => ", checked by Lean's kernel",
                (true, false) => ", reported as checked by Lean's kernel",
                (false, _) => "",
            }
        ));
        if let (Some(covered), Some(registered)) =
            (report.subject.covered, report.subject.registered)
            && registered > 0
        {
            let mut line = format!(
                "{} of {} registered instructions have a model",
                grouped_u64(covered),
                grouped_u64(registered)
            );
            if volume.distinct != volume.tiles.len() {
                line.push_str(&format!(
                    "; {} distinct theorems, because a family's instructions share its invariants",
                    grouped(volume.distinct)
                ));
            }
            out.push(format!("{line}."));
        }
        if !volume.axioms.is_empty() {
            out.push(format!(
                "Axioms used anywhere: {}.",
                volume.axioms.join(", ")
            ));
        }
        return out;
    }
    if !volume.vouched() {
        out.push(NOT_RECHECKED.to_owned());
    }
    out.push(
        "Each obligation is one condition the verifier tries to establish. A proof covers the conditions stated in this report, subject to the listed assumptions. It relies on the \
         obligation generator, the kernel, the modelled ledger effects describing the deployed \
         executor, and the compiler producing bytecode that implements the source. It says nothing \
         about fees, availability, key custody, the soundness of cryptography, or unstated properties."
            .to_owned(),
    );
    out
}

pub(super) fn garden_summary(volume: &Volume, selected: Option<usize>) -> String {
    let totals = volume.report().totals;
    let mut out = format!(
        "Proof garden of {}: {} of {} {} proved",
        volume.report().subject.name,
        totals.proved,
        totals.all(),
        volume.noun(totals.all())
    );
    if let Some((unit, obligation)) = selected.and_then(|tile| volume.tile(tile)) {
        out.push_str(&format!(
            ". Selected {} {} {}: {}",
            obligation.status.name(),
            unit.name,
            obligation.kind,
            obligation.title
        ));
    }
    out
}

/// Size of a certificate.
pub(super) fn nodes(count: u64) -> String {
    if count == 1 {
        "1 node".to_owned()
    } else {
        format!("{} nodes", grouped_u64(count))
    }
}

/// Digits in groups of three.
pub(super) fn grouped(value: usize) -> String {
    grouped_u64(u64::try_from(value).unwrap_or(u64::MAX))
}

pub(super) fn grouped_u64(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}
