//! `iroha sccp export-cut`: save the certified World cut that the authenticated commands use.
//!
//! A root whose State commitment covers the complete World proves a single record only against
//! every element. Torii serves that complete cut over HTTPS to an account holding
//! `CanReadCertifiedOriginals` or `CanReadAllLedgerData`. This command verifies it from the
//! retained signed genesis before anything is written. The saved frame holds key and value
//! hashes, no ledger values.

use super::{checked_blocks::CheckedBlocks, node_reads, origin};
use crate::RunContext;
use eyre::{Result, WrapErr as _, ensure, eyre};
use iroha::{
    blocking::Client as BlockingClient,
    client::{Client, NativeReadHttpError},
    config::{Config, LoadPath},
    crypto::Hash,
    data_model::{
        NetworkId,
        block::consensus::SumeragiRootScope,
        sumeragi_finality::{
            SumeragiFinalityProof, SumeragiFinalityVerifier, VerifiedWorldStateSnapshotV1,
            WorldStateSnapshotV1,
        },
    },
    http::https_transport_with_root,
};
use iroha_sccp_wallet::pure::preflight::MAX_CUT_LAG_BLOCKS;
use iroha_torii_shared::resource_names_state::{
    NativeResourceNamesStateV1, decode_unverified_native_resource_names_state_v1,
};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use std::{
    io::Write as _,
    num::NonZeroU64,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Blocks a cut may lie above the observed height. It bounds the certificate walk an endpoint
/// can cause by advertising a newer tip.
const MAX_CUT_LEAD_BLOCKS: u64 = 64;
/// So many new blocks may come in each second that the command itself needs for older ones.
const NEW_BLOCKS_PER_SECOND: u64 = 2;

/// Arguments of `iroha sccp export-cut`.
#[derive(clap::Args, Debug)]
pub struct Args {
    /// Trust root of the exported cut.
    #[command(flatten)]
    genesis: origin::GenesisArgs,
    /// Independently selected installation schema anchor, as in `--world-schema-hash` elsewhere.
    #[arg(long)]
    world_schema_hash: Hash,
    /// Certified height read from other validators. The cut must be at this height or at most
    /// 64 blocks above it, besides the blocks that come while the command checks older ones.
    #[arg(long, value_parser = clap::value_parser!(u64).range(2..))]
    observed_height: u64,
    /// New owner-only file for the canonical snapshot frame.
    #[arg(long)]
    output: PathBuf,
    /// DER certificate that alone vouches for the endpoint, for a node outside the public
    /// certificate system.
    #[arg(long, value_name = "FILE")]
    tls_root: Option<PathBuf>,
}

/// The configuration of another account of `network`, which only reads the cut.
fn reader_config(path: &Path, network: NetworkId) -> Result<Config> {
    let (config, _) = crate::load_cli_client_config(LoadPath::Explicit(path.to_path_buf()))
        .map_err(|error| eyre!("cannot use {}: {error:?}", path.display()))?;
    ensure!(
        config.network_id == network,
        "{} belongs to another network than this command",
        path.display()
    );
    Ok(config)
}

/// The client of the configuration in `reader`, or else of the command, over HTTPS that trusts
/// only the certificate in `tls_root` if there is one.
fn client<C: RunContext>(
    context: &C,
    reader: Option<&Path>,
    tls_root: Option<&Path>,
) -> Result<Client> {
    if reader.is_none() && tls_root.is_none() {
        return context.client_from_config();
    }
    let mut builder = if let Some(path) = reader {
        Client::builder(reader_config(path, context.config().network_id)?)
    } else {
        let mut builder = Client::builder(context.config().clone());
        builder.operator_key_pair = context.operator_key_pair().cloned();
        builder
    };
    if let Some(path) = tls_root {
        let root =
            std::fs::read(path).wrap_err_with(|| format!("cannot read {}", path.display()))?;
        let transport = https_transport_with_root(&builder.torii_url, &root)?;
        builder = builder.http_transport(transport);
    }
    Ok(builder.build()?)
}

/// How far above the observed height a cut may lie after the command has run for `elapsed`.
fn allowed_lead(elapsed: Duration) -> u64 {
    let new = elapsed.as_secs().saturating_mul(NEW_BLOCKS_PER_SECOND);
    new.saturating_add(MAX_CUT_LEAD_BLOCKS)
}

/// Refuse an old cut, and one far enough ahead to buy an unbounded walk.
fn check_height(observed: u64, lead: u64, height: u64) -> Result<()> {
    ensure!(
        height >= observed,
        "the endpoint serves height {height}, below the observed height {observed}"
    );
    ensure!(
        height - observed <= lead,
        "the endpoint claims height {height}, over {lead} blocks above the observed height \
         {observed}; read the height again"
    );
    Ok(())
}

/// The lowest height of a cut that is new enough. The endpoint names `named` as its newest block.
/// This computer has checked block `known` before, and the user has read `selected` from another
/// validator, so an endpoint that does not know these blocks is behind, or it hides them.
fn lowest_cut(named: u64, known: u64, selected: Option<u64>) -> Result<u64> {
    // The nodes of a working chain are often a few blocks apart.
    let exists = known
        .saturating_sub(MAX_CUT_LAG_BLOCKS)
        .max(selected.unwrap_or(0));
    ensure!(
        named >= exists,
        "the newest block of this node is {named}, but the chain has block {exists}. The node is \
         behind and cannot show the present state: run the command again later, or with another node"
    );
    // The command refuses an older cut anyway.
    Ok(named.saturating_sub(MAX_CUT_LAG_BLOCKS).max(exists).max(2))
}

/// Authenticate the served snapshot at the height of `claimed` and return its canonical frame.
#[allow(clippy::too_many_arguments)]
fn certified_cut(
    verifier: &mut SumeragiFinalityVerifier,
    checked: Option<&CheckedBlocks>,
    schema: Hash,
    observed: u64,
    lead: u64,
    claimed: &SumeragiFinalityProof,
    snapshot: &WorldStateSnapshotV1,
    fetch: impl FnMut(NonZeroU64) -> Result<SumeragiFinalityProof>,
) -> Result<(Vec<u8>, VerifiedWorldStateSnapshotV1)> {
    check_height(observed, lead, claimed.height())?;
    let tip = origin::certified_tip(verifier, checked, claimed.height(), fetch)?;
    ensure!(
        tip.header().hash() == claimed.block_header.hash(),
        "the served cut names a block other than the certified one"
    );
    let wire = norito::encode_canonical(snapshot)?;
    let (world, _) = origin::authenticated_world(&wire, schema, &tip)?;
    Ok((wire, world))
}

/// Say whose matter a refusal is: only a refused account needs a permission.
fn not_served(error: eyre::Report) -> eyre::Report {
    let account = error
        .downcast_ref::<NativeReadHttpError>()
        .is_some_and(|error| matches!(error.status(), 401 | 403));
    error.wrap_err(if account {
        "could not read a World cut; the account needs CanReadCertifiedOriginals"
    } else {
        "could not read a World cut"
    })
}

/// The newest cut of the endpoint, which nobody has checked yet. A busy endpoint is asked again.
fn served_cut(client: &Client, scope: SumeragiRootScope) -> Result<NativeResourceNamesStateV1> {
    let wire = node_reads::Patience::new(node_reads::PATIENCE)
        .read(|| {
            // Each answer has to hold its own challenge.
            let mut challenge = [0; 32];
            SysRng
                .try_fill_bytes(&mut challenge)
                .map_err(|error| eyre!("cannot generate the cut challenge: {error}"))?;
            client.get_native_resource_names_state_wire(challenge, scope)
        })
        .map_err(not_served)?;
    Ok(decode_unverified_native_resource_names_state_v1(&wire)?)
}

/// Read and authenticate the newest cut of the endpoint, at `observed` or above it.
///
/// A cut is good for a few blocks only. What takes long and does not need it therefore comes
/// first: `prepare`, which is [`origin::known_schemas`], and every block up to `observed`.
fn take(
    client: &Client,
    verifier: &mut SumeragiFinalityVerifier,
    checked: Option<&CheckedBlocks>,
    schema: Hash,
    observed: u64,
    prepare: impl FnOnce(Hash) -> Result<Vec<Hash>>,
) -> Result<(Vec<u8>, VerifiedWorldStateSnapshotV1)> {
    let begun = Instant::now();
    let scope = verifier.root_scope();
    let certificates = |end| node_reads::certificates(client.clone(), scope, end);
    prepare(schema)?;
    // Without saved positions this walk would only be done twice.
    if checked.is_some() {
        let mut walk = certificates(observed);
        origin::certified_tip(&mut verifier.clone(), checked, observed, |height| {
            walk.read(height)
        })?;
    }
    let served = served_cut(client, scope)?;
    let claimed = &served.attestation.body.finality_proof;
    let mut walk = certificates(claimed.height());
    certified_cut(
        verifier,
        checked,
        schema,
        observed,
        allowed_lead(begun.elapsed()),
        claimed,
        &served.world_snapshot,
        |height| walk.read(height),
    )
}

/// Publish the complete frame under a new name, or nothing.
fn save(path: &Path, wire: &[u8]) -> Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    staged.write_all(wire)?;
    staged.as_file().sync_all()?;
    staged
        .persist_noclobber(path)
        .wrap_err("could not save the cut under a new name")?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

/// The height and the frame of the newest cut, for a command that needs one now. The file exists
/// as long as the returned value.
pub(super) fn newest<C: RunContext>(
    context: &C,
    genesis: &origin::GenesisArgs,
    schema: Hash,
    selected: Option<u64>,
    reader: Option<&Path>,
    tls_root: Option<&Path>,
) -> Result<(u64, tempfile::NamedTempFile)> {
    let mut verifier = origin::genesis_verifier(context.config().network_id, genesis)?;
    let client = client(context, reader, tls_root)?;
    let checked = origin::checked_blocks(context, &verifier);
    // Before the question to the endpoint, whose answer then cannot be older.
    let known = checked
        .as_ref()
        .and_then(|checked| checked.resume(u64::MAX))
        .map_or(0, |(_, tip)| tip.height());
    let named = origin::newest_height(&BlockingClient::from_client(client.clone())?)?;
    let observed = lowest_cut(named, known, selected)?;
    let (wire, world) = take(
        &client,
        &mut verifier,
        checked.as_ref(),
        schema,
        observed,
        origin::known_schemas,
    )?;
    let mut snapshot = tempfile::NamedTempFile::new()?;
    snapshot.write_all(&wire)?;
    Ok((world.height(), snapshot))
}

/// Run `iroha sccp export-cut`.
pub(super) fn run<C: RunContext>(context: &mut C, args: &Args) -> Result<()> {
    let mut verifier = origin::genesis_verifier(context.config().network_id, &args.genesis)?;
    let client = client(context, None, args.tls_root.as_deref())?;
    let checked = origin::checked_blocks(context, &verifier);
    let (wire, world) = take(
        &client,
        &mut verifier,
        checked.as_ref(),
        args.world_schema_hash,
        args.observed_height,
        origin::known_schemas,
    )?;
    save(&args.output, &wire)?;
    context.print_data(&norito::json!({
        "network_id": (verifier.initial_epoch().network_id),
        "consensus_instance": (verifier.instance().0),
        "at_height": (world.height()),
        "block_time_ms": (world.block_time_ms()),
        "world_root": (world.world_root()),
        "world_schema_hash": (args.world_schema_hash),
        "world_snapshot": (args.output.display().to_string()),
    }))
}

#[cfg(test)]
mod tests {
    use super::{super::node_reads::tests::Node, *};
    use iroha::{
        data_model::{
            sumeragi_finality::{WorldStateElementKindV1, WorldStateSnapshotEntryV1},
            testing::native_finality::NativeFinalityFixture,
        },
        http::StatusCode,
    };

    fn snapshot() -> WorldStateSnapshotV1 {
        WorldStateSnapshotV1 {
            schema_hash: Hash::new(b"independently selected synthetic registry schema"),
            entries: vec![WorldStateSnapshotEntryV1 {
                field_id: "world.sccp_committee_current".into(),
                kind: WorldStateElementKindV1::Cell,
                key_hash: None,
                value_hash: Hash::new(b"generation"),
            }],
        }
    }

    /// Heights 1 to 3 of one root; the third block certifies `snapshot`. The genesis time
    /// selects the network: a reset keeps the chain label and changes the genesis.
    fn chain(genesis_time_ms: u64) -> (NativeFinalityFixture, Vec<SumeragiFinalityProof>) {
        let mut native = NativeFinalityFixture::start_at("export-cut", genesis_time_ms);
        let mut proofs = vec![native.genesis_proof().clone()];
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(native.certify(block));
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(native.certify_with_world_root(block, snapshot().root().unwrap()));
        (native, proofs)
    }

    /// The verifier as the command builds it, before any certificate. The fixture's own
    /// verifier already stands at its tip.
    fn genesis_verifier(native: &NativeFinalityFixture) -> SumeragiFinalityVerifier {
        let committee = native.genesis_proof().committee.clone();
        SumeragiFinalityVerifier::new(native.genesis(), native.chain_id(), committee).unwrap()
    }

    fn cut(
        native: &NativeFinalityFixture,
        proofs: &[SumeragiFinalityProof],
        observed: u64,
        claimed: &SumeragiFinalityProof,
        snapshot: &WorldStateSnapshotV1,
    ) -> (Result<(Vec<u8>, VerifiedWorldStateSnapshotV1)>, usize) {
        let mut fetched = 0;
        let result = certified_cut(
            &mut genesis_verifier(native),
            None,
            super::tests::snapshot().schema_hash,
            observed,
            MAX_CUT_LEAD_BLOCKS,
            claimed,
            snapshot,
            |height| {
                fetched += 1;
                let index = usize::try_from(height.get() - 1)?;
                proofs
                    .get(index)
                    .cloned()
                    .ok_or_else(|| eyre!("no certificate"))
            },
        );
        (result, fetched)
    }

    #[test]
    fn a_certified_cut_is_saved_once_and_reopens_as_origin_input() {
        let (native, proofs) = chain(1);
        let (result, fetched) = cut(&native, &proofs, 3, &proofs[2], &snapshot());
        let (wire, world) = result.unwrap();
        assert_eq!((fetched, world.height()), (3, 3));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("world.nrt");
        save(&path, &wire).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let reopened = std::fs::read(&path).unwrap();
        let tip = origin::certified_tip(&mut genesis_verifier(&native), None, 3, |height| {
            Ok(proofs[usize::try_from(height.get() - 1)?].clone())
        })
        .unwrap();
        origin::authenticated_world(&reopened, snapshot().schema_hash, &tip).unwrap();
        // An existing cut is never replaced, and a failed save leaves no partial file.
        assert!(save(&path, b"other").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), wire);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_stale_or_distant_cut_is_refused_before_any_certificate_is_read() {
        let lead = allowed_lead(Duration::ZERO);
        assert_eq!(lead, MAX_CUT_LEAD_BLOCKS);
        assert!(check_height(2, lead, 2 + lead).is_ok());
        assert!(check_height(2, lead, 3 + lead).is_err());
        let (native, proofs) = chain(1);
        let (result, fetched) = cut(&native, &proofs, 4, &proofs[2], &snapshot());
        assert!(result.is_err());
        assert_eq!(fetched, 0);
    }

    #[test]
    fn an_endpoint_that_is_behind_cannot_name_the_newest_cut() {
        const LAG: u64 = MAX_CUT_LAG_BLOCKS;
        // Without anything to compare with, the endpoint alone decides.
        assert_eq!(lowest_cut(100, 0, None).unwrap(), 100 - LAG);
        assert_eq!(lowest_cut(3, 0, None).unwrap(), 2);
        // What this computer has checked exists. Another node may be a few blocks behind it.
        assert_eq!(lowest_cut(100, 100, None).unwrap(), 100 - LAG);
        assert_eq!(lowest_cut(100, 100 + LAG, None).unwrap(), 100);
        let error = lowest_cut(100, 101 + LAG, None).unwrap_err().to_string();
        assert!(error.contains("but the chain has block 101"), "{error}");
        // So does what the user has read from another validator, and the cut is not below it.
        assert_eq!(lowest_cut(100, 0, Some(98)).unwrap(), 98);
        assert_eq!(lowest_cut(100, 0, Some(100)).unwrap(), 100);
        assert!(lowest_cut(100, 0, Some(101)).is_err());
    }

    #[test]
    fn blocks_that_come_while_the_command_runs_may_lie_above_the_observed_height() {
        let lead = allowed_lead(Duration::from_secs(300));
        assert_eq!(lead, MAX_CUT_LEAD_BLOCKS + 600);
        assert!(check_height(2, lead, 2 + lead).is_ok());
        assert!(check_height(2, lead, 3 + lead).is_err());
        assert_eq!(allowed_lead(Duration::MAX), u64::MAX);
    }

    /// The command does everything else first, because the chain goes on while it works. Then it
    /// asks until the endpoint has a cut, and it blames the account only if the account is refused.
    #[test]
    fn a_cut_is_read_last_and_again_while_the_endpoint_is_busy() {
        let (native, proofs) = chain(1);
        let directory = tempfile::tempdir().unwrap();
        let journal = directory.path().join("journal");
        let checked = CheckedBlocks::open(&journal, &genesis_verifier(&native)).unwrap();
        let refusals = [503, 429, 403].map(|status| ("resource-names", status, ""));
        let node = Node::new(proofs, refusals);
        let error = take(
            &node.client(),
            &mut genesis_verifier(&native),
            Some(&checked),
            snapshot().schema_hash,
            3,
            |_| {
                assert!(node.asked().is_empty());
                Ok(Vec::new())
            },
        )
        .map(|_| ())
        .unwrap_err();
        assert!(
            error.to_string().contains("CanReadCertifiedOriginals"),
            "{error:#}"
        );
        let mut walk = node.asked();
        let cuts = walk.split_off(3);
        assert_eq!(
            walk,
            [
                "/v1/node/capabilities",
                "/v1/bridge/finality/1",
                "/v1/bridge/finality/interval/2/3",
            ]
        );
        // Each try has its own challenge.
        let cuts: std::collections::BTreeSet<_> = cuts.into_iter().collect();
        assert_eq!(cuts.len(), 3);
        assert!(
            cuts.iter()
                .all(|path| path.starts_with("/v1/ledger/resource-names/"))
        );
        // The next command does not walk again.
        assert_eq!(checked.resume(3).unwrap().1.height(), 3);
    }

    #[test]
    fn a_busy_endpoint_is_not_blamed_on_the_account() {
        let refusal = |status| not_served(NativeReadHttpError::new(status).into()).to_string();
        for status in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
            assert!(refusal(status).contains("CanReadCertifiedOriginals"));
        }
        for status in [
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::NOT_FOUND,
        ] {
            assert_eq!(refusal(status), "could not read a World cut");
        }
    }

    #[test]
    fn the_account_that_only_reads_the_cut_belongs_to_the_same_network() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let source = include_str!("../../../../defaults/client.toml");
        std::fs::write(file.path(), source).unwrap();
        let load_path = LoadPath::Explicit(file.path().to_path_buf());
        let (config, _) = crate::load_cli_client_config(load_path).unwrap();
        let read = reader_config(file.path(), config.network_id).unwrap();
        assert_eq!(read.account, config.account);
        let error = reader_config(file.path(), chain(1).0.network_id()).unwrap_err();
        assert!(error.to_string().contains("another network"), "{error:#}");
        let missing = file.path().with_extension("missing");
        assert!(reader_config(&missing, config.network_id).is_err());
        // A mistake in the file is named by its place. The line can hold the private key.
        std::fs::write(file.path(), "[account]\nprivate_key = \"NOT-A-KEY\n").unwrap();
        let error = reader_config(file.path(), config.network_id).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("at line 2, column "), "{error}");
        assert!(!error.contains("NOT-A-KEY"), "{error}");
    }

    #[test]
    fn a_cut_of_another_root_block_or_world_is_refused() {
        let (native, proofs) = chain(1);
        let (foreign, foreign_proofs) = chain(10);
        assert_eq!(native.chain_id(), foreign.chain_id());
        assert_ne!(native.network_id(), foreign.network_id());
        let refusal = |proofs: &[SumeragiFinalityProof], claimed, snapshot: &_| {
            let (result, fetched) = cut(&native, proofs, 3, claimed, snapshot);
            (result.map(|_| ()).unwrap_err().to_string(), fetched)
        };
        // The unchanged inputs are accepted, so each refusal below has its own cause.
        assert!(cut(&native, &proofs, 3, &proofs[2], &snapshot()).0.is_ok());
        // Certificates of a reset network do not extend the selected genesis.
        let served = &foreign_proofs[2];
        assert_eq!(refusal(&foreign_proofs, served, &snapshot()).1, 1);
        // Nor may a response pair the selected certificates with another block.
        let (error, fetched) = refusal(&proofs, served, &snapshot());
        assert_eq!(fetched, 3);
        assert!(error.contains("other than the certified one"), "{error}");
        // A certificate gap cannot be skipped.
        let (error, _) = refusal(&proofs[..2], &proofs[2], &snapshot());
        assert_eq!(error, "no certificate");
        let mut value = snapshot();
        value.entries[0].value_hash = Hash::new(b"other generation");
        let mut schema = snapshot();
        schema.schema_hash = Hash::new(b"other schema");
        let mut omitted = snapshot();
        omitted.entries.clear();
        for changed in [value, schema, omitted] {
            assert_eq!(refusal(&proofs, &proofs[2], &changed).1, 3);
        }
    }

    #[test]
    fn export_requires_an_independent_root_and_height() {
        #[derive(clap::Parser, Debug)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        let key = iroha_crypto::KeyPair::from_seed(vec![1; 32], iroha_crypto::Algorithm::Ed25519)
            .public_key()
            .to_string();
        let hash = Hash::new(b"genesis").to_string();
        let full = [
            ("--signed-genesis", "genesis.nrt"),
            ("--genesis-manifest", "genesis.json"),
            ("--genesis-public-key", &key),
            ("--genesis-hash", &hash),
            ("--world-schema-hash", &hash),
            ("--observed-height", "2"),
            ("--output", "world.nrt"),
        ];
        let parse = |skip: Option<usize>| {
            let words = full
                .iter()
                .enumerate()
                .filter(|(index, _)| Some(*index) != skip)
                .flat_map(|(_, (name, value))| [*name, *value]);
            <Cli as clap::Parser>::try_parse_from(std::iter::once("export-cut").chain(words))
        };
        assert_eq!(parse(None).unwrap().args.observed_height, 2);
        for missing in 0..full.len() {
            assert!(parse(Some(missing)).is_err(), "{}", full[missing].0);
        }
    }
}
