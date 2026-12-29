//! Produce actual target storage records after an authenticated archive walk.
//! A prepared database is not a snapshot or permission to start validators.

use super::{
    AccountId, Digest, GenesisSelfStakeV1, HISTORY_LIMIT, ISSUE_LIMIT, MigratedIssueV1, Path,
    Permission, Result, Sha256, Source, file_digest,
};
use iroha_adoption_import::{
    issued_assets::migration::producer as money,
    retained_history::producer::OriginalStore,
    transition_consensus::producer::{StakeBindingsV1, StakeStoreV1, TransitionRecordsV1},
};
use iroha_fs::PrivateDirectory;
use std::collections::BTreeMap;

type Files = BTreeMap<String, Vec<u8>>;
const INPUT_DOMAIN: &[u8] = b"iroha:taira:producer-inputs:v1\0";
const MAX_FILE: usize = 64 << 20;

#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaRecordGenerationV1")]
struct Generation {
    network: [u8; 32],
    height: u64,
    block: [u8; 32],
    result: [u8; 32],
    source_snapshot: [u8; 32],
    source_inputs: [u8; 32],
    includes_custody: bool,
    includes_escrow: bool,
    transaction_commitments: [[u8; 32]; 4],
    files: BTreeMap<String, [u8; 32]>,
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn inputs_pin(g: &Generation, rows: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(INPUT_DOMAIN);
    h.update(g.network);
    h.update(g.height.to_be_bytes());
    h.update(g.block);
    h.update(g.result);
    h.update(g.source_snapshot);
    h.update([if g.includes_custody {
        1
    } else if g.includes_escrow {
        2
    } else {
        0
    }]);
    for data in rows {
        h.update(hash(data));
    }
    h.finalize().into()
}

fn validate_files(out: &PrivateDirectory, manifest: &Generation) -> Result<()> {
    let wire = out.read("generation.norito", 1 << 20)?;
    if *wire != norito::encode_canonical(manifest)?
        || out.entries(128)?.len() != manifest.files.len() + 1
    {
        return Err("produced generation differs".into());
    }
    for (name, expected) in &manifest.files {
        if hash(&out.read(name, MAX_FILE)?) != *expected {
            return Err("record readback digest differs".into());
        }
    }
    out.revalidate()?;
    Ok(())
}

fn publish(files: Files, g: &mut Generation, path: &Path) -> Result<PrivateDirectory> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let dir = PrivateDirectory::open(parent)?;
    let name = path
        .file_name()
        .ok_or("missing generation directory name")?;
    if files.is_empty()
        || files.contains_key("generation.norito")
        || files.values().any(|v| v.is_empty() || v.len() > MAX_FILE)
    {
        return Err("invalid generation files".into());
    }
    g.files = files.iter().map(|(k, v)| (k.clone(), hash(v))).collect();
    let manifest = norito::encode_canonical(g)?;
    let mut entries = files
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect::<Vec<_>>();
    entries.push(("generation.norito", &manifest));
    let out = dir.publish_private_child(name, &entries)?;
    dir.revalidate()?;
    Ok(out)
}

macro_rules! decode {
    ($kind:ty, $bytes:expr) => {{
        let raw: &[u8] = $bytes;
        let data: $kind =
            norito::decode_canonical_with_limits(raw, norito::canonical_decode_limits(raw.len()))?;
        if norito::encode_canonical(&data)? != raw {
            return Err("noncanonical producer input".into());
        }
        data
    }};
}

#[path = "producer/lane_table.rs"]
pub(super) mod lane_table;
#[cfg(feature = "native-successor")]
#[path = "producer/native.rs"]
pub(super) mod native;

/// Freeze the private typed inputs and check their independent pins before
/// doing a full finality walk. The walk still authenticates each field below.
pub(super) struct Inputs {
    src: PrivateDirectory,
    generation: Generation,
    issue: MigratedIssueV1,
    grants: Vec<(AccountId, Permission)>,
    principal: Vec<GenesisSelfStakeV1>,
    bindings: Option<StakeBindingsV1>,
    files: Files,
}

/// The header and the Sumeragi core use distinct hash domains.
fn binding_matches(
    g: &Generation,
    projected: (u64, [u8; 32], [u8; 32]),
    binding: (u64, [u8; 32], [u8; 32]),
) -> bool {
    let (height, _, result) = binding;
    binding == projected && height == g.height && result == g.result
}

