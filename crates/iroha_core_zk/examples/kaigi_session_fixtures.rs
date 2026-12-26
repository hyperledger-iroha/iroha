//! Generate the fixture of typed Kaigi call instructions and usage vouchers for every SDK.
//!
//! `cargo run -p iroha_core_zk --example kaigi_session_fixtures -- <fixture.json>` writes one
//! canonical case per instruction, one signed voucher, what Torii answers about the call, and the
//! values every SDK must refuse.
//! Each run writes the same bytes, because Ed25519 signatures are deterministic.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use iroha_core_zk::kaigi_client_v1::verify_kaigi_voucher_bytes_v1;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PrivateKey};
use iroha_data_model::{
    NetworkId,
    account::{AccountId, address::ChainDiscriminantGuard},
    isi::{
        InstructionBox, instruction_wire_id,
        kaigi_session::{
            ClaimKaigiUsageV1, FundKaigiUsageV1, PruneKaigiV1, RefundKaigiUsageV1,
            SetKaigiMediaKeyV1, SetKaigiTariffV1,
        },
    },
    kaigi::{
        KaigiId,
        session::{
            KAIGI_CLAIM_WINDOW_MAX_MS_V1, KAIGI_CLAIM_WINDOW_MIN_MS_V1, KaigiDepositV1,
            KaigiMediaKeyIdV1, KaigiTariffV1, KaigiUsageVoucherBodyV1, KaigiUsageVoucherV1,
        },
    },
};
use iroha_primitives::numeric::Quantity;
use norito::{json, json::Value};
use std::{error::Error, fs, num::NonZeroU64};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const CHAIN_DISCRIMINANT: u16 = 753;
const DOMAIN: &str = "kaigi.universal";
const CALL: &str = "typed-room";
const ASSET: &str = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM";
const PRICE_PER_MINUTE: &str = "0.25";
const CLAIM_WINDOW_MS: u64 = 3_600_000;
const DEPOSIT: &str = "12.5";
const TOP_UP: &str = "0.1";
const SERIAL: u64 = 3;
const CUMULATIVE_MS: u64 = 754_321;
const CREATED_MS: u64 = 1_700_000_000_000;
const PAID: &str = "2.5";
const CLAIMED_MS: u64 = 600_000;
// Public disposable keys of this fixture, never wallet credentials.
const MEDIA_SEED: [u8; 32] = [0x44; 32];
const VOUCHER_SEED: [u8; 32] = [0x55; 32];
const OTHER_VOUCHER_SEED: [u8; 32] = [0x66; 32];
const INPUT: i32 = -701;
const FRAME: i32 = -702;
const REJECTED: i32 = -704;

fn key(seed: [u8; 32]) -> Result<KeyPair> {
    let private = PrivateKey::from_bytes(Algorithm::Ed25519, &seed)?;
    Ok(KeyPair::from_private_key(private)?)
}

fn public_bytes(seed: [u8; 32]) -> Result<[u8; 32]> {
    Ok(key(seed)?.public_key().to_bytes().1.try_into()?)
}

fn account(seed: u8) -> Result<AccountId> {
    Ok(AccountId::new(key([seed; 32])?.public_key().clone()))
}

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([seed; 32])))
}

fn call() -> Result<KaigiId> {
    Ok(json::from_value(
        json!({ "domain_id": DOMAIN, "call_name": CALL }),
    )?)
}

fn instance() -> Hash {
    Hash::new(b"fixture call instance")
}

fn tariff(price: &str, claim_window_ms: u64) -> Result<KaigiTariffV1> {
    Ok(KaigiTariffV1 {
        asset: ASSET.parse()?,
        price_per_minute: price.parse()?,
        claim_window_ms,
    })
}

fn body() -> Result<KaigiUsageVoucherBodyV1> {
    Ok(KaigiUsageVoucherBodyV1 {
        network: network(7),
        instance: instance(),
        payer: account(2)?,
        serial: SERIAL,
        cumulative_ms: NonZeroU64::new(CUMULATIVE_MS).ok_or("zero time")?,
    })
}

