//! Detached, offline approval of the change of release: operation 2 before the run and the
//! request for operation 4 after it.
//!
//! The input committee is selected only by the authenticated predecessor walk. Neither the
//! choices nor their signatures confer execution or voting authority.
//!
//! The order is operation 1, 3, 2, a trial without signatures, the run, 4. Operation 2 needs
//! the signed files of operations 1 and 3. Operation 4 needs the signed operation 2 and the
//! facts that the run wrote. A missing or foreign file is refused by name. The trial belongs to
//! the run program: it holds no key, makes no certified block and therefore gives no facts.
//!
//! Until the first choices exist, operations 1 and 3 can be made again for the same A, for
//! example for corrected programs. The State at A holds operation 1, so the conversion must run
//! again too (ruling 58).
//!
//! New choices can replace earlier ones for the same A, see `taira_cut::replaced`. Then
//! operations 1 and 3 are not repeated: they name the programs of the first choices. So every
//! check of these two uses [`Chain::first`], and everything else uses the programs of the
//! choices at hand.
use super::{
    Certified, HISTORY_LIMIT, ISSUE_LIMIT, Local, Path, Result, Signature, Source, carried_lines,
    certified, digest, local_evidence,
    offline_money::{self, Accepted},
    producer::native::reconstruct::parts,
    read, reconcile,
};
use iroha_adoption_import::{
    OLD_SNAPSHOT_LIMIT,
    taira_cut::{
        AllowedTransactions, CHOICES_FILE, CarriedState, Choices, FACTS_FILE, NamedTransaction,
        OfflineRemainder, OriginalAddresses, ReservationTable, RunFacts, SignedChoices,
        SourceCut as Cut, TRANSACTION_FILES,
        lanes::Lane,
        release::{Release, own_program},
        replaced::{Difference, Earlier, Programs},
        statement_lines,
        transactions::{self, Checked, Position},
    },
};
use iroha_core::{
    runtime::lifecycle_activation::taira_migration::{CERTIFICATE_PATH, Request},
    state::{AllocationBudget, taira_successor::cold},
};
use iroha_crypto::PublicKey;
use iroha_data_model::sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1};
use iroha_fs::PrivateDirectory;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    time::{SystemTime, UNIX_EPOCH},
};

#[path = "commission/archived.rs"]
mod archived;
#[path = "commission/authorization.rs"]
mod authorization;
pub(super) use authorization::review_boundary;
#[path = "commission/consent.rs"]
mod consent;
#[path = "commission/disposition.rs"]
mod disposition;
#[path = "commission/evidence.rs"]
mod evidence;
#[path = "commission/lanes.rs"]
mod lanes;
#[path = "commission/lists.rs"]
mod lists;
#[path = "commission/multisig_table.rs"]
mod multisig_table;
#[cfg(test)]
#[path = "commission/pages.rs"]
mod pages;
#[path = "commission/release.rs"]
mod release;
#[path = "commission/returned_stakes.rs"]
mod returned_stakes;
#[path = "commission/successor.rs"]
mod successor;
use evidence::Evidence;
use lists::{Known, List};
pub(super) use successor::{accepts as accepts_successor, run as run_successor};

/// The reviewed output of `commission-source`, kept beside the other private inputs.
const SOURCE_REVIEW: &str = "source-review.norito";
/// Operation 1 with its four signatures.
const RECEIPT: &str = "runtime-certificate.norito";
const RECEIPT_LIMIT: usize = 8192;
/// The page of operation 2. The five files of [`lists`] lie beside it.
const REQUEST_PAGE: &str = "commission-request.txt";
/// The complete State at A in the new encoding, with the new runtime and operation 1.
const CONVERTED: &str = "converted.snapshot";
/// The complete State at A+1, as the run wrote it.
const NEW_STATE: &str = "target.snapshot";
const TRANSACTION_LIMIT: usize = 64 << 10;
const CUT_LIMIT: usize = 4096;
/// Most lines of the page of operation 2 after the lines of the seat signer. A person reads them,
/// and `seat-sign.py` refuses a longer page too.
const PAGE_LINES: usize = 400;

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The first line of every page beside a request. It names the exact file that the page explains,
/// so the script that asks for the signature can refuse a page about something else.
///
/// For a request to a seat, the lines of the seat signer follow without its own first line, then
/// one empty line, then the explanation of this program.
fn page_head(purpose: &str, request: [u8; 32]) -> String {
    format!(
        "taira-page:v1 purpose={purpose} network={} request={}",
        hex::encode(TAIRA_NETWORK_ID_V1),
        hex::encode(request)
    )
}

fn cut(source: &Source, snapshot_sha256: [u8; 32], npos: &[u8]) -> Result<Cut> {
    let history = source.inventory.commitments();
    Ok(Cut::from_anchor(
        &source.anchor,
        history,
        snapshot_sha256,
        npos,
    )?)
}

fn decode_cut(bytes: &[u8]) -> Result<Cut> {
    if bytes.is_empty() || bytes.len() > CUT_LIMIT {
        return Err("invalid source review length".into());
    }
    Ok(Cut::open(bytes)?)
}

/// Read the source review selected by its independently reviewed digest.
/// The digest fixes the whole cut: height, block, roots, snapshot, NPoS and committee.
fn pinned_review(local: &Path, pin: [u8; 32]) -> Result<(Cut, Vec<u8>)> {
    let bytes = read(&local.join(SOURCE_REVIEW), CUT_LIMIT)?;
    if sha(&bytes) != pin {
        return Err("source review differs from its independently reviewed digest".into());
    }
    Ok((decode_cut(&bytes)?, bytes))
}

