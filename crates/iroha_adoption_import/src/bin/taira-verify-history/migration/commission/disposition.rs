//! What the upgrade does with every stored original program.
//!
//! The four validators approve this table inside the release and transition approval. Its
//! digest is part of that signed review. The migration evidence names the digest of the
//! complete approval, so the migration certificate commits to the table as well.
//!
//! Only `AuthorSupplied` leaves a contract callable. It needs a complete image from the
//! author and that author's verified consent. This upgrade converts no program. No other
//! entry waits for a person outside the four validators.
use super::{
    Cut, Result,
    consent::{self, Binding, Contracts, Program, Replacement, Verified},
    every_row,
    lists::{List, Part, Row as Listed},
    publish,
};
use crate::migration::producer::native::{
    contracts::carry::{
        BlockingTrigger, Outcome, Outcomes, StoppedSponsorship, Supplied, blocking_triggers,
        stopped_sponsorships as stopped,
    },
    reconstruct::parts,
};
use iroha_adoption_import::{
    OLD_SNAPSHOT_LIMIT,
    taira_cut::{OriginalAddresses, readable_address, readable_name},
};
use iroha_crypto::Hash;
use iroha_data_model::smart_contract::{
    ContractArtifactId, contract_code_hash, manifest::ContractManifest,
};
use norito::json::{self, JsonKeyCodec as _, Value};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Canonical table, installed beside the consents.
pub(super) const RECORD: &str = "contract-dispositions.norito";
/// Bounded size of the table. Any account can publish a program and bind addresses to it, so the
/// table grows with the old State.
pub(super) const RECORD_LIMIT: usize = OLD_SNAPSHOT_LIMIT;
/// The same decisions in plain words, with every trigger that they block.
const SUMMARY: &str = "contract-dispositions.txt";
/// Exact original programs and manifest rows of every stored original. A program without a
/// manifest is none, see [`consent::contracts`].
pub(super) const RETAINED: &str = "retained-originals.norito";
/// Bounded size of the retained originals. Their rows are rows of the old State.
pub(super) const RETAINED_LIMIT: usize = OLD_SNAPSHOT_LIMIT;

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaContractDispositionV1")]
enum Disposition {
    /// No address uses the program. Its exact bytes are kept and never execute.
    RetainedUnbound,
    /// Addresses, owners, state and program are kept. Every call is refused.
    RetainedBoundRefused,
    /// The author supplied exactly this image and consented to its use.
    AuthorSupplied(Supply),
}

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaAuthorSuppliedImageV1")]
struct Supply {
    replacement: Replacement,
    consent_sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaContractDispositionRowV1")]
struct Row {
    original: ContractArtifactId,
    program: Program,
    bindings: Vec<Binding>,
    disposition: Disposition,
}

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaContractDispositionsV1")]
struct Table {
    network: [u8; 32],
    source_height: u64,
    source_block: [u8; 32],
    source_snapshot_sha256: [u8; 32],
    rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaRetainedOriginalV1")]
struct Retained {
    original: ContractArtifactId,
    code: Vec<u8>,
    /// Exact text of the source manifest row, including the author's provenance.
    manifest_row: String,
}

/// The rows of one World, by table name.
type Parts<'a> = BTreeMap<&'a str, Cow<'a, str>>;
type Consents = BTreeMap<ContractArtifactId, Verified>;

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The default table: use each image with a verified consent, refuse calls to the rest.
fn propose(donor: &Cut, contracts: &Contracts, consents: &Consents) -> Table {
    let rows = contracts.stored.iter().map(|(original, program)| {
        let bindings = contracts
            .bindings
            .get(original)
            .cloned()
            .unwrap_or_default();
        let disposition = match consents.get(original) {
            _ if bindings.is_empty() => Disposition::RetainedUnbound,
            None => Disposition::RetainedBoundRefused,
            Some(verified) => Disposition::AuthorSupplied(Supply {
                replacement: verified.replacement.clone(),
                consent_sha256: verified.consent_sha256,
            }),
        };
        Row {
            original: *original,
            program: program.clone(),
            bindings,
            disposition,
        }
    });
    Table {
        network: donor.network,
        source_height: donor.height,
        source_block: donor.block,
        source_snapshot_sha256: donor.snapshot_sha256,
        rows: rows.collect(),
    }
}

/// Check a table against this seat's own source and verified consents. The validators may
/// refuse calls to an original although its author consented. Nothing else is a choice.
fn check(donor: &Cut, contracts: &Contracts, consents: &Consents, record: &[u8]) -> Result<Table> {
    if record.is_empty() || record.len() > RECORD_LIMIT {
        return Err("invalid contract disposition length".into());
    }
    let table: Table = super::own_record(record)?;
    let mut own = propose(donor, contracts, consents);
    if !own
        .rows
        .iter()
        .map(|row| row.original)
        .eq(table.rows.iter().map(|row| row.original))
    {
        return Err("contract dispositions omit, repeat or invent an original".into());
    }
    for (own, given) in own.rows.iter_mut().zip(&table.rows) {
        if given.disposition == own.disposition {
            continue;
        }
        let code = own.original.code_hash;
        match (&own.disposition, &given.disposition) {
            (Disposition::AuthorSupplied(_), Disposition::RetainedBoundRefused) => {
                own.disposition = Disposition::RetainedBoundRefused;
            }
            (_, Disposition::AuthorSupplied(_)) => {
                return Err(format!("no verified author consent for this image: {code}").into());
            }
            (_, Disposition::RetainedUnbound) => {
                return Err(format!("a contract address still uses the program: {code}").into());
            }
            _ => return Err(format!("no contract address uses the program: {code}").into()),
        }
    }
    if own != table {
        return Err("contract dispositions differ from the authenticated source".into());
    }
    Ok(table)
}

pub(super) const TRIGGERS: Part = Part {
    title: "Triggers that call a refused contract",
    rule: &[
        "  A trigger that calls a refused contract stays registered, and every call through it is",
        "  refused. A data trigger does more: every transaction that fires it is refused, for",
        "  example a debit of a watched account.",
        "This seat looked for them in its own State at A:",
    ],
    none: "  None. No trigger calls a refused contract.",
    some: "  THESE TRIGGERS CALL A REFUSED CONTRACT AND STAY REGISTERED:",
    name: "refused_triggers",
    file: "refused-triggers.txt",
};

pub(super) const RULES: Part = Part {
    title: "Sponsor rules that end",
    rule: &[
        "  A sponsor rule names one exact program. If an author supplied another program for the",
        "  contract, the rule ends until the sponsor publishes a new revision.",
        "This seat looked for them in its own State at A:",
    ],
    none: "  None. No sponsor rule ends because of a supplied image.",
    some: "  THESE SPONSOR RULES END:",
    name: "stopped_sponsor_rules",
    file: "stopped-sponsor-rules.txt",
};

/// The stores of the old network that hold triggers.
const STORES: [&str; 4] = [
    "data_triggers",
    "pipeline_triggers",
    "time_triggers",
    "by_call_triggers",
];

/// The triggers that call a refused program, one row for each call. The validators sign the
/// number and the digest of these rows, because the effect reaches people who never call the
/// contract themselves.
///
/// A trigger that stays in the archive is not among them: the new State does not hold it, and it
/// has no effect. `archived` names these triggers as store, slash and ID.
///
/// Anybody could choose these names on the old network, so the row is made to hold any name.
fn refused_triggers(raw: &str, outcomes: &Outcomes, archived: &BTreeSet<String>) -> Result<List> {
    let mut blocking = blocking_triggers(raw, outcomes)
        .map_err(|refusal| format!("the source triggers cannot be reviewed ({refusal})"))?;
    blocking.retain(|call| !archived.contains(&format!("{}/{}", call.store, call.trigger)));
    let stored: Value = json::from_str(raw)?;
    let row = |call: BlockingTrigger| -> Result<Listed> {
        let store = STORES.into_iter().find(|store| *store == call.store);
        let table = store.ok_or("a trigger lies in an unknown store")?;
        let owner = stored
            .get(table)
            .and_then(|store| store.get("blocks"))
            .and_then(|rows| rows.get(call.trigger.as_str()))
            .and_then(|action| action.get("authority"))
            .and_then(Value::as_str)
            .ok_or("a trigger of the old State has no owner")?;
        let effect = if table == "data_triggers" {
            "every transaction that fires it is refused, for example a debit of a watched account"
        } else {
            "every call through it is refused"
        };
        Ok(Listed {
            line: format!(
                "address={} trigger={} owner={} store={table} entrypoint={} effect={effect}",
                readable_name(&call.address),
                readable_name(&call.trigger),
                readable_address(owner),
                readable_name(&call.entrypoint)
            ),
            table,
            reason: effect,
            owners: vec![owner.to_owned()],
            sum: None,
            // Another account with a permission for it could register the trigger in his name.
            named_by_others: true,
            kept: None,
        })
    };
    let rows = blocking.into_iter().map(row).collect::<Result<_>>()?;
    List::new(&TRIGGERS, rows)
}

/// The sponsor rules that stop matching, because they name the exact program that a supplied
/// image replaces. Only the sponsor can approve the new program.
fn stopped_sponsorships(programs: &str, revisions: &str, outcomes: &Outcomes) -> Result<List> {
    let rules = stopped(programs, revisions, outcomes)
        .map_err(|refusal| format!("the source sponsor rules cannot be reviewed ({refusal})"))?;
    let row = |rule: StoppedSponsorship| -> Result<Listed> {
        let effect = match rule.effect.as_str() {
            "allow" => "sponsored calls stop until the sponsor publishes a new revision",
            "deny" => "the denial ends until the sponsor publishes a new revision",
            _ => return Err("a sponsor rule has an unknown effect".into()),
        };
        Ok(Listed {
            line: format!(
                "address={} sponsor={} program={} revision={} rule={} effect={effect}",
                readable_name(&rule.address),
                readable_address(&rule.sponsor),
                readable_name(&rule.program),
                rule.revision,
                rule.effect
            ),
            table: "fee_sponsor_program_revisions",
            reason: effect,
            owners: vec![rule.sponsor],
            sum: None,
            named_by_others: false,
            kept: None,
        })
    };
    List::new(&RULES, rules.into_iter().map(row).collect::<Result<_>>()?)
}

/// The two lists that the validators sign, from the old State, the decisions about its programs
/// and the triggers that stay in the archive.
pub(super) fn signed_lists(
    source: &str,
    outcomes: &Outcomes,
    archived: &BTreeSet<String>,
) -> Result<[List; 2]> {
    let split = |raw| parts(raw).map_err(|c| format!("invalid source trigger table ({c})"));
    let state = split(source)?;
    let world = split(state.get("world").ok_or("missing source World")?)?;
    let triggers = world.get("triggers").ok_or("missing source triggers")?;
    let programs = world
        .get("fee_sponsor_programs")
        .ok_or("missing source sponsor programs")?;
    let revisions = world
        .get("fee_sponsor_program_revisions")
        .ok_or("missing source sponsor revisions")?;
    Ok([
        refused_triggers(triggers, outcomes, archived)?,
        stopped_sponsorships(programs, revisions, outcomes)?,
    ])
}

/// What the validators see of the decisions before they sign.
pub(super) struct Treatment {
    /// Number of originals for each treatment.
    pub(super) counts: String,
    /// See [`refused_triggers`].
    pub(super) refused_triggers: List,
    /// See [`stopped_sponsorships`].
    pub(super) stopped_sponsorships: List,
    /// The addresses of every contract that runs a supplied program after the cut.
    pub(super) supplied: BTreeSet<String>,
}

/// A verified table with the consents that it relies on.
pub(super) struct Decided {
    table: Table,
    consents: Consents,
    /// SHA-256 of the canonical table. The validators sign it.
    pub(super) sha256: [u8; 32],
}

impl Decided {
    /// The decision for every stored program, in the form that the importer carries out.
    /// Every supplied image passes the admission of this release once more.
    pub(super) fn outcomes(&self) -> Result<Outcomes> {
        let mut outcomes = Outcomes::new();
        for row in &self.table.rows {
            let outcome = match &row.disposition {
                Disposition::RetainedUnbound => Outcome::RetainedUnbound,
                Disposition::RetainedBoundRefused => Outcome::RetainedBoundRefused,
                Disposition::AuthorSupplied(_) => {
                    let own = self.consents.get(&row.original).ok_or("missing consent")?;
                    let image =
                        Supplied::admit(row.original, own.code.clone(), own.manifest.clone())
                            .map_err(|refusal| {
                                format!("the supplied image is not admissible ({refusal})")
                            })?;
                    Outcome::AuthorSupplied(Box::new(image))
                }
            };
            outcomes.insert(row.original, outcome);
        }
        Ok(outcomes)
    }