fn sign(body: KaigiUsageVoucherBodyV1) -> Result<KaigiUsageVoucherV1> {
    Ok(body.sign(key(VOUCHER_SEED)?.private_key())?)
}

/// Render one instruction frame, its canonical JSON and its wire identity.
fn case(name: &str, instruction: InstructionBox, payload: Value) -> Result<Value> {
    let wire_id = instruction_wire_id(&instruction).ok_or("unregistered instruction")?;
    Ok(json!({
        "name": name,
        "wire_id": wire_id,
        "json": payload,
        "instruction": (BASE64.encode(norito::to_bytes(&instruction)?)),
    }))
}

macro_rules! case {
    ($name:literal, $instruction:expr) => {{
        let instruction = $instruction;
        let payload = json::to_value(&instruction)?;
        case($name, instruction.into(), payload)
    }};
}

fn instructions(voucher: &KaigiUsageVoucherV1) -> Result<Vec<Value>> {
    let tariff = tariff(PRICE_PER_MINUTE, CLAIM_WINDOW_MS)?;
    tariff.check()?;
    let fund = |amount: &str| -> Result<FundKaigiUsageV1> {
        Ok(FundKaigiUsageV1 {
            call_id: call()?,
            instance: instance(),
            tariff: tariff.clone(),
            voucher_key: public_bytes(VOUCHER_SEED)?,
            amount: amount.parse()?,
        })
    };
    Ok(vec![
        case!(
            "setMediaKey",
            SetKaigiMediaKeyV1::install(call()?, key(MEDIA_SEED)?.public_key())
        )?,
        case!("withdrawMediaKey", SetKaigiMediaKeyV1::withdraw(call()?))?,
        case!(
            "setTariff",
            SetKaigiTariffV1 {
                call_id: call()?,
                tariff: tariff.clone(),
            }
        )?,
        case!("fundUsage", fund(DEPOSIT)?)?,
        case!("topUpUsage", fund(TOP_UP)?)?,
        case!(
            "claimUsage",
            ClaimKaigiUsageV1 {
                call_id: call()?,
                voucher: voucher.clone(),
            }
        )?,
        case!(
            "refundUsage",
            RefundKaigiUsageV1 {
                call_id: call()?,
                payer: account(2)?,
            }
        )?,
        case!("prune", PruneKaigiV1 { call_id: call()? })?,
    ])
}

