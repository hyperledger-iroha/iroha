//! Parliament seating rules, genesis rendering and the seating command (`specs/sccp.md` §4.14.5).

use super::*;
use clap::Parser as _;
use iroha::data_model::{
    asset::{AssetBalancePolicy, AssetDefinition},
    block::consensus::SumeragiGenesisContextParameters,
    domain::Domain,
    parameter::{Parameter, system::SumeragiNposParameters},
};
use iroha_model_base::{domain::DomainId, peer::PeerId};
use iroha_primitives::numeric::NumericSpec;

const CANONICAL_XOR: &str = "6TEAJqbb8oEPmLncoNiMRbLEK6tw";

fn canonical() -> SeatingProfile {
    SeatingProfile::canonical().expect("canonical Taira seating profile")
}

fn failed(profile: &SeatingProfile, citizens: Option<u64>) -> Vec<&'static str> {
    profile
        .requirements(citizens)
        .into_iter()
        .filter(|requirement| !requirement.ok)
        .map(|requirement| requirement.name)
        .collect()
}

fn account(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("fixture key")
            .public_key()
            .clone(),
    )
}

/// A profile built from `gov` assignments plus an enabled 25 000 XOR faucet with `faucet`.
fn profile(gov: &str, faucet: &str) -> SeatingProfile {
    SeatingProfile::from_toml(&format!(
        "[gov]\n{gov}\n[torii.faucet]\nenabled = true\namount = \"25000\"\n{faucet}\n"
    ))
    .expect("fixture profile")
}

const SEATED_GOV: &str = "citizenship_bond_amount = \"1000000\"
rules_committee_size = 5
agenda_council_size = 5
interest_panel_size = 5
review_panel_size = 5
coordination_council_size = 5
mpc_committee_size = 5
fma_committee_size = 5
oversight_committee_size = 5
policy_jury_size = 9
confirmation_jury_size = 7";
const ADAPTIVE_FAUCET: &str = "pow_adaptive_lookback_blocks = 64
pow_adaptive_claims_per_extra_bit = 2
pow_adaptive_max_extra_bits = 8";

#[test]
fn canonical_profile_is_the_recommended_taira_profile() {
    let profile = canonical();
    assert!(
        profile.public_bodies.iter().all(|(_, size)| *size == 5),
        "{:?}",
        profile.public_bodies
    );
    assert!(profile.coordination_explicit);
    assert_eq!(profile.policy_jury_size, 9);
    assert_eq!(profile.confirmation_jury_size, 7);
    assert_eq!(profile.citizenship_bond, Quantity::from(1_000_000_u32));
    assert_eq!(profile.citizenship_asset_id, CANONICAL_XOR);
    let faucet = profile
        .faucet
        .as_ref()
        .expect("canonical faucet is enabled");
    assert_eq!(faucet.amount, Quantity::from(2_500_u32));
    assert!(
        faucet.lookback_blocks > 0 && faucet.claims_per_extra_bit > 0 && faucet.max_extra_bits > 0
    );
    assert_eq!(faucet.difficulty_bits, 4);
    assert_eq!(faucet.max_anchor_age_blocks, 6);
    assert!(faucet.max_anchor_age_blocks < faucet.lookback_blocks);
    // The README and config.toml figures: the cheapest bond-sized burst against flat PoW.
    assert_eq!(faucet.burst_evaluations(40), 81_984);
    assert_eq!(faucet.flat_evaluations(40), 640);
    assert_eq!(profile.largest_required_body(), ("policy_jury_size", 9));
    assert_eq!(profile.minimum_citizens(), 9);
    assert!(failed(&profile, None).is_empty());
    assert!(failed(&profile, Some(u64::from(DEFAULT_GENESIS_CITIZENS))).is_empty());
    // The checked-in escrow is the published sample account; seating always replaces it.
    let error = refuse_unseated(&profile, u64::from(DEFAULT_GENESIS_CITIZENS))
        .unwrap_err()
        .to_string();
    assert!(error.contains("citizenship_escrow_is_custodial"), "{error}");
    assert!(!error.contains("citizens_cover_bodies"), "{error}");
    let seated = with_escrow(
        &profile_table(CANONICAL_TAIRA_PROFILE),
        &fixture_citizenship_escrow(),
    );
    refuse_unseated(&seated, u64::from(DEFAULT_GENESIS_CITIZENS)).expect("sixteen seat Taira");
    let error = refuse_unseated(&seated, 8).unwrap_err().to_string();
    assert!(error.contains("citizens_cover_bodies"), "{error}");
    assert!(error.contains("§4.14.5"), "{error}");
}

fn profile_table(text: &str) -> toml::Table {
    toml::from_str(text).expect("fixture TOML")
}

/// The profile of `config` with its citizenship escrow set to `escrow`.
fn with_escrow(config: &toml::Table, escrow: &AccountId) -> SeatingProfile {
    let mut config = config.clone();
    set_citizenship_escrow(&mut config, escrow).expect("escrow override");
    SeatingProfile::from_config(&config).expect("fixture profile")
}

fn taira_literal(account: &AccountId) -> String {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    account.to_string()
}

#[test]
fn published_accounts_cover_every_key_shipped_in_the_repository() {
    use iroha_test_samples as samples;
    let published = published_accounts();
    for account in [
        samples::ALICE_ID.clone(),
        samples::BOB_ID.clone(),
        samples::CARPENTER_ID.clone(),
        samples::SAMPLE_GENESIS_ACCOUNT_ID.clone(),
        samples::REAL_GENESIS_ACCOUNT_ID.clone(),
        AccountId::new(samples::PEER_KEYPAIR.public_key().clone()),
        iroha_config::parameters::defaults::governance::citizenship_escrow_account_id(),
        iroha_config::parameters::defaults::governance::bond_escrow_account_id(),
        iroha_config::parameters::defaults::governance::slash_receiver_account_id(),
    ] {
        assert!(published.contains(&account), "{account}");
    }
    // Every compiled sample key parses, and the Kagami dev profile keys are scanned.
    for key in PUBLISHED_SAMPLE_PUBLIC_KEYS {
        let key: iroha_crypto::PublicKey = key.parse().expect("canonical sample key");
        assert!(published.contains(&AccountId::new(key)));
    }
    let dev_identity: iroha_crypto::PublicKey =
        "ed0120251E8C5AA2621EBEF90085AF39EE70F24E848B926843D3A65C2BD5E4572AFAB6"
            .parse()
            .unwrap();
    assert!(published.contains(&AccountId::new(dev_identity)));
    assert!(!published.contains(&fixture_citizenship_escrow()));
    assert!(!published.contains(&account(77)));
}

#[test]
fn citizenship_escrow_must_not_be_controlled_by_a_published_key() {
    let base = profile_table(&format!("[gov]\n{SEATED_GOV}\n"));
    let requirement = |profile: &SeatingProfile| profile.citizenship_escrow_requirement();

    let unset = SeatingProfile::from_config(&base).unwrap();
    let verdict = requirement(&unset);
    assert_eq!(verdict.name, "citizenship_escrow_is_custodial");
    assert!(!verdict.ok);
    assert!(verdict.detail.contains("unset"), "{}", verdict.detail);

    for published in [
        iroha_config::parameters::defaults::governance::citizenship_escrow_account_id(),
        iroha_test_samples::BOB_ID.clone(),
    ] {
        let verdict = requirement(&with_escrow(&base, &published));
        assert!(!verdict.ok, "{published}");
        assert!(verdict.detail.contains("published"), "{}", verdict.detail);
        let error = refuse_unseated(&with_escrow(&base, &published), 16)
            .unwrap_err()
            .to_string();
        assert!(error.contains("citizenship_escrow_is_custodial"), "{error}");
    }
    // The canonical config.toml literal is a sample account whose test key is published.
    let checked_in = canonical();
    let sample = checked_in
        .citizenship_escrow()
        .expect("canonical escrow literal parses");
    assert!(published_accounts().contains(&sample), "{sample}");
    assert!(!requirement(&checked_in).ok);

    let fresh = with_escrow(&base, &fixture_citizenship_escrow());
    assert!(requirement(&fresh).ok, "{}", requirement(&fresh).detail);
    assert_eq!(
        fresh.citizenship_escrow(),
        Some(fixture_citizenship_escrow())
    );
    refuse_unseated(&fresh, 16).expect("fresh escrow seats");

    let mut garbage = base.clone();
    garbage
        .get_mut("gov")
        .and_then(toml::Value::as_table_mut)
        .unwrap()
        .insert("citizenship_escrow_account".into(), "escrow".into());
    let garbage = SeatingProfile::from_config(&garbage).unwrap();
    assert!(!requirement(&garbage).ok);
    assert!(garbage.citizenship_escrow().is_none());
    let mut malformed = base;
    malformed
        .get_mut("gov")
        .and_then(toml::Value::as_table_mut)
        .unwrap()
        .insert("citizenship_escrow_account".into(), toml::Value::Integer(1));
    assert!(SeatingProfile::from_config(&malformed).is_err());
}

#[test]
fn citizenship_escrow_override_writes_the_taira_literal() {
    let escrow = fixture_citizenship_escrow();
    let mut config = toml::Table::new();
    set_citizenship_escrow(&mut config, &escrow).unwrap();
    assert_eq!(
        config["gov"]["citizenship_escrow_account"].as_str(),
        Some(taira_literal(&escrow).as_str())
    );
    let mut replaced: toml::Table = toml::from_str(&format!(
        "[gov]\ncitizenship_escrow_account = \"{}\"\npolicy_jury_size = 9\n",
        taira_literal(
            &iroha_config::parameters::defaults::governance::citizenship_escrow_account_id()
        )
    ))
    .unwrap();
    set_citizenship_escrow(&mut replaced, &escrow).unwrap();
    assert_eq!(
        replaced["gov"]["citizenship_escrow_account"].as_str(),
        Some(taira_literal(&escrow).as_str())
    );
    assert_eq!(replaced["gov"]["policy_jury_size"].as_integer(), Some(9));
    let mut malformed: toml::Table = toml::from_str("gov = 1\n").unwrap();
    assert!(set_citizenship_escrow(&mut malformed, &escrow).is_err());
}

#[test]
fn anchor_age_must_stay_below_the_adaptive_lookback() {
    let failed_names = |faucet: &str| failed(&profile(SEATED_GOV, faucet), Some(16));
    let seated = profile(SEATED_GOV, ADAPTIVE_FAUCET);
    let faucet = seated.faucet.as_ref().unwrap();
    // Unset keys take the iroha_config defaults: 18 base bits and a 6-block anchor age.
    assert_eq!(faucet.difficulty_bits, 18);
    assert_eq!(faucet.max_anchor_age_blocks, 6);
    assert!(failed_names(ADAPTIVE_FAUCET).is_empty());
    // A claimant pinning an anchor older than the lookback is never counted.
    let stale = format!("{ADAPTIVE_FAUCET}\npow_max_anchor_age_blocks = 256");
    assert_eq!(failed_names(&stale), ["faucet_anchor_age_below_lookback"]);
    let detail = profile(SEATED_GOV, &stale)
        .requirements(Some(16))
        .into_iter()
        .find(|requirement| requirement.name == "faucet_anchor_age_below_lookback")
        .unwrap()
        .detail;
    assert!(detail.contains("pow_max_anchor_age_blocks=256"), "{detail}");
    // Below the lookback but at least a bond's claims old: the burst still pays flat PoW.
    let bond_sized = format!("{ADAPTIVE_FAUCET}\npow_max_anchor_age_blocks = 40");
    assert_eq!(
        failed_names(&bond_sized),
        ["faucet_anchor_age_below_lookback"]
    );
    let tight = format!("{ADAPTIVE_FAUCET}\npow_max_anchor_age_blocks = 1");
    assert!(failed_names(&tight).is_empty());
    // With adaptive difficulty off only that requirement fails.
    assert_eq!(
        failed_names("pow_adaptive_lookback_blocks = 64\npow_max_anchor_age_blocks = 256"),
        ["adaptive_faucet_difficulty"]
    );
}