    /// Describe the decisions and their effect on the triggers of the source. `archived` names
    /// the triggers that stay in the archive.
    pub(super) fn treatment(
        &self,
        source: &str,
        outcomes: &Outcomes,
        archived: &BTreeSet<String>,
    ) -> Result<Treatment> {
        let [refused_triggers, stopped_sponsorships] = signed_lists(source, outcomes, archived)?;
        let count = |wanted: fn(&Outcome) -> bool| outcomes.values().filter(|o| wanted(o)).count();
        Ok(Treatment {
            counts: format!(
                "originals={} unused={} refused={} supplied={}",
                outcomes.len(),
                count(|o| matches!(o, Outcome::RetainedUnbound)),
                count(|o| matches!(o, Outcome::RetainedBoundRefused)),
                count(|o| matches!(o, Outcome::AuthorSupplied(_)))
            ),
            refused_triggers,
            stopped_sponsorships,
            supplied: self
                .table
                .rows
                .iter()
                .filter(|row| matches!(row.disposition, Disposition::AuthorSupplied(_)))
                .flat_map(|row| &row.bindings)
                .map(|binding| binding.address.clone())
                .collect(),
        })
    }

    /// One line for each stored program.
    fn lines(&self) -> Vec<String> {
        let rows = self.table.rows.iter().map(|row| {
            let (name, target) = match &row.disposition {
                Disposition::RetainedUnbound => ("retained-unbound", None),
                Disposition::RetainedBoundRefused => ("retained-bound-refused", None),
                Disposition::AuthorSupplied(new) => {
                    ("author-supplied", Some(new.replacement.target.code_hash))
                }
            };
            format!(
                "original={} disposition={name} addresses={} executes_today={} target={}",
                row.original.code_hash,
                row.bindings.len(),
                row.program.executes && row.bindings.iter().any(|binding| binding.active),
                target.map_or_else(|| "none".to_owned(), |hash| hash.to_string())
            )
        });
        rows.collect()
    }
}

/// Collect the exact original of every entry, also where an image replaces it.
fn retain(source: &str, table: &Table) -> Result<Vec<Retained>> {
    let split = |raw| parts(raw).map_err(|c| format!("invalid source contract table ({c})"));
    let state = split(source)?;
    let world = split(state.get("world").ok_or("missing source World")?)?;
    let (codes, manifests) = (
        rows(&world, "contract_code")?,
        rows(&world, "contract_manifests")?,
    );
    let mut found = Vec::new();
    for row in &table.rows {
        let code: Vec<u8> = json::from_str(codes.get(&row.original).ok_or("missing original")?)?;
        let manifest_row = manifests
            .get(&row.original)
            .ok_or("missing manifest")?
            .clone();
        if sha(&code) != row.program.code_sha256
            || sha(manifest_row.as_bytes()) != row.program.manifest_row_sha256
        {
            return Err("retained original differs from its approved entry".into());
        }
        found.push(Retained {
            original: row.original,
            code,
            manifest_row,
        });
    }
    Ok(found)
}

/// Rows of one World table that is keyed by artifact.
fn rows(world: &Parts<'_>, name: &str) -> Result<BTreeMap<ContractArtifactId, String>> {
    let split = |raw| every_row(raw).map_err(|why| format!("invalid contract table ({why})"));
    let table = split(world.get(name).ok_or("missing contract table")?)?;
    let mut found = BTreeMap::new();
    for (key, raw) in split(table.get("blocks").ok_or("missing contract rows")?)? {
        found.insert(ContractArtifactId::decode_json_key(key)?, raw.into_owned());
    }
    Ok(found)
}

/// Everything that one seat derives for itself before it approves a table.
pub(super) struct Local<'a> {
    pub(super) consent: consent::Local<'a>,
    pub(super) source: &'a str,
}

/// Write the default table and the retained originals for review. `archived` names the triggers
/// that stay in the archive.
pub(super) fn write(
    local: &Local<'_>,
    consents: &[u8],
    archived: &BTreeSet<String>,
    output: &Path,
) -> Result<()> {
    let (consents, ignored) = consent::verified(&local.consent, consents)?;
    for problem in &ignored {
        println!("CONSENT NOT USED {problem}");
    }
    let table = propose(local.consent.donor, local.consent.contracts, &consents);
    let encoded = norito::encode_canonical(&table)?;
    check(
        local.consent.donor,
        local.consent.contracts,
        &consents,
        &encoded,
    )?;
    let retained = norito::encode_canonical(&retain(local.source, &table)?)?;
    if retained.len() > RETAINED_LIMIT {
        return Err("excessive retained originals".into());
    }
    let decided = Decided {
        table,
        consents,
        sha256: sha(&encoded),
    };
    let treatment = decided.treatment(local.source, &decided.outcomes()?, archived)?;
    let mut summary = decided.lines();
    for line in treatment.refused_triggers.lines() {
        summary.push(format!("REFUSED TRIGGER {line}"));
    }
    for line in treatment.stopped_sponsorships.lines() {
        summary.push(format!("STOPPED SPONSORSHIP {line}"));
    }
    summary.push(treatment.counts);
    let summary = summary.join("\n") + "\n";
    publish(
        output,
        &[
            (RECORD, &encoded),
            (RETAINED, &retained),
            (SUMMARY, summary.as_bytes()),
        ],
    )?;
    print!("{summary}");
    println!(
        "dispositions_sha256={} retained_sha256={} approved=false",
        hex::encode(decided.sha256),
        hex::encode(sha(&retained))
    );
    Ok(())
}

/// Verify the installed table and the retained originals. No target World exists yet.
///
/// The conversion carries out this decision. [`verify`] also compares the target with it. A
/// consent can name the account of a trigger, so the caller shows that it uses their form.
pub(super) fn decide(
    local: &Local<'_>,
    consents: &[u8],
    record: &[u8],
    retained: &[u8],
    _addresses: &OriginalAddresses,
) -> Result<Decided> {
    checked(local, consents, record, retained).map(|(decided, _)| decided)
}

fn checked(
    local: &Local<'_>,
    consents: &[u8],
    record: &[u8],
    retained: &[u8],
) -> Result<(Decided, Vec<Retained>)> {
    let (consents, ignored) = consent::verified(&local.consent, consents)?;
    for problem in &ignored {
        println!("CONSENT NOT USED {problem}");
    }
    let table = check(
        local.consent.donor,
        local.consent.contracts,
        &consents,
        record,
    )?;
    let kept = retain(local.source, &table)?;
    if norito::encode_canonical(&kept)? != retained {
        return Err("retained originals differ from the authenticated source".into());
    }
    let decided = Decided {
        table,
        consents,
        sha256: sha(record),
    };
    Ok((decided, kept))
}

/// Verify the installed table, the retained originals and the target World.
/// The result holds the digest that the validators sign and every decision.
///
/// The complete transition check derives owners, state and triggers from the source. This
/// check independently requires that no unapproved program or address exists.
pub(super) fn verify(
    local: &Local<'_>,
    consents: &[u8],
    record: &[u8],
    retained: &[u8],
    target: &Parts<'_>,
) -> Result<Decided> {
    // A manifest can name the account of a trigger.
    let _addresses = OriginalAddresses::enter();
    let (decided, kept) = checked(local, consents, record, retained)?;
    installed(&decided.table, &kept, &decided.consents, target)?;
    Ok(decided)
}

/// True if this release could run the program. The predecessor's programs all name an
/// earlier ABI, so none of them may pass.
fn admissible(code: &[u8]) -> bool {
    ivm_artifact_admission::verify_contract_artifact(code).is_ok()
        || ivm_artifact_admission::verify_contract_artifact_with_declared_profile(code).is_ok()
}

fn installed(
    table: &Table,
    kept: &[Retained],
    consents: &Consents,
    target: &Parts<'_>,
) -> Result<()> {
    let manifests = rows(target, "contract_manifests")?;
    let codes = rows(target, "contract_code")?;
    let split =
        |raw| every_row(raw).map_err(|why| format!("invalid target contract table ({why})"));
    let instances = split(
        target
            .get("contract_instances")
            .ok_or("missing target instances")?,
    )?;
    let instances = split(instances.get("blocks").ok_or("missing target instances")?)?;
    let kept: BTreeMap<_, _> = kept.iter().map(|row| (row.original, &row.code)).collect();
    let mut allowed = BTreeSet::new();
    let mut addresses = BTreeMap::new();
    for row in &table.rows {
        let holds = match &row.disposition {
            Disposition::AuthorSupplied(new) => {
                let id = new.replacement.target;
                let own = consents.get(&row.original).ok_or("missing consent")?;
                let code: Vec<u8> =
                    json::from_str(codes.get(&id).ok_or("missing replacement image")?)?;
                let manifest: ContractManifest =
                    json::from_str(manifests.get(&id).ok_or("missing replacement manifest")?)?;
                if contract_code_hash(&code) != id.code_hash || code != own.code {
                    return Err("replacement image differs from the author's consent".into());
                }
                if manifest != own.manifest {
                    return Err("replacement manifest differs from the author's consent".into());
                }
                id
            }
            _ => {
                // An unbound original may live only in the retained file.
                let raw = codes.get(&row.original);
                if raw.is_none() && !row.bindings.is_empty() {
                    return Err("missing original program of a refused contract".into());
                }
                if let Some(raw) = raw {
                    let code: Vec<u8> = json::from_str(raw)?;
                    if kept.get(&row.original) != Some(&&code) {
                        return Err("retained program changed in the target".into());
                    }
                    if admissible(&code) {
                        return Err("a retained program would still run in this release".into());
                    }
                }
                row.original
            }
        };
        allowed.insert(holds);
        for binding in row.bindings.iter().filter(|binding| binding.active) {
            addresses.insert(binding.address.as_str(), holds.code_hash);
        }
    }
    if !codes.keys().all(|code| allowed.contains(code)) {
        return Err("the target holds a program that nobody approved".into());
    }
    if instances.len() != addresses.len() {
        return Err("the target lost or gained a contract address".into());
    }
    for (address, raw) in instances {
        let code: Hash = json::from_str(&raw)?;
        if addresses.get(address) != Some(&code) {
            return Err("a target contract address holds another program".into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "disposition/tests.rs"]
pub(super) mod tests;