/// Rederive the reviewed cut from this seat's authenticated archive.
/// The file contributes only the snapshot digest. Every other field must reproduce.
fn reviewed(source: &Source, local: &Path, pin: [u8; 32], npos: &[u8]) -> Result<(Cut, Vec<u8>)> {
    let (claimed, bytes) = pinned_review(local, pin)?;
    let donor = cut(source, claimed.snapshot_sha256, npos)?;
    if norito::encode_canonical(&donor)? != bytes {
        return Err("reviewed cut differs from the authenticated archive".into());
    }
    Ok((donor, bytes))
}

fn detached(path: &Path) -> Result<[Signature; 4]> {
    let dir = PrivateDirectory::open(path)?;
    if dir.entries(5)?.len() != 4 {
        return Err("expected exactly four detached approvals".into());
    }
    let mut signatures = Vec::new();
    for i in 0..4 {
        let bytes = dir.read(format!("{i}.sig"), 96)?;
        if bytes.len() != 96 {
            return Err("expected a canonical BLS-normal approval".into());
        }
        signatures.push(Signature::try_from_bytes(&bytes)?);
    }
    dir.revalidate()?;
    signatures
        .try_into()
        .map_err(|_| "missing detached approvals".into())
}

/// Read one record of this seat's own folder that must be the exact encoding of its value.
///
/// Rows of strangers can make such a record longer than the 64 MiB that the codec takes as one
/// frame. That limit is one value for the whole process, so nothing here changes it. The value is
/// read from the bytes behind the header, with the limits that follow from their length. Then its
/// encoding must be the same bytes again. This also covers the type, the layout, the length and
/// the checksum in the header.
fn own_record<T>(bytes: &[u8]) -> Result<T>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    use norito::core::{Header, WireLayout, payload_padding_for_layout};
    let start = Header::SIZE + payload_padding_for_layout::<T>(WireLayout::Compact);
    let value = bytes.get(start..).ok_or("a record is too short")?;
    let value: T = norito::codec::decode_adaptive(value)?;
    if norito::encode_canonical(&value)? != bytes {
        return Err("a record is not the exact encoding of its value".into());
    }
    Ok(value)
}

fn publish(path: &Path, files: &[(&str, &[u8])]) -> Result<()> {
    let parent = PrivateDirectory::open(path.parent().ok_or("missing private output parent")?)?;
    let dir = parent.publish_private_child(
        path.file_name().ok_or("invalid approval destination")?,
        files,
    )?;
    let opened = PrivateDirectory::open(path)?;
    if opened.identity()? != dir.identity()?
        || opened.entries(files.len() + 1)?.len() != files.len()
    {
        return Err("approval directory changed".into());
    }
    for (name, expected) in files {
        let data = opened.read(name, expected.len())?;
        if data.as_slice() != *expected {
            return Err("approval readback mismatch".into());
        }
    }
    opened.revalidate()?;
    parent.revalidate()?;
    Ok(())
}

/// Read one signed file that an earlier operation leaves in the private folder.
fn earlier(local: &Path, name: &str, limit: usize, operation: u8) -> Result<Vec<u8>> {
    read(&local.join(name), limit)
        .map_err(|error| format!("operation {operation} comes first, {name}: {error}").into())
}

/// The programs of the choices at hand, and the earlier links that these choices replace.
struct Chain<'a> {
    descriptor: &'a [u8],
    /// The evidence about these programs, as this seat holds it.
    evidence: Vec<u8>,
    stated: Evidence,
    earlier: Earlier,
}

impl<'a> Chain<'a> {
    /// Read the evidence and the earlier links of this seat. The evidence must name the programs
    /// of `descriptor`.
    fn open(local: &Path, descriptor: &'a [u8]) -> Result<Self> {
        let evidence = Evidence::file(local)?;
        Ok(Self {
            stated: Evidence::open(&evidence, descriptor)?,
            earlier: Earlier::read(&PrivateDirectory::open(local)?)?,
            evidence,
            descriptor,
        })
    }

    fn own(&self) -> Programs<'_> {
        Programs {
            descriptor: self.descriptor,
            evidence: &self.evidence,
        }
    }

    /// The programs that operations 1 and 3 name.
    fn first(&self) -> Programs<'_> {
        self.earlier.first(self.own())
    }
}

/// What operations 1 and 3 permit the conversion of the State at A to install.
pub(super) struct Approved {
    pub(super) request: Request,
    /// The complete file of operation 1 with its four signatures.
    pub(super) receipt: Vec<u8>,
    pub(super) outcomes: super::producer::native::contracts::carry::Outcomes,
}

/// Read the file of operation 1. `verify` compares it with the request of this seat.
fn receipt(
    local: &Path,
    verify: impl FnOnce(&[u8]) -> std::result::Result<(), String>,
) -> Result<Vec<u8>> {
    let receipt = earlier(local, RECEIPT, RECEIPT_LIMIT, 1)?;
    verify(&receipt).map_err(|refusal| {
        format!(
            "LOCAL/{RECEIPT} is not operation 1 for these programs, their test evidence and this \
             last old block: {refusal}. {AGAIN}"
        )
    })?;
    Ok(receipt)
}

/// The way for corrected programs before the first choices.
const AGAIN: &str = "If the programs or their evidence changed before any choices were signed, \
    the order is: operation 1 again, operation 3 again, both new files into LOCAL, then \
    convert-state again, and then operation 2";

