//! Owner-private Ed25519 identities for the authenticated wallet pipe.
//!
//! Creation is explicit. The worker binds the complete ordered role selection,
//! network and chain prefix to the ciphertext. Only public identities survive
//! open. No protocol can be offered for execution from this inventory alone.
#[path = "privacy_wallet_setup_ace.rs"]
mod ace;
#[path = "privacy_wallet_setup_bootle.rs"]
mod bootle;
#[path = "privacy_wallet_setup_credentials.rs"]
mod credentials;
#[path = "privacy_wallet_setup_pools.rs"]
mod managed;

use super::{CommandKind, MAX_PATH_BYTES, WorkerError};
use iroha_core_privacy::privacy_profiles::compiled_privacy_profile_catalog_v1;
use iroha_crypto::{
    Algorithm, PrivateKey, PublicKey,
    encryption::{ChaCha20Poly1305, SymmetricEncryptor},
};
use iroha_data_model::{
    asset::AssetBalanceScope,
    isi::{InstructionBox, privacy::BootstrapPrivacyOrchardPoolV1},
    prelude::{AccountId, AssetDefinitionId},
    privacy::{
        PrivacyCompiledProfileResultV1, PrivacyOrchardPoolBootstrapV1, PrivacyPoolIdV1,
        PrivacyRuntimeProtocolIdV1,
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use norito::json::{self, Value};
use rand::{TryRng as _, rngs::SysRng};
use std::{fs::File, path::Path};
use zeroize::Zeroizing;

const LOCK: &str = "role-vault.lock";
const STORE: &str = "ed25519-roles.v1";
const MAX_ROLES: usize = 64;
const MAX_REQUEST: usize = 16 * 1024;
const MAX_SEALED: usize = MAX_ROLES * 32 + 64;
const INVALID: &str = "privacy_invalid_request";
const REFUSED: &str = "privacy_vault_io_or_authentication_failed";
const LOCKED: &str = "privacy_vault_locked";

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Default)]
pub(super) struct Session(Option<Opened>);

struct Opened {
    directory: PrivateDirectory,
    lock: File,
    sealed: Zeroizing<Vec<u8>>,
    prefix: u16,
    public: Value,
}

impl Session {
    pub(super) fn request(
        &mut self,
        kind: CommandKind,
        payload: &[u8],
    ) -> std::result::Result<Vec<u8>, WorkerError> {
        let result = match kind {
            CommandKind::RoleVaultStatus if payload == b"{}" => self.status(),
            CommandKind::OpenRoleVault if self.0.is_none() => self.open(payload),
            CommandKind::BuildPublicSetup => self.build_setup(payload),
            _ => Err(INVALID),
        };
        let response = match result {
            Ok(value) => norito::json!({"ok": true, "result": value}),
            Err(code) => norito::json!({"ok": false, "error": code}),
        };
        json::to_json_bounded(&response, 128 * 1024)
            .map(String::into_bytes)
            .map_err(|_| WorkerError::CapacityExceeded)
    }

    fn checked(&mut self) -> Result<&Opened> {
        let opened = self.0.as_ref().ok_or(LOCKED)?;
        if opened.check().is_err() {
            self.0 = None;
            return Err(REFUSED);
        }
        self.0.as_ref().ok_or(LOCKED)
    }

    fn status(&mut self) -> Result<Value> {
        Ok(self.checked()?.public.clone())
    }

    fn build_setup(&mut self, payload: &[u8]) -> Result<Value> {
        let opened = self.checked()?;
        let value =
            super::validate_canonical_json_bytes(payload, MAX_REQUEST, WorkerError::InvalidPayload)
                .map_err(|_| INVALID)?;
        let fields = value.as_object().ok_or(INVALID)?;
        let network = fields
            .get("network_id_hex")
            .and_then(Value::as_str)
            .ok_or(INVALID)?;
        if fields.len() != 4
            || opened.public.get("network_id").and_then(Value::as_str) != Some(network)
        {
            return Err(INVALID);
        }
        let instruction = selected_setup(
            fields
                .get("protocol")
                .and_then(Value::as_str)
                .ok_or(INVALID)?,
            fields
                .get("setup_step")
                .and_then(Value::as_str)
                .ok_or(INVALID)?,
            fields
                .get("public_params")
                .and_then(Value::as_object)
                .ok_or(INVALID)?,
            opened.prefix,
        )?;
        let wire = norito::to_bytes(&instruction).map_err(|_| INVALID)?;
        Ok(norito::json!({"network_id_hex": network, "instruction_hex": (hex::encode(wire))}))
    }