#[test]
fn burst_cost_counts_only_claims_older_than_the_anchor_age() {
    let reach = |age: u64, lookback: u64, per_bit: u64, max_bits: u64| FaucetReach {
        amount: Quantity::from(25_000_u32),
        difficulty_bits: 4,
        max_anchor_age_blocks: age,
        lookback_blocks: lookback,
        claims_per_extra_bit: per_bit,
        max_extra_bits: max_bits,
    };
    assert_eq!(reach(6, 64, 2, 8).burst_evaluations(40), 81_984);
    // Zero anchor age: bits 4 to 11 for the first 16 claims, then 12.
    assert_eq!(reach(0, 64, 2, 8).burst_evaluations(40), 106_464);
    // An anchor age of at least the burst length leaves every claim at the base.
    assert_eq!(reach(256, 64, 2, 8).burst_evaluations(40), 640);
    assert_eq!(reach(40, 64, 2, 8).burst_evaluations(40), 640);
    // Disabled adaptation is flat.
    for disabled in [reach(0, 0, 2, 8), reach(0, 64, 0, 8), reach(0, 64, 2, 0)] {
        assert_eq!(
            disabled.burst_evaluations(40),
            disabled.flat_evaluations(40)
        );
    }
    // The lookback caps the count.
    assert_eq!(
        reach(0, 4, 1, 8).burst_evaluations(6),
        16 + 32 + 64 + 128 + 256 + 256
    );
    assert_eq!(reach(0, 64, 2, 8).flat_evaluations(0), 0);
    // Huge difficulties saturate instead of overflowing.
    let mut huge = reach(0, 64, 2, 8);
    huge.difficulty_bits = 255;
    assert_eq!(huge.burst_evaluations(40), u128::MAX);
    assert_eq!(huge.flat_evaluations(2), u128::MAX);
}

/// The Taira-config parse test: the checked-in `[gov]` table passes every `iroha_config`
/// assertion (corpus covers both juries, windows cover the corpus, anonymity floors).
#[test]
fn canonical_gov_table_parses_through_iroha_config() {
    use iroha_config::{
        base::{env::MockEnv, read::ConfigReader, toml::TomlSource},
        parameters::user,
    };
    // Taira account literals carry the Taira address discriminant.
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let mut document: toml::Table = toml::from_str(CANONICAL_TAIRA_PROFILE).unwrap();
    let gov = document
        .remove("gov")
        .and_then(|gov| gov.as_table().cloned())
        .expect("canonical [gov]");
    let gov = ConfigReader::new()
        .with_env(MockEnv::default())
        .with_toml_source(TomlSource::inline(gov))
        .read_and_complete::<user::Governance>()
        .expect("canonical [gov] reads through the production schema")
        .parse();
    assert_eq!(gov.policy_jury_size, 9);
    assert_eq!(gov.confirmation_jury_size, 7);
    assert_eq!(gov.coordination_council_size, 5);
    assert_eq!(gov.parliament_alternate_size, 3);
    assert_eq!(gov.min_enactment_delay, 50);
    assert_eq!(gov.parliament_invitation_phase_blocks, 300);
    assert_eq!(gov.parliament_public_finding_phase_blocks, 900);
    assert_eq!(gov.citizenship_bond_amount, Quantity::from(1_000_000_u32));
}

#[test]
fn default_profile_cannot_seat_sixteen_citizens() {
    let profile = SeatingProfile::from_toml("").unwrap();
    assert!(profile.faucet.is_none());
    assert_eq!(
        failed(&profile, Some(16)),
        [
            "citizens_cover_bodies",
            "policy_jury_confirmation_margin",
            "coordination_council_explicit",
        ]
    );
}

#[test]
fn bond_reach_and_adaptive_difficulty_follow_the_faucet() {
    let seated = profile(SEATED_GOV, ADAPTIVE_FAUCET);
    assert!(failed(&seated, Some(16)).is_empty());
    let cheap = profile(
        &SEATED_GOV.replace("\"1000000\"", "\"999999\""),
        ADAPTIVE_FAUCET,
    );
    assert_eq!(failed(&cheap, Some(16)), ["bond_beyond_faucet_reach"]);
    let flat = profile(SEATED_GOV, "pow_adaptive_lookback_blocks = 64");
    assert_eq!(failed(&flat, Some(16)), ["adaptive_faucet_difficulty"]);
    let no_lookback = profile(
        SEATED_GOV,
        &ADAPTIVE_FAUCET.replace("lookback_blocks = 64", "lookback_blocks = 0"),
    );
    assert_eq!(
        failed(&no_lookback, Some(16)),
        ["adaptive_faucet_difficulty"]
    );
    // A live faucet paying more than the profile says is measured against the live amount.
    let (ok, detail) = seated.bond_beyond_faucet_reach(Some(&Quantity::from(25_001_u32)));
    assert!(!ok, "{detail}");
    assert!(
        seated
            .bond_beyond_faucet_reach(Some(&Quantity::from(100_u32)))
            .0
    );
    let disabled = SeatingProfile::from_toml(&format!(
        "[gov]\n{SEATED_GOV}\n[torii.faucet]\nenabled = false\n"
    ))
    .unwrap();
    assert!(disabled.faucet.is_none());
    assert!(failed(&disabled, Some(16)).is_empty());
    assert!(SeatingProfile::from_toml("[torii.faucet]\nenabled = true\namount = \"0\"\n").is_err());
}

#[test]
fn juries_and_coordination_are_enforced() {
    let unset = profile(
        &SEATED_GOV.replace("coordination_council_size = 5\n", ""),
        ADAPTIVE_FAUCET,
    );
    assert_eq!(
        failed(&unset, Some(16)),
        ["citizens_cover_bodies", "coordination_council_explicit"]
    );
    let anonymous = profile(
        &SEATED_GOV.replace("confirmation_jury_size = 7", "confirmation_jury_size = 2"),
        ADAPTIVE_FAUCET,
    );
    assert_eq!(failed(&anonymous, Some(16)), ["hidden_ballot_anonymity"]);
    let large_jury = profile(
        &SEATED_GOV.replace("policy_jury_size = 9", "policy_jury_size = 25"),
        ADAPTIVE_FAUCET,
    );
    assert_eq!(large_jury.minimum_citizens(), 28);
    assert_eq!(
        failed(&large_jury, Some(27)),
        ["policy_jury_confirmation_margin"]
    );
    assert!(failed(&large_jury, Some(28)).is_empty());
    assert!(
        failed(&large_jury, None).contains(&"policy_jury_confirmation_margin"),
        "a jury above 20 seats cannot be proven without a citizen count"
    );
}

#[test]
fn seating_keys_replace_only_the_parliament_profile() {
    let canonical_table: toml::Table = toml::from_str(CANONICAL_TAIRA_PROFILE).unwrap();
    let mut config: toml::Table = toml::from_str(
        "chain = \"x\"\n[gov]\ncitizenship_escrow_account = \"escrow\"\nrules_committee_size = 50\n\
         [torii.faucet]\nenabled = true\namount = \"25000\"\npow_difficulty_bits = 8\n",
    )
    .unwrap();
    apply_seating_keys(&mut config, &canonical_table).unwrap();
    let gov = config["gov"].as_table().unwrap();
    assert_eq!(gov["citizenship_escrow_account"].as_str(), Some("escrow"));
    for key in GOV_SEATING_KEYS {
        assert_eq!(gov.get(key), canonical_table["gov"].get(key), "{key}");
    }
    let faucet = config["torii"]["faucet"].as_table().unwrap();
    assert_eq!(faucet["pow_difficulty_bits"].as_integer(), Some(8));
    for key in FAUCET_SEATING_KEYS {
        assert_eq!(
            faucet.get(key),
            canonical_table["torii"]["faucet"].get(key),
            "{key}"
        );
    }
    assert_eq!(config["chain"].as_str(), Some("x"));
    assert!(failed(&SeatingProfile::from_config(&config).unwrap(), Some(16)).is_empty());

    let mut without_faucet: toml::Table = toml::from_str("chain = \"x\"\n").unwrap();
    apply_seating_keys(&mut without_faucet, &canonical_table).unwrap();
    assert!(without_faucet.get("torii").is_none());
    let mut malformed: toml::Table = toml::from_str("gov = 1\n").unwrap();
    assert!(apply_seating_keys(&mut malformed, &canonical_table).is_err());
    assert_eq!(
        canonical_seating_config_toml(),
        canonical_seating_config_toml(),
        "the seated fixture renders deterministically"
    );
    assert!(
        failed(
            &SeatingProfile::from_toml(&canonical_seating_config_toml()).unwrap(),
            Some(16)
        )
        .is_empty()
    );
}

#[test]
fn a_config_string_is_optional_and_never_converted() {
    let table: toml::Table = toml::from_str("text = \"150\"\nnumber = 150\n").unwrap();
    assert_eq!(
        table_string(Some(&table), "text").unwrap().as_deref(),
        Some("150")
    );
    assert_eq!(table_string(Some(&table), "absent").unwrap(), None);
    assert_eq!(table_string(None, "text").unwrap(), None);
    let error = table_string(Some(&table), "number").unwrap_err();
    assert_eq!(error.to_string(), "`number` must be a string");
}

#[test]
fn a_validator_gov_table_is_created_once_and_never_replaced() {
    let mut config = toml::Table::new();
    validator_gov(&mut config)
        .unwrap()
        .insert("window_span".into(), 7.into());
    let gov = validator_gov(&mut config).unwrap();
    assert_eq!(gov["window_span"].as_integer(), Some(7));
    assert_eq!(config.len(), 1);
    let mut malformed: toml::Table = toml::from_str("gov = 1").unwrap();
    let error = validator_gov(&mut malformed).unwrap_err();
    assert_eq!(error.to_string(), "validator [gov] must be a table");
    assert_eq!(malformed["gov"].as_integer(), Some(1));
}

#[test]
fn canonical_keys_replace_the_generated_ones_and_must_exist() {
    let canonical_table: toml::Table = toml::from_str("span = 3600\nasset = \"xor\"\n").unwrap();
    let mut target: toml::Table = toml::from_str("span = 100\nother = true\n").unwrap();
    copy_canonical_keys(&mut target, &canonical_table, "gov", &["span", "asset"]).unwrap();
    let expected: toml::Table =
        toml::from_str("span = 3600\nasset = \"xor\"\nother = true\n").unwrap();
    assert_eq!(target, expected);
    let error = copy_canonical_keys(&mut target, &canonical_table, "gov", &["other"]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "canonical profile [gov] lacks `other`",
        "a key that only the generated config has is not canonical"
    );
}

#[test]
fn a_governance_account_is_written_as_a_taira_address() {
    let mut config: toml::Table =
        toml::from_str("[gov]\nslash_receiver_account = \"published\"\nwindow_span = 7\n").unwrap();
    // The caller's address prefix must not reach the file.
    let _caller = ChainDiscriminantGuard::enter(753);
    set_governance_account(&mut config, SLASH_RECEIVER_KEY, &account(9)).unwrap();
    let gov = config["gov"].as_table().unwrap();
    assert_eq!(
        gov[SLASH_RECEIVER_KEY].as_str(),
        Some(taira_literal(&account(9)).as_str())
    );
    assert_eq!(gov["window_span"].as_integer(), Some(7));
    let mut malformed: toml::Table = toml::from_str("gov = 1").unwrap();
    assert!(set_governance_account(&mut malformed, SLASH_RECEIVER_KEY, &account(9)).is_err());
}