/// Verify the signed files of operations 1 and 3 again. No target World exists yet.
///
/// `release` is the descriptor of this seat's present choices. Both operations name the one of
/// the first choices, which lies with the earlier links if there are any.
pub(super) fn approved(
    local: &Path,
    donor: &Cut,
    source: &str,
    release: &[u8],
    next_committee: &[PublicKey],
) -> Result<Approved> {
    let addresses = OriginalAddresses::enter();
    let chain = Chain::open(local, release)?;
    let first = chain.first();
    let request = authorization::runtime(donor, source, next_committee, first, &addresses)?;
    let receipt = receipt(local, |stored| request.verify_stored(stored))?;
    let outcomes = disposition::decide(
        &disposition::Local {
            consent: consent::Local {
                donor,
                release: first.descriptor,
                contracts: &consent::contracts(source)?,
                supplied: &consent::supplied(local)?,
            },
            source,
        },
        &earlier(local, consent::RECORD, consent::RECORD_LIMIT, 3)?,
        &earlier(local, disposition::RECORD, disposition::RECORD_LIMIT, 3)?,
        &earlier(local, disposition::RETAINED, disposition::RETAINED_LIMIT, 3)?,
        &addresses,
    )?
    .outcomes()?;
    Ok(Approved {
        request,
        receipt,
        outcomes,
    })
}

/// Members of a JSON object of a State, still as text.
type Members<'a> = BTreeMap<&'a str, Cow<'a, str>>;

fn damaged(code: u32) -> String {
    format!("missing or invalid target runtime record ({code})")
}

/// Every row of one table of a State, however many there are.
///
/// `parts` takes at most 1,024 members. That is enough for a record with fixed fields, but any
/// account of the old network could store more programs and bind more addresses than that.
fn every_row(raw: &str) -> Result<Members<'_>> {
    use norito::json::{KeyRef, MapVisitor, Parser};
    const DAMAGED: &str = "the table is damaged";
    let mut parser = Parser::new(raw);
    let mut map = MapVisitor::new(&mut parser).map_err(|_| DAMAGED)?;
    let mut rows = Members::new();
    while let Some(key) = map.next_key().map_err(|_| DAMAGED)? {
        let KeyRef::Borrowed(name) = key else {
            return Err("the table has a key with an escaped sign".into());
        };
        let row = map
            .parse_value_with_parser(|p| {
                p.skip_ws();
                let start = p.position();
                p.skip_value_lexical()?;
                Ok(&raw[start..p.position()])
            })
            .map_err(|_| DAMAGED)?;
        if rows.insert(name, Cow::Borrowed(row)).is_some() {
            return Err(format!("the table has two rows {name}").into());
        }
    }
    map.finish().map_err(|_| DAMAGED)?;
    parser.skip_ws();
    if parser.position() != raw.len() {
        return Err(DAMAGED.into());
    }
    Ok(rows)
}

fn member<'a>(members: &'a Members<'_>, name: &str) -> Result<Members<'a>> {
    let text = members
        .get(name)
        .ok_or_else(|| format!("a State holds no {name}"))?;
    Ok(parts(text).map_err(damaged)?)
}

/// Open one complete State with the node's own reader. It must stand at exactly this block.
///
/// The reader refuses every account ID of the original network unless the thread uses its form.
fn opened<'a>(
    raw: &'a [u8],
    height: u64,
    block: [u8; 32],
    _addresses: &OriginalAddresses,
) -> Result<Members<'a>> {
    let budget = AllocationBudget::new(4 * OLD_SNAPSHOT_LIMIT);
    let result = cold::inspect(raw, height, block, &budget)
        .map_err(|refusal| format!("candidate cold restore refused at {height}: {refusal}"))?;
    if !result.keyed {
        return Err("candidate lost keyed State".into());
    }
    Ok(parts(std::str::from_utf8(raw)?).map_err(damaged)?)
}

/// This seat's own files behind the signed values. None of them comes from another seat.
struct Papers<'a> {
    local: &'a Path,
    donor: &'a Cut,
    /// The descriptor that operations 1 and 3 name.
    release: &'a [u8],
    /// The old State at A.
    original: &'a str,
    /// Operation 1 with its four signatures.
    receipt: &'a [u8],
    /// The rows of both States name accounts of the original network.
    addresses: &'a OriginalAddresses,
}

/// What a State in the new encoding must hold because of the operations 1 and 3.
struct Held {
    decided: disposition::Decided,
    reservations: ReservationTable,
}

/// Compare the World of a State with the signed operations 1 and 3 and with the old State.
///
/// This holds for the converted State at A, and also at A+1: the first new block carries one
/// log entry, which changes none of these rows. Triggers that are due by time run in that block
/// too. One that changes such a row makes every seat refuse here, and the rehearsal must show it.
///
/// At A+1 a refusal comes when nobody can go back. So the trial of A+1 compares the same tables
/// before anything is signed: `changed_table` in
/// `iroha_core/src/sumeragi/node/taira_cut/trial.rs`. A table that is added here must be added
/// there too.
fn held(papers: &Papers<'_>, world: &Members<'_>) -> Result<Held> {
    let Papers {
        local,
        donor,
        release,
        original,
        receipt,
        addresses: _addresses,
    } = *papers;
    let decided = disposition::verify(
        &disposition::Local {
            consent: consent::Local {
                donor,
                release,
                contracts: &consent::contracts(original)?,
                supplied: &consent::supplied(local)?,
            },
            source: original,
        },
        &earlier(local, consent::RECORD, consent::RECORD_LIMIT, 3)?,
        &earlier(local, disposition::RECORD, disposition::RECORD_LIMIT, 3)?,
        &earlier(local, disposition::RETAINED, disposition::RETAINED_LIMIT, 3)?,
        world,
    )?;
    release::check_target(
        release,
        member(world, "runtime_selection")?
            .get("blocks")
            .ok_or("missing active selection")?,
        member(world, "runtime_definitions")?
            .get("blocks")
            .ok_or("missing published definitions")?,
    )?;
    let rows = |world: &Members<'_>| {
        let table = world.get("smart_contract_state");
        multisig_table::current(table.ok_or("a State has no contract storage")?)
    };
    let stored = rows(world)?;
    if stored.get(CERTIFICATE_PATH).map(Vec::as_slice) != Some(receipt) {
        return Err(format!(
            "the new State holds another operation 1 than LOCAL/{RECEIPT}. {AGAIN}"
        )
        .into());
    }
    let old = rows(&member(&parts(original).map_err(damaged)?, "world")?)?;
    // The accounts and signers of the new State, derived again from the old rows.
    multisig_table::registry::verify(&old, &stored)?;
    Ok(Held {
        decided,
        reservations: multisig_table::verify(&old, &stored)?,
    })
}

