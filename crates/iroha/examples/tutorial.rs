//! This file contains examples from the Rust tutorial.
use eyre::{Error, WrapErr};
use iroha::config::{Config, LoadPath};
use iroha_model_base::domain::DomainId;
// #region rust_config_crates
// #endregion rust_config_crates
fn main() {
    // #region rust_config_load
    let config = Config::load(LoadPath::Explicit("../../defaults/client.toml")).unwrap();
    // #endregion rust_config_load
    // Your code goes here…
    account_definition_test().expect("Account definition example is expected to work correctly");
    account_registration_test(config.clone())
        .expect("Account registration example is expected to work correctly");
    asset_registration_test(config.clone())
        .expect("Asset registration example is expected to work correctly");
    asset_minting_test(config.clone())
        .expect("Asset minting example is expected to work correctly");
    asset_burning_test(config.clone())
        .expect("Asset burning example is expected to work correctly");
    collection_query_test(config.clone())
        .expect("Collection query example is expected to work correctly");
    // output_visualising_test(&config).expect(msg: "Visualising outputs example is expected to work correctly");
    println!("Success!");
}
fn account_definition_test() -> Result<(), Error> {
    // #region account_definition_comparison
    use iroha::{crypto::KeyPair, data_model::prelude::AccountId};
    // Generate a new public key for a new account
    let (public_key, _) = KeyPair::try_random()
        .wrap_err("Failed to generate tutorial account keypair")?
        .into_parts();
    // Derive a domainless account ID from the public key.
    let longhand_account_id = AccountId::new(public_key.clone());
    // Create an AccountId instance by parsing the canonical I105 account address form
    let canonical_account_id = longhand_account_id
        .canonical_i105()
        .expect("Single-key account IDs can be rendered as I105");
    let account_id = AccountId::parse_encoded(&canonical_account_id)
        .expect("Valid, because the I105 payload was generated from a valid AccountId");
    // Check that two ways to define an account match
    assert_eq!(account_id, longhand_account_id);
    // #endregion account_definition_comparison
    Ok(())
}
fn account_registration_test(config: Config) -> Result<(), Error> {
    // #region register_account_crates
    use iroha::{
        blocking::Client,
        client::AccountTransactionDraft,
        crypto::KeyPair,
        data_model::prelude::{Account, AccountId, InstructionBox, Register},
    };
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::metadata::Metadata;
    // #endregion register_account_crates
    // Create an Iroha client
    let client = Client::new(config)?;
    // #region register_account_create
    // Generate a new public key for a new account
    let (public_key, _) = KeyPair::try_random()
        .wrap_err("Failed to generate tutorial account-registration keypair")?
        .into_parts();
    // The public key alone determines this single-key account ID.
    let account_id = AccountId::new(public_key);
    // #endregion register_account_create
    // #region register_account_generate
    // The domain below is independent of registration. This instruction binds no alias.
    let _account_domain: DomainId =
        DomainId::try_new("wonderland", "universal").expect("valid domain id");
    let create_account = Register::account(Account::new(account_id.clone()));
    // #endregion register_account_generate
    // #region register_account_prepare_tx
    // Prepare and sign the registration with the configured account.
    let metadata = Metadata::default();
    let instructions: Vec<InstructionBox> = vec![create_account.into()];
    let tx = {
        let account = client.account_client();
        account
            .prepare_transaction(AccountTransactionDraft::new(
                instructions,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                metadata,
            ))
            .and_then(|payload| account.sign_transaction(payload))
    }?;
    // #endregion register_account_prepare_tx
    // #region register_account_submit_tx
    // This call returns on Torii acceptance without waiting for finality.
    client.submit_transaction(&tx)?;
    // #endregion register_account_submit_tx
    // Finish the test successfully
    Ok(())
}
fn asset_registration_test(config: Config) -> Result<(), Error> {
    // #region register_asset_crates
    use iroha::{
        blocking::Client,
        crypto::KeyPair,
        data_model::prelude::{
            AccountId, AssetDefinition, AssetDefinitionId, AssetId, Mint, Quantity, Register,
        },
    };
    // #endregion register_asset_crates
    // Create an Iroha client
    let client = Client::new(config)?;
    // #region register_asset_create_asset
    // Derive the definition ID for `time` in the `looking_glass` domain.
    let asset_def_id = AssetDefinitionId::derive_from_components(
        DomainId::try_new("looking_glass", "universal").expect("valid domain identifier"),
        "time".parse().expect("valid asset identifier"),
    );
    // #endregion register_asset_create_asset
    // #region register_asset_init_submit
    // Allow the numeric asset to be minted once, with global balances.
    let register_time = Register::asset_definition(
        AssetDefinition::numeric(
            asset_def_id.clone(),
            "time".to_owned(),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .mintable_once(),
    );
    // Wait for the definition to be registered before minting.
    client.submit(
        register_time,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    // #endregion register_asset_init_submit
    // Generate a new public key for a new account
    let (public_key, _) = KeyPair::try_random()
        .wrap_err("Failed to generate tutorial asset-holder keypair")?
        .into_parts();
    // The holder's ID is independent of the asset definition's domain.
    let account_id = AccountId::new(public_key);
    // #region register_asset_mint_submit
    // Mint 12.34 units of the registered asset for the holder.
    let mint = Mint::asset_quantity(
        "12.34".parse::<Quantity>().expect("quantity"),
        AssetId::new(asset_def_id, account_id),
    );
    // Submit a minting transaction
    client.submit_all(
        [mint],
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    // #endregion register_asset_mint_submit
    // Finish the test successfully
    Ok(())
}
fn asset_minting_test(config: Config) -> Result<(), Error> {
    // #region mint_asset_crates
    use iroha::{
        blocking::Client,
        data_model::prelude::{AccountId, AssetDefinitionId, AssetId, Mint},
    };
    // #endregion mint_asset_crates
    // Create an Iroha client
    let client = Client::new(config)?;
    // Define the instances of an Asset and Account
    // #region mint_asset_define_asset_account
    let roses = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("valid domain identifier"),
        "rose".parse().expect("valid asset identifier"),
    );
    let alice = AccountId::new(
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .expect("Valid, because this is a valid public key literal"),
    );
    // #endregion mint_asset_define_asset_account
    // Mint the Asset instance
    // #region mint_asset_mint
    let mint_roses = Mint::asset_quantity(42u32, AssetId::new(roses.clone(), alice.clone()));
    // #endregion mint_asset_mint
    // #region mint_asset_submit_tx
    client
        .submit(
            mint_roses,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("Failed to submit transaction")?;
    // #endregion mint_asset_submit_tx
    // #region mint_asset_mint_alt
    // Mint the Asset instance (alternate syntax).
    // AssetId textual representation uses the canonical internal balance-bucket
    // `<base58-asset-definition-id>#<i105-account-id>` form with optional `#dataspace:<id>` suffix.
    // Public asset ids remain bare Base58 asset-definition ids.
    let alice_roses_literal = AssetId::new(roses, alice).canonical_literal();
    let alice_roses: AssetId = alice_roses_literal.parse()?;
    let mint_roses_alt = Mint::asset_quantity(10u32, alice_roses);
    // #endregion mint_asset_mint_alt
    // #region mint_asset_submit_tx_alt
    client
        .submit(
            mint_roses_alt,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("Failed to submit transaction")?;
    // #endregion mint_asset_submit_tx_alt
    // Finish the test successfully
    Ok(())
}
fn asset_burning_test(config: Config) -> Result<(), Error> {
    // #region burn_asset_crates
    use iroha::{
        blocking::Client,
        data_model::prelude::{AccountId, AssetDefinitionId, AssetId, Burn},
    };
    // #endregion burn_asset_crates
    // Create an Iroha client
    let client = Client::new(config)?;
    // #region burn_asset_define_asset_account
    // Define the instances of an Asset and Account
    let roses = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").expect("valid domain identifier"),
        "rose".parse().expect("valid asset identifier"),
    );
    let alice = AccountId::new(
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .expect("Valid, because this is a valid public key literal"),
    );
    // #endregion burn_asset_define_asset_account
    // #region burn_asset_burn
    // Burn the Asset instance
    let burn_roses = Burn::asset_quantity(10u32, AssetId::new(roses.clone(), alice.clone()));
    // #endregion burn_asset_burn
    // #region burn_asset_submit_tx
    client
        .submit(
            burn_roses,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("Failed to submit transaction")?;
    // #endregion burn_asset_submit_tx
    // #region burn_asset_burn_alt
    // Burn the Asset instance (alternate syntax).
    // AssetId textual representation uses the canonical internal balance-bucket
    // `<base58-asset-definition-id>#<i105-account-id>` form with optional `#dataspace:<id>` suffix.
    // Public asset ids remain bare Base58 asset-definition ids.
    let alice_roses_literal = AssetId::new(roses, alice).canonical_literal();
    let alice_roses: AssetId = alice_roses_literal.parse()?;
    let burn_roses_alt = Burn::asset_quantity(10u32, alice_roses);
    // #endregion burn_asset_burn_alt
    // #region burn_asset_submit_tx_alt
    client
        .submit(
            burn_roses_alt,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .wrap_err("Failed to submit transaction")?;
    // #endregion burn_asset_submit_tx_alt
    // Finish the test successfully
    Ok(())
}
fn collection_query_test(config: Config) -> Result<(), Error> {
    // #region collection_query_crates
    use iroha::{
        account_address::encode_account_id_to_i105,
        blocking::Client,
        collections::{Collection, ListQuery, SortKey, field},
    };
    // #endregion collection_query_crates
    // Create an Iroha client
    let client = Client::new(config)?;
    // #region collection_query_list
    // Asset definitions owned by this account, by id, 25 per page
    let me = encode_account_id_to_i105(
        client.client().account(),
        client.client().account_chain_discriminant(),
    )?;
    let query = ListQuery::new()
        .filter(field("owned_by").eq(me))
        .sort_by(SortKey::asc("id"))
        .limit(25);
    let first_page = client.list_page(&Collection::AssetDefinitions, &query)?;
    println!(
        "{} definitions on the first page; more pages: {}",
        first_page.items.len(),
        first_page.has_more()
    );
    // #endregion collection_query_list
    // #region collection_query_iterate
    // Every matching definition; further pages are fetched lazily
    for definition in client.list(Collection::AssetDefinitions, query) {
        println!("{:?}", definition?.get("id"));
    }
    // #endregion collection_query_iterate
    Ok(())
}
#[cfg(test)]
mod tests {
    use iroha::crypto::{Algorithm, KeyPair};
    #[test]
    fn tutorial_key_generation_uses_checked_default_keypair() {
        let key_pair = KeyPair::try_random().expect("checked tutorial key generation");
        assert_eq!(
            key_pair
                .public_key()
                .try_algorithm()
                .expect("generated public key algorithm"),
            Algorithm::MlDsa
        );
    }
}
