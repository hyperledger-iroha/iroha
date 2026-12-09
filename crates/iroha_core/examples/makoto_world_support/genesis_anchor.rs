//! Write the signed genesis of the configured chain and the height-1 values that anchor it.
//!
//! Set `MAKOTO_GENESIS_ANCHOR=DIR` together with any chain mode. After the chain has applied its
//! signed genesis, the run writes the anchor to DIR and captures nothing else.
//!
//! The height-1 execution result is read with the same `SumeragiFinalityVerifier` that
//! `makoto_peer_checkpoint` uses for `execution_result`, over the stored height-1 block, and is
//! checked against the committed receipt.
use super::Result;
use crate::makoto_world_support::hex;
use iroha_core::{state::WorldReadOnly, sumeragi::test_chain::CertifiedTestChain};
use iroha_data_model::{
    block::{consensus::RootFeePolicy, decode_framed_signed_block},
    sumeragi_finality::{
        FinalityValidator, SumeragiFinalityProof, SumeragiFinalityVerifier, authenticated_genesis,
    },
};
use sha2::Digest;
use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

pub fn directory() -> Option<PathBuf> {
    std::env::var_os("MAKOTO_GENESIS_ANCHOR").map(PathBuf::from)
}

pub fn write(chain: &CertifiedTestChain, folder: &Path) -> Result<()> {
    fs::create_dir_all(folder)?;
    let validated = chain.validated_genesis();
    let root = validated.canonical_wire();
    // The file irohad reads, decoded with irohad's own bounded signed-genesis decoder.
    let genesis =
        iroha_genesis::decode_signed_genesis(root).map_err(|error| format!("{error:#}"))?;
    if genesis.encode_wire()?.as_slice() != root
        || genesis.hash() != validated.expected_hash()
        || genesis.hash() != chain.genesis().hash()
    {
        return Err(
            "the signed genesis wire, its pinned hash and the applied genesis differ".into(),
        );
    }
    let chain_id = chain.state().chain_id_ref().to_string();
    let (algorithm, issuer) = validated.public_key().to_bytes();
    if algorithm != iroha_crypto::Algorithm::Ed25519 || issuer.len() != 32 {
        return Err("the genesis issuer is not an Ed25519 key".into());
    }
    let committed = chain.committed(1);
    if committed.core_hash().as_bytes() != genesis.hash().as_ref() {
        return Err("the committed height-1 core hash is not the genesis hash".into());
    }
    let (epoch, _) = authenticated_genesis(&genesis)?.into_parts();
    let validators = epoch
        .committee
        .iter()
        .map(|member| FinalityValidator {
            public_key: member.validator.public_key().clone(),
            proof_of_possession: member.proof_of_possession.clone(),
        })
        .collect::<Vec<_>>();
    let mut verifier = SumeragiFinalityVerifier::new(&genesis, &chain_id, validators.clone())?;
    let wire = committed.block().encode_wire()?;
    let proof = SumeragiFinalityProof {
        block_header: decode_framed_signed_block(&wire)?.header(),
        block_wire: wire,
        committee: validators,
    };
    let mut notes = format!(
        "arguments\t{}\n",
        std::env::args().skip(2).collect::<Vec<_>>().join(" ")
    );
    let result = match verifier.verify(&proof) {
        Ok(verified) => {
            if verified.height() != 1
                || verified.core_hash().as_bytes() != genesis.hash().as_ref()
                || verified.result() != committed.result()
            {
                return Err("the verified height-1 block disagrees with the receipt".into());
            }
            notes.push_str("result\tSumeragiFinalityVerifier over the stored height-1 block; equal to the committed receipt\n");
            verified.result()
        }
        Err(error) => {
            writeln!(
                notes,
                "result\tcommitted receipt only; the verifier refused the stored block: {error}"
            )?;
            committed.result()
        }
    };
    if verifier.instance() != chain.instance() {
        return Err("the verifier instance differs from the chain instance".into());
    }
    let view = chain.state().world_view();
    let parameters = view.parameters();
    let mut custom = String::new();
    for parameter in parameters.custom().values() {
        writeln!(
            custom,
            "{}\t{}",
            parameter.id().0,
            parameter.payload().get()
        )?;
    }
    match RootFeePolicy::from_parameters(parameters)? {
        Some(policy) => {
            let sink = policy.fee_sink_account_id.to_string();
            writeln!(
                notes,
                "root_fees_v1\tpresent\nfee_sink_account_id\t{sink}\nfee_sink_literal_in_payload\t{}",
                custom.contains(&format!("\"{sink}\""))
            )?;
        }
        None => notes.push_str("root_fees_v1\tabsent\n"),
    }
    writeln!(notes, "network_id\t{}", chain.network_id())?;
    let digest: [u8; 32] = sha2::Sha256::digest(root).into();
    let line = |text: String| text + "\n";
    fs::write(folder.join("genesis.signed.nrt"), root)?;
    fs::write(folder.join("genesis.sha256"), line(hex(&digest)))?;
    fs::write(folder.join("issuer.hex"), line(hex(issuer)))?;
    fs::write(folder.join("chain_id.txt"), line(chain_id))?;
    fs::write(
        folder.join("discriminant.txt"),
        line(iroha_data_model::account::address::chain_discriminant().to_string()),
    )?;
    fs::write(folder.join("result.hex"), line(hex(result.as_bytes())))?;
    fs::write(
        folder.join("header_hash.hex"),
        line(hex(genesis.hash().as_ref())),
    )?;
    fs::write(
        folder.join("instance.hex"),
        line(hex(chain.instance().as_bytes())),
    )?;
    fs::write(folder.join("custom-parameters.tsv"), custom)?;
    fs::write(folder.join("notes.txt"), notes)?;
    Ok(())
}