/// The second derivation of the multisig rows, for tests of the converter. The arguments are
/// the members `smart_contract_state` of the old and of the converted State.
#[cfg(test)]
pub(super) fn second_multisig(source: &str, converted: &str) -> Result<ReservationTable> {
    let [old, new] = [source, converted].map(multisig_table::current);
    let (old, new) = (old?, new?);
    multisig_table::registry::verify(&old, &new)?;
    multisig_table::verify(&old, &new)
}

/// Offline money that nobody can withdraw after the cut, checked against the old State.
struct GivenUp {
    /// The checked rows, for the choices.
    rows: Vec<OfflineRemainder>,
    /// The same money in plain words, for the page that the signers read.
    lines: Vec<String>,
}

/// Check the list of this seat against the old State.
///
/// Working choice, owner decision 21: no cut while offline money is open. Nothing is signed
/// yet, so the list is the one of this seat. The validators sign the same rows with the
/// choices, and `check_signed` reads only those.
fn given_up(local: &Path, source: &[u8]) -> Result<GivenUp> {
    let list = offline_money::on_file(&PrivateDirectory::open(local)?)?;
    let money = offline_money::check_snapshot(source, Accepted::Unsigned(&list))?;
    Ok(GivenUp {
        rows: list.rows().to_vec(),
        lines: offline_money::lines(&money),
    })
}

/// What the converted State at A proves about the values that the validators choose.
struct Target {
    receipt: [u8; 32],
    dispositions: [u8; 32],
    treatment: disposition::Treatment,
    reservations: ReservationTable,
    money: GivenUp,
    /// What the new State does not hold as the old one did: the stakes that return, the proposals
    /// and the rows that stay in the archive.
    lists: [List; 3],
}

impl Target {
    /// The five lists in the order of the page.
    fn lists(&self) -> [&List; 5] {
        let [stakes, proposals, rows] = &self.lists;
        let disposition::Treatment {
            refused_triggers,
            stopped_sponsorships,
            ..
        } = &self.treatment;
        [
            stakes,
            proposals,
            rows,
            refused_triggers,
            stopped_sponsorships,
        ]
    }
}

/// Verify the converted State at A against its source and the operations 1 and 3.
///
/// `carried` comes from `reconcile`, which compared the accounts, balances, permissions, stakes
/// and offline money of both States. That comparison is not repeated here: it is a function of
/// the two texts and of the archive, and both files must still have the SHA-256 of the texts
/// that it read.
///
/// `first` are the programs that operations 1 and 3 name, see [`Chain::first`]. `archived` are
/// the rows without a use in the converted State, as the same comparison found them.
fn verify_target(
    local: &Path,
    donor: &Cut,
    (carried, archived): (&CarriedState, &super::ArchivedRows),
    first: Programs<'_>,
    next_committee: &[PublicKey],
) -> Result<Target> {
    use super::producer::native::reconstruct::verify_carried;
    // Until the last comparison: `verify_carried` compares the printed IDs of the accounts.
    let addresses = OriginalAddresses::enter();
    let source = authorization::checked_source(local, donor)?;
    let money = given_up(local, &source)?;
    let original = std::str::from_utf8(&source)?;
    let raw = read(&local.join(CONVERTED), OLD_SNAPSHOT_LIMIT)?;
    if sha(&raw) != carried.converted_state {
        return Err("converted snapshot changed during review".into());
    }
    // No block has run on this State. It still stands at A.
    let state = opened(&raw, donor.height, donor.block, &addresses)?;
    let world = member(&state, "world")?;
    let request = authorization::runtime(donor, original, next_committee, first, &addresses)?;
    let receipt = receipt(local, |stored| request.verify_stored(stored))?;
    let papers = Papers {
        local,
        donor,
        release: first.descriptor,
        original,
        receipt: &receipt,
        addresses: &addresses,
    };
    let Held {
        decided,
        reservations,
    } = held(&papers, &world)?;
    let outcomes = decided.outcomes()?;
    verify_carried(
        original,
        state.get("sccp").ok_or("missing target SCCP history")?,
        &world,
        donor.height,
        &request,
        &outcomes,
        next_committee,
        &PrivateDirectory::open(local)?,
    )
    .map_err(|refusal| format!("the target differs from the approved transition ({refusal})"))?;
    let rows = archived::rows(original, donor.height)?;
    rows.same_as(archived)?;
    Ok(Target {
        receipt: sha(&receipt),
        dispositions: decided.sha256,
        treatment: decided.treatment(original, &outcomes, &rows.triggers())?,
        reservations,
        money,
        lists: [
            returned_stakes::list(original, donor.height)?,
            archived::proposals(original, donor.height)?,
            rows.list,
        ],
    })
}