    fn open(&mut self, payload: &[u8]) -> Result<Value> {
        // The raw key is borrowed from the authenticated frame and wiped with
        // that frame. Only public data enters the JSON parser or serializer.
        let (public, key) = payload.split_last_chunk::<32>().ok_or(INVALID)?;
        let value =
            super::validate_canonical_json_bytes(public, MAX_REQUEST, WorkerError::InvalidPayload)
                .map_err(|_| INVALID)?;
        let fields = value.as_object().ok_or(INVALID)?;
        if fields.len() != 5 || key.iter().all(|&byte| byte == 0) {
            return Err(INVALID);
        }
        let directory = fields
            .get("vault_dir")
            .and_then(Value::as_str)
            .ok_or(INVALID)?;
        let network = fields
            .get("network_id")
            .and_then(Value::as_str)
            .ok_or(INVALID)?;
        let create = fields
            .get("create")
            .and_then(Value::as_bool)
            .ok_or(INVALID)?;
        let prefix = fields
            .get("chain_discriminant")
            .and_then(Value::as_u64)
            .and_then(|id| u16::try_from(id).ok())
            .ok_or(INVALID)?;
        let ids = fields
            .get("wallet_ids")
            .and_then(Value::as_array)
            .ok_or(INVALID)?;
        let mut network_bytes = [0u8; 32];
        hex::decode_to_slice(network, &mut network_bytes).map_err(|_| INVALID)?;
        if directory.len() > MAX_PATH_BYTES
            || !Path::new(directory).is_absolute()
            || hex::encode(network_bytes) != network
            || network_bytes[31] & 1 != 1
            || !(1..=MAX_ROLES).contains(&ids.len())
        {
            return Err(INVALID);
        }
        let mut roles = Vec::with_capacity(ids.len());
        for value in ids {
            let role = value.as_str().ok_or(INVALID)?;
            if !(1..=64).contains(&role.len())
                || !role.as_bytes()[0].is_ascii_lowercase()
                || !role
                    .bytes()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'_')
                || roles.last().is_some_and(|last| *last >= role)
            {
                return Err(INVALID);
            }
            roles.push(role);
        }

