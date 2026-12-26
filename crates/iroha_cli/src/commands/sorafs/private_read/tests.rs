use super::*;
use iroha_data_model::{
    sumeragi_finality::SumeragiFinalityProof, testing::native_finality::NativeFinalityFixture,
};
use iroha_deploy::verify::finality::FinalityAttestation;
use iroha_model_base::peer::PeerId;
use sorafs_orchestrator::soranet::circuit::pinned::PinnedObject;

#[derive(clap::Parser, Debug)]
#[command(no_binary_name = true)]
struct Cli {
    #[command(subcommand)]
    command: PrivateReadCommand,
}

fn parse(line: &str) -> clap::error::Result<PrivateReadCommand> {
    use clap::Parser as _;
    Cli::try_parse_from(line.split_whitespace()).map(|cli| cli.command)
}

/// Certificates that one node serves.
struct Served<'a>(&'a [SumeragiFinalityProof]);
impl FinalitySource for Served<'_> {
    type Error = io::Error;
    fn finality_proof(&self, height: NonZeroU64) -> io::Result<SumeragiFinalityProof> {
        self.0
            .iter()
            .find(|proof| proof.height() == height.get())
            .cloned()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
    fn latest_attestation(&self, _: &PeerId, _: &[u8; 32]) -> io::Result<FinalityAttestation> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

fn chain(name: &str, blocks: usize) -> (NativeFinalityFixture, Vec<SumeragiFinalityProof>) {
    let mut native = NativeFinalityFixture::start(name);
    let mut proofs = vec![native.genesis_proof().clone()];
    for _ in 1..blocks {
        let block = native.block_with_submitted_work(native.next_header());
        proofs.push(native.certify(block));
    }
    (native, proofs)
}

fn config(native: &NativeFinalityFixture) -> crate::Config {
    let mut config = crate::fallback_config();
    config.network_id = native.network_id();
    config.chain = native.chain_id().parse().unwrap();
    config
}

#[test]
fn an_archive_starts_at_a_pinned_checkpoint_and_then_continues_from_its_own() {
    let (native, _) = chain("private-read", 2);
    let config = config(&native);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("checkpoint.nrt");
    let checkpoint = native.checkpoint();
    let bytes = checkpoint.encode_canonical().unwrap();
    fs::write(&path, &bytes).unwrap();
    let digest = blake3::hash(&bytes).to_hex();
    let update = |options: &str| {
        let line = format!("update --evidence e --archive a {options}");
        match parse(&line) {
            Ok(PrivateReadCommand::Update(args)) => args,
            other => panic!("{other:?}"),
        }
    };
    let pinned = |digest: &str| {
        update(&format!(
            "--trusted-checkpoint {} --checkpoint-blake3 {digest}",
            path.display()
        ))
    };
    let started = pinned(&digest).verifier(None, &config).unwrap();
    assert_eq!(started.checkpoint().height(), 2);
    assert!(pinned(&"0".repeat(64)).verifier(None, &config).is_err());
    assert!(update("").verifier(None, &config).is_err());
    let held = || Some(checkpoint.clone());
    let continued = update("").verifier(held(), &config).unwrap();
    assert_eq!(continued.checkpoint().height(), 2);
    // A second trust decision is never taken silently.
    assert!(pinned(&digest).verifier(held(), &config).is_err());
    let (foreign, _) = chain("private-read-after-reset", 2);
    let foreign = self::config(&foreign);
    assert!(update("").verifier(held(), &foreign).is_err());
}

#[test]
fn certificates_reach_the_exact_block_of_the_evidence_or_nothing() {
    let (native, proofs) = chain("private-read", 5);
    let (_, foreign) = chain("private-read-after-reset", 5);
    let (origin, _) = chain("private-read", 2);
    let start = || {
        FinalityVerifier::from_checkpoint(
            origin.checkpoint(),
            native.network_id(),
            native.chain_id(),
        )
        .unwrap()
    };
    let run = |proofs: &[SumeragiFinalityProof], height| {
        let mut verifier = start();
        certify(&mut verifier, height, |_| Ok(Served(proofs)))
            .map(|()| verifier.checkpoint().height())
    };
    assert_eq!(run(&proofs, 4).unwrap(), 4);
    assert_eq!(
        run(&[], 2).unwrap(),
        2,
        "the verified block needs no source"
    );
    assert!(run(&proofs, 1).is_err(), "older than the archive");
    assert!(run(&proofs[..3], 4).is_err(), "a missing certificate");
    assert!(run(&proofs, u64::MAX).is_err(), "an invented height");
    assert!(run(&foreign, 4).is_err(), "certificates of another network");
}

fn fetch(root: &Path, options: &str) -> clap::error::Result<PrivateFetchArgs> {
    let line = format!(
        "fetch --manifest {0}/manifest --plan {0}/plan --archive {0}/archive \
         --state {0}/state --tls-roots {0}/roots --output {0}/output {options}",
        root.display()
    );
    parse(&line).map(|command| match command {
        PrivateReadCommand::Fetch(args) => args,
        other => panic!("{other:?}"),
    })
}

#[test]
fn a_fetch_takes_only_the_object_that_its_trusted_digest_names() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let (object, other) = (
        PinnedObject::new(&vec![7; 90_000]),
        PinnedObject::new(&[8; 10]),
    );
    let write = |name: &str, bytes: &[u8]| fs::write(root.join(name), bytes).unwrap();
    write("manifest", &object.manifest);
    write("plan", &object.plan);
    let named = |id: [u8; 32]| fetch(root, &format!("--manifest-id {}", hex::encode(id))).unwrap();
    let (id, plan) = named(object.id).object().unwrap();
    assert_eq!((id, plan.content_length), (object.id, 90_000));
    assert!(named(other.id).object().is_err());
    write("plan", &other.plan);
    assert!(named(object.id).object().is_err());
}

#[test]
fn an_unqualified_transport_refuses_a_fetch_before_it_touches_any_state() {
    let directory = tempfile::tempdir().unwrap();
    let args = fetch(directory.path(), "--manifest-id 00").unwrap();
    let refused = Runtime::new()
        .unwrap()
        .block_on(args.fetch(&crate::fallback_config()))
        .unwrap_err();
    assert!(refused.to_string().contains("requalification"), "{refused}");
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn the_commands_offer_no_direct_mode_and_bound_the_guards() {
    let root = Path::new("/r");
    assert_eq!(fetch(root, "--manifest-id 00").unwrap().guards, 2);
    assert_eq!(
        fetch(root, "--manifest-id 00 --guards 4").unwrap().guards,
        4
    );
    for refused in [
        "",
        "--manifest-id 00 --guards 0",
        "--manifest-id 00 --guards 5",
        "--manifest-id 00 --transport-policy direct-only",
    ] {
        assert!(fetch(root, refused).is_err(), "{refused}");
    }
    let pinned = "update --evidence e --archive a";
    assert!(parse(&format!("{pinned} --trusted-checkpoint c")).is_err());
    assert!(parse(&format!("{pinned} --checkpoint-blake3 00")).is_err());
    assert!(parse("evidence --head h --snapshot s --output o").is_ok());
    assert!(parse("evidence --head h --snapshot s").is_err());
}

#[test]
fn a_result_appears_complete_under_a_new_name_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("content");
    save(&path, b"verified").unwrap();
    assert!(save(&path, b"other").is_err());
    assert_eq!(read(&path, 8, "content").unwrap(), b"verified");
    assert!(read(&path, 7, "content").is_err());
    assert!(read(directory.path(), 8, "content").is_err());
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