/// Make the two signed lists again from the old State and compare them with the choices.
///
/// The choices hold only the number and the digest of these rows, so every program that uses
/// signed choices has to do this. `outcomes` are the decisions about the original contracts, and
/// `archived` names the triggers that stay in the archive, as store, slash and ID.
pub(super) fn same_lists(
    source: &str,
    outcomes: &super::producer::native::contracts::carry::Outcomes,
    choices: &Choices,
    archived: &BTreeSet<String>,
) -> Result<()> {
    let signed = [choices.refused_triggers, choices.stopped_sponsorships];
    for (list, signed) in disposition::signed_lists(source, outcomes, archived)?
        .iter()
        .zip(signed)
    {
        if list.signed() != signed {
            return Err(format!(
                "the signed choices have another list than this seat makes from its own old \
                 State. Signed: {} rows, sha256 {}. This seat: {}",
                signed.count,
                hex::encode(signed.sha256),
                list.numbers()
            )
            .into());
        }
    }
    Ok(())
}

/// Open the State at A+1 and check its contents before the four validators sign its digest.
///
/// The comparison of the digest alone would accept a file that is cut short, or that stands at
/// another block, if all seats have the same one. Operation 4 must never be signed twice, so
/// such a file has to be found before.
///
/// The root of this State and its balances are not computed here, see [`explain_facts`].
pub(super) fn verify_new_state(local: &Path, donor: &Cut, mine: &Local) -> Result<()> {
    let addresses = OriginalAddresses::enter();
    let choices = mine.signed.choices();
    let source = authorization::checked_source(local, donor)?;
    let release = read(&local.join("release.norito"), ISSUE_LIMIT)?;
    let receipt = earlier(local, RECEIPT, RECEIPT_LIMIT, 1)?;
    if sha(&release) != choices.release_sha256
        || sha(&receipt) != choices.runtime_certificate_sha256
    {
        return Err("the release or operation 1 differs from the signed choices".into());
    }
    let chain = Chain::open(local, &release)?;
    // Choices that were replaced are never the present ones again, whoever puts them back.
    chain.earlier.admit(choices, chain.own())?;
    release::check_program(&release, own_program()?)?;
    let raw = read(&local.join(NEW_STATE), OLD_SNAPSHOT_LIMIT)?;
    let state = new_state(&raw, &mine.facts, &addresses)?;
    let papers = Papers {
        local,
        donor,
        release: chain.first().descriptor,
        original: std::str::from_utf8(&source)?,
        receipt: &receipt,
        addresses: &addresses,
    };
    let Held {
        decided,
        reservations,
    } = held(&papers, &member(&state, "world")?)?;
    same_as_chosen(choices, decided.sha256, reservations)?;
    let archived = archived::rows(papers.original, donor.height)?.triggers();
    same_lists(papers.original, &decided.outcomes()?, choices, &archived)
}

/// The State that the run names, and only at A+1.
fn new_state<'a>(
    raw: &'a [u8],
    facts: &RunFacts,
    addresses: &OriginalAddresses,
) -> Result<Members<'a>> {
    if sha(raw) != facts.target_snapshot {
        return Err("the snapshot at A+1 changed during review".into());
    }
    opened(raw, facts.first.height, facts.first.block, addresses)
}

fn same_as_chosen(
    choices: &Choices,
    dispositions: [u8; 32],
    reservations: ReservationTable,
) -> Result<()> {
    if dispositions != choices.dispositions_sha256 || reservations != choices.reservations {
        return Err("the State at A+1 holds other contracts or names than the choices".into());
    }
    Ok(())
}

/// Read and check the two transactions that the owner signed. A transaction that earlier choices
/// brought names their commit, and a new one names the commit of this release.
fn read_transactions(local: &Path, release: &[u8], earlier: &Earlier) -> Result<[Checked; 2]> {
    let [first, second] = TRANSACTION_FILES.map(|name| {
        read(&local.join(name), TRANSACTION_LIMIT)
            .map_err(|e| format!("the signed transaction for a new block is missing, {name}: {e}"))
    });
    let commit = release::source(release)?.commit;
    Ok(earlier.check_transactions([&first?, &second?], &commit)?)
}

/// Put the choices together. Every value was checked before, and each one has one source.
fn compose(
    donor: Cut,
    carried: CarriedState,
    chain: &Chain<'_>,
    lanes: Vec<Lane>,
    target: &Target,
    transactions: &[Checked; 2],
) -> Result<Choices> {
    let choices = Choices {
        chain: TAIRA_CHAIN_ID_V1.to_owned(),
        carried,
        runtime_certificate_sha256: target.receipt,
        release_sha256: sha(chain.descriptor),
        dispositions_sha256: target.dispositions,
        refused_triggers: target.treatment.refused_triggers.signed(),
        stopped_sponsorships: target.treatment.stopped_sponsorships.signed(),
        lanes_sha256: sha(&lanes::encode(&lanes, donor.height)?),
        lanes,
        reservations: target.reservations,
        accepted_offline_remainders: target.money.rows.clone(),
        transactions: transactions.each_ref().map(|checked| checked.sha256),
        evidence: chain.stated.sha256(),
        replaces: chain.earlier.replaces(),
        source: donor,
    };
    choices.check()?;
    Ok(choices)
}

/// The choices with what this seat found out about them.
struct Chosen {
    choices: Choices,
    target: Target,
    transactions: [Checked; 2],
    /// The accounts whose rows the page shows one by one.
    known: Known,
    /// What the comparison of both States at A counted, in plain words.
    compared: Vec<String>,
    /// The tests of these programs that did not run, as the evidence states it.
    not_run: Vec<String>,
    /// The transactions of these choices, and of every earlier link for this A.
    allowed: AllowedTransactions,
    /// What these choices change in the ones that they replace.
    changes: Vec<Difference>,
}

