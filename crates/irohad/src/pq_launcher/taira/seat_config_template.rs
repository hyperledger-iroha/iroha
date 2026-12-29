//! Test support: a complete seat file of the old release, and the accounts in it in both forms.
//!
//! `seat_config_template.toml` is the Taira template of the old release, byte for byte
//! (`configs/soranexus/taira/config.toml` at commit 5434cdcc41). Every key here comes from a
//! fixed test seed and protects nothing.

use super::{accounts::DISCRIMINANT, *};
use iroha_crypto::{ExposedPrivateKey, consensus_pop_prove};
use iroha_data_model::account::{
    AccountId,
    address::{I105_SYMBOLS, i105_checksum_digits, write_i105_sentinel},
};

const TEMPLATE: &str = include_str!("seat_config_template.toml");

/// The accounts of the template, as the templates of the old and of the new release have them.
pub(in super::super) const OPERATOR: [&str; 2] = [
    "testuﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76",
    "testQﾌaHｲﾇｷﾀZQMｻDA6aﾔｸ7ｹｾBCBwL87ﾂﾋyﾙ8vDﾚAmrbXP4QﾙｻSｹｦﾗxﾅS56rVb7KCP25P",
];
const SPONSOR: [&str; 2] = [
    "testuﾛ1PｵEmｷjMZZﾑﾙeｱﾁﾎﾅﾂﾊmECepdbﾎｳ2uWﾃｸﾊﾘvｵi2ｦP1Y18A",
    "testQﾌTﾕﾈﾋpM2bﾗLY7ﾅﾓ6ｱBｼcヱGﾃ9Aﾌrﾛw6bﾑﾘﾘQｼﾕﾊqｦ4ﾄｼﾄHｽAVXﾖYDoﾐScgﾃT7WF6F",
];
const TREASURY: [&str; 2] = [
    "testuﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV",
    "testQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ",
];
const SUBMITTER: [&str; 2] = [
    "testuﾛ1Pｶt8ｵgｷﾗﾗｸ5ﾕﾆヰﾁｳヱﾜｦヱLLﾉVｾﾕXｹｼﾘnﾉﾊjｸ9eQL2MVG9T",
    "testQﾌ2AｻﾜﾓHﾀｻMVi2XﾕﾕﾄﾀｸQﾐmﾔLmkkﾋR21ARヱPﾀﾜｳヱﾔ4ﾇﾍ3ｶ8poKﾓ7hﾗoWCﾜﾗQ8TKVC",
];

/// Seeds of the accounts that belong to keys.
pub(in super::super) const ONBOARDING: u8 = 21;
pub(in super::super) const FAUCET: u8 = 22;
pub(in super::super) const SIGNER: u8 = 23;
/// An account that looks like a one-key account in the old form and is a protocol account.
pub(in super::super) const CUSTODY: u8 = 24;

pub(in super::super) fn pair(seed: u8, algorithm: Algorithm) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], algorithm).unwrap()
}

/// The private key of a pair, as a configuration file has it.
pub(in super::super) fn private(pair: &KeyPair) -> String {
    ExposedPrivateKey(pair.private_key().clone())
        .try_to_multihash_string()
        .unwrap()
}

/// An address of the old release: the header, the controller and the checksum in base 105.
fn retired(id: &[u8], discriminant: u16) -> String {
    let mut digits = Vec::new();
    let mut number = id.to_vec();
    while number.iter().any(|byte| *byte != 0) {
        let mut rest = 0_u32;
        for byte in &mut number {
            rest = (rest << 8) | u32::from(*byte);
            *byte = u8::try_from(rest / 105).unwrap();
            rest %= 105;
        }
        digits.push(u8::try_from(rest).unwrap());
    }
    digits.reverse();
    digits.extend(i105_checksum_digits(id));
    let mut numeric = [0; 6];
    let network = write_i105_sentinel(discriminant, &mut numeric);
    let mut text = std::str::from_utf8(network).unwrap().to_owned();
    for digit in digits {
        text.push_str(I105_SYMBOLS[usize::from(digit)]);
    }
    text
}

/// The old text of the account of one Ed25519 key.
fn old_text(key: &PublicKey, discriminant: u16) -> String {
    let (algorithm, key) = key.to_bytes();
    assert_eq!(algorithm, Algorithm::Ed25519);
    let mut id = vec![0x02, 0x00, 0x01, 0x20];
    id.extend_from_slice(&key);
    retired(&id, discriminant)
}