#[test]
fn custody_needs_a_named_account_that_no_published_key_controls() {
    let check = |literal: Option<&str>| {
        let requirement = custodial_requirement("custody", "escrow", "ballot escrow", literal);
        assert_eq!(requirement.name, "custody");
        (requirement.ok, requirement.detail)
    };
    let (ok, detail) = check(None);
    assert!(!ok && detail.starts_with("gov.escrow is unset"), "{detail}");
    let (ok, detail) = check(Some("not-an-account"));
    assert!(!ok && detail.contains("gov.escrow"), "{detail}");
    for published in published_accounts() {
        let (ok, detail) = check(Some(&taira_literal(&published)));
        assert!(!ok && detail.contains("published"), "{detail}");
    }
    let literal = taira_literal(&account(9));
    assert_eq!(
        check(Some(&literal)),
        (
            true,
            format!("ballot escrow {literal} is not controlled by a published key")
        )
    );
}

#[test]
fn every_keyless_account_is_new() {
    let accounts = (0..4)
        .map(|_| keyless_account("ballot escrow").unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(accounts.len(), 4);
    assert!(accounts.is_disjoint(&published_accounts()));
}

#[test]
fn a_founding_selection_covers_exactly_what_the_network_needs() {
    use iroha_core::runtime::catalog;
    for (operator, testnets, referenda, expected) in [
        (false, false, false, None),
        (
            true,
            false,
            false,
            Some(catalog::sccp_genesis_parameter_v1()),
        ),
        (
            false,
            false,
            true,
            Some(catalog::citizen_referenda_genesis_parameter_v1()),
        ),
        (
            true,
            false,
            true,
            Some(catalog::sccp_citizen_referenda_genesis_parameter_v1()),
        ),
        (
            true,
            true,
            false,
            Some(catalog::sccp_testnets_genesis_parameter_v1()),
        ),
        (
            true,
            true,
            true,
            Some(catalog::sccp_testnets_citizen_referenda_genesis_parameter_v1()),
        ),
    ] {
        assert_eq!(
            founding_selection(
                operator,
                FoundingNeeds {
                    testnets,
                    referenda,
                    ..FoundingNeeds::default()
                }
            )
            .unwrap(),
            expected.transpose().unwrap(),
            "operator {operator}, testnets {testnets}, referenda {referenda}"
        );
    }
    for (referenda, payments) in [(false, false), (true, false), (false, true)] {
        let needs = FoundingNeeds {
            testnets: true,
            referenda,
            payments,
            ..FoundingNeeds::default()
        };
        let error = founding_selection(false, needs).unwrap_err();
        assert!(error.to_string().contains("--sccp-operator-public-key"));
    }
    assert_eq!(
        founding_selection(
            true,
            FoundingNeeds {
                testnets: true,
                payments: true,
                ..FoundingNeeds::default()
            }
        )
        .unwrap(),
        Some(catalog::sccp_testnets_private_payments_genesis_parameter_v1().unwrap())
    );
    // Exactly one option set may request the poll-bearing foundation. The token registration has
    // its own recipe and comes only with the polls, and the strict polls come only with it.
    for (polls, tokens, expected) in [
        (
            ApplicationPolls::Standard,
            false,
            Some(catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1().unwrap()),
        ),
        (
            ApplicationPolls::Standard,
            true,
            Some(
                catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
                    .unwrap(),
            ),
        ),
        (ApplicationPolls::MlDsa65, false, None),
        (
            ApplicationPolls::MlDsa65,
            true,
            Some(
                catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1()
                    .unwrap(),
            ),
        ),
    ] {
        for mask in 0..16 {
            let select = |polls| {
                founding_selection(
                    mask & 1 != 0,
                    FoundingNeeds {
                        testnets: mask & 2 != 0,
                        referenda: mask & 4 != 0,
                        payments: mask & 8 != 0,
                        polls,
                        tokens,
                    },
                )
            };
            let selected = select(Some(polls));
            match &expected {
                Some(expected) if mask == 0b1011 => {
                    assert_eq!(selected.unwrap().as_ref(), Some(expected));
                }
                _ => assert!(selected.is_err(), "poll combination {mask} for {polls:?}"),
            }
            if tokens {
                let error = select(None).unwrap_err().to_string();
                assert!(error.contains("needs --application-polls"), "{error}");
            }
        }
    }
    for (operator, testnets, referenda) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (true, false, true),
        (true, true, true),
    ] {
        let needs = FoundingNeeds {
            testnets,
            referenda,
            payments: true,
            ..FoundingNeeds::default()
        };
        let error = founding_selection(operator, needs).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("--private-payments needs --sccp-testnets"),
            "operator {operator}, testnets {testnets}, referenda {referenda}: {error}"
        );
    }
}

#[test]
fn a_second_founding_recipe_is_found_whichever_it_is() {
    use iroha_core::runtime::catalog;
    let recipes = [
        catalog::private_swap_genesis_parameter_v1().unwrap(),
        catalog::sorafs_reliability_genesis_parameter_v1().unwrap(),
        catalog::sccp_genesis_parameter_v1().unwrap(),
        catalog::citizen_referenda_genesis_parameter_v1().unwrap(),
        catalog::sccp_citizen_referenda_genesis_parameter_v1().unwrap(),
        catalog::npos_election_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_citizen_referenda_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_private_payments_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1().unwrap(),
        catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1().unwrap(),
        catalog::axt_source_receipts_genesis_parameter_v1().unwrap(),
        catalog::commission_only_genesis_parameter().unwrap(),
        catalog::local_time_ironwood_genesis_v1().unwrap().0,
    ];
    for selected in &recipes {
        assert_eq!(
            other_founding_recipe(&Parameters::default(), selected),
            None
        );
        for present in &recipes {
            let mut parameters = Parameters::default();
            parameters.set_parameter(Parameter::Custom(present.clone()));
            assert_eq!(
                other_founding_recipe(&parameters, selected),
                (present != selected).then_some(present)
            );
        }
        for reserved in [
            iroha_data_model::runtime::child_admin::foundation::ChildRuntimeFoundationV1::parameter_id()
                .clone(),
            "runtime_future_foundation_v9".parse().unwrap(),
        ] {
            let other = CustomParameter::new(reserved, iroha_primitives::json::Json::new("test"));
            let mut parameters = Parameters::default();
            parameters.set_parameter(Parameter::Custom(other.clone()));
            assert_eq!(other_founding_recipe(&parameters, selected), Some(&other));
        }
    }
}

#[test]
fn a_registered_asset_definition_is_read_with_its_scale() {
    let id = AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap();
    for spec in [NumericSpec::fractional(9), NumericSpec::unconstrained()] {
        let instruction: InstructionBox = Register::asset_definition(AssetDefinition::new(
            id.clone(),
            "XOR",
            spec,
            AssetBalancePolicy::Global,
            None,
        ))
        .into();
        let definition = registered_asset_definition(&instruction).unwrap();
        assert_eq!((&definition.id, definition.spec), (&id, spec));
    }
    let account: InstructionBox = Register::account(Account::new(account(9))).into();
    assert!(registered_asset_definition(&account).is_none());
}

#[test]
fn referenda_bring_the_canonical_voting_rules_and_their_own_custody() {
    let canonical_table: toml::Table = toml::from_str(CANONICAL_TAIRA_PROFILE).unwrap();
    let custody = fixture_ballot_custody();
    let mut config: toml::Table = toml::from_str(
        "chain = \"x\"\n[gov]\nwindow_span = 100\nconviction_step_blocks = 7\n\
         bond_escrow_account = \"published\"\n",
    )
    .unwrap();
    apply_referendum_profile(&mut config, &canonical_table, &custody).unwrap();
    let gov = config["gov"].as_table().unwrap();
    for key in REFERENDUM_SEATING_KEYS {
        assert_eq!(gov.get(key), canonical_table["gov"].get(key), "{key}");
        assert!(!GOV_SEATING_KEYS.contains(&key), "{key} is copied once");
    }
    // The generated default allows windows of 100 blocks only.
    assert_eq!(gov["window_span"].as_integer(), Some(3_600));
    assert_eq!(gov["conviction_step_blocks"].as_integer(), Some(7));
    for (key, account) in &custody {
        assert_eq!(gov[*key].as_str(), Some(taira_literal(account).as_str()));
    }
    let profile = SeatingProfile::from_toml(&referendum_seating_config_toml()).unwrap();
    assert!(
        profile
            .referendum_requirements()
            .iter()
            .chain([&profile.citizenship_escrow_requirement()])
            .all(|requirement| requirement.ok)
    );
    assert!(failed(&profile, Some(16)).is_empty());
    // Without the profile, voting is on but both stakes go to a published key.
    let default = SeatingProfile::from_toml(&canonical_seating_config_toml()).unwrap();
    assert_eq!(
        default
            .referendum_requirements()
            .map(|requirement| (requirement.name, requirement.ok)),
        [
            ("plain_voting_enabled", true),
            ("ballot_escrow_is_custodial", false),
            ("slash_receiver_is_custodial", false),
        ]
    );
    for malformed in [
        "plain_voting_enabled = 1",
        "voting_asset_id = 1",
        "bond_escrow_account = 1",
        "slash_receiver_account = 1",
    ] {
        assert!(SeatingProfile::from_toml(&format!("[gov]\n{malformed}\n")).is_err());
    }
}

#[test]
fn citizen_instructions_seat_every_citizen_and_the_census_counts_them() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let asset = AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap();
    let citizens = [account(1), account(2), account(3)];
    let escrow = account(9);
    let proposer = account(10);
    let bond = Quantity::from(1_000_000_u32);
    let instructions = citizen_genesis_instructions(
        &citizens,
        &asset,
        &bond,
        &Quantity::from(1_000_u32),
        Some(&escrow),
        Some(&proposer),
    )
    .unwrap();
    assert_eq!(instructions.len(), 1 + citizens.len() * 3 + 1);
    let census = genesis_citizen_census(&instructions, &bond);
    assert_eq!(census.eligible, citizens.iter().cloned().collect());
    assert_eq!(census.underbonded, 0);
    assert_eq!(census.parliament_manager_grants, 0);
    assert!(census.registered_accounts.contains(&escrow));
    assert!(
        citizens
            .iter()
            .all(|citizen| census.registered_accounts.contains(citizen))
    );
    let minted = instructions
        .iter()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<iroha::data_model::isi::MintBox>()
        })
        .count();
    assert_eq!(minted, citizens.len());
    let grants = instructions
        .iter()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
        .map(|grant| match grant {
            GrantBox::Permission(grant) => {
                (grant.object.name().to_owned(), grant.destination.clone())
            }
            other => panic!("unexpected grant {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        grants,
        [("CanProposeSccpRouteGovernance".to_owned(), proposer.clone())]
    );

    // A bond below the configured amount is not eligible, and a Parliament manager is refused.
    let mut mixed = instructions.clone();
    mixed.push(
        RegisterCitizen {
            owner: account(4),
            amount: Quantity::from(999_999_u32),
        }
        .into(),
    );
    mixed.push(Grant::account_permission(CanManageParliament, proposer).into());
    let census = genesis_citizen_census(&mixed, &bond);
    assert_eq!(census.eligible.len(), 3);
    assert_eq!(census.underbonded, 1);
    assert_eq!(census.parliament_manager_grants, 1);
    let error = require_seated_genesis(&canonical(), &mixed)
        .unwrap_err()
        .to_string();
    assert!(error.contains("CanManageParliament"), "{error}");
    let error = require_seated_genesis(&canonical(), &instructions)
        .unwrap_err()
        .to_string();
    assert!(error.contains("citizens_cover_bodies"), "{error}");
    assert_eq!(
        citizen_genesis_instructions(&citizens, &asset, &bond, &Quantity::from(0_u32), None, None)
            .unwrap()
            .len(),
        citizens.len() * 3
    );
}

#[test]
fn appended_genesis_transaction_is_instruction_only() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let asset = AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap();
    let instructions = citizen_genesis_instructions(
        &[account(1)],
        &asset,
        &Quantity::from(1_000_000_u32),
        &Quantity::from(1_000_u32),
        None,
        None,
    )
    .unwrap();
    let mut document = norito::json!({"chain": "x", "transactions": [{"instructions": []}]});
    append_genesis_transaction(&mut document, &instructions).unwrap();
    let transactions = document["transactions"].as_array().unwrap();
    assert_eq!(transactions.len(), 2);
    let appended = transactions[1].as_object().unwrap();
    assert_eq!(
        appended.keys().map(String::as_str).collect::<Vec<_>>(),
        ["instructions", "ivm_triggers", "topology"]
    );
    assert_eq!(
        appended
            .get("instructions")
            .and_then(Value::as_array)
            .unwrap()
            .len(),
        3
    );
    assert!(append_genesis_transaction(&mut norito::json!({}), &instructions).is_err());
}