/// One altered voucher or key, checked to fail with its code in this build.
fn voucher_negatives(voucher: &KaigiUsageVoucherV1) -> Result<Vec<Value>> {
    let valid = norito::encode_canonical(voucher)?;
    let key = public_bytes(VOUCHER_SEED)?;
    let altered = |alter: fn(&mut KaigiUsageVoucherV1) -> Result<()>| -> Result<Option<Vec<u8>>> {
        let mut voucher = voucher.clone();
        alter(&mut voucher)?;
        Ok(Some(norito::encode_canonical(&voucher)?))
    };
    // The point of order one passes a careless check of any signature equation.
    let mut small_order = [0; 32];
    small_order[0] = 1;
    [
        (
            "changed_network",
            REJECTED,
            altered(|voucher| {
                voucher.body.network = network(8);
                Ok(())
            })?,
            None,
        ),
        (
            "changed_instance",
            REJECTED,
            altered(|voucher| {
                voucher.body.instance = Hash::new(b"another call instance");
                Ok(())
            })?,
            None,
        ),
        (
            "changed_payer",
            REJECTED,
            altered(|voucher| {
                voucher.body.payer = account(4)?;
                Ok(())
            })?,
            None,
        ),
        (
            "changed_serial",
            REJECTED,
            altered(|voucher| {
                voucher.body.serial += 1;
                Ok(())
            })?,
            None,
        ),
        (
            "changed_time",
            REJECTED,
            altered(|voucher| {
                voucher.body.cumulative_ms = voucher.body.cumulative_ms.saturating_add(1);
                Ok(())
            })?,
            None,
        ),
        (
            "changed_signature",
            REJECTED,
            altered(|voucher| {
                voucher.signature[0] ^= 1;
                Ok(())
            })?,
            None,
        ),
        (
            "truncated_voucher",
            FRAME,
            Some(valid[..valid.len() - 1].to_vec()),
            None,
        ),
        (
            "trailing_voucher",
            FRAME,
            Some([valid.as_slice(), &[0]].concat()),
            None,
        ),
        (
            "wrong_voucher_key",
            REJECTED,
            None,
            Some(public_bytes(OTHER_VOUCHER_SEED)?.to_vec()),
        ),
        (
            "small_order_voucher_key",
            REJECTED,
            None,
            Some(small_order.to_vec()),
        ),
        ("short_voucher_key", INPUT, None, Some(key[..31].to_vec())),
    ]
    .into_iter()
    .map(|(name, code, changed, changed_key)| -> Result<Value> {
        let mut rendered = json::Map::new();
        rendered.insert("name".to_owned(), json!(name));
        rendered.insert("code".to_owned(), json!(code));
        if let Some(bytes) = &changed {
            rendered.insert("voucher".to_owned(), json!(BASE64.encode(bytes)));
        }
        if let Some(bytes) = &changed_key {
            rendered.insert("voucher_key".to_owned(), json!(hex::encode(bytes)));
        }
        let refused = verify_kaigi_voucher_bytes_v1(
            changed.as_deref().unwrap_or(&valid),
            changed_key.as_deref().unwrap_or(&key),
        );
        match refused {
            Err(error) if error.code() as i32 == code => Ok(Value::Object(rendered)),
            other => Err(format!("{name} expected {code}, found {other:?}").into()),
        }
    })
    .collect()
}

/// Genuine vouchers that pay nothing for the fixture call.
fn claim_negatives() -> Result<Vec<Value>> {
    let mut other_instance = body()?;
    other_instance.instance = Hash::new(b"another call instance");
    let mut other_network = body()?;
    other_network.network = network(8);
    [
        ("other_instance", other_instance),
        ("other_network", other_network),
    ]
    .into_iter()
    .map(|(name, body)| -> Result<Value> {
        let voucher = norito::encode_canonical(&sign(body)?)?;
        verify_kaigi_voucher_bytes_v1(&voucher, &public_bytes(VOUCHER_SEED)?)?;
        Ok(json!({ "name": name, "code": FRAME, "voucher": (BASE64.encode(voucher)) }))
    })
    .collect()
}