        // All context is public. The encrypted plaintext is one independent
        // 32-byte Ed25519 seed per role in this exact, authenticated order.
        let aad = json::to_json(&norito::json!({
            "purpose": "iroha-role-vault-ed25519-v1", "network_id": network,
            "chain_discriminant": prefix, "wallet_ids": (ids.clone())
        }))
        .map_err(|_| INVALID)?;
        let (profiles, protocols) = profiles()?;
        let cipher =
            SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(key).map_err(|_| REFUSED)?;
        let directory = if create {
            PrivateDirectory::open_or_create(directory)
        } else {
            PrivateDirectory::open(directory)
        }
        .map_err(|_| REFUSED)?;
        let lock = if create {
            if !directory.entries(1).map_err(|_| REFUSED)?.is_empty() {
                return Err(REFUSED);
            }
            directory.create_lock(LOCK)
        } else {
            directory.open_existing_lock(LOCK)
        }
        .map_err(|_| REFUSED)?;
        lock.try_lock().map_err(|_| REFUSED)?;
        directory
            .require_same_lock(LOCK, &lock)
            .map_err(|_| REFUSED)?;
        if create {
            let mut seeds = Zeroizing::new(vec![0; roles.len() * 32]);
            SysRng.try_fill_bytes(&mut seeds).map_err(|_| REFUSED)?;
            let sealed = cipher
                .encrypt_easy(aad.as_bytes(), seeds.as_slice())
                .map_err(|_| REFUSED)?;
            directory
                .write_atomic(STORE, &sealed, PublishMode::CreateNew)
                .map_err(|_| REFUSED)?;
        }
        let sealed = directory.read(STORE, MAX_SEALED).map_err(|_| REFUSED)?;
        let mut seeds = Zeroizing::new(Vec::new());
        cipher
            .decrypt_easy_into(aad.as_bytes(), sealed.as_slice(), &mut seeds)
            .map_err(|_| REFUSED)?;
        if seeds.len() != 32 * roles.len() {
            return Err(REFUSED);
        }
        let mut wallets = Vec::new();
        for (role, seed) in roles.into_iter().zip(seeds.as_chunks::<32>().0) {
            let private = PrivateKey::from_bytes(Algorithm::Ed25519, seed).map_err(|_| REFUSED)?;
            let account = AccountId::new(PublicKey::from(private))
                .to_i105_for_discriminant(prefix)
                .map_err(|_| REFUSED)?;
            wallets.push(norito::json!({
                "wallet_id": role, "role": role, "purpose": "transaction_signing", "account_id": account
            }));
        }
        let opened = Opened {
            directory,
            lock,
            sealed,
            prefix,
            public: norito::json!({
                "network_id": network, "wallets": wallets, "protocols": protocols, "pending_actions": []
            }),
        };
        opened.check()?;
        self.0 = Some(opened);
        Ok(norito::json!({"network_id": network, "profiles": profiles}))
    }
}

/// Construct only the public Global Orchard bootstrap. The reserve must be
/// an explicit canonical account on the selected chain. No wallet role,
/// display name or fee asset supplies a default.
pub(crate) fn orchard_pool_instruction(
    pool_id_hex: &str,
    asset: &str,
    reserve_account: &str,
    prefix: u16,
) -> Result<InstructionBox> {
    let mut pool = [0u8; 32];
    hex::decode_to_slice(pool_id_hex, &mut pool).map_err(|_| INVALID)?;
    let definition = AssetDefinitionId::parse_address_literal(asset).map_err(|_| INVALID)?;
    if hex::encode(pool) != pool_id_hex || definition.to_string() != asset {
        return Err(INVALID);
    }
    let account =
        crate::parse_selected_account_id_native(reserve_account, "reserve_account", prefix)
            .map_err(|_| INVALID)?;
    let bootstrap = PrivacyOrchardPoolBootstrapV1::new(
        PrivacyPoolIdV1::new(pool),
        definition,
        AssetBalanceScope::Global,
        account,
    )
    .map_err(|_| INVALID)?;
    Ok(BootstrapPrivacyOrchardPoolV1::new(bootstrap).into())
}

/// Rebuild a typed instruction from independently selected canonical fields.
pub(crate) fn public_setup_from_json(
    protocol: &str,
    step: &str,
    public_params: &str,
    prefix: u16,
) -> Result<InstructionBox> {
    let value = super::validate_canonical_json_bytes(
        public_params.as_bytes(),
        MAX_REQUEST,
        WorkerError::InvalidPayload,
    )
    .map_err(|_| INVALID)?;
    selected_setup(protocol, step, value.as_object().ok_or(INVALID)?, prefix)
}

fn selected_setup(
    protocol: &str,
    step: &str,
    params: &json::Map,
    prefix: u16,
) -> Result<InstructionBox> {
    if step != "bootstrap_pool" {
        if protocol == PrivacyRuntimeProtocolIdV1::ZkAcePqAuthorizationV1.canonical_label() {
            return ace::build(step, params, prefix);
        }
        if protocol == PrivacyRuntimeProtocolIdV1::IrohaBootleLanternAnoncredV1.canonical_label() {
            return bootle::build(step, params);
        }
        return credentials::build(protocol, step, params);
    }
    if protocol != PrivacyRuntimeProtocolIdV1::OrchardHalo2ActionsV1.canonical_label() {
        return managed::build(protocol, params, prefix);
    }
    if params.len() != 3 {
        return Err(INVALID);
    }
    let text = |key: &str| params.get(key).and_then(Value::as_str).ok_or(INVALID);
    orchard_pool_instruction(
        text("pool_id_hex")?,
        text("asset")?,
        text("reserve_account")?,
        prefix,
    )
}