/// Read and check this seat's own files. No value comes from an argument.
fn choose(source: &Source, donor: Cut, local: &Path, release: &[u8]) -> Result<Chosen> {
    let chain = Chain::open(local, release)?;
    let (carried, compared, archived) = reconcile(local, &source.inventory, &source.consensus)?;
    if carried.source_snapshot != donor.snapshot_sha256 {
        return Err("reviewed snapshot differs from pinned source".into());
    }
    let next_committee = authorization::next(source)?;
    let found = (&carried, &archived);
    let target = verify_target(local, &donor, found, chain.first(), &next_committee)?;
    let lanes = lanes::read_both(local, donor.height)?;
    let genesis = lists::genesis_keys(&PrivateDirectory::open(local)?)?;
    combine(
        local,
        &chain,
        donor,
        (carried, compared),
        lanes,
        target,
        genesis,
    )
}

/// Put the checked parts together with the transactions of the owner and the earlier choices.
fn combine(
    local: &Path,
    chain: &Chain<'_>,
    donor: Cut,
    (carried, compared): (CarriedState, Vec<String>),
    lanes: Vec<Lane>,
    target: Target,
    genesis: BTreeSet<[u8; 32]>,
) -> Result<Chosen> {
    let transactions = read_transactions(local, chain.descriptor, &chain.earlier)?;
    let choices = compose(donor, carried, chain, lanes, &target, &transactions)?;
    // New choices may change the programs and the transactions, and nothing else.
    let changes = chain.earlier.admit(&choices, chain.own())?;
    Ok(Chosen {
        not_run: chain.stated.not_run(),
        allowed: AllowedTransactions::of(&choices, chain.own(), &chain.earlier)?,
        changes,
        known: Known::new(
            genesis,
            transactions.iter().map(Checked::payer).cloned().collect(),
            target.treatment.supplied.clone(),
        ),
        choices,
        target,
        transactions,
        compared,
    })
}

/// Everything that a validator approves with this signature, in plain words.
///
/// The page begins with [`page_head`] and the lines that the seat signer prints. After them it
/// says what was not tested and what replaced choices change. Then it explains the digests that
/// a reader cannot open: the comparison of both States, the offline money, the five lists of
/// [`Target::lists`], both transactions and the release.
///
/// Whatever rows the old State has, the page stays short enough for a person, see [`lists`]. If
/// it became longer than [`PAGE_LINES`] all the same, there would be no page.
fn explain(chosen: &Chosen, release: &[u8], message: &[u8]) -> Result<String> {
    let Chosen {
        choices,
        target,
        transactions,
        known,
        compared,
        not_run,
        allowed,
        changes,
    } = chosen;
    let hex = |bytes: &[u8; 32]| hex::encode(bytes);
    let approved = Release::open(release)?;
    let source = &approved.source;
    if sha(release) != choices.release_sha256
        || transactions.each_ref().map(|checked| checked.sha256) != choices.transactions
    {
        return Err("the choices name another release or transaction than these files".into());
    }
    let mut lines = vec![page_head("release", sha(message))];
    lines.extend(choices.lines());
    let signer = lines.len();
    lines.push(String::new());
    lines.push("The people who tested these programs state that this did not run:".to_owned());
    lines.extend(not_run.iter().cloned());
    lines.push("The complete list is the file runtime-qualification.evidence.".to_owned());
    if choices.replaces != [0; 32] {
        lines.push(String::new());
        lines.extend(replacement(allowed, changes));
    }
    lines.extend([
        String::new(),
        "Operation 2: approval of one release and of the change to it, before the run".to_owned(),
        "The run follows these values without another question. No new block exists yet."
            .to_owned(),
        String::new(),
        "Sign the complete file commission-request.bin with the validator's BLS-normal key."
            .to_owned(),
        format!("Its SHA-256 is {}.", hex(&sha(message))),
        "The seat signer must show exactly the lines between the first line of this page and the"
            .to_owned(),
        "words about the tests that did not run.".to_owned(),
        String::new(),
    ]);
    lines.push("This seat compared the old and the converted State at A:".to_owned());
    lines.extend(compared.iter().map(|line| format!("  {line}")));
    lines.push(String::new());
    lines.extend(target.money.lines.iter().cloned());
    lines.push(String::new());
    for list in target.lists() {
        lines.extend(list.page(known));
        lines.push(String::new());
    }
    for (position, checked) in [Position::First, Position::Second]
        .into_iter()
        .zip(transactions)
    {
        lines.extend(checked.lines(position));
    }
    lines.push(transactions::deadline(transactions));
    lines.extend([
        String::new(),
        "The release descriptor names:".to_owned(),
        format!("  executable       {}", hex(&approved.image_sha256)),
        format!("  source manifest  {}", hex(&approved.build_sha256)),
        format!("  build record     {}", hex(&source.record_sha256)),
        format!("  source commit    {}", source.commit),
        format!("  source tree      {}", source.tree),
        format!("  commit signed by {}", source.signer),
        format!("  feature list     {}", hex(&source.features_sha256)),
        format!("  seat signer      {}", hex(&source.seat_signer_sha256)),
        format!("  run program      {}", hex(&source.cut_run_sha256)),
        // The command refuses if this program is another one, see `release::check_program`.
        format!("  State converter  {}", hex(&source.verify_history_sha256)),
        format!(
            "  transactions     {}",
            hex(&source.cut_transactions_sha256)
        ),
        // `release::prepare` refuses the package otherwise, so no request can say no.
        "  built without test fixtures: yes".to_owned(),
        "The contract table holds:".to_owned(),
        format!("  {}", target.treatment.counts),
    ]);
    let own = lines.len() - signer;
    if own > PAGE_LINES {
        return Err(format!(
            "the page would have {own} lines after those of the seat signer. Nobody reads more \
             than {PAGE_LINES} lines before a signature"
        )
        .into());
    }
    Ok(lines.join("\n") + "\n")
}