impl Inputs {
    pub(super) fn new(
        local: &Path,
        snapshot: [u8; 32],
        pin: [u8; 32],
        action: &str,
        (height, block, result): (u64, [u8; 32], [u8; 32]),
    ) -> Result<Self> {
        let (escrow, custody) = match action {
            "produce-records" => (false, false),
            "produce-escrow" => (true, false),
            "produce-custody" => (true, true),
            _ => return Err("unknown producer operation".into()),
        };
        let src = PrivateDirectory::open(local)?;
        if snapshot == [0; 32] || src.read_optional("INCOMPLETE", 1)?.is_some() {
            return Err("missing snapshot pin or incomplete producer input".into());
        }
        let generation = Generation {
            network: iroha_data_model::sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
            height,
            block,
            result,
            source_snapshot: snapshot,
            source_inputs: pin,
            includes_escrow: escrow,
            includes_custody: custody,
            transaction_commitments: [[0; 32]; 4],
            files: BTreeMap::new(),
        };
        let issue_bytes = src.read("source-issue.norito", ISSUE_LIMIT)?;
        let grants_bytes = src.read("source-grants.norito", ISSUE_LIMIT)?;
        let stake_bytes = src.read("source-principals.norito", ISSUE_LIMIT)?;
        let binding_bytes = if escrow {
            Some(src.read("source-bindings.norito", ISSUE_LIMIT)?)
        } else {
            None
        };
        let mut rows = vec![
            issue_bytes.as_slice(),
            grants_bytes.as_slice(),
            stake_bytes.as_slice(),
        ];
        if let Some(b) = &binding_bytes {
            rows.push(b.as_slice());
        }
        if inputs_pin(&generation, &rows) != pin {
            return Err("producer source pin mismatch".into());
        }
        let issue = decode!(MigratedIssueV1, &issue_bytes);
        let grants = decode!(Vec<(AccountId, Permission)>, &grants_bytes);
        let principal = decode!(Vec<GenesisSelfStakeV1>, &stake_bytes);
        let mut files = Files::new();
        for (name, digest) in [
            ("movements", issue.controls.movements),
            ("authorities", issue.controls.authorities),
            ("wallet-actions", issue.controls.wallet_actions),
        ] {
            let bytes = src.read(format!("source-{name}.bin"), HISTORY_LIMIT)?;
            if bytes.is_empty() || hash(&bytes) != digest {
                return Err("unmatched monetary history".into());
            }
            files.insert(format!("{name}.bin"), bytes.to_vec());
        }
        let finance = money::produce(&issue, &grants)?;
        files.insert("monetary.norito".into(), finance);
        let bindings = if let Some(b) = binding_bytes {
            let parsed = decode!(StakeBindingsV1, &b);
            // The schedule identifies the Sumeragi core. The source input
            // pin identifies the Iroha header. Authenticate both separately
            // in the archive walk and compare the exact projection again.
            let projection = src.read("pre-execution-npos.norito", HISTORY_LIMIT)?;
            let projected = decode!(
                iroha_adoption_import::transition_consensus::TairaNposProjectionV1,
                &projection
            );
            if !binding_matches(&generation, projected.tip, parsed.tip) {
                return Err("escrow inputs belong to a different cut".into());
            }
            Some(parsed)
        } else {
            None
        };
        if custody {
            if file_digest(&local.join("source.snapshot"), 1 << 30)? != snapshot {
                return Err("snapshot digest mismatch".into());
            }
            let raw = src.read("source-wallet-rows.bin", HISTORY_LIMIT)?;
            if hash(&raw) != issue.controls.wallet_rows {
                return Err("wallet ledger preimage differs".into());
            }
            let wallet = wallet_rows(&raw, issue.controls.wallet_count)?;
            let reserves = money::reserve_rows(&issue, &wallet, generation.network)?;
            files.insert(
                "reserve-owners.norito".into(),
                norito::encode_canonical(&reserves)?,
            );
            files.insert("wallet-rows.bin".into(), raw.to_vec());
        }
        src.revalidate()?;
        Ok(Self {
            src,
            generation,
            issue,
            grants,
            principal,
            bindings,
            files,
        })
    }
}