#[test]
fn citizen_client_config_signs_from_the_key_file_and_the_published_identity() {
    let template: toml::Table = toml::from_str(
        "chain = \"c\"\nnetwork_id = \"stale\"\ntorii_url = \"http://127.0.0.1:8080/\"\n\
         [account]\nchain_discriminant = 369\npublic_key = \"old\"\nprivate_key = \"old\"\n",
    )
    .unwrap();
    let key = KeyPair::try_from_seed(vec![7; 32], Algorithm::Ed25519).unwrap();
    let identity = Path::new("/network/genesis.expected_hash");
    let rendered: toml::Table = toml::from_str(
        &citizen_client_config(
            &template,
            key.public_key(),
            "citizen-07.private_key",
            identity,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(rendered["chain"].as_str(), Some("c"));
    assert!(
        rendered.get("network_id").is_none(),
        "inline identity goes stale on re-sign"
    );
    assert_eq!(
        rendered["network_id_file"].as_str(),
        Some("/network/genesis.expected_hash")
    );
    let account = rendered["account"].as_table().unwrap();
    assert_eq!(
        account["chain_discriminant"].as_integer(),
        Some(369),
        "the template's network context is retained"
    );
    assert_eq!(
        account["public_key"].as_str(),
        Some(key.public_key().to_string().as_str())
    );
    assert!(
        account.get("private_key").is_none(),
        "no inline citizen key"
    );
    assert_eq!(
        account["private_key_file"].as_str(),
        Some("citizen-07.private_key")
    );
    assert!(citizen_client_config(&toml::Table::new(), key.public_key(), "k", identity).is_err());
}

fn generated_genesis(instructions: Vec<InstructionBox>) -> iroha_genesis::RawGenesisTransaction {
    let _author = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let asset = AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap();
    let custody =
        iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_sink_account_id;
    let staking = iroha_genesis::default_staking_policy(asset.clone(), custody.clone(), custody);
    let npos = SumeragiNposParameters {
        xor_asset_definition_id: asset,
        ..Default::default()
    };
    let topology = (110_u8..114)
        .map(|seed| {
            let validator = KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal).unwrap();
            iroha_genesis::GenesisTopologyEntry::new(
                PeerId::new(validator.public_key().clone()),
                iroha_crypto::bls_normal_pop_prove(validator.private_key()).unwrap(),
            )
        })
        .collect();
    let mut builder = iroha_genesis::GenesisBuilder::new_without_executor(
        TAIRA_CHAIN_ID.into(),
        ".",
        iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
            iroha_crypto::Algorithm::Ed25519,
            iroha_crypto::Algorithm::Secp256k1,
            iroha_crypto::Algorithm::BlsNormal,
        ])
        .expect("explicit canonical genesis producer policy"),
    )
    .with_staking_policy(staking)
    .expect("explicit fixture staking policy")
    .with_sumeragi_context_parameters(SumeragiGenesisContextParameters::recommended())
    .append_parameter(Parameter::Custom(npos.into_custom_parameter()))
    .set_topology(topology);
    for instruction in instructions {
        builder = builder.append_instruction(instruction);
    }
    builder
        .build_raw()
        .unwrap()
        .with_chain_discriminant(TAIRA_CHAIN_DISCRIMINANT)
        .with_consensus_mode(iroha::data_model::parameter::system::SumeragiConsensusMode::Npos)
        .with_consensus_meta()
        .expect("valid fixture consensus parameters")
}

#[cfg(unix)]
#[test]
fn seat_parliament_seats_a_generated_network_once() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let directory = tempfile::tempdir().unwrap();
    let localnet = directory.path().join("network");
    fs::create_dir(&localnet).unwrap();
    fs::set_permissions(&localnet, fs::Permissions::from_mode(0o700)).unwrap();
    let asset = AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap();
    let proposer_key = KeyPair::try_from_seed(vec![40; 32], Algorithm::Ed25519).unwrap();
    let proposer = AccountId::new(proposer_key.public_key().clone());
    // Kagami names the published default governance account as the citizenship escrow.
    let published_escrow =
        iroha_config::parameters::defaults::governance::citizenship_escrow_account_id();
    let escrow = published_escrow.clone();
    let genesis = generated_genesis(vec![
        Register::domain(Domain::new(
            DomainId::parse_fully_qualified("universal.universal").unwrap(),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::new(
            asset.clone(),
            "XOR",
            NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Register::account(Account::new(proposer.clone())).into(),
    ]);
    fs::write(
        localnet.join("genesis.json"),
        json::to_json_pretty(&genesis).unwrap(),
    )
    .unwrap();
    for index in 0..2 {
        fs::write(
            localnet.join(format!("peer{index}.toml")),
            format!(
                "chain = \"{TAIRA_CHAIN_ID}\"\n[gov]\ncitizenship_escrow_account = \"{escrow}\"\n\
                 [torii.faucet]\nenabled = true\namount = \"25000\"\nasset_definition_id = \"{CANONICAL_XOR}\"\n\
                 pow_adaptive_lookback_blocks = 64\npow_adaptive_claims_per_extra_bit = 0\npow_adaptive_max_extra_bits = 0\n"
            ),
        )
        .unwrap();
    }
    let client_key = KeyPair::try_from_seed(vec![42; 32], Algorithm::Ed25519).unwrap();
    fs::write(
        localnet.join("client.toml"),
        format!(
            "chain = \"{TAIRA_CHAIN_ID}\"\ntorii_url = \"http://127.0.0.1:8080/\"\n[account]\n\
             chain_discriminant = 369\npublic_key = \"{}\"\nprivate_key = \"{}\"\n",
            client_key.public_key(),
            ExposedPrivateKey(client_key.private_key().clone())
                .try_to_multihash_string()
                .unwrap()
        ),
    )
    .unwrap();
    let prior_network_id =
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"pre-seating genesis"),
        ));
    fs::write(
        localnet.join(GENESIS_EXPECTED_HASH_FILE),
        format!("{prior_network_id}\n"),
    )
    .unwrap();
    let args = SeatParliament {
        localnet_dir: localnet.clone(),
        citizens: DEFAULT_GENESIS_CITIZENS,
        fee_float: DEFAULT_FEE_FLOAT_XOR.parse().unwrap(),
        sccp_proposer_public_key: Some(proposer_key.public_key().clone()),
        sccp_operator_public_key: Some(proposer_key.public_key().clone()),
        sccp_testnets: false,
        private_payments: false,
        application_polls: None,
        sccp_token_registration: false,
        citizen_referenda: false,
        escrow_court_public_key: None,
        fhe_governor_public_key: None,
        citizen_dir: None,
    };
    let mut output = Vec::new();
    args.run_with_writer(&mut output).unwrap();
    let report: Value = json::from_slice(&output).unwrap();
    assert_eq!(report["schema"].as_str(), Some(SEAT_REPORT_SCHEMA_V1));
    assert_eq!(report["citizens"].as_u64(), Some(16));
    assert_eq!(
        report["next"].as_str(),
        Some(resign_instructions(prior_network_id).as_str())
    );
    assert_eq!(
        report["previous_network_id"].as_str(),
        Some(prior_network_id.to_string().as_str())
    );
    assert!(
        report["next"]
            .as_str()
            .unwrap()
            .contains("--expected-hash-out genesis.expected_hash --replace-expected-hash")
    );
    assert!(!report["next"].as_str().unwrap().contains("mv "));

    // Without the optional features the report has no other field.
    assert_eq!(
        report.as_object().unwrap().keys().collect::<BTreeSet<_>>(),
        [
            "citizen_dir",
            "citizens",
            "citizenship_bond_amount",
            "citizenship_escrow_account",
            "fee_float",
            "next",
            "previous_network_id",
            "schema",
            "sccp_operator",
            "sccp_proposer",
        ]
        .map(str::to_owned)
        .iter()
        .collect::<BTreeSet<_>>()
    );

    let citizen_dir = localnet.join(CITIZEN_DIRECTORY);
    assert_eq!(fs::metadata(&citizen_dir).unwrap().mode() & 0o777, 0o700);
    let manifest: CitizenManifestV1 =
        json::from_slice(&fs::read(citizen_dir.join(CITIZEN_MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(manifest.schema, CITIZEN_MANIFEST_SCHEMA_V1);
    assert_eq!(manifest.citizens.len(), 16);
    assert_eq!(manifest.citizenship_bond_amount, "1000000");
    assert_eq!(manifest.sccp_proposer, Some(proposer.to_string()));
    assert_eq!(manifest.sccp_operator, Some(proposer.to_string()));
    assert_eq!(
        report["sccp_operator"].as_str(),
        Some(proposer.to_string().as_str())
    );
    // The seated escrow is fresh: not the published one, not a citizen, and its key was never
    // written anywhere in the runtime directory.
    assert_eq!(
        report["citizenship_escrow_account"].as_str(),
        Some(manifest.citizenship_escrow_account.as_str())
    );
    let fresh_escrow = parse_account(&manifest.citizenship_escrow_account, "escrow").unwrap();
    assert_ne!(fresh_escrow, published_escrow);
    assert!(!published_accounts().contains(&fresh_escrow));
    assert!(
        manifest
            .citizens
            .iter()
            .all(|entry| entry.account_id != manifest.citizenship_escrow_account)
    );
    assert_eq!(
        fs::read_dir(&citizen_dir).unwrap().count(),
        1 + 2 * manifest.citizens.len(),
        "only the manifest and each citizen's key and client config"
    );
    for entry in &manifest.citizens {
        for file in
            std::iter::once(&entry.private_key_file).chain(entry.client_config_file.as_ref())
        {
            let metadata = fs::metadata(citizen_dir.join(file)).unwrap();
            assert_eq!(metadata.mode() & 0o777, 0o600, "{file}");
        }
        let key: iroha_crypto::PrivateKey =
            fs::read_to_string(citizen_dir.join(&entry.private_key_file))
                .unwrap()
                .trim_end()
                .parse()
                .unwrap();
        let public: iroha_crypto::PublicKey = entry.public_key.parse().unwrap();
        assert_eq!(iroha_crypto::PublicKey::from(key), public);
        assert_eq!(entry.account_id, AccountId::new(public).to_string());
    }
    // Re-signing publishes the new identity; every citizen config then loads as that citizen.
    let network_id = iroha::data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"seated genesis")),
    );
    fs::write(
        localnet.join(GENESIS_EXPECTED_HASH_FILE),
        format!("{network_id}\n"),
    )
    .unwrap();
    for entry in &manifest.citizens {
        let path = citizen_dir.join(entry.client_config_file.as_ref().expect("client config"));
        let config = iroha::config::Config::load_file(&path)
            .unwrap_or_else(|error| panic!("citizen config {}: {error:?}", path.display()));
        assert_eq!(config.network_id, network_id);
        assert_eq!(config.key_pair.public_key().to_string(), entry.public_key);
    }

    let seated: iroha_genesis::RawGenesisTransaction =
        json::from_slice(&fs::read(localnet.join("genesis.json")).unwrap()).unwrap();
    let [first, second, sccp] = &seated.transactions()[genesis.transactions().len()..] else {
        panic!("expected two seating batches and the missing SCCP initializer");
    };
    assert_eq!(
        registered_account(&first.instructions()[0]),
        Some(fresh_escrow.clone())
    );
    assert!(
        second
            .instructions()
            .last()
            .unwrap()
            .as_any()
            .is::<GrantBox>()
    );
    assert_eq!(sccp.instructions().len(), 1);
    assert!(sccp.instructions()[0].as_any().is::<InitializeSccpV1>());
    for (instructions, citizens) in [
        (&first.instructions()[1..], &manifest.citizens[..8]),
        (
            &second.instructions()[..second.instructions().len() - 1],
            &manifest.citizens[8..],
        ),
    ] {
        assert_eq!(instructions.len(), citizens.len() * 3);
        for (group, citizen) in instructions.chunks_exact(3).zip(citizens) {
            let owner = parse_account(&citizen.account_id, "citizen").unwrap();
            assert_eq!(registered_account(&group[0]), Some(owner.clone()));
            let Some(iroha::data_model::isi::MintBox::Asset(mint)) =
                group[1]
                    .as_any()
                    .downcast_ref::<iroha::data_model::isi::MintBox>()
            else {
                panic!("expected citizen funding before bond registration");
            };
            assert_eq!(mint.destination().account(), &owner);
            assert_eq!(
                group[2]
                    .as_any()
                    .downcast_ref::<RegisterCitizen>()
                    .unwrap()
                    .owner,
                owner
            );
        }
    }
    let census = require_seated_localnet(&localnet, &seated).unwrap();
    assert_eq!(census.eligible.len(), 16);
    assert!(census.registered_accounts.contains(&fresh_escrow));
    assert!(
        !census.registered_accounts.contains(&escrow),
        "the published escrow is not registered by the seating"
    );
    assert_eq!(
        seated
            .instructions()
            .filter_map(|instruction| instruction.as_any().downcast_ref::<GrantBox>())
            .count(),
        1
    );
    let mut expected = genesis.effective_parameters().unwrap();
    for parameter in parliament_parameters(expected.sumeragi().block_cadence_ms().get()).unwrap() {
        expected.set_parameter(Parameter::Custom(parameter));
    }
    expected.set_parameter(Parameter::Custom(
        sccp_operator::custom_parameter(&proposer).unwrap(),
    ));
    expected.set_parameter(Parameter::Custom(sccp_foundation()));
    assert_eq!(seated.effective_parameters().unwrap(), expected);
    assert_eq!(
        seated
            .instructions()
            .filter(|i| i.as_any().is::<InitializeSccpV1>())
            .count(),
        1
    );
    let profile = localnet_seating_profile(&localnet).unwrap();
    assert!(failed(&profile, Some(16)).is_empty());
    for index in 0..2 {
        let peer: toml::Table = toml::from_str(
            &fs::read_to_string(localnet.join(format!("peer{index}.toml"))).unwrap(),
        )
        .unwrap();
        assert_eq!(
            peer["gov"]["citizenship_escrow_account"].as_str(),
            Some(manifest.citizenship_escrow_account.as_str())
        );
        // The voting rules and the ballot custody stay as Kagami rendered them.
        assert_eq!(
            peer["gov"]
                .as_table()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            GOV_SEATING_KEYS
                .into_iter()
                .chain([CITIZENSHIP_ESCROW_KEY])
                .collect::<BTreeSet<_>>()
        );
        assert_eq!(
            peer["torii"]["faucet"]["pow_adaptive_max_extra_bits"].as_integer(),
            Some(8)
        );
        assert_eq!(
            peer["torii"]["faucet"]["pow_max_anchor_age_blocks"].as_integer(),
            Some(6)
        );
        assert_eq!(
            fs::metadata(localnet.join(format!("peer{index}.toml")))
                .unwrap()
                .mode()
                & 0o777,
            0o600
        );
    }

    // A seated network is never seated twice.
    let error = SeatParliament {
        citizen_dir: Some(directory.path().join("again")),
        ..args
    }
    .run_with_writer(&mut Vec::new())
    .unwrap_err()
    .to_string();
    assert!(error.contains("already registers citizens"), "{error}");

    // Validators pointed back at the published escrow are refused by the reset tooling.
    for index in 0..2 {
        let path = localnet.join(format!("peer{index}.toml"));
        let mut peer: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        set_citizenship_escrow(&mut peer, &published_escrow).unwrap();
        fs::write(&path, toml::to_string(&peer).unwrap()).unwrap();
    }
    let error = format!(
        "{:#}",
        require_seated_localnet(&localnet, &seated).unwrap_err()
    );
    assert!(error.contains("citizenship_escrow_is_custodial"), "{error}");
}

