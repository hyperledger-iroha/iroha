//! Reports for tests and design previews: the committed fixtures and synthetic catalogs.

use mochi_core::proofs::{LoadedProof, ProofReport};
use norito::json::{self, Value};
use std::path::PathBuf;

/// The committed, fully proved contract report.
pub(crate) fn savings() -> ProofReport {
    open("savings.proof.json").report
}

/// The committed report with a refuted, an unknown and an unsupported obligation.
pub(crate) fn auction() -> ProofReport {
    open("auction.proof.json").report
}

/// A committed fixture with its source text.
pub(crate) fn open(name: &str) -> LoadedProof {
    LoadedProof::open(&fixture(name)).unwrap()
}

/// Path of a committed fixture.
pub(crate) fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures/proofs")
        .join(name)
}

const FAMILIES: [(&str, &str); 10] = [
    ("Account", "iroha.account"),
    ("Asset", "iroha.asset"),
    ("Custody", "iroha.custody"),
    ("Finance", "iroha.finance"),
    ("Governance", "iroha.gov"),
    ("Kernel", "iroha.kernel"),
    ("Nft", "iroha.nft"),
    ("Privacy", "iroha.privacy"),
    ("Registry", "iroha.registry"),
    ("SorafsMarket", "iroha.sorafs"),
];

const FACTS: [(&str, &str, &str); 7] = [
    (
        "characterization",
        "exec_ok_iff",
        "∀ (args : Args) (w w' : World State),\n  (exec args).run w = .ok ((), w') ↔ accepted args w.fam ∧ w' = { w with fam := after args w.fam }",
    ),
    (
        "effects",
        "exec_within",
        "∀ (args : Args), (exec args).Within Effects.tables",
    ),
    (
        "authority",
        "authority_required",
        "∀ (args : Args) (w w' : World State),\n  (exec args).run w = .ok ((), w') → w.holds args.authority .manage = true",
    ),
    (
        "conservation",
        "totals_unchanged",
        "∀ (args : Args) (w w' : World State),\n  (exec args).run w = .ok ((), w') → w'.ledger.total = w.ledger.total",
    ),
    (
        "invariant",
        "no_replay",
        "∀ (args : Args) (w w' : World State),\n  (exec args).run w = .ok ((), w') → (exec args).run w' = .error .policy",
    ),
    (
        "property",
        "revision_increases",
        "∀ (args : Args) (w w' : World State),\n  (exec args).run w = .ok ((), w') → w.fam.revision < w'.fam.revision",
    ),
    (
        "invariant",
        "solvent_preserved",
        "∀ {s s' : State}, Step s s' → solvent s → solvent s'",
    ),
];

/// A synthetic catalog of `units` instructions with `facts` theorems each. Its names are invented
/// and it asserts nothing about the real catalog.
pub(crate) fn garden(units: usize, facts: usize) -> ProofReport {
    garden_with(units, |_| facts, |_, _| "proved")
}

/// A synthetic catalog whose size and outcomes vary per unit.
pub(crate) fn garden_with(
    units: usize,
    facts: impl Fn(usize) -> usize,
    status: impl Fn(usize, usize) -> &'static str,
) -> ProofReport {
    let text = |value: &str| Value::String(value.to_owned());
    let number = |value: usize| json::to_value(&(value as u64)).unwrap();
    let object = |entries: Vec<(&str, Value)>| {
        Value::Object(
            entries
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    };
    let mut totals = [0_usize; 4];
    let names = ["proved", "refuted", "unknown", "unsupported"];
    let mut listed = Vec::new();
    for unit in 0..units {
        // Families of visibly different sizes.
        let family = (unit * unit + unit * 3) % 23 % FAMILIES.len();
        listed.push((family, unit));
    }
    listed.sort_unstable();
    let units_json = listed
        .iter()
        .map(|(family, unit)| {
            let (name, wire) = FAMILIES[*family];
            let obligations = (0..facts(*unit))
                .map(|fact| {
                    let (kind, theorem, statement) = FACTS[fact % FACTS.len()];
                    let status = status(*unit, fact);
                    totals[names.iter().position(|name| *name == status).unwrap()] += 1;
                    object(vec![
                        (
                            "id",
                            text(&format!("Iroha.Isi.{name}.Op{unit}.{theorem}{fact}")),
                        ),
                        ("kind", text(kind)),
                        ("status", text(status)),
                        ("title", text(statement)),
                        (
                            "axioms",
                            Value::Array(vec![text("propext"), text("Quot.sound")]),
                        ),
                    ])
                })
                .collect();
            object(vec![
                ("name", text(&format!("{wire}.op{unit}"))),
                ("kind", text(name)),
                ("model", text(&format!("Iroha.Isi.{name}.Op{unit}.exec"))),
                (
                    "rust",
                    Value::Array(vec![text(
                        "crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Sample",
                    )]),
                ),
                ("obligations", Value::Array(obligations)),
            ])
        })
        .collect::<Vec<_>>();
    let document = object(vec![
        ("schema", text("iroha.proof_report.v1")),
        (
            "subject",
            object(vec![
                ("kind", text("isi_catalog")),
                ("name", text("Iroha Special Instructions")),
                ("registered", number(units)),
                ("covered", number(units)),
            ]),
        ),
        (
            "checkers",
            Value::Array(vec![object(vec![
                ("name", text("lean")),
                ("version", text("4.30.0")),
                ("status", text("checked")),
            ])]),
        ),
        (
            "totals",
            object(
                names
                    .iter()
                    .zip(totals)
                    .map(|(name, total)| (*name, number(total)))
                    .collect(),
            ),
        ),
        ("units", Value::Array(units_json)),
        (
            "assumptions",
            Value::Array(vec![
                text(
                    "theorems are about the Lean models in formal/lean; each model is tied to its \
                     Rust handler by a reviewed source digest, not by a refinement proof",
                ),
                text("signatures, proofs, hashes and canonical encodings are abstract predicates"),
            ]),
        ),
    ]);
    ProofReport::parse(&json::to_vec(&document).unwrap()).unwrap()
}
