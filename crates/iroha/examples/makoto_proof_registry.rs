//! Submit and observe stock generic VerifyProof on a disposable loopback network.
use base64::{Engine, engine::general_purpose::STANDARD};
use eyre::{Result, ensure, eyre};
use iroha::{
    client::{AccountTransactionDraft, Client, FeeQuoteRequest},
    config::{Config, LoadPath},
    crypto::Hash,
    data_model::{
        Level,
        block::decode_framed_signed_block,
        confidential::ConfidentialStatus,
        isi::{
            verifying_keys::{RegisterVerifyingKey, UpdateVerifyingKey},
            zk::VerifyProof,
        },
        prelude::*,
        proof::{
            ProofAttachment, ProofBox, ProofId, ProofStatus, VerifyingKeyBox, VerifyingKeyId,
            VerifyingKeyRecord,
        },
        query::proof::prelude::FindProofRecordById,
        sumeragi_finality::world_state_value_hash_v1,
        zk::{BackendTag, NativePipaRProofV1, OpenVerifyEnvelope},
    },
};
use sha2::{Digest, Sha256};
use std::{env, fs, path::Path, time::Duration};
const BACKEND: &str = "pipa-r/pasta";
const KEY: &str = "makoto-confidential-proof-evidence";

fn id() -> VerifyingKeyId {
    VerifyingKeyId::new(BACKEND, KEY)
}

fn register(dir: &Path) -> Result<RegisterVerifyingKey> {
    let bytes = fs::read(dir.join("transfer.carrier"))?;
    let envelope =
        norito::decode_canonical::<OpenVerifyEnvelope>(&fs::read(dir.join("transfer.envelope"))?)?;
    let key = VerifyingKeyBox::new(BACKEND.into(), bytes);
    let mut record = VerifyingKeyRecord::new(
        9173,
        &envelope.circuit_id,
        BackendTag::NativePipaRPasta,
        "vesta",
        Hash::new(&envelope.public_inputs).into(),
        envelope.vk_hash,
    );
    record.vk_len = u32::try_from(key.bytes.len())?;
    record.max_proof_bytes = 192 * 1024;
    record.gas_schedule_id = Some("native_pipa_r_default".into());
    record.status = ConfidentialStatus::Active;
    record.key = Some(key);
    Ok(RegisterVerifyingKey { id: id(), record })
}

fn originals(dir: &Path, alter: bool) -> Result<(VerifyProof, ProofId)> {
    let mut bytes = fs::read(dir.join("transfer.envelope"))?;
    if alter {
        let mut outer = norito::decode_canonical::<OpenVerifyEnvelope>(&bytes)?;
        let mut inner = norito::decode_canonical::<NativePipaRProofV1>(&outer.proof_bytes)?;
        *inner.proof.last_mut().ok_or_else(|| eyre!("empty proof"))? ^= 1;
        outer.proof_bytes = norito::encode_canonical(&inner)?;
        bytes = norito::encode_canonical(&outer)?;
    }
    let mut hash = Sha256::new();
    hash.update(b"iroha:zk:v1:proof");
    hash.update((BACKEND.len() as u64).to_be_bytes());
    hash.update(BACKEND.as_bytes());
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(&bytes);
    let pid = ProofId {
        backend: BACKEND.into(),
        proof_hash: hash.finalize().into(),
    };
    let attachment =
        ProofAttachment::new_ref(BACKEND.into(), ProofBox::new(BACKEND.into(), bytes), id());
    Ok((VerifyProof::new(attachment), pid))
}

fn genesis_registry(signed: &Path, out: &Path) -> Result<()> {
    let original = fs::read(signed)?;
    let genesis = decode_framed_signed_block(&original)?;
    iroha::data_model::sumeragi_finality::authenticated_genesis(&genesis)
        .map_err(|error| eyre!("invalid signed genesis: {error}"))?;
    let mut records = Vec::new();
    for transaction in genesis.external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return Err(eyre!("unexpected genesis executable"));
        };
        for instruction in instructions {
            let value = instruction.as_any();
            ensure!(
                value.downcast_ref::<UpdateVerifyingKey>().is_none(),
                "fixture expects registrations without updates"
            );
            if let Some(registration) = value.downcast_ref::<RegisterVerifyingKey>() {
                records.push((
                    world_state_value_hash_v1(registration.id())?,
                    (registration.id().clone(), registration.record().clone()),
                ));
            }
        }
    }
    records.sort_by_key(|(hash, _)| *hash);
    ensure!(
        records.windows(2).all(|pair| pair[0].0 != pair[1].0),
        "duplicate verifier in signed genesis"
    );
    let records: Vec<_> = records.into_iter().map(|(_, pair)| pair).collect();
    let selected = records
        .iter()
        .find(|(key, _)| key == &id())
        .ok_or_else(|| eyre!("target verifier missing"))?;
    fs::write(out.with_extension("commitment"), selected.1.commitment)?;
    fs::write(out, norito::codec::encode_adaptive(&records))?;
    println!("{} registry records", records.len());
    Ok(())
}