/// What a validator must know before a second signature for the same A.
fn replacement(allowed: &AllowedTransactions, changes: &[Difference]) -> Vec<String> {
    let number = allowed.earlier().len() + 1;
    let mut lines = vec![
        "THESE CHOICES REPLACE EARLIER ONES for the same last old block.".to_owned(),
        format!(
            "  They are number {number} of the chain. Every earlier link has four valid signatures."
        ),
        "  Compared with the replaced choices, only these differ:".to_owned(),
    ];
    lines.extend(changes.iter().map(|change| format!("    {change}")));
    let words =
        |text: &[&str]| -> Vec<String> { text.iter().map(|line| (*line).to_owned()).collect() };
    lines.extend(words(&[
        "  The converted State at A, its settings and operations 1 and 3 are the same.",
    ]));
    if changes.contains(&Difference::Evidence) {
        lines.extend(words(&[
            "  Operations 1 and 3 name the programs of the first choices. The test evidence in these",
            "  choices is the one of the new programs.",
        ]));
    }
    let old = allowed.replaced();
    if old.is_empty() {
        lines.extend(words(&[
            "  No earlier choices name another transaction. A block that is certified already",
            "  carries one of the two transactions below, and the run finishes it.",
        ]));
    } else {
        lines.extend(words(&[
            "  AN OLD BLOCK MAY STILL BE FINISHED. If a certificate for it exists already, the run",
            "  finishes it with the old transaction in it. Then no block carries the new one. The",
            "  four validators signed the earlier choices too. These are the old transactions, each",
            "  with the number of the choices that named it first:",
        ]));
        lines.extend(old.iter().map(old_transaction));
        lines.extend(words(&[
            "  A new block without a certificate can only carry a transaction of these choices.",
            "  Every transaction that no block used stays valid until its lifetime ends. Whoever has",
            "  it can send it after A+2: one more log entry, and the owner pays its fee.",
        ]));
    }
    lines.extend(words(&[
        "Sign only if all four validators confirmed this to each other.",
    ]));
    lines
}

/// One line: the new block, the transaction, and the number of the choices that named it first.
fn old_transaction(old: &NamedTransaction) -> String {
    let number = old
        .replaced
        .map_or(String::new(), |link| format!(" number {link}"));
    format!("    {} {}{number}", old.block, hex::encode(old.sha256))
}

/// The page beside the request for operation 4: [`page_head`], the lines of the seat signer, and
/// this explanation.
///
/// It says what this program cannot see. The root of a State in the new encoding needs the
/// complete State with the settings of the node, which only `taira-cut-run` opens. The
/// balances at A+1 differ from those at A by the fees of the block, so no comparison with A can
/// check them, only the execution of A+1 on the State at A. `finish facts` does both.
fn explain_facts(
    statement: &[String],
    request: [u8; 32],
    carried: &[NamedTransaction; 2],
) -> String {
    let mut lines = vec![page_head("migration", request)];
    lines.extend_from_slice(statement);
    lines.extend(
        [
            "",
            "Operation 4: the facts of the run, after the signed choices",
            "Checked: A+1 and A+2 each carry one transaction that the four chose, and no lane merge.",
        ]
        .map(str::to_owned),
    );
    lines.extend(
        carried_lines(carried)
            .iter()
            .map(|line| format!("  {line}")),
    );
    lines.extend(
        [
            "Checked: the snapshot opens at A+1 and holds the approved runtime, contracts and names.",
            "NOT checked here: the root of the snapshot, and the balances in it.",
            "The step taira-cut-run finish facts checks both, because it executes A+1 again.",
            "Sign only if that step ended without an error on this seat, with this seat's own store.",
            "",
            "Sign the complete file migration-request.bin with the validator's BLS-normal key.",
        ]
        .map(str::to_owned),
    );
    lines.extend([
        format!("Its SHA-256 is {}.", hex::encode(request)),
        "All four seats must have the same SHA-256.".to_owned(),
        "The seat signer must show exactly the lines above \"Operation 4\", without the first one."
            .to_owned(),
    ]);
    lines.join("\n") + "\n"
}

/// Check what the run made and write the request for operation 4.
///
/// The facts come from this seat's own run. They must fit the signed choices, the two
/// certified blocks with their transactions, and the contents of the State at A+1, which
/// `local_evidence` opens. Nothing here asks the operator for a value.
fn write_facts(
    source: &Source,
    height: u64,
    local: &Path,
    current: &Path,
    output: &Path,
) -> Result<()> {
    let mine = local_evidence(local, source)?;
    let Certified { plan, carried, .. } = certified(source, current, &mine)?;
    let request = plan.signing_bytes()?;
    let evidence = norito::encode_canonical(&mine.evidence)?;
    let text = explain_facts(&statement_lines(&plan), sha(&request), &carried);
    publish(
        output,
        &[
            (FACTS_FILE, &mine.facts.to_bytes()?),
            ("taira-migration-evidence.norito", &evidence),
            ("migration-request.bin", &request),
            ("migration-request.txt", text.as_bytes()),
        ],
    )?;
    print!("{text}");
    println!(
        "migration_request={height} sha256={} authorized=false",
        hex::encode(sha(&request))
    );
    Ok(())
}