/// The account of the Ed25519 key of this seed, in the old and in the new form.
pub(in super::super) fn account(seed: u8) -> [String; 2] {
    let key = pair(seed, Algorithm::Ed25519).public_key().clone();
    let old = old_text(&key, DISCRIMINANT);
    let new = if seed == CUSTODY {
        AccountId::protocol(
            iroha_data_model::account::protocol_domains::LOCALNET_GAS_CUSTODY,
            &[b"test"],
        )
    } else {
        AccountId::new(key)
    };
    [old, new.id_bytes().to_i105(DISCRIMINANT)]
}

/// Every account of these files, in the old and in the new form.
pub(in super::super) fn all_accounts() -> Vec<[String; 2]> {
    let published = [OPERATOR, SPONSOR, TREASURY, SUBMITTER].map(|pair| pair.map(str::to_owned));
    let seeds = [ONBOARDING, FAUCET, SIGNER, CUSTODY].map(account);
    published.into_iter().chain(seeds).collect()
}

/// The converter's table for [`all_accounts`].
pub(in super::super) fn address_table() -> String {
    let mut rows: Vec<_> = all_accounts()
        .into_iter()
        .map(|[old, new]| {
            let class = if account(CUSTODY)[0] == old {
                "protocol"
            } else {
                "single"
            };
            format!("{old}\t{new}\t{class}\n")
        })
        .collect();
    rows.sort();
    format!("old\tnew\tclass\n{}", rows.concat())
}

/// This text with the new form of every account, by plain replacement.
pub(in super::super) fn renewed_text(text: &str) -> String {
    all_accounts()
        .iter()
        .fold(text.to_owned(), |text, [old, new]| text.replace(old, new))
}

/// Replace a piece of a text that stands there once.
pub(in super::super) fn replace_once(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from}");
    text.replace(from, to)
}