pub(super) fn run(mut source: Source, inputs: Inputs, output: &Path) -> Result<()> {
    let Inputs {
        src,
        mut generation,
        issue,
        grants,
        principal,
        bindings,
        mut files,
    } = inputs;
    if generation.network != *source.anchor.network_id().as_bytes()
        || generation.height != source.anchor.height()
        || generation.block
            != <[u8; 32]>::from(iroha_crypto::Hash::from(source.anchor.block_hash()))
        || generation.result != source.anchor.result()
    {
        return Err("producer inputs differ from authenticated cut".into());
    }
    generation.transaction_commitments = source.inventory.commitments();
    let npos = TransitionRecordsV1::prepare(&source.consensus, &principal)?;
    let projection = source.consensus.projection_bytes()?;
    if src
        .read("pre-execution-npos.norito", HISTORY_LIMIT)?
        .as_slice()
        != projection
    {
        return Err("producer NPoS projection differs".into());
    }
    files.insert("npos.norito".into(), npos.to_bytes()?);
    if let Some(binding) = &bindings {
        let store = StakeStoreV1::prepare(&source.consensus, &principal, binding)?;
        files.insert("escrow.norito".into(), store.to_bytes()?);
    }
    let store = source
        .originals
        .take()
        .ok_or("transaction store not produced")?;
    let count = store.pages.len();
    files.insert("membership.norito".into(), store.membership);
    for (i, page) in store.pages.into_iter().enumerate() {
        files.insert(format!("transactions-{i:03}.norito"), page);
    }
    src.revalidate()?;
    let out = publish(files, &mut generation, output)?;
    // Reopen the generation by its final name, revalidate the original
    // descriptor and rederive logical source inventories from persisted rows.
    let opened = PrivateDirectory::open(output)?;
    if opened.identity()? != out.identity()? {
        return Err("published directory changed".into());
    }
    validate_files(&opened, &generation)?;
    let reader = |name: &str| opened.read(name, MAX_FILE);
    money::verify_readback(&issue, &grants, &reader("monetary.norito")?)?;
    TransitionRecordsV1::reconstruct(&source.consensus, &principal, &reader("npos.norito")?)?;
    if let Some(b) = bindings {
        StakeStoreV1::reconstruct(&source.consensus, &principal, &b, &reader("escrow.norito")?)?;
    }
    if generation.includes_custody {
        let raw = reader("wallet-rows.bin")?;
        let wallet = wallet_rows(&raw, issue.controls.wallet_count)?;
        let stored = decode!(Wallet, &reader("reserve-owners.norito")?);
        money::verify_reserve_rows(&issue, &wallet, generation.network, &stored)?;
    }
    let stored = OriginalStore {
        membership: reader("membership.norito")?.to_vec(),
        pages: (0..count)
            .map(|i| reader(&format!("transactions-{i:03}.norito")).map(|b| b.to_vec()))
            .collect::<std::io::Result<Vec<_>>>()?,
    };
    let restored = stored.readback(&source.inventory)?;
    if restored != source.inventory {
        return Err("transaction readback mismatch".into());
    }
    out.revalidate()?;
    opened.revalidate()?;
    println!(
        "generation_sha256={} pages={} external={} all={} holdings={} stakes={} seats={} escrow={} custody={} snapshot_created=false",
        hex::encode(hash(&norito::encode_canonical(&generation)?)),
        count,
        restored.external_index().len(),
        restored.receipts().len(),
        issue.holdings.len(),
        npos.stakes.len(),
        npos.custody.len(),
        generation.includes_escrow,
        generation.includes_custody
    );
    Ok(())
}

type Key = iroha_data_model::kagemusha::KagemushaWalletLedgerKeyV1;
type Wallet = BTreeMap<Key, Vec<u8>>;