/// Generate the network that a TAIRA reset seats, with four validators.
#[cfg(unix)]
fn canonical_network(directory: &Path) -> PathBuf {
    canonical_network_voting_with(directory, Algorithm::BlsNormal)
}

#[cfg(unix)]
fn canonical_network_voting_with(directory: &Path, algorithm: Algorithm) -> PathBuf {
    use iroha_deploy::sora_network::{
        FaucetSigner, NetworkOptions, SoraProfile, generate_network_with_validators,
    };

    let root = iroha_fs::PrivateDirectory::open_or_create(directory.join("private")).unwrap();
    let network = root.path().join("network");
    generate_network_with_validators(
        &NetworkOptions {
            sora_profile: SoraProfile::Nexus,
            peers: std::num::NonZeroU16::new(4).unwrap(),
            seed: Some("taira-seating-budget".into()),
            bind_host: "127.0.0.1".into(),
            public_host: "127.0.0.1".into(),
            base_api_port: 28880,
            base_p2p_port: 21337,
            out_dir: network.clone(),
            block_cadence_ms: None,
        },
        &mut std::io::BufWriter::new(Vec::new()),
        Some(TAIRA_CHAIN_ID),
        None,
        FaucetSigner::NetworkDefault,
        None,
        None,
        algorithm,
    )
    .unwrap();
    network
}

/// The founding of Taira with ML-DSA-65 votes, from the generator to the executed genesis.
#[cfg(unix)]
#[test]
fn ml_dsa_validators_are_seated_with_the_sccp_keys_of_their_own_folders() {
    use iroha_config::{base::toml::TomlSource, parameters::actual};
    use iroha_data_model::{
        parameter::sccp_outbound_seats,
        sumeragi_finality::{authenticated_genesis, xmss_parameter_v1},
    };

    let temp = tempfile::tempdir().unwrap();
    let network = canonical_network_voting_with(temp.path(), Algorithm::MlDsa);
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let genesis = network.join("genesis.json");
    let original = fs::read(&genesis).unwrap();
    let operator = KeyPair::try_from_seed(vec![93; 32], Algorithm::MlDsa).unwrap();
    let seat = || {
        SeatParliament {
            localnet_dir: network.clone(),
            citizens: DEFAULT_GENESIS_CITIZENS,
            fee_float: DEFAULT_FEE_FLOAT_XOR.parse().unwrap(),
            sccp_proposer_public_key: None,
            sccp_operator_public_key: Some(operator.public_key().clone()),
            sccp_testnets: true,
            private_payments: true,
            application_polls: Some(ApplicationPolls::MlDsa65),
            sccp_token_registration: true,
            citizen_referenda: false,
            escrow_court_public_key: None,
            fhe_governor_public_key: None,
            citizen_dir: None,
        }
        .run_with_writer(&mut Vec::new())
    };
    let refused = |reason: &str| {
        let error = format!("{:#}", seat().unwrap_err());
        assert!(error.contains(reason), "{error}");
        assert_eq!(fs::read(&genesis).unwrap(), original);
        assert!(!network.join(CITIZEN_DIRECTORY).exists());
    };
    refused("peer0.toml` names no sumeragi.sccp_outbound_dir");

    // The founding moves each folder to its lasting place and names it there.
    let lasting = network.parent().unwrap().join("outbound");
    iroha_fs::PrivateDirectory::open_or_create(&lasting).unwrap();
    let folder = |index: u8| lasting.join(format!("validator-{index}"));
    for index in 0..4 {
        fs::rename(
            network.join(format!("runtime/peer{index}/sccp-outbound")),
            folder(index),
        )
        .unwrap();
        let config = network.join(format!("peer{index}.toml"));
        let text = fs::read_to_string(&config).unwrap();
        let setting = format!("[sumeragi]\nsccp_outbound_dir = {:?}\n", folder(index));
        assert_eq!(text.matches("[sumeragi]\n").count(), 1);
        fs::write(&config, text.replace("[sumeragi]\n", &setting)).unwrap();
    }
    // Two folders in each other's place: refused before any file changes.
    let swap = || {
        let spare = lasting.join("spare");
        fs::rename(folder(0), &spare).unwrap();
        fs::rename(folder(1), folder(0)).unwrap();
        fs::rename(&spare, folder(1)).unwrap();
    };
    swap();
    refused("of validator 0");
    swap();
    seat().unwrap();

    let seated = iroha_genesis::RawGenesisTransaction::from_path(&genesis).unwrap();
    let source = TomlSource::from_file(network.join("peer0.toml")).unwrap();
    let config = actual::Root::from_toml_source(source).unwrap();
    let key = fs::read_to_string(network.join("genesis.private_key")).unwrap();
    let key = KeyPair::from_private_key(key.trim().parse().unwrap()).unwrap();
    let sign = |genesis| {
        iroha_deploy::genesis::staging::bind_and_sign_staged_sumeragi_context(
            genesis,
            &key,
            Some(&config),
            Some(iroha_core::da::proof_policy_bundle(
                &config.nexus.lane_config,
            )),
            iroha_core::state::default_genesis_confidential_policy_hash(),
            None,
        )
    };
    // Strict polls need the one-time keys of the four validators in the same genesis.
    let error = format!("{:#}", sign(seated.clone()).err().unwrap());
    assert!(error.contains("the signed XMSS roster"), "{error}");
    // `kagami genesis sign --xmss-roster` adds the enrolled public keys in this way.
    let keys = [[1; 40], [2; 40], [3; 40], [4; 40]];
    let (discriminant, mode) = (seated.chain_discriminant(), seated.consensus_mode());
    let enrolled = seated
        .into_builder()
        .append_parameter(Parameter::Custom(xmss_parameter_v1(&keys).unwrap()))
        .build_raw()
        .unwrap()
        .with_chain_discriminant(discriminant)
        .with_consensus_mode(mode)
        .with_consensus_meta()
        .unwrap();
    let (_, block) = sign(enrolled).expect("core executes the seated genesis");
    let authenticated = authenticated_genesis(&block.0).unwrap();
    let roster = authenticated.xmss_roster().unwrap().clone();
    let (epoch, _) = authenticated.into_parts();
    assert_eq!(roster.for_epoch(&epoch), Some(keys.as_slice()));
    // The signed order: the seats, then SCCP, each once.
    let signed = block
        .0
        .external_transactions()
        .filter_map(|transaction| match transaction.instructions() {
            iroha_data_model::transaction::Executable::Instructions(batch) => Some(batch),
            _ => None,
        })
        .flatten()
        .filter_map(|instruction| {
            let isi = instruction.as_any();
            if isi.is::<InitializeSccpV1>() {
                return Some("initialization");
            }
            let set = isi.downcast_ref::<iroha_data_model::isi::SetParameter>()?;
            matches!(set.inner(), Parameter::Custom(custom) if custom.id() == sccp_outbound_seats::parameter_id())
                .then_some("seats")
        })
        .collect::<Vec<_>>();
    assert_eq!(signed, ["seats", "initialization"]);
}

