//! Export a test chain's canonical signed genesis and check its first stored receipt.
//!
//! The finality verifier checks the stored block against signed genesis. The
//! result is local execution evidence, not a successor certificate.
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
use std::{fmt::Write as _, fs, path::Path};

pub(super) fn write(chain: &CertifiedTestChain, folder: &Path) -> Result<()> {
    fs::create_dir_all(folder)?;
    let validated = chain.validated_genesis();
    let root = validated.canonical_wire();
    // Use the same bounded signed-genesis decoder as irohad.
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
    let verified = verifier.verify(&proof)?;
    if verified.height() != 1
        || verified.core_hash() != committed.core_hash()
        || verified.result() != committed.result()
    {
        return Err("the verified height-one block disagrees with the receipt".into());
    }
    let result = verified.result();
    let mut notes =
        String::from("result\tlocal genesis execution checked against the stored receipt\n");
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

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::AccountId;

    #[test]
    fn exports_canonical_genesis_and_its_own_receipt() -> Result<()> {
        let accounts = [42u8, 43].map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
            AccountId::new(key.public_key().clone())
        });
        let (chain, _, _) = crate::configured_chain(&accounts, 10_000)?;
        let dir = tempfile::tempdir()?;
        write(&chain, dir.path())?;
        assert_eq!(
            fs::read(dir.path().join("genesis.signed.nrt"))?,
            chain.validated_genesis().canonical_wire()
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("result.hex"))?.trim(),
            hex(chain.committed(1).result().as_bytes())
        );
        Ok(())
    }
}