pub(super) fn accepts(action: &str, count: usize) -> bool {
    matches!(
        (action, count),
        ("commission-source", 1)
            | ("commission-runtime-request", 3)
            | ("commission-runtime-assemble", 4)
            | ("commission-consent-request", 6)
            | ("commission-consent-assemble", 7)
            | ("commission-consent-review", 4)
            | ("commission-dispositions", 3)
            | ("commission-lanes", 4)
            | ("commission-request", 3)
            | ("commission-approve", 4)
            | ("commission-facts", 3)
    )
}

/// Derive the lane table from this seat's archive, State and lane stores.
fn write_lanes(
    source: &Source,
    archive: &Path,
    donor: &Cut,
    args: &[String],
    output: &Path,
) -> Result<()> {
    let [_, local, contexts, stores] = args else {
        return Err("missing lane stores".into());
    };
    let state = authorization::checked_source(Path::new(local), donor)?;
    let state = std::str::from_utf8(&state)?;
    let folders = lanes::Folders {
        archive,
        contexts: Path::new(contexts),
        stores: Path::new(stores),
    };
    let rows = lanes::derive(folders, &source.anchor, state)?;
    let table = lanes::encode(&rows, donor.height)?;
    let text = lanes::lines(&rows).join("\n") + "\n";
    publish(
        output,
        &[
            (lanes::TABLE, &table),
            ("continuing-lanes.txt", text.as_bytes()),
        ],
    )?;
    print!("{text}");
    println!(
        "lanes={} sha256={} authorized=false",
        rows.len(),
        hex::encode(Sha256::digest(&table))
    );
    Ok(())
}

pub(super) fn run(
    source: &Source,
    archive: &Path,
    action: &str,
    args: &[String],
    output: &Path,
    addresses: &OriginalAddresses,
) -> Result<()> {
    let npos = source.consensus.projection_bytes()?;
    let pinned = digest(args.first().ok_or("missing source pin")?)?;
    if action == "commission-source" {
        // Here the pin is the snapshot digest. All later actions pin this review instead.
        let donor = cut(source, pinned, &npos)?;
        let encoded = norito::encode_canonical(&donor)?;
        let height = donor.height;
        publish(
            output,
            &[
                (SOURCE_REVIEW, &encoded),
                ("pre-execution-npos.norito", &npos),
            ],
        )?;
        println!(
            "reviewed_source={height} sha256={} authorized=false",
            hex::encode(Sha256::digest(&encoded))
        );
        return Ok(());
    }
    let local = args.get(1).ok_or("missing private source directory")?;
    let (donor, encoded) = reviewed(source, Path::new(local), pinned, &npos)?;
    let height = donor.height;
    if action == "commission-lanes" {
        return write_lanes(source, archive, &donor, args, output);
    }
    if matches!(
        action,
        "commission-runtime-request"
            | "commission-runtime-assemble"
            | "commission-consent-request"
            | "commission-consent-assemble"
            | "commission-consent-review"
            | "commission-dispositions"
    ) {
        return authorization::run(source, &donor, action, args, output, addresses);
    }
    let [_, local, inputs, rest @ ..] = args else {
        return Err("missing review inputs".into());
    };
    let local = Path::new(local);
    if action == "commission-facts" {
        return write_facts(source, height, local, Path::new(inputs), output);
    }
    let package = PrivateDirectory::open(Path::new(inputs))?;
    let executable = release::prepare(&package)?;
    release::check_action(action, &executable, own_program()?)?;
    if read(&local.join("pre-execution-npos.norito"), HISTORY_LIMIT)? != npos {
        return Err("approval NPoS projection differs from archive".into());
    }
    let chosen = choose(source, donor, local, &executable)?;
    let message = chosen.choices.signing_bytes()?;
    match (action, rest) {
        ("commission-request", []) => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
            let warning =
                transactions::require_time_to_sign(&chosen.transactions, u64::try_from(now)?)?;
            let summary = explain(&chosen, &executable, &message)?;
            let lists = chosen.target.lists();
            let mut files: Vec<(&str, &[u8])> = vec![
                (SOURCE_REVIEW, encoded.as_slice()),
                ("release-candidate.norito", executable.as_slice()),
                ("commission-request.bin", message.as_slice()),
                (REQUEST_PAGE, summary.as_bytes()),
            ];
            files.extend(lists.iter().map(|list| list.file()));
            publish(output, &files)?;
            lists::check_folder(output, &summary, lists)?;
            print!("{summary}");
            println!(
                "approval_request={height} sha256={} authorized=false",
                hex::encode(sha(&message))
            );
            if let Some(warning) = warning {
                eprintln!("{warning}");
            }
        }
        ("commission-approve", [signatures]) => {
            let signed = SignedChoices::assemble(chosen.choices, detached(Path::new(signatures))?)?;
            release::recheck(&package, &executable)?;
            let authorization = signed.to_bytes()?;
            let restored = SignedChoices::open(&authorization)?;
            if restored != signed || restored.choices().signing_bytes()? != message {
                return Err("authorization changed on readback".into());
            }
            publish(
                output,
                &[
                    (CHOICES_FILE, &authorization),
                    ("release.norito", &executable),
                ],
            )?;
            println!(
                "choices_approvals=4 source={height} sha256={} run=false",
                hex::encode(signed.sha256())
            );
        }
        _ => return Err("unexpected commissioning arguments".into()),
    }
    Ok(())
}

#[cfg(test)]
#[path = "commission/tests.rs"]
mod tests;