#[cfg(unix)]
#[test]
fn seat_parliament_fits_canonical_genesis_and_refuses_overflow_before_publication() {
    use iroha_data_model::parameter::FastpqSourcePolicyV1;

    let temp = tempfile::tempdir().unwrap();
    let network = canonical_network(temp.path());
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let genesis = network.join("genesis.json");
    let original = fs::read(&genesis).unwrap();
    let peer = fs::read(network.join("peer0.toml")).unwrap();
    let operator_key = KeyPair::try_from_seed(vec![93; 32], Algorithm::Ed25519).unwrap();
    let operator = AccountId::new(operator_key.public_key().clone());
    let seat = |citizens| {
        SeatParliament {
            localnet_dir: network.clone(),
            citizens,
            fee_float: DEFAULT_FEE_FLOAT_XOR.parse().unwrap(),
            sccp_proposer_public_key: None,
            sccp_operator_public_key: Some(operator_key.public_key().clone()),
            sccp_testnets: false,
            private_payments: false,
            application_polls: None,
            sccp_token_registration: false,
            citizen_referenda: false,
            escrow_court_public_key: None,
            fhe_governor_public_key: None,
            citizen_dir: None,
        }
        .run_with_writer(&mut Vec::new())
    };
    let error = seat(DEFAULT_GENESIS_CITIZENS + 1).unwrap_err();
    assert!(format!("{error:#}").contains("exceeding the FASTPQ bootstrap limit"));
    assert_eq!(fs::read(&genesis).unwrap(), original);
    assert_eq!(fs::read(network.join("peer0.toml")).unwrap(), peer);
    assert!(!network.join(CITIZEN_DIRECTORY).exists());

    seat(DEFAULT_GENESIS_CITIZENS).unwrap();
    let before: iroha_genesis::RawGenesisTransaction = json::from_slice(&original).unwrap();
    let after = iroha_genesis::RawGenesisTransaction::from_path(&genesis).unwrap();
    assert_eq!(before.transactions().len(), 7);
    assert_eq!(after.transactions().len(), 9);
    // Seating the operator changes the structured parameters and no generated instruction.
    let apart_from_parameters = |transaction: &iroha_genesis::RawGenesisTx| {
        let mut value = json::to_value(transaction).unwrap();
        value.as_object_mut().unwrap().remove("parameters");
        value
    };
    for (original, retained) in before.transactions().iter().zip(after.transactions()) {
        assert_eq!(
            apart_from_parameters(original),
            apart_from_parameters(retained)
        );
    }
    for batch in &after.transactions()[7..] {
        let deltas = batch
            .instructions()
            .iter()
            .filter(|instruction| {
                let isi = instruction.as_any();
                isi.is::<iroha::data_model::isi::MintBox>() || isi.is::<RegisterCitizen>()
            })
            .count();
        assert_eq!(
            u32::try_from(deltas).unwrap(),
            FastpqSourcePolicyV1::bootstrap().intrinsic.max_deltas
        );
    }
    assert_eq!(
        u32::try_from(after.clone().parse().unwrap().len()).unwrap(),
        FastpqSourcePolicyV1::BOOTSTRAP_NETWORK_INPUTS
    );
    // The owner-held operator is a new, unfunded account that genesis itself selects.
    let holds_operator = |genesis: &iroha_genesis::RawGenesisTransaction| {
        genesis
            .instructions()
            .filter(|i| registered_account(i).as_ref() == Some(&operator))
            .count()
    };
    assert_eq!(holds_operator(&before), 0);
    assert_eq!(holds_operator(&after), 1);
    let parameters = after.effective_parameters().unwrap();
    let selected = &parameters.custom()[sccp_operator::parameter_id()];
    assert_eq!(sccp_operator::account_id(selected).unwrap(), operator);
    let foundation = sccp_foundation();
    assert_eq!(parameters.custom()[foundation.id()], foundation);
}

/// Holders of exactly the FHE scope that seating grants. Any other FHE grant fails the test.
fn fhe_governance_grants(genesis: &iroha_genesis::RawGenesisTransaction) -> Vec<AccountId> {
    let expected = fhe_governance_permission();
    genesis
        .instructions()
        .filter_map(
            |instruction| match instruction.as_any().downcast_ref::<GrantBox>() {
                Some(GrantBox::Permission(grant)) if grant.object.name() == expected.name() => {
                    assert_eq!(grant.object, expected);
                    Some(grant.destination.clone())
                }
                _ => None,
            },
        )
        .collect()
}

#[test]
fn one_account_can_hold_the_court_and_the_fhe_policy() {
    let both = account(94);
    let instructions = civic_genesis_instructions(None, Some(&both), Some(&both), |_| false);
    assert_eq!(
        instructions
            .iter()
            .filter_map(registered_account)
            .collect::<Vec<_>>(),
        [both.clone()],
        "genesis must register an account once"
    );
    assert_eq!(instructions.len(), 3);
    let known = civic_genesis_instructions(None, None, Some(&both), |id| *id == both);
    assert_eq!(
        known.len(),
        1,
        "a registered account only receives the grant"
    );
    assert!(civic_genesis_instructions(None, None, None, |_| false).is_empty());
}

/// Every optional feature at once, on the genesis that a TAIRA reset seats. The bootstrap limits
/// allow eleven signed transactions, so nothing here may add one.
#[cfg(unix)]
#[test]
fn seat_parliament_founds_referenda_and_a_court_within_the_canonical_genesis() {
    use iroha_data_model::parameter::FastpqSourcePolicyV1;

    let temp = tempfile::tempdir().unwrap();
    let network = canonical_network(temp.path());
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let genesis = network.join("genesis.json");
    let before = iroha_genesis::RawGenesisTransaction::from_path(&genesis).unwrap();
    let key = |seed: u8| KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap();
    let mut output = Vec::new();
    SeatParliament {
        localnet_dir: network.clone(),
        citizens: DEFAULT_GENESIS_CITIZENS,
        fee_float: DEFAULT_FEE_FLOAT_XOR.parse().unwrap(),
        sccp_proposer_public_key: None,
        sccp_operator_public_key: Some(key(93).public_key().clone()),
        sccp_testnets: false,
        private_payments: false,
        application_polls: None,
        sccp_token_registration: false,
        citizen_referenda: true,
        escrow_court_public_key: Some(key(94).public_key().clone()),
        fhe_governor_public_key: Some(key(95).public_key().clone()),
        citizen_dir: None,
    }
    .run_with_writer(&mut output)
    .unwrap();

    let after = iroha_genesis::RawGenesisTransaction::from_path(&genesis).unwrap();
    assert_eq!(
        after.transactions().len(),
        before.transactions().len() + 2,
        "only the two batches of citizens"
    );
    assert_eq!(
        u32::try_from(after.clone().parse().unwrap().len()).unwrap(),
        FastpqSourcePolicyV1::BOOTSTRAP_NETWORK_INPUTS
    );
    let mut expected = before.effective_parameters().unwrap();
    for parameter in parliament_parameters(expected.sumeragi().block_cadence_ms().get()).unwrap() {
        expected.set_parameter(Parameter::Custom(parameter));
    }
    for parameter in [
        sccp_operator::custom_parameter(&account(93)).unwrap(),
        combined_foundation(),
    ] {
        expected.set_parameter(Parameter::Custom(parameter));
    }
    assert_eq!(after.effective_parameters().unwrap(), expected);

    // Two fresh accounts for ballot stakes, in every validator config and in genesis.
    let report: Value = json::from_slice(&output).unwrap();
    let custody = [
        BALLOT_ESCROW_KEY,
        SLASH_RECEIVER_KEY,
        CITIZENSHIP_ESCROW_KEY,
    ]
    .map(|key| report[key].as_str().unwrap().to_owned());
    assert_eq!(custody.iter().collect::<BTreeSet<_>>().len(), 3);
    let canonical_table: toml::Table = toml::from_str(CANONICAL_TAIRA_PROFILE).unwrap();
    for path in peer_configs(&network).unwrap() {
        let peer: toml::Table = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        for (key, literal) in [
            BALLOT_ESCROW_KEY,
            SLASH_RECEIVER_KEY,
            CITIZENSHIP_ESCROW_KEY,
        ]
        .iter()
        .zip(&custody)
        {
            assert_eq!(peer["gov"][*key].as_str(), Some(literal.as_str()));
        }
        for key in REFERENDUM_SEATING_KEYS {
            assert_eq!(peer["gov"][key], canonical_table["gov"][key], "{key}");
        }
    }
    let first = &after.transactions()[before.transactions().len()];
    let registered = first
        .instructions()
        .iter()
        .filter_map(registered_account)
        .collect::<Vec<_>>();
    for literal in &custody {
        let account = parse_account(literal, "custody").unwrap();
        assert!(!published_accounts().contains(&account));
        assert_eq!(registered.iter().filter(|id| **id == account).count(), 1);
    }

    // One court member, who gets a permission and no funds.
    let court = account(94);
    assert_eq!(
        report["escrow_court"].as_str(),
        Some(court.to_string().as_str())
    );
    assert_eq!(registered.iter().filter(|id| **id == court).count(), 1);
    let appointment = iroha::data_model::permission::Permission::from(CanResolveEscrowDispute);
    let grants = after
        .instructions()
        .filter_map(
            |instruction| match instruction.as_any().downcast_ref::<GrantBox>() {
                Some(GrantBox::Permission(grant)) if grant.object == appointment => {
                    Some(grant.destination.clone())
                }
                _ => None,
            },
        )
        .collect::<Vec<_>>();
    assert_eq!(grants, [court]);

    // One FHE governor for one service and policy, also without funds.
    let governor = account(95);
    assert_eq!(
        report["fhe_governor"].as_str(),
        Some(governor.to_string().as_str())
    );
    assert_eq!(report["fhe_service"].as_str(), Some(FHE_CHECK_SERVICE));
    assert_eq!(report["fhe_policy"].as_str(), Some(FHE_CHECK_POLICY));
    assert_eq!(registered.iter().filter(|id| **id == governor).count(), 1);
    assert_eq!(fhe_governance_grants(&after), [governor]);
    assert_eq!(
        report["founding_recipe"].as_str(),
        Some("runtime_sccp_citizen_referenda_foundation_v1")
    );

    // Other tools read the citizen manifest, so it has no new field.
    let manifest: CitizenManifestV1 = json::from_slice(
        &fs::read(network.join(CITIZEN_DIRECTORY).join(CITIZEN_MANIFEST_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest.citizens.len(), 16);
    require_seated_localnet(&network, &after).unwrap();
}

#[test]
fn taira_windows_and_capacity_follow_the_generated_genesis_cadence() {
    for (cadence, attempts, per_block) in [(1_000, 4, 3), (4_000, 3, 7), (5_000, 2, 7)] {
        let [ballot, lifecycle, runtime] = parliament_parameters(cadence).unwrap();
        let ballot = ParliamentBallotParametersV1::from_custom_parameter(&ballot).unwrap();
        let lifecycle = ParliamentLifecycleParametersV1::from_custom_parameter(&lifecycle).unwrap();
        let runtime = RuntimeUpgradePolicyV1::from_custom_parameter(&runtime).unwrap();
        assert_eq!(
            ballot.validate(cadence).unwrap().ballots_per_block,
            per_block
        );
        assert_eq!(ballot.max_nonterminal_attempts, attempts);
        assert_eq!(ballot.vote_notice_ms, 60_000);
        assert_eq!(ballot.casting_window_ms, 1_800_000);
        assert_eq!(lifecycle.lifecycle.public_finding_window_ms, 1_800_000);
        assert_eq!(lifecycle.lifecycle.enactment_delay_ms, 0);
        for notice in [runtime.activation, runtime.disable] {
            assert_eq!(notice.ms, 1_800_000);
            assert_eq!(notice.blocks, 1);
            assert_eq!(notice.approval_cushion_ms, 0);
        }
    }
    assert!(parliament_parameters(20_000).is_err());
}

#[test]
fn plain_seating_commits_timing_without_selecting_a_founding_recipe() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let manifest = generated_genesis(Vec::new());
    let mut doc = json::to_value(&manifest).unwrap();
    assert_eq!(
        seat_genesis_parameters(&manifest, &mut doc, None, FoundingNeeds::default()).unwrap(),
        None
    );
    let seated: iroha_genesis::RawGenesisTransaction =
        json::value::from_value(doc.clone()).unwrap();
    let mut expected = manifest.effective_parameters().unwrap();
    for parameter in parliament_parameters(expected.sumeragi().block_cadence_ms().get()).unwrap() {
        expected.set_parameter(Parameter::Custom(parameter));
    }
    assert_eq!(seated.effective_parameters().unwrap(), expected);
    let unchanged = doc.clone();
    seat_genesis_parameters(&seated, &mut doc, None, FoundingNeeds::default()).unwrap();
    assert_eq!(doc, unchanged);
}

#[test]
fn a_seating_selects_one_founding_recipe_for_what_the_network_needs() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let generated = json::to_value(&generated_genesis(Vec::new())).unwrap();
    let parse = |document: &Value| -> iroha_genesis::RawGenesisTransaction {
        json::value::from_value(document.clone()).unwrap()
    };
    // The later testnet routes, citizen referenda, private payments, polls and the token
    // registration.
    type Needs = (bool, bool, bool, Option<ApplicationPolls>, bool);
    const STANDARD: Option<ApplicationPolls> = Some(ApplicationPolls::Standard);
    const STRICT: Option<ApplicationPolls> = Some(ApplicationPolls::MlDsa65);
    let seat = |document: &Value, operator: Option<AccountId>, needs: Needs| {
        let mut seated = document.clone();
        seat_genesis_parameters(
            &parse(document),
            &mut seated,
            operator,
            FoundingNeeds {
                testnets: needs.0,
                referenda: needs.1,
                payments: needs.2,
                polls: needs.3,
                tokens: needs.4,
            },
        )
        .map(|_| seated)
    };
    let recipes = [
        sccp_foundation(),
        iroha_core::runtime::catalog::citizen_referenda_genesis_parameter_v1().unwrap(),
        combined_foundation(),
        iroha_core::runtime::catalog::sccp_testnets_genesis_parameter_v1().unwrap(),
        iroha_core::runtime::catalog::sccp_testnets_citizen_referenda_genesis_parameter_v1()
            .unwrap(),
        iroha_core::runtime::catalog::sccp_testnets_private_payments_genesis_parameter_v1()
            .unwrap(),
        iroha_core::runtime::catalog::sccp_testnets_private_payments_polls_genesis_parameter_v1()
            .unwrap(),
        iroha_core::runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
            .unwrap(),
        iroha_core::runtime::catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1()
            .unwrap(),
    ];
    let operator = account(91);
    // The last value is a need that the same genesis cannot serve as well.
    for (requested, needs, selected, other_need) in [
        (
            Some(&operator),
            (false, false, false, None, false),
            0,
            (false, true, false, None, false),
        ),
        (
            None,
            (false, true, false, None, false),
            1,
            (false, true, false, None, false),
        ),
        (
            Some(&operator),
            (false, true, false, None, false),
            2,
            (false, false, false, None, false),
        ),
        (
            Some(&operator),
            (true, false, false, None, false),
            3,
            (true, false, true, None, false),
        ),
        (
            Some(&operator),
            (true, true, false, None, false),
            4,
            (true, false, false, None, false),
        ),
        (
            Some(&operator),
            (true, false, true, None, false),
            5,
            (true, false, false, None, false),
        ),
        (
            Some(&operator),
            (true, false, true, STANDARD, false),
            6,
            (true, false, true, STANDARD, true),
        ),
        (
            Some(&operator),
            (true, false, true, STANDARD, true),
            7,
            (true, false, true, STANDARD, false),
        ),
        (
            Some(&operator),
            (true, false, true, STRICT, true),
            8,
            (true, false, true, STANDARD, true),
        ),
    ] {
        let seated = seat(&generated, requested.cloned(), needs).unwrap();
        let parameters = parse(&seated).effective_parameters().unwrap();
        for (index, recipe) in recipes.iter().enumerate() {
            assert_eq!(
                parameters.custom().get(recipe.id()),
                (index == selected).then_some(recipe)
            );
        }
        assert_eq!(founds_citizen_referenda(&parameters).unwrap(), needs.1);
        let again = seat(&seated, requested.cloned(), needs).unwrap();
        assert_eq!(again, seated);
        let error = seat(&seated, Some(operator.clone()), other_need)
            .unwrap_err()
            .to_string();
        assert!(error.contains("only one founding recipe"), "{error}");
        let present = recipes[selected].id().to_string();
        assert!(
            error.contains(&format!("already selects {present},")),
            "{error}"
        );
    }
}