/// What Torii answers about the call, and altered fields that every client must refuse.
fn reads() -> Result<Value> {
    let id = call()?.to_string();
    let host = account(3)?.to_i105_for_discriminant(CHAIN_DISCRIMINANT)?;
    let payer = account(2)?.to_i105_for_discriminant(CHAIN_DISCRIMINANT)?;
    let instance = hex::encode(instance().as_ref());
    let tariff = json::to_value(&tariff(PRICE_PER_MINUTE, CLAIM_WINDOW_MS)?)?;
    let deposit = json::to_value(&KaigiDepositV1 {
        serial: SERIAL,
        voucher_key: public_bytes(VOUCHER_SEED)?,
        funded: DEPOSIT.parse()?,
        paid: PAID.parse()?,
        claimed_ms: CLAIMED_MS,
        metered_ms: 0,
        present_since_ms: Some(CREATED_MS + 1_000),
        departed_at_ms: None,
    })?;
    let call_view = json!({
        "call_id": id,
        "domain": DOMAIN,
        "call_name": CALL,
        "host_account_id": host,
        "max_participants": 16,
        "gas_rate_per_minute": 0,
        "metadata": { "topic": "weekly", "weight": 0.5 },
        "privacy_mode": "transparent",
        "room_policy": "public",
        "roster_root_hex": instance,
        "instance_hex": instance,
        "tariff": tariff,
        "participant_count": 1,
        "commitment_count": 0,
        "nullifier_count": 0,
        "usage_commitment_count": 0,
        "status": "active",
        "expires_at_ms": (CREATED_MS + 86_400_000),
        "created_at_ms": CREATED_MS,
        "total_duration_ms": 0,
        "total_billed_gas": 0,
        "segments_recorded": 0
    });
    let participation = json!({
        "call_id": id,
        "privacy_mode": "transparent",
        "status": "active",
        "expires_at_ms": (CREATED_MS + 86_400_000),
        "is_host": false,
        "active": true,
        "admission_granted": false,
        "original_account_id": payer,
        "host_account_id": host,
        "roster_root_hex": instance,
        "instance_hex": instance,
        "deposit": deposit,
        "segments_recorded": 0
    });
    let negatives = [
        tariff_negatives(&tariff)?,
        deposit_negatives(&deposit)?,
        instance_negatives(&instance),
    ]
    .concat();
    Ok(json!({ "call": call_view, "participation": participation, "negatives": negatives }))
}

/// `value` replaces the field `field` of the answer `read`.
fn read_negative(name: &str, read: &str, field: &str, value: &Value) -> Value {
    json!({ "name": name, "read": read, "field": field, "value": value })
}

/// A copy of a JSON object with one field set or, without a value, removed.
fn altered(object: &Value, field: &str, value: Option<Value>) -> Value {
    let mut fields = object.as_object().cloned().unwrap_or_default();
    match value {
        Some(value) => fields.insert(field.to_owned(), value),
        None => fields.remove(field),
    };
    Value::Object(fields)
}

fn tariff_negatives(tariff: &Value) -> Result<Vec<Value>> {
    let price = "price_per_minute";
    let window = "claim_window_ms";
    let too_short = KAIGI_CLAIM_WINDOW_MIN_MS_V1 - 1;
    let too_long = KAIGI_CLAIM_WINDOW_MAX_MS_V1 + 1;
    [
        ("zero_price", price, Some(json!("0"))),
        ("padded_price", price, Some(json!("0.250"))),
        ("numeric_price", price, Some(json!(1))),
        ("short_claim_window", window, Some(json!(too_short))),
        ("long_claim_window", window, Some(json!(too_long))),
        ("invalid_asset", "asset", Some(json!("credits"))),
        ("missing_claim_window", window, None),
        ("unknown_tariff_field", "fee", Some(json!("1"))),
    ]
    .into_iter()
    .map(|(name, field, value)| {
        let value = altered(tariff, field, value);
        let read = json::from_value::<KaigiTariffV1>(value.clone());
        if read.is_ok_and(|tariff| tariff.check().is_ok()) {
            return Err(format!("{name} must be refused").into());
        }
        Ok(read_negative(name, "call", "tariff", &value))
    })
    .collect()
}

fn deposit_negatives(deposit: &Value) -> Result<Vec<Value>> {
    let key = hex::encode(public_bytes(VOUCHER_SEED)?);
    let mut negatives = [
        ("short_voucher_key", "voucher_key", Some(json!(&key[..62]))),
        ("negative_serial", "serial", Some(json!(-1))),
        ("padded_funds", "funded", Some(json!("12.50"))),
        ("missing_paid", "paid", None),
        ("unknown_deposit_field", "held", Some(json!("10"))),
    ]
    .into_iter()
    .map(|(name, field, value)| {
        let value = altered(deposit, field, value);
        if json::from_value::<KaigiDepositV1>(value.clone()).is_ok() {
            return Err(format!("{name} must be refused").into());
        }
        Ok(read_negative(name, "participation", "deposit", &value))
    })
    .collect::<Result<Vec<_>>>()?;
    // Rust also reads upper-case hex, which Torii never writes.
    negatives.push(read_negative(
        "uppercase_voucher_key",
        "participation",
        "deposit",
        &altered(deposit, "voucher_key", Some(json!(key.to_uppercase()))),
    ));
    Ok(negatives)
}