/// Convert the lossless public list response to the stock typed record. The list
/// prints fixed digests as hex and the verifying key bytes as base64.
fn list_record(mut value: norito::json::Value) -> Result<VerifyingKeyRecord> {
    let record = value
        .as_object_mut()
        .ok_or_else(|| eyre!("missing verifier record"))?;
    for field in ["public_inputs_schema_hash", "commitment"] {
        let text = record
            .get(field)
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre!("missing {field}"))?;
        let bytes = hex::decode(text)?;
        ensure!(bytes.len() == 32, "invalid {field}");
        record.insert(field.into(), norito::json::to_value(&bytes)?);
    }
    if let Some(key) = record
        .get_mut("key")
        .and_then(norito::json::Value::as_object_mut)
    {
        let encoded = key
            .remove("bytes_b64")
            .ok_or_else(|| eyre!("missing key bytes"))?;
        let bytes = STANDARD.decode(
            encoded
                .as_str()
                .ok_or_else(|| eyre!("expected base64 key"))?,
        )?;
        key.insert("bytes".into(), norito::json::to_value(&bytes)?);
    }
    Ok(norito::json::from_value(value)?)
}

async fn registry(cfg: &Config, out: &Path) -> Result<()> {
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .build()?;
    const PAGE: usize = 16;
    let mut rows = Vec::new();
    loop {
        let mut url = cfg.torii_api_url.join("/v1/zk/vk")?;
        url.query_pairs_mut()
            .append_pair("limit", &PAGE.to_string())
            .append_pair("offset", &rows.len().to_string());
        let resp = http.get(url).send().await?;
        let status = resp.status();
        let response = resp.bytes().await?;
        ensure!(
            status.is_success(),
            "list verifying keys returned {status}: {}",
            String::from_utf8_lossy(&response)
        );
        let page = norito::json::from_slice::<Vec<norito::json::Value>>(&response)?;
        let count = page.len();
        ensure!(
            count <= PAGE && rows.len() + count <= 510,
            "unsupported registry size"
        );
        for item in page {
            let mut object = item
                .as_object()
                .ok_or_else(|| eyre!("invalid verifier list item"))?
                .clone();
            let id: VerifyingKeyId =
                norito::json::from_value(object.remove("id").ok_or_else(|| eyre!("missing id"))?)?;
            let record = list_record(
                object
                    .remove("record")
                    .ok_or_else(|| eyre!("missing record"))?,
            )?;
            rows.push((world_state_value_hash_v1(&id)?, (id, record)));
        }
        if count < PAGE {
            break;
        }
    }
    let selected = rows
        .iter()
        .map(|(_, row)| row)
        .find(|(k, _)| k == &id())
        .ok_or_else(|| eyre!("target verifier missing"))?;
    fs::write(out.with_extension("commitment"), selected.1.commitment)?;
    rows.sort_by_key(|(hash, _)| *hash);
    let pairs: Vec<_> = rows.into_iter().map(|(_, v)| v).collect();
    fs::write(out, norito::codec::encode_adaptive(&pairs))?;
    println!("{} registry records", pairs.len());
    Ok(())
}
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if let [mode, genesis, out] = args.as_slice()
        && mode == "genesis-registry"
    {
        return genesis_registry(Path::new(genesis), Path::new(out));
    }
    if let [mode, fixtures] = args.as_slice()
        && mode == "genesis-key"
    {
        let op = InstructionBox::from(register(Path::new(fixtures))?);
        println!("{}", norito::json::to_string(&op)?);
        return Ok(());
    }
    if let [mode, signed, bare] = args.as_slice()
        && mode == "check-instruction"
    {
        let original = fs::read(signed)?;
        let tx: SignedTransaction = norito::decode_canonical(&original)?;
        tx.verify_signature()?;
        let Executable::Instructions(instructions) = tx.instructions() else {
            return Err(eyre!(
                "signed transaction must contain the single typed VerifyProof"
            ));
        };
        ensure!(instructions.len() == 1, "expected one external instruction");
        let proof = instructions[0]
            .as_any()
            .downcast_ref::<VerifyProof>()
            .ok_or_else(|| eyre!("unexpected signed instruction type"))?;
        ensure!(
            norito::codec::encode_adaptive(proof) == fs::read(bare)?,
            "signed VerifyProof differs from the supplied instruction"
        );
        return Ok(());
    }
    let [mode, config, port, fixture, label, out] = args.as_slice() else {
        return Err(eyre!(
            "genesis-key FIXTURE, genesis-registry SIGNED_GENESIS OUTPUT, check-instruction SIGNED BARE, or opening|registry|submit|receipt CONFIG LOOPBACK_PORT FIXTURE valid|altered OUT"
        ));
    };
    let mut cfg = Config::load(LoadPath::Explicit(config))?;
    ensure!(
        cfg.torii_api_url.host_str() == Some("127.0.0.1"),
        "a disposable loopback config is required"
    );
    cfg.torii_api_url
        .set_port(Some(port.parse()?))
        .map_err(|_| eyre!("invalid port"))?;
    let path = Path::new(out);
    if mode == "registry" {
        return registry(&cfg, path).await;
    }
    ensure!(
        label == "valid" || label == "altered",
        "unknown expected case"
    );
    let opening = mode == "opening";
    let (instruction, pid) = originals(Path::new(fixture), label == "altered")?;
    let account = Client::builder(cfg).build()?.account_client()?;
    if mode == "receipt" {
        let rec = account
            .query_single(FindProofRecordById { id: pid })
            .await?;
        let expected = if label == "valid" {
            ProofStatus::Verified
        } else {
            ProofStatus::Rejected
        };
        ensure!(
            rec.status == expected && rec.vk_ref == Some(id()),
            "unexpected receipt status or key: {:?}",
            rec.status
        );
        fs::write(path, norito::codec::encode_adaptive(&rec))?;
        println!(
            "{} {:?}",
            rec.verified_at_height
                .ok_or_else(|| eyre!("missing verification height"))?,
            rec.status
        );
        return Ok(());
    }
    ensure!(opening || mode == "submit", "unrecognized mode");
    let (operation, bare): (InstructionBox, Vec<u8>) = if opening {
        let marker = Log::new(Level::INFO, "Makoto registered proof opening".to_owned());
        let bytes = norito::codec::encode_adaptive(&marker);
        (marker.into(), bytes)
    } else {
        let bytes = norito::codec::encode_adaptive(&instruction);
        (instruction.into(), bytes)
    };
    let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
        Executable::from(vec![operation]),
        FeePaymentIntent::authority(vec![], None),
        Default::default(),
    ))?;
    let quote = account
        .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
        .await?;
    payload.fee_payment = quote.intent;
    let tx = account.sign_transaction(payload)?;
    fs::write(
        path.with_extension("signed.nrt"),
        norito::encode_canonical(&tx)?,
    )?;
    fs::write(path, bare)?;
    let hash = account.submit_transaction_and_wait(&tx).await?;
    println!("{hash:?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torii_list_record_recovers_opaque_key_bytes_and_fixed_digests() {
        let mut record = VerifyingKeyRecord::new(
            3,
            "pipa-r/pasta/confidential-transfer-v1",
            BackendTag::NativePipaRPasta,
            "vesta",
            [1; 32],
            [2; 32],
        );
        record.key = Some(VerifyingKeyBox::new(BACKEND.into(), vec![0, 255, 17]));
        record.vk_len = 3;
        record.status = ConfidentialStatus::Active;
        let mut view = norito::json::to_value(&record).unwrap();
        let map = view.as_object_mut().unwrap();
        map.insert("commitment".into(), hex::encode(record.commitment).into());
        map.insert(
            "public_inputs_schema_hash".into(),
            hex::encode(record.public_inputs_schema_hash).into(),
        );
        map.insert("status".into(), "Active".into());
        map.insert(
            "key".into(),
            norito::json!({"backend": BACKEND, "bytes_b64": "AP8R"}),
        );
        assert_eq!(list_record(view.clone()).unwrap(), record);
        view.as_object_mut()
            .unwrap()
            .insert("commitment".into(), "ff".into());
        assert!(list_record(view).is_err());
    }
}