// Original wallet data uses an application-specific, NUL-terminated domain.
// Its digest is checked against the independently pinned issue before decoding.
fn wallet_rows(raw: &[u8], expected: u64) -> Result<Wallet> {
    fn take<'a>(remaining: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
        let (part, rest) = remaining
            .split_at_checked(n)
            .ok_or("truncated wallet image")?;
        *remaining = rest;
        Ok(part)
    }
    let end = raw
        .iter()
        .take(128)
        .position(|v| *v == 0)
        .filter(|n| *n > 0)
        .ok_or("invalid wallet framing")?;
    let mut body = &raw[end + 1..];
    let count = u64::from_be_bytes(take(&mut body, 8)?.try_into()?);
    if count != expected || count == 0 || count > 262144 {
        return Err("invalid wallet cardinality".into());
    }
    let mut entries = Wallet::new();
    for _ in 0..count {
        let kind = take(&mut body, 1)?[0];
        let key = Key::from_parts(
            kind,
            take(&mut body, 32)?.try_into()?,
            take(&mut body, 32)?.try_into()?,
            take(&mut body, 32)?.try_into()?,
        );
        let len = usize::try_from(u64::from_be_bytes(take(&mut body, 8)?.try_into()?))?;
        if len == 0 || entries.last_key_value().is_some_and(|(k, _)| *k >= key) {
            return Err("invalid wallet row".into());
        }
        entries.insert(key, take(&mut body, len)?.to_vec());
    }
    if !body.is_empty() {
        return Err("trailing wallet rows".into());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generation() -> Generation {
        Generation {
            network: [1; 32],
            height: 8000,
            block: [3; 32],
            result: [4; 32],
            source_snapshot: [5; 32],
            source_inputs: [6; 32],
            includes_custody: false,
            includes_escrow: false,
            transaction_commitments: [[7; 32]; 4],
            files: BTreeMap::new(),
        }
    }

    #[test]
    fn escrow_uses_the_projected_core_hash_and_the_pinned_height_and_result() {
        let g = generation();
        let core = (g.height, [9; 32], g.result);
        assert!(binding_matches(&g, core, core));
        let header = (g.height, g.block, g.result);
        assert!(!binding_matches(&g, core, header));
        let other = (g.height + 1, core.1, g.result);
        assert!(!binding_matches(&g, other, other));
        let wrong = (g.height, core.1, [8; 32]);
        assert!(!binding_matches(&g, wrong, wrong));
    }

    #[test]
    fn producer_pin_binds_source_cut_custody_and_order() {
        let mut g = generation();
        let pin = inputs_pin(&g, &[b"a", b"bc"]);
        assert_ne!(pin, inputs_pin(&g, &[b"ab", b"c"]));
        assert_ne!(pin, inputs_pin(&g, &[b"bc", b"a"]));
        g.height += 1;
        assert_ne!(pin, inputs_pin(&g, &[b"a", b"bc"]));
        g.height -= 1;
        g.includes_escrow = true;
        let escrow_pin = inputs_pin(&g, &[b"a", b"bc"]);
        assert_ne!(pin, escrow_pin);
        g.includes_custody = true;
        assert_ne!(escrow_pin, inputs_pin(&g, &[b"a", b"bc"]));
        assert_ne!(pin, inputs_pin(&g, &[b"a", b"bc"]));
        g.includes_custody = false;
        g.includes_escrow = false;
        g.source_snapshot[0] ^= 1;
        assert_ne!(pin, inputs_pin(&g, &[b"a", b"bc"]));
    }

    #[test]
    fn wallet_rejects_reordered_duplicate_missing_or_trailing_rows() {
        let image = |a, b| {
            let mut raw = b"fixtures\0".to_vec();
            raw.extend(2u64.to_be_bytes());
            for tag in [a, b] {
                raw.extend([tag; 97]);
                raw.extend(1u64.to_be_bytes());
                raw.push(tag);
            }
            raw
        };
        let mut good = image(1, 3);
        assert_eq!(wallet_rows(&good, 2).unwrap().len(), 2);
        assert!(wallet_rows(&good, 1).is_err());
        assert!(wallet_rows(&image(3, 1), 2).is_err());
        assert!(wallet_rows(&image(1, 1), 2).is_err());
        assert!(wallet_rows(&good[..good.len() - 1], 2).is_err());
        good.push(0);
        assert!(wallet_rows(&good, 2).is_err());
    }

    #[test]
    fn atomic_generation_cannot_replace_files_or_accept_altered_storage() {
        let temp = tempfile::tempdir().unwrap();
        let parent = iroha_fs::OwnerDirectory::open(temp.path())
            .unwrap()
            .create_private_child("owner")
            .unwrap();
        let dest = parent.path().join("new");
        let mut g = generation();
        let files = Files::from([("one".into(), vec![42; 32])]);
        let out = publish(files.clone(), &mut g, &dest).unwrap();
        validate_files(&out, &g).unwrap();
        assert!(publish(files, &mut g, &dest).is_err());
        std::fs::write(dest.join("one"), [44; 32]).unwrap();
        assert!(validate_files(&out, &g).is_err());
    }
}