fn instance_negatives(instance: &str) -> Vec<Value> {
    // Every Iroha hash has an odd last byte.
    let unmarked = format!("{}00", &instance[..62]);
    ["call", "participation"]
        .into_iter()
        .flat_map(|read| {
            [
                ("short_instance", instance[..62].to_owned()),
                ("uppercase_instance", instance.to_uppercase()),
                ("unmarked_instance", unmarked.clone()),
            ]
            .map(|(name, value)| read_negative(name, read, "instance_hex", &json!(value)))
        })
        .collect()
}

fn fixture() -> Result<Value> {
    let body = body()?;
    let voucher = sign(body.clone())?;
    let voucher_key = public_bytes(VOUCHER_SEED)?;
    voucher.verify(&voucher_key)?;
    let refused_claim_windows = [
        0,
        KAIGI_CLAIM_WINDOW_MIN_MS_V1 - 1,
        KAIGI_CLAIM_WINDOW_MAX_MS_V1 + 1,
    ];
    for window in refused_claim_windows {
        if tariff(PRICE_PER_MINUTE, window)?.check().is_ok() {
            return Err("claim window must be refused".into());
        }
    }
    if tariff("0", CLAIM_WINDOW_MS)?.check().is_ok() {
        return Err("a zero price must be refused".into());
    }
    let below_one_minute = "0.24";
    if below_one_minute.parse::<Quantity>()? >= PRICE_PER_MINUTE.parse()? {
        return Err("the refused deposit must stay below one minute".into());
    }
    let media = key(MEDIA_SEED)?;
    Ok(json!({
        "format": "iroha-kaigi-session-instructions-v1",
        "chain_discriminant": CHAIN_DISCRIMINANT,
        "network_id": (hex::encode(network(7).as_bytes())),
        "domain_id": DOMAIN,
        "call_name": CALL,
        "instance": (hex::encode(instance().as_ref())),
        "payer_id": (account(2)?.to_i105_for_discriminant(CHAIN_DISCRIMINANT)?),
        "asset_definition_id": ASSET,
        "price_per_minute": PRICE_PER_MINUTE,
        "claim_window_ms": CLAIM_WINDOW_MS,
        "deposit": DEPOSIT,
        "top_up": TOP_UP,
        "media_public_key": (media.public_key().to_string()),
        "media_key_id": (hex::encode(Hash::from(KaigiMediaKeyIdV1::new(media.public_key())).as_ref())),
        "voucher_seed": (hex::encode(VOUCHER_SEED)),
        "voucher_public_key": (hex::encode(voucher_key)),
        "voucher_serial": SERIAL,
        "voucher_cumulative_ms": CUMULATIVE_MS,
        "voucher_body": (BASE64.encode(norito::encode_canonical(&body)?)),
        "voucher_digest": (hex::encode(body.signing_digest()?.as_ref())),
        "voucher_signature": (hex::encode(voucher.signature)),
        "voucher": (BASE64.encode(norito::encode_canonical(&voucher)?)),
        "instructions": (instructions(&voucher)?),
        "voucher_negatives": (voucher_negatives(&voucher)?),
        "claim_negatives": (claim_negatives()?),
        "reads": (reads()?),
        "refused_claim_windows_ms": (refused_claim_windows.to_vec()),
        "refused_prices": ["0"],
        "refused_deposits": ["0", below_one_minute],
        "refused_top_ups": ["0"]
    }))
}

fn main() -> Result<()> {
    let _literals = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
    match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [output] => Ok(fs::write(
            output,
            json::to_string_pretty(&fixture()?)? + "\n",
        )?),
        _ => Err("usage: <fixture.json>".into()),
    }
}