/// The template as a complete seat file of the old release: every placeholder has a value, the
/// four validators are named, and the settings that `seat-config` asks for are there.
pub(in super::super) fn seat_text() -> String {
    let validators: Vec<_> = (31..34)
        .map(|seed| pair(seed, Algorithm::BlsNormal))
        .collect();
    let peers: String = validators
        .iter()
        .zip(2..)
        .map(|(pair, number)| {
            let key = pair.public_key();
            format!("  \"{key}@taira-validator-{number}.sora.org:1337\",\n")
        })
        .collect();
    let proofs: String = validators
        .iter()
        .map(|pair| {
            let proof = hex::encode(consensus_pop_prove(pair.private_key()).unwrap());
            let key = pair.public_key();
            format!("  {{ public_key = \"{key}\", pop_hex = \"{proof}\" }},\n")
        })
        .collect();
    let key = |seed: u8| {
        let pair = pair(seed, Algorithm::Ed25519);
        pair.public_key().clone()
    };
    let [onboarding, faucet, signer] =
        [ONBOARDING, FAUCET, SIGNER].map(|seed| account(seed)[0].clone());
    let hash = |byte: &str| format!("blake3:{}", byte.repeat(32));
    let mut text = with_staking_terms(TEMPLATE);
    for (from, to) in [
        ("1337\",\n]\n", format!("1337\",\n{peers}]\n")),
        ("\" },\n]\n", format!("\" }},\n{proofs}]\n")),
        (
            "\nrole = \"validator\"\n",
            format!(
                "\nrole = \"validator\"\n[sumeragi.keys]\nallowed_algorithms = [\"bls_normal\"]\n\
                 [crypto]\nallowed_signing = [\"ed25519\", \"secp256k1\", \"bls_normal\"]\n\
                 [kura]\ninit_mode = \"strict\"\n[snapshot]\nmode = \"read_write\"\n\
                 upgrade_checkpoint = {{ height = 5527, block_hash = \"{}\" }}\n",
                "ab".repeat(32)
            ),
        ),
        (
            "expected_hash_file = \"/run/iroha/genesis.expected_hash\"",
            "file = \"/srv/genesis.nrt\"\nexpected_hash = \
             \"hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774\""
                .to_owned(),
        ),
        // The old release hosts no guest on Taira.
        (
            "enabled = true\nportable_vm_uid = 70000\nportable_vm_gid = 70000\n",
            "enabled = false\n".to_owned(),
        ),
        (
            "trusted_guest_manifest_digest_hex = \"REPLACE_WITH_INROU_TRUSTED_GUEST_MANIFEST_DIGEST_HEX\"\n",
            String::new(),
        ),
        (
            "trusted_guest_content_cid = \"REPLACE_WITH_INROU_TRUSTED_GUEST_CONTENT_CID\"\n",
            String::new(),
        ),
        (
            "REPLACE_WITH_SORANET_TRANSPORT_PUBLIC_KEY",
            key(41).to_string(),
        ),
        (
            "REPLACE_WITH_STREAMING_IDENTITY_PUBLIC_KEY",
            key(42).to_string(),
        ),
        ("REPLACE_WITH_TAIRA_ONBOARDING_AUTHORITY", onboarding),
        (
            "REPLACE_WITH_TAIRA_ONBOARDING_PRIVATE_KEY_FILE",
            "/run/secrets/iroha/onboarding".to_owned(),
        ),
        (
            "REPLACE_WITH_TAIRA_BOI_ONBOARDING_CREDENTIAL_ID",
            "boi".to_owned(),
        ),
        (
            "REPLACE_WITH_TAIRA_DPN_ONBOARDING_CREDENTIAL_ID",
            "dpn".to_owned(),
        ),
        (
            "REPLACE_WITH_TAIRA_CANARY_ONBOARDING_CREDENTIAL_ID",
            "canary".to_owned(),
        ),
        ("REPLACE_WITH_TAIRA_BOI_ONBOARDING_TOKEN_HASH", hash("a1")),
        ("REPLACE_WITH_TAIRA_DPN_ONBOARDING_TOKEN_HASH", hash("a2")),
        (
            "REPLACE_WITH_TAIRA_CANARY_ONBOARDING_TOKEN_HASH",
            hash("a3"),
        ),
        ("REPLACE_WITH_TAIRA_FAUCET_AUTHORITY", faucet),
        (
            "REPLACE_WITH_TAIRA_FAUCET_PRIVATE_KEY_FILE",
            "/run/secrets/iroha/faucet".to_owned(),
        ),
        (
            "REPLACE_WITH_SORACLOUD_RUNTIME_SIGNER_HANDLE",
            "signer://soracloud/runtime-mutation/primary".to_owned(),
        ),
        ("REPLACE_WITH_SORACLOUD_RUNTIME_SIGNER_AUTHORITY", signer),
        (
            "REPLACE_WITH_SORACLOUD_RUNTIME_SIGNER_ALGORITHM",
            "ed25519".to_owned(),
        ),
        (
            "REPLACE_WITH_SORACLOUD_RUNTIME_SIGNER_PUBLIC_KEY_HEX",
            hex::encode(key(SIGNER).to_bytes().1),
        ),
        (
            "\"REPLACE_WITH_SORACLOUD_RUNTIME_SIGNER_REVISION\"",
            "1".to_owned(),
        ),
        (
            "REPLACE_WITH_SORACLOUD_RUNTIME_SIGNER_POLICY_DIGEST_HEX",
            "a5".repeat(32),
        ),
    ] {
        text = replace_once(&text, from, &to);
    }
    // The comments of the template speak of placeholders, but no setting has one now.
    assert!(!text.contains("REPLACE_WITH"));
    text
}

/// The template with the retired staking terms of the original network. The gas custody owns the
/// stake there.
fn with_staking_terms(text: &str) -> String {
    let modes = "restricted_validator_mode = \"admin_managed\"\n";
    let custody = &account(CUSTODY)[0];
    replace_once(
        text,
        modes,
        &format!(
            "{modes}unbonding_delay_ms = 1814400000\n\
             stake_asset_id = \"6TEAJqbb8oEPmLncoNiMRbLEK6tw\"\n\
             stake_escrow_account_id = \"{custody}\"\nslash_sink_account_id = \"{custody}\"\n"
        ),
    )
}

/// The shared tables of [`seat_text`] as the policy file of the four seats, in the old form.
pub(in super::super) fn policy_text() -> String {
    let tables = TEMPLATE.split_once("[nexus.registry]").unwrap().1;
    with_staking_terms(&format!(
        "[nexus]\nlane_count = 8\n\n[nexus.registry]{tables}"
    ))
}

#[test]
fn the_old_text_of_a_key_is_the_published_one() {
    let key = hex::decode("0b513ad9b4924015ca0902ed079044d3ac5dbec2306f06948c10da8eb6e39f2d");
    let key = PublicKey::from_bytes(Algorithm::Ed25519, &key.unwrap()).unwrap();
    // Case R1 of `fixtures/account/rekey_vectors.json`.
    assert_eq!(
        old_text(&key, 753),
        "sorauﾛ1NkﾍﾒRAﾌﾎzLsﾉaPg53ﾊﾐp6SﾏﾅﾏcgNJsﾇzkjﾃUｽAﾗMUUXV1"
    );
}