#[cfg(unix)]
#[test]
fn seat_parliament_refuses_an_office_or_a_voting_asset_that_cannot_work() {
    use std::os::unix::fs::PermissionsExt as _;

    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let directory = tempfile::tempdir().unwrap();
    let localnet = directory.path().join("network");
    fs::create_dir(&localnet).unwrap();
    fs::set_permissions(&localnet, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(localnet.join("peer0.toml"), "[gov]\n").unwrap();
    let write_genesis = |spec: NumericSpec| {
        let genesis = generated_genesis(vec![
            Register::domain(Domain::new(
                DomainId::parse_fully_qualified("universal.universal").unwrap(),
            ))
            .into(),
            Register::asset_definition(AssetDefinition::new(
                AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap(),
                "XOR",
                spec,
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
        ]);
        fs::write(
            localnet.join("genesis.json"),
            json::to_json_pretty(&genesis).unwrap(),
        )
        .unwrap();
    };
    let refusal = |citizen_referenda,
                   court: Option<iroha_crypto::PublicKey>,
                   fhe_governor: Option<iroha_crypto::PublicKey>| {
        let genesis = fs::read(localnet.join("genesis.json")).unwrap();
        let error = SeatParliament {
            localnet_dir: localnet.clone(),
            citizens: DEFAULT_GENESIS_CITIZENS,
            fee_float: Quantity::from(1_000_u32),
            sccp_proposer_public_key: None,
            sccp_operator_public_key: None,
            sccp_testnets: false,
            private_payments: false,
            application_polls: None,
            sccp_token_registration: false,
            citizen_referenda,
            escrow_court_public_key: court,
            fhe_governor_public_key: fhe_governor,
            citizen_dir: None,
        }
        .run_with_writer(&mut Vec::new())
        .unwrap_err();
        assert_eq!(fs::read(localnet.join("genesis.json")).unwrap(), genesis);
        assert_eq!(fs::read(localnet.join("peer0.toml")).unwrap(), b"[gov]\n");
        assert!(!localnet.join(CITIZEN_DIRECTORY).exists());
        format!("{error:#}")
    };

    // Conviction counts whole units of a fixed scale, so creation would always fail.
    write_genesis(NumericSpec::unconstrained());
    let error = refusal(true, None, None);
    assert!(error.contains("no fixed decimal scale"), "{error}");
    write_genesis(NumericSpec::fractional(9));
    let published: iroha_crypto::PublicKey = PUBLISHED_SAMPLE_PUBLIC_KEYS[0].parse().unwrap();
    let error = refusal(false, Some(published.clone()), None);
    assert!(error.contains("anyone could rule on disputes"), "{error}");
    let error = refusal(false, None, Some(published));
    assert!(
        error.contains("replace or revoke the FHE policy"),
        "{error}"
    );
}

/// The check that the reset tooling repeats on the signed network.
#[test]
fn a_genesis_with_referenda_needs_custody_that_no_published_key_controls() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let xor = AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap();
    let with_referenda = |instructions: Vec<InstructionBox>| {
        let manifest = generated_genesis(instructions);
        let mut document = json::to_value(&manifest).unwrap();
        seat_genesis_parameters(
            &manifest,
            &mut document,
            None,
            FoundingNeeds {
                referenda: true,
                ..FoundingNeeds::default()
            },
        )
        .unwrap();
        json::value::from_value::<iroha_genesis::RawGenesisTransaction>(document).unwrap()
    };
    let asset: InstructionBox = Register::asset_definition(AssetDefinition::new(
        xor,
        "XOR",
        NumericSpec::fractional(9),
        AssetBalancePolicy::Global,
        None,
    ))
    .into();
    let custody = fixture_ballot_custody();
    let mut complete = vec![asset.clone()];
    complete.extend(civic_genesis_instructions(
        Some(&custody),
        None,
        None,
        |_| false,
    ));
    let prepared = SeatingProfile::from_toml(&referendum_seating_config_toml()).unwrap();
    let default = SeatingProfile::from_toml(&canonical_seating_config_toml()).unwrap();
    require_referendum_founding(&prepared, &with_referenda(complete.clone())).unwrap();
    // A network without referenda keeps its profile.
    require_referendum_founding(&default, &generated_genesis(vec![asset.clone()])).unwrap();

    let refusal = |profile: &SeatingProfile, instructions| {
        require_referendum_founding(profile, &with_referenda(instructions))
            .unwrap_err()
            .to_string()
    };
    let error = refusal(&default, complete);
    for requirement in ["ballot_escrow_is_custodial", "slash_receiver_is_custodial"] {
        assert!(error.contains(requirement), "{requirement}: {error}");
    }
    let error = refusal(&prepared, vec![asset]);
    for role in ["ballot escrow", "slash receiver"] {
        assert!(
            error.contains(&format!("genesis does not register the {role}")),
            "{role}: {error}"
        );
    }
    let error = refusal(
        &prepared,
        civic_genesis_instructions(Some(&custody), None, None, |_| false),
    );
    assert!(
        error.contains("does not register the voting asset"),
        "{error}"
    );
    let mut silent = prepared.clone();
    silent.plain_voting_enabled = false;
    let error = refusal(&silent, Vec::new());
    assert!(error.contains("plain_voting_enabled=false"), "{error}");
}

#[test]
fn seated_genesis_must_register_the_configured_escrow() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let asset = AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap();
    let citizens = (1..=16).map(account).collect::<Vec<_>>();
    let bond = Quantity::from(1_000_000_u32);
    let profile = SeatingProfile::from_toml(&canonical_seating_config_toml()).unwrap();
    let unregistered =
        citizen_genesis_instructions(&citizens, &asset, &bond, &Quantity::from(0_u32), None, None)
            .unwrap();
    let error = require_seated_genesis(&profile, &unregistered)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("does not register the citizenship escrow"),
        "{error}"
    );
    let registered = citizen_genesis_instructions(
        &citizens,
        &asset,
        &bond,
        &Quantity::from(0_u32),
        Some(&fixture_citizenship_escrow()),
        None,
    )
    .unwrap();
    let census = require_seated_genesis(&profile, &registered).unwrap();
    assert_eq!(census.eligible.len(), 16);
}

#[cfg(unix)]
#[test]
fn seat_parliament_refuses_unseatable_requests() {
    use std::os::unix::fs::PermissionsExt as _;

    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let directory = tempfile::tempdir().unwrap();
    let localnet = directory.path().join("network");
    fs::create_dir(&localnet).unwrap();
    fs::set_permissions(&localnet, fs::Permissions::from_mode(0o700)).unwrap();
    let genesis = generated_genesis(Vec::new());
    fs::write(
        localnet.join("genesis.json"),
        json::to_json_pretty(&genesis).unwrap(),
    )
    .unwrap();
    fs::write(localnet.join("peer0.toml"), "[gov]\n").unwrap();
    let seat = |citizens: u32| SeatParliament {
        localnet_dir: localnet.clone(),
        citizens,
        fee_float: Quantity::from(1_000_u32),
        sccp_proposer_public_key: None,
        sccp_operator_public_key: None,
        sccp_testnets: false,
        private_payments: false,
        application_polls: None,
        sccp_token_registration: false,
        citizen_referenda: false,
        escrow_court_public_key: None,
        fhe_governor_public_key: None,
        citizen_dir: None,
    };
    let error = format!(
        "{:#}",
        seat(8).run_with_writer(&mut Vec::new()).unwrap_err()
    );
    assert!(error.contains("citizens_cover_bodies"), "{error}");
    let error = format!(
        "{:#}",
        seat(16).run_with_writer(&mut Vec::new()).unwrap_err()
    );
    assert!(
        error.contains("does not register the citizenship asset"),
        "{error}"
    );
    assert!(!localnet.join(CITIZEN_DIRECTORY).exists());
    fs::set_permissions(&localnet, fs::Permissions::from_mode(0o755)).unwrap();
    let error = format!(
        "{:#}",
        seat(16).run_with_writer(&mut Vec::new()).unwrap_err()
    );
    assert!(error.contains("owner-only"), "{error}");
}

