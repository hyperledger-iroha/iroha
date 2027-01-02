//! Live checks of the Solana builder against public Solana testnet (`specs/sccp_solana.md` §5).
//!
//! They read the public JSON-RPC and the repair ports of public validators and send no
//! transaction. They are ignored by default. `SCCP_SOLANA_CAPTURE_DIR` names a directory for the
//! shreds that they read, and `SCCP_SOLANA_SLOTS=<first>-<last>` selects older blocks.
//!
//! ```text
//! SCCP_SOLANA_CAPTURE_DIR=target/solana-live \
//!   cargo test -p iroha_sccp_rpc --test live_solana -- --ignored --nocapture --test-threads 1
//! ```

use std::{fs, path::Path, time::Instant};

use iroha_sccp::light_client::profile::SOLANA_TESTNET;
use iroha_sccp_rpc::{
    EndpointSet, FailoverPolicy, HttpConfig, HttpTransport,
    builders::solana::{SolanaBuilder, SolanaSource as _},
    solana::SolanaClient,
};

const ENDPOINT: &str = "https://api.testnet.solana.com";

fn builder() -> SolanaBuilder {
    let endpoints = EndpointSet::parse(&[ENDPOINT], &[]).expect("the public endpoint");
    let transport = HttpTransport::new(endpoints, HttpConfig::default(), FailoverPolicy::default())
        .expect("transport");
    SolanaBuilder::new(SOLANA_TESTNET, SolanaClient::new(transport)).expect("builder")
}

/// Consecutive blocks close under our Merkle tree, follow each other by block id, and the
/// certificates in their footers name blocks that were read.
#[test]
#[ignore = "reads public Solana testnet validators"]
fn blocks_follow_each_other_and_carry_certificates() {
    let builder = builder();
    let finalized = builder.finalized_slot().expect("finalized slot");
    let (first, last) = std::env::var("SCCP_SOLANA_SLOTS")
        .ok()
        .and_then(|range| {
            let (first, last) = range.split_once('-')?;
            Some((first.parse().ok()?, last.parse().ok()?))
        })
        .unwrap_or((finalized - 24, finalized - 8));
    let slots = builder.block_slots(first, last).expect("block slots");
    println!("finalized {finalized}, {} slots with blocks", slots.len());
    let capture = std::env::var_os("SCCP_SOLANA_CAPTURE_DIR");
    let mut blocks = Vec::new();
    for slot in slots {
        let started = Instant::now();
        let block = builder.block(slot).expect("block");
        println!(
            "slot {slot} read in {:?}: id {} parent {} replaced {} version {}",
            started.elapsed(),
            hex::encode(block.block_id()),
            block.parent().0,
            block.replaced_parent(),
            block.shred_version(),
        );
        match block.carried_certificate() {
            Ok(Some(certificate)) => println!(
                "  certifies {} {} fast {} signers {} {:?}",
                certificate.slot,
                hex::encode(certificate.block_id),
                certificate.notarize.is_none(),
                certificate.last.ranks.len(),
                certificate.notarize.as_ref().map(|votes| votes.ranks.len()),
            ),
            other => println!("  no certificate: {other:?}"),
        }
        if let Some(directory) = &capture {
            fs::create_dir_all(directory).expect("capture directory");
            fs::write(
                Path::new(directory).join(format!("{slot}.shreds")),
                block.shreds().concat(),
            )
            .expect("write shreds");
        }
        blocks.push(block);
    }
    let mut certified = 0;
    for pair in blocks.windows(2) {
        assert_eq!(pair[1].parent(), (pair[0].slot(), pair[0].block_id()));
    }
    for block in &blocks {
        block.footer().expect("footer");
        if let Some(certificate) = block.carried_certificate().expect("readable footer")
            && let Some(named) = blocks.iter().find(|other| other.slot() == certificate.slot)
        {
            assert_eq!(named.block_id(), certificate.block_id);
            certified += 1;
        }
    }
    println!("{certified} certificates name blocks that were read");
    assert!(certified > 0);
}