impl Opened {
    fn check(&self) -> Result<()> {
        self.directory
            .require_same_lock(LOCK, &self.lock)
            .map_err(|_| REFUSED)?;
        if self.directory.entries(2).map_err(|_| REFUSED)?.len() != 2
            || self
                .directory
                .read(STORE, MAX_SEALED)
                .map_err(|_| REFUSED)?
                .as_slice()
                != self.sealed.as_slice()
        {
            return Err(REFUSED);
        }
        self.directory
            .require_same_lock(LOCK, &self.lock)
            .map_err(|_| REFUSED)
    }
}

fn profiles() -> Result<(Vec<Value>, Vec<Value>)> {
    let catalog = compiled_privacy_profile_catalog_v1().map_err(|_| REFUSED)?;
    let mut profiles = Vec::new();
    let mut protocols = Vec::new();
    for row in catalog.protocols {
        let id = row.protocol_id.canonical_label();
        // TODO: Enable each action only after native preparation, signed
        // envelope recovery and authenticated settlement are implemented.
        protocols.push(norito::json!({"protocol_id": id, "ready": false}));
        if let PrivacyCompiledProfileResultV1::Available(p) = row.compiled_profile {
            profiles.push(norito::json!({
                "protocol": id,
                "parameter_id": (hex::encode(p.parameter_id.as_bytes())),
                "parameter_digest": (hex::encode(p.parameter_digest.as_bytes())),
                "verifier_digest": (hex::encode(p.verifier_digest.as_bytes())),
                "statement_schema_digest": (hex::encode(p.statement_schema_digest.as_bytes())),
                "engine_manifest_digest": (hex::encode(p.engine_manifest_digest.as_bytes()))
            }));
        }
    }
    Ok((profiles, protocols))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(path: &Path, create: bool) -> Value {
        norito::json!({
            "vault_dir": (path.to_str().unwrap()),
            "wallet_ids": ["alice", "bob"], "create": create,
            "chain_discriminant": 369u16, "network_id": (hex::encode([0x35;32]))
        })
    }

    fn open(session: &mut Session, request: &Value, key: u8) -> Result<Value> {
        let mut bytes = Zeroizing::new(json::to_json(request).unwrap().into_bytes());
        bytes.extend_from_slice(&[key; 32]);
        session.open(&bytes)
    }

    #[test]
    fn authenticated_status_before_open_is_locked_without_vault_access() {
        use crate::privacy_wallet_worker::{
            AuthenticatedFrame, decode_frame, encode_frame, run_pipe_session,
        };
        let key = [0x53; 32];
        let request = AuthenticatedFrame {
            kind: CommandKind::RoleVaultStatus,
            sequence: 1,
            payload: b"{}".to_vec(),
        };
        let wire = encode_frame(&request, &key).unwrap();
        let mut answer = Vec::new();
        run_pipe_session(&mut wire.as_slice(), &mut answer, Zeroizing::new(key)).unwrap();
        let frame = decode_frame(&answer, &key).unwrap();
        assert!(matches!(frame.kind, CommandKind::RoleVaultStatus));
        assert_eq!(frame.sequence, 1);
        assert_eq!(
            json::parse_value(std::str::from_utf8(&frame.payload).unwrap()).unwrap(),
            norito::json!({"error": LOCKED, "ok": false})
        );
    }

    #[test]
    fn managed_pools_bind_the_protocol_and_node_derived_genesis() {
        use iroha_data_model::{
            isi::privacy::BootstrapPrivacyProofManagedPoolV1,
            privacy::PrivacyProofManagedPoolBootstrapV1 as Bootstrap,
        };
        use iroha_model_base::{domain::DomainId, name::Name};

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("vault");
        let mut session = Session::default();
        open(&mut session, &input(&path, true), 1).unwrap();
        let status = session.status().unwrap();
        let reserve = status.get("wallets").unwrap().as_array().unwrap()[0]
            .get("account_id")
            .unwrap()
            .as_str()
            .unwrap();
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("app", "universal").unwrap(),
            "test".parse::<Name>().unwrap(),
        )
        .to_string();
        let network = hex::encode([0x35; 32]);
        let pool = hex::encode([0x33; 32]);
        let note = hex::encode([0x11; 32]);
        let other = hex::encode([0x22; 32]);
        let pq = "pq-masp-stark-v1";
        let ivm = "iroha-ivm-private-note-stark-v1";
        let fcmp = "monero-fcmp-plus-plus-v1";
        let notes = norito::json!({"pool_id_hex": (pool.as_str()), "asset": (asset.as_str()),
            "initial_note_commitments_hex": [(note.as_str()), (other.as_str())]});
        let program = norito::json!({"pool_id_hex": (pool.as_str()), "asset": (asset.as_str()),
            "initial_note_commitments_hex": [(note.as_str()), (other.as_str())],
            "program_id_hex": (hex::encode([0x44;32])), "reserve_account": reserve});
        let outputs = norito::json!({"pool_id_hex": (pool.as_str()), "asset": (asset.as_str()),
        "initial_outputs": [{
            "output_key_hex": "8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c",
            "linking_tag_generator_hex": "8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394",
            "amount_commitment_hex": "ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1"
        }]});
        for (protocol, params) in [(pq, &notes), (ivm, &program), (fcmp, &outputs)] {
            let payload = norito::json!({"network_id_hex": (network.as_str()), "protocol": protocol,
                "setup_step": "bootstrap_pool", "public_params": (params.clone())});
            let result = session
                .build_setup(json::to_json(&payload).unwrap().as_bytes())
                .unwrap();
            let original = public_setup_from_json(
                protocol,
                "bootstrap_pool",
                &json::to_json(params).unwrap(),
                369,
            )
            .unwrap();
            assert_eq!(
                hex::encode(norito::to_bytes(&original).unwrap()),
                result.get("instruction_hex").unwrap().as_str().unwrap()
            );
            let typed = &original
                .as_any()
                .downcast_ref::<BootstrapPrivacyProofManagedPoolV1>()
                .unwrap()
                .bootstrap;
            assert_eq!(typed.protocol_id().canonical_label(), protocol);
            assert_eq!(typed.asset_definition_id().to_string(), asset);
            assert_eq!(
                typed.initial_note_commitments().map(|items| items.len()),
                (protocol != fcmp).then_some(2)
            );
            if let Bootstrap::IrohaIvmPrivateNoteStarkV1(data) = typed {
                assert_eq!(data.public_balance_scope, AssetBalanceScope::Global);
                assert_eq!(
                    data.reserve_account.to_i105_for_discriminant(369).unwrap(),
                    reserve
                );
                assert_eq!(data.program_id.as_bytes(), &[0x44; 32]);
            }
        }
        for (protocol, wrong_params) in [
            (ivm, &notes),
            (fcmp, &program),
            (pq, &outputs),
            (pq, &program),
            ("unknown", &notes),
        ] {
            assert!(
                selected_setup(
                    protocol,
                    "bootstrap_pool",
                    wrong_params.as_object().unwrap(),
                    369
                )
                .is_err()
            );
        }
        assert!(selected_setup(ivm, "bootstrap_pool", program.as_object().unwrap(), 117).is_err());
        for changed in [
            vec![],
            vec![note.clone(), note.clone()],
            vec![other.clone(), note.clone()],
            vec!["00".repeat(32)],
            vec!["AA".repeat(32)],
        ] {
            let mut params = notes.as_object().unwrap().clone();
            params.insert(
                "initial_note_commitments_hex".into(),
                Value::Array(changed.into_iter().map(Value::String).collect()),
            );
            assert!(selected_setup(pq, "bootstrap_pool", &params, 369).is_err());
        }
        let mut bad = outputs.as_object().unwrap().clone();
        bad.get_mut("initial_outputs")
            .unwrap()
            .as_array_mut()
            .unwrap()[0]
            .as_object_mut()
            .unwrap()
            .insert(
                "output_key_hex".into(),
                Value::String("01".to_owned() + &"00".repeat(31)),
            );
        assert!(selected_setup(fcmp, "bootstrap_pool", &bad, 369).is_err());
    }
    #[test]
    fn orchard_setup_binds_selection_and_builds_one_global_instruction() {
        use iroha_model_base::{domain::DomainId, name::Name};
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("vault");
        let mut session = Session::default();
        assert_eq!(session.build_setup(b"{}"), Err(LOCKED));
        open(&mut session, &input(&path, true), 1).unwrap();
        let status = session.status().unwrap();
        let reserve = status.get("wallets").unwrap().as_array().unwrap()[0]
            .get("account_id")
            .unwrap()
            .as_str()
            .unwrap();
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("app", "universal").unwrap(),
            "orchard".parse::<Name>().unwrap(),
        );
        let network = hex::encode([0x35; 32]);
        let request = norito::json!({
            "network_id_hex": (network.as_str()), "protocol": "orchard-halo2-actions-v1",
            "setup_step": "bootstrap_pool", "public_params": {
                "pool_id_hex": (hex::encode([0xaa; 32])),
                "asset": (asset.to_string()), "reserve_account": reserve
            }
        });
        let payload = json::to_json(&request).unwrap();
        let reply = session
            .request(CommandKind::try_from(19).unwrap(), payload.as_bytes())
            .unwrap();
        let json = json::parse_value(std::str::from_utf8(&reply).unwrap()).unwrap();
        let result = json.get("result").unwrap();
        assert_eq!(
            result.get("network_id_hex").unwrap().as_str(),
            Some(network.as_str())
        );
        let wire = hex::decode(result.get("instruction_hex").unwrap().as_str().unwrap()).unwrap();
        let instruction = norito::decode_from_bytes::<InstructionBox>(&wire).unwrap();
        let typed = instruction
            .as_any()
            .downcast_ref::<BootstrapPrivacyOrchardPoolV1>()
            .unwrap();
        assert_eq!(typed.bootstrap.pool_id, PrivacyPoolIdV1::new([0xaa; 32]));
        assert_eq!(typed.bootstrap.asset_definition_id, asset);
        assert_eq!(
            typed.bootstrap.public_balance_scope,
            AssetBalanceScope::Global
        );
        assert_eq!(
            typed
                .bootstrap
                .reserve_account
                .to_i105_for_discriminant(369)
                .unwrap(),
            reserve
        );
        assert_eq!(norito::to_bytes(&instruction).unwrap(), wire);
        for (field, value) in [
            ("network_id_hex", hex::encode([0x37; 32])),
            ("protocol", "pq-masp-stark-v1".to_owned()),
            ("setup_step", "shield".to_owned()),
            ("extra", String::new()),
        ] {
            let mut changed = request.clone();
            changed
                .as_object_mut()
                .unwrap()
                .insert(field.into(), Value::String(value));
            assert_eq!(
                session.build_setup(json::to_json(&changed).unwrap().as_bytes()),
                Err(INVALID)
            );
        }
        for (field, value) in [
            ("asset", "ds#app.universal".to_owned()),
            (
                "reserve_account",
                typed
                    .bootstrap
                    .reserve_account
                    .to_i105_for_discriminant(117)
                    .unwrap(),
            ),
            ("pool_id_hex", "00".repeat(32)),
            ("pool_id_hex", "AA".repeat(32)),
            ("pool_id_hex", "aa".repeat(31)),
            ("public_balance_scope", "Global".to_owned()),
        ] {
            let mut changed = request.clone();
            changed
                .as_object_mut()
                .unwrap()
                .get_mut("public_params")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(field.into(), Value::String(value));
            assert_eq!(
                session.build_setup(json::to_json(&changed).unwrap().as_bytes()),
                Err(INVALID)
            );
        }
        assert_eq!(
            session.build_setup(format!(" {payload}").as_bytes()),
            Err(INVALID)
        );
        assert_eq!(session.status().unwrap(), status);
        std::fs::write(path.join(STORE), b"changed").unwrap();
        assert_eq!(session.build_setup(payload.as_bytes()), Err(REFUSED));
        assert_eq!(session.status(), Err(LOCKED));
    }

    #[test]
    fn invalid_request_never_creates_files() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("vault");
        let request = input(&path, true);
        let mut session = Session::default();
        for (field, wrong) in [
            ("wallet_ids", norito::json!(["bob", "alice"])),
            ("wallet_ids", norito::json!(["alice", "alice"])),
            ("wallet_ids", norito::json!(["../alice"])),
            ("wallet_ids", norito::json!([])),
            ("network_id", Value::String(hex::encode([0x22; 32]))),
            ("chain_discriminant", norito::json!(65536u32)),
            ("extra", Value::Bool(true)),
        ] {
            let mut invalid = request.clone();
            invalid.as_object_mut().unwrap().insert(field.into(), wrong);
            assert_eq!(open(&mut session, &invalid, 1), Err(INVALID));
        }
        assert_eq!(open(&mut session, &request, 0), Err(INVALID));
        assert_eq!(open(&mut session, &input(&path, false), 1), Err(REFUSED));
        assert!(!path.exists());
    }

    #[test]
    fn durable_roles_are_exclusive_and_bound_to_all_inputs() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("vault");
        let mut session = Session::default();
        let create = input(&path, true);
        let reopen = input(&path, false);
        let result = open(&mut session, &create, 1).unwrap();
        assert!(
            !result
                .get("profiles")
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
        let status = session.status().unwrap();
        let wallets = status.get("wallets").unwrap().as_array().unwrap();
        assert_eq!(wallets.len(), 2);
        assert_ne!(wallets[0].get("account_id"), wallets[1].get("account_id"));
        let protocols = status.get("protocols").unwrap().as_array().unwrap();
        assert_eq!(protocols.len(), 12);
        assert!(
            protocols
                .iter()
                .all(|row| row.get("ready") == Some(&Value::Bool(false)))
        );
        assert!(
            status
                .get("pending_actions")
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );
        let mut other = Session::default();
        assert_eq!(open(&mut other, &reopen, 1), Err(REFUSED));
        drop(session);
        let file = path.join(STORE);
        let original = std::fs::read(&file).unwrap();
        assert_eq!(open(&mut other, &create, 1), Err(REFUSED));
        assert_eq!(open(&mut other, &reopen, 2), Err(REFUSED));
        for (field, wrong) in [
            ("network_id", Value::String(hex::encode([0x37; 32]))),
            ("wallet_ids", norito::json!(["alice", "eve"])),
            ("chain_discriminant", norito::json!(117u16)),
        ] {
            let mut wrong_request = reopen.clone();
            wrong_request
                .as_object_mut()
                .unwrap()
                .insert(field.into(), wrong);
            assert_eq!(open(&mut other, &wrong_request, 1), Err(REFUSED));
        }
        assert_eq!(open(&mut other, &reopen, 1).unwrap(), result);
        assert_eq!(other.status().unwrap(), status);
        assert_eq!(std::fs::read(&file).unwrap(), original);
        let mut damaged = original;
        damaged[0] ^= 1;
        std::fs::write(&file, damaged).unwrap();
        assert_eq!(other.status(), Err(REFUSED));
        assert_eq!(other.status(), Err(LOCKED));
        assert_eq!(open(&mut other, &reopen, 1), Err(REFUSED));
    }
}