#[derive(clap::Parser, Debug)]
struct TairaCli {
    #[command(subcommand)]
    command: crate::taira::Command,
}

#[test]
fn seat_parliament_and_doctor_flags_parse() {
    let parsed =
        TairaCli::try_parse_from(["taira", "seat-parliament", "--localnet-dir", "/n"]).unwrap();
    let crate::taira::Command::SeatParliament(seat) = parsed.command else {
        panic!("seat-parliament parses");
    };
    assert_eq!(seat.citizens, DEFAULT_GENESIS_CITIZENS);
    assert_eq!(seat.fee_float, Quantity::from(1_000_u32));
    assert!(
        seat.sccp_proposer_public_key.is_none(),
        "no SCCP proposer by default"
    );
    assert!(
        seat.sccp_operator_public_key.is_none(),
        "no SCCP test-network operator by default"
    );
    assert!(!seat.citizen_referenda, "no citizen referenda by default");
    assert!(!seat.private_payments, "no private payments by default");
    assert!(seat.application_polls.is_none());
    assert!(!seat.sccp_token_registration);
    assert!(
        seat.escrow_court_public_key.is_none(),
        "no escrow court by default"
    );
    assert!(
        seat.fhe_governor_public_key.is_none(),
        "no FHE governor by default"
    );
    assert!(seat.citizen_dir.is_none());
    for citizens in ["0", "257"] {
        assert!(
            TairaCli::try_parse_from([
                "taira",
                "seat-parliament",
                "--localnet-dir",
                "/n",
                "--citizens",
                citizens,
            ])
            .is_err(),
            "{citizens} citizens are out of range"
        );
    }
    let key = KeyPair::try_from_seed(vec![5; 32], Algorithm::Ed25519).unwrap();
    let parsed = TairaCli::try_parse_from([
        "taira",
        "seat-parliament",
        "--localnet-dir",
        "/n",
        "--sccp-proposer-public-key",
        &key.public_key().to_string(),
    ])
    .unwrap();
    let crate::taira::Command::SeatParliament(seat) = parsed.command else {
        panic!("seat-parliament parses");
    };
    assert_eq!(
        seat.sccp_proposer_public_key.as_ref(),
        Some(key.public_key())
    );
    let parsed = TairaCli::try_parse_from([
        "taira",
        "seat-parliament",
        "--localnet-dir",
        "/n",
        "--citizen-referenda",
        "--escrow-court-public-key",
        &key.public_key().to_string(),
        "--fhe-governor-public-key",
        &key.public_key().to_string(),
    ])
    .unwrap();
    let crate::taira::Command::SeatParliament(seat) = parsed.command else {
        panic!("seat-parliament parses");
    };
    assert!(seat.citizen_referenda);
    assert_eq!(
        seat.escrow_court_public_key.as_ref(),
        Some(key.public_key())
    );
    assert_eq!(
        seat.fhe_governor_public_key.as_ref(),
        Some(key.public_key())
    );
    let with_polls = |polls| {
        TairaCli::try_parse_from([
            "taira",
            "seat-parliament",
            "--localnet-dir",
            "/n",
            "--sccp-operator-public-key",
            &key.public_key().to_string(),
            "--sccp-testnets",
            "--private-payments",
            polls,
            "--sccp-token-registration",
        ])
    };
    for (option, expected) in [
        ("--application-polls", ApplicationPolls::Standard),
        ("--application-polls=standard", ApplicationPolls::Standard),
        ("--application-polls=ml-dsa-65", ApplicationPolls::MlDsa65),
    ] {
        let crate::taira::Command::SeatParliament(seat) = with_polls(option).unwrap().command
        else {
            panic!("seat-parliament parses");
        };
        assert!(seat.sccp_testnets && seat.private_payments && seat.sccp_token_registration);
        assert_eq!(seat.application_polls, Some(expected));
    }
    assert!(with_polls("--application-polls=other").is_err());
    for alone in ["--application-polls", "--sccp-token-registration"] {
        assert!(
            TairaCli::try_parse_from(["taira", "seat-parliament", "--localnet-dir", "/n", alone])
                .is_err()
        );
    }
    assert!(parse_public_key("not-a-key").is_err());
    // Citizens act through `iroha gov parliament`; the Taira group has no second copy.
    assert!(
        TairaCli::try_parse_from(["taira", "citizen", "respond-invitation"]).is_err(),
        "citizen transitions live under `iroha gov parliament`"
    );
    let parsed = TairaCli::try_parse_from(["taira", "doctor", "--parliament"]).unwrap();
    let crate::taira::Command::Doctor(doctor) = parsed.command else {
        panic!("doctor parses");
    };
    assert!(doctor.parliament);
}

#[test]
fn sccp_genesis_instruction_uses_the_taira_genesis_values_and_a_fresh_nonce() {
    use iroha::data_model::{isi::sccp::InitializeSccpV1, sccp::params::SccpParametersV1};
    assert!(sccp_genesis_instruction([0; 32]).is_err());
    let first = fresh_sccp_reset_nonce().expect("nonce");
    let second = fresh_sccp_reset_nonce().expect("nonce");
    assert_ne!(first, second);
    let instruction = sccp_genesis_instruction(first).expect("instruction");
    let initialize = instruction
        .as_any()
        .downcast_ref::<InitializeSccpV1>()
        .expect("InitializeSccpV1");
    assert_eq!(initialize.reset_nonce, first);
    assert_eq!(initialize.parameters, SccpParametersV1::taira_genesis());
}

/// The founding selection that lets an operator activate the routes it registers.
fn sccp_foundation() -> iroha_data_model::parameter::CustomParameter {
    iroha_core::runtime::catalog::sccp_genesis_parameter_v1().unwrap()
}

/// The founding selection of an operator's network whose citizens also hold referenda.
fn combined_foundation() -> iroha_data_model::parameter::CustomParameter {
    iroha_core::runtime::catalog::sccp_citizen_referenda_genesis_parameter_v1().unwrap()
}

#[test]
fn sccp_operator_seating_preserves_an_existing_genesis_selection() {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_CHAIN_DISCRIMINANT);
    let manifest = generated_genesis(vec![sccp_genesis_instruction([42; 32]).unwrap()]);
    let mut doc = json::to_value(&manifest).unwrap();
    let original = doc.clone();
    let operator = account(91);
    assert_eq!(
        seat_genesis_parameters(
            &manifest,
            &mut doc,
            Some(operator.clone()),
            FoundingNeeds::default()
        )
        .unwrap(),
        Some(operator.clone())
    );
    let seated: iroha_genesis::RawGenesisTransaction =
        json::value::from_value(doc.clone()).unwrap();
    let selected = seated.effective_parameters().unwrap();
    let foundation = sccp_foundation();
    assert_eq!(selected.custom()[foundation.id()], foundation);
    let with_operator = doc.clone();
    for request in [None, Some(operator.clone())] {
        assert_eq!(
            seat_genesis_parameters(&seated, &mut doc, request, FoundingNeeds::default()).unwrap(),
            Some(operator.clone())
        );
    }
    assert!(
        seat_genesis_parameters(
            &seated,
            &mut doc,
            Some(account(92)),
            FoundingNeeds::default()
        )
        .is_err()
    );
    assert_eq!(doc, with_operator);

    // An operator without the founding selection gains it. Another selection is refused.
    let manifest_with = |custom: iroha_data_model::parameter::CustomParameter| {
        let mut parameters = manifest.effective_parameters().unwrap();
        parameters.set_parameter(Parameter::Custom(custom));
        let mut doc = original.clone();
        *doc.get_mut("transactions")
            .and_then(Value::as_array_mut)
            .and_then(|transactions| {
                transactions
                    .iter_mut()
                    .find_map(|tx| tx.get_mut("parameters").filter(|v| !v.is_null()))
            })
            .unwrap() = json::to_value(&parameters).unwrap();
        let genesis: iroha_genesis::RawGenesisTransaction =
            json::value::from_value(doc.clone()).unwrap();
        (genesis, doc)
    };
    let (genesis, mut doc) = manifest_with(sccp_operator::custom_parameter(&operator).unwrap());
    assert_eq!(
        seat_genesis_parameters(&genesis, &mut doc, None, FoundingNeeds::default()).unwrap(),
        Some(operator.clone())
    );
    assert_eq!(doc, with_operator);
    let other = iroha_data_model::parameter::CustomParameter::new(
        foundation.id().clone(),
        iroha_primitives::json::Json::new("another selection"),
    );
    let (genesis, mut doc) = manifest_with(other);
    let unchanged = doc.clone();
    assert!(
        seat_genesis_parameters(&genesis, &mut doc, Some(operator), FoundingNeeds::default())
            .is_err()
    );
    assert_eq!(doc, unchanged);

    let (genesis, mut doc) = manifest_with(
        RuntimeUpgradePolicyV1::default()
            .to_custom_parameter()
            .unwrap(),
    );
    let unchanged = doc.clone();
    let error =
        seat_genesis_parameters(&genesis, &mut doc, None, FoundingNeeds::default()).unwrap_err();
    assert!(error.to_string().contains("runtime_upgrade_policy_v1"));
    assert_eq!(doc, unchanged);
}

#[test]
fn resign_identity_requires_one_canonical_line() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join(GENESIS_EXPECTED_HASH_FILE);
    let prior = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"prior genesis"),
    ));
    for text in [
        prior.to_string(),
        format!(" {prior}\n"),
        format!("{prior}\n\n"),
        "stale\n".to_owned(),
    ] {
        fs::write(&path, text).unwrap();
        assert!(read_prior_network_identity(&path).is_err());
    }
    fs::write(&path, format!("{prior}\n")).unwrap();
    assert_eq!(read_prior_network_identity(&path).unwrap(), prior);
    let next = resign_instructions(prior);
    assert!(next.contains(&format!("--replace-expected-hash '{prior}'")));
    assert!(next.contains("--expected-hash-out genesis.expected_hash"));
    assert!(next.contains("--nexus-context-output nexus-amx-context.v1.bin"));
    assert!(!next.contains(".next"));
}

#[test]
fn generated_genesis_authors_taira_monetary_policy_before_build_and_restores_context() {
    use iroha_data_model::block::consensus::{PublicLaneStakingPolicy, RootFeePolicy};
    let _caller = ChainDiscriminantGuard::enter(753);
    let manifest = generated_genesis(Vec::new());
    assert_eq!(
        iroha_data_model::account::address::chain_discriminant(),
        753
    );
    assert_eq!(manifest.chain_discriminant(), TAIRA_CHAIN_DISCRIMINANT);
    let _author = ChainDiscriminantGuard::enter(manifest.chain_discriminant());
    let expected = AssetDefinitionId::parse_address_literal(CANONICAL_XOR).unwrap();
    let parameters = manifest.effective_parameters().unwrap();
    let staking = PublicLaneStakingPolicy::from_parameters(&parameters).unwrap();
    let npos = SumeragiNposParameters::from_custom_parameter(
        parameters
            .custom()
            .get(&SumeragiNposParameters::parameter_id())
            .unwrap(),
    )
    .unwrap()
    .unwrap();
    let fees = RootFeePolicy::from_parameters(&parameters)
        .unwrap()
        .unwrap();
    assert_eq!(staking.stake_asset_id, expected);
    assert_eq!(npos.xor_asset_definition_id, expected);
    assert_eq!(fees.fee_asset_id, expected);
    manifest
        .validate_mode_specific_consensus_parameters()
        .unwrap();
}
