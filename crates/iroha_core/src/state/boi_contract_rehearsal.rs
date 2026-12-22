//! DIAGNOSTIC ONLY, NEVER DEPLOYED: rehearse contract lifecycle and call transactions on the
//! temporary State owned by an authenticated offline replay.
//!
//! Each step runs one real transaction body through the production Network attempt in its own
//! successor overlay and, when it succeeds, publishes that World overlay to the in-memory
//! temporary State only, so later steps and Torii views observe it. There is no block, vote, QC,
//! Kura write or real signature: transactions name the real authority but are signed by a throwaway
//! key and enter below signature admission. Signature admission is therefore not rehearsed.
#![allow(missing_docs, clippy::too_many_lines, clippy::missing_errors_doc)]

use super::*;
use crate::{
    exec_witness,
    smartcontracts::{Execute as _, ivm::cache::IvmCache, triggers::set::SetReadOnly as _},
    state::{
        State, StateReadOnly, WorldReadOnly, network_policy_routes::CapturedNetworkPolicyRoute,
        world_projection::WorldStateAccumulator,
    },
    tx::AcceptedTransaction,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{Account, AccountId},
    block::{BlockHeader, execution_output::ExecutionInputs},
    isi::{
        InstructionBox, Register,
        smart_contract_code::{RegisterSmartContractBytes, RegisterSmartContractCode},
    },
    smart_contract::{ContractAddress, ContractArtifactId},
    transaction::{
        Executable, FeePaymentIntent, TransactionBuilder, executable::ContractInvocation,
    },
    trigger::TriggerId,
};
use iroha_primitives::json::Json;
use mv::storage::StorageReadOnly as _;
use norito::json::Value;
use std::num::NonZeroU64;

struct One<'a>(&'a TransactionEntrypoint);
impl ExecutionInputs for One<'_> {
    fn input_count(&self) -> usize {
        1
    }
    fn input_at(&self, index: usize) -> Option<&TransactionEntrypoint> {
        (index == 0).then_some(self.0)
    }
}

fn throwaway() -> KeyPair {
    KeyPair::from_seed(b"boi-c10-rehearsal-throwaway".to_vec(), Algorithm::Ed25519)
}
fn state_prefix(address: &ContractAddress) -> String {
    let digest = hex::encode(Hash::new(address.to_string().as_bytes()).as_ref());
    format!("sc/{digest}/")
}

impl State {
    fn boi_guard(&self) -> Result<(), String> {
        if self.kura.is_temporary_staging() {
            Ok(())
        } else {
            Err("contract rehearsal requires the owned temporary replay store".into())
        }
    }

    /// Hand one contract's lifecycle to a disposable account, so that a real manifest signature can
    /// be rehearsed without the owner's key. Copies the owner's direct permissions.
    pub fn boi_adopt(&self, address: &ContractAddress, who: &AccountId) -> Result<Value, String> {
        use iroha_data_model::smart_contract::ContractLifecycleOwnerV1;
        self.boi_guard()?;
        let (mut block, ()) = self
            .block_with_owned_start_stages(
                self.boi_header()?,
                |_| Ok::<_, String>(()),
                |_, captured| Ok(captured),
            )
            .map_err(|error| format!("overlay acquisition failed: {error:?}"))?;
        let mut tx = block
            .try_transaction()
            .map_err(|error| format!("transaction admission refused: {error:?}"))?;
        if tx.world.account(who).is_err() {
            Register::account(Account::new(who.clone()))
                .execute(who, &mut tx)
                .map_err(|error| format!("disposable account: {error}"))?;
        }
        let binding =
            tx.world.contract_subject_bindings.get_mut(address).ok_or("contract is not bound")?;
        let previous = match &binding.lifecycle.owner {
            ContractLifecycleOwnerV1::Account(owner) => owner.clone(),
            other => return Err(format!("unexpected owner {other:?}")),
        };
        binding.lifecycle.owner = ContractLifecycleOwnerV1::Account(who.clone());
        let grants = tx.world.account_permissions.get(&previous).cloned();
        if let Some(grants) = grants {
            tx.world.account_permissions.insert(who.clone(), grants);
        }
        tx.apply();
        block.boi_commit_world_overlay().map_err(|error| format!("{error:?}"))?;
        Ok(norito::json!({"from": (previous.to_string()), "to": (who.to_string())}))
    }

    /// Lifecycle record, artifact header, triggers, grants and a digest of every stored row.
    pub fn boi_observe(&self, addresses: &[ContractAddress], rows: bool) -> Result<Value, String> {
        self.boi_guard()?;
        let view = self.view();
        let world = view.world();
        let mut out = Vec::new();
        for address in addresses {
            let binding = world.contract_subject_bindings().get(address);
            let active = world.contract_instances().get(address).copied();
            let subject = address.subject_id();
            let prefix = state_prefix(address);
            let mut digest = blake3::Hasher::new();
            let mut names = std::collections::BTreeMap::<String, u64>::new();
            let mut listed = Vec::new();
            for (path, value) in world.smart_contract_state().iter() {
                let text = path.to_string();
                let Some(rest) = text.strip_prefix(&prefix) else { continue };
                digest.update(&(text.len() as u64).to_le_bytes());
                digest.update(text.as_bytes());
                digest.update(&(value.len() as u64).to_le_bytes());
                digest.update(value);
                *names.entry(rest.split('/').next().unwrap_or("").to_owned()).or_default() += 1;
                if rows {
                    listed.push(norito::json!({"path": rest, "bytes": (value.len() as u64),
                        "blake3": (blake3::hash(value).to_hex().to_string())}));
                }
            }
            let mut artifact = Value::Null;
            let mut triggers = Vec::new();
            if let Some(hash) = active {
                let id = ContractArtifactId::for_address(address, hash).map_err(|e| e.to_string())?;
                if let Some(bytes) = world.contract_code().get(&id) {
                    artifact = norito::json!({"bytes": (bytes.len() as u64),
                        "header": (hex::encode(&bytes[..bytes.len().min(50)]))});
                }
                if let Some(entrypoints) =
                    world.contract_manifests().get(&id).and_then(|m| m.entrypoints.as_ref())
                {
                    for descriptor in entrypoints.iter().flat_map(|e| e.triggers.iter()) {
                        let registered = world.triggers().inspect_by_id(&descriptor.id, |action| {
                            (action.authority().to_string(), format!("{:?}", action.repeats()))
                        });
                        triggers.push(norito::json!({"id": (descriptor.id.to_string()),
                            "registered": (registered.is_some()),
                            "authority": (registered.as_ref().map(|r| r.0.clone())),
                            "repeats": (registered.map(|r| r.1))}));
                    }
                }
            }
            let grants = |who: &AccountId| -> Vec<String> {
                world.account_permissions().get(who).map_or_else(Vec::new, |set| {
                    set.iter().map(|p| format!("{} {}", p.name(), p.payload())).collect()
                })
            };
            let owner = binding.map(|b| format!("{:?}", b.lifecycle.owner));
            let owner_grants = binding.and_then(|b| match &b.lifecycle.owner {
                iroha_data_model::smart_contract::ContractLifecycleOwnerV1::Account(id) => {
                    Some(grants(id))
                }
                _ => None,
            });
            out.push(norito::json!({
                "address": (address.to_string()),
                "active": (active.map(|h| h.to_string())),
                "retained": (binding.and_then(|b| b.lifecycle.retained_code_hash).map(|h| h.to_string())),
                "revision": (binding.map(|b| b.lifecycle.revision)),
                "owner": owner,
                "origin": (binding.map(|b| format!("{:?}", b.lifecycle.origin))),
                "pendingTransition": (crate::smartcontracts::code::pending_contract_lifecycle(world, address)
                    .map(|p| p.map(|p| format!("{p:?}"))).map_err(|e| e.to_string())?),
                "pendingOwner": (binding.map(|b| format!("{:?}", b.lifecycle.pending_owner))),
                "hold": (binding.map(|b| b.lifecycle.emergency_hold.is_some())),
                "subject": (subject.to_string()),
                "subjectRegistered": (world.accounts().get(&subject).is_some()),
                "subjectGrants": (grants(&subject)),
                "ownerGrants": owner_grants,
                "artifact": artifact,
                "triggers": triggers,
                "stateRows": (names.values().sum::<u64>()),
                "stateNames": names,
                "stateDigest": (digest.finalize().to_hex().to_string()),
                "rows": listed
            }));
        }
        Ok(norito::json!({"height": (view.height() as u64), "contracts": out}))
    }

    fn boi_header(&self) -> Result<BlockHeader, String> {
        let view = self.view();
        let tip = view.native_execution_tip().ok_or("authenticated native parent is absent")?;
        let height = NonZeroU64::new(tip.height() + 1).ok_or("invalid successor height")?;
        Ok(BlockHeader::new(
            height,
            Some(tip.iroha_hash()),
            None,
            tip.creation_time_ms() + 1_000,
            0,
        ))
    }

    /// Store an artifact and its manifest as a throwaway registered account.
    pub fn boi_register_artifact(
        &self,
        address: &ContractAddress,
        code: Vec<u8>,
    ) -> Result<Value, String> {
        self.boi_guard()?;
        let keys = throwaway();
        let who = AccountId::new(keys.public_key().clone());
        let (mut block, ()) = self
            .block_with_owned_start_stages(
                self.boi_header()?,
                |_| Ok::<_, String>(()),
                |_, captured| Ok(captured),
            )
            .map_err(|error| format!("overlay acquisition failed: {error:?}"))?;
        let verified = crate::smartcontracts::ivm::verify_contract_in_world(
            &block.world,
            &code,
            &self.ivm_execution_budget(),
        )
        .map_err(|error| format!("the node's verifier refuses this artifact: {error}"))?;
        let artifact_id = ContractArtifactId::for_address(address, verified.code_hash)
            .map_err(|error| error.to_string())?;
        let signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let manifest = verified
            .manifest
            .clone()
            .try_signed(signing.context(), signing.max_frame_bytes(), &keys)
            .map_err(|error| error.to_string())?;
        let mut tx = block
            .try_transaction()
            .map_err(|error| format!("transaction admission refused: {error:?}"))?;
        if tx.world.account(&who).is_err() {
            Register::account(Account::new(who.clone()))
                .execute(&who, &mut tx)
                .map_err(|error| format!("throwaway account: {error}"))?;
        }
        RegisterSmartContractBytes { artifact_id, code: code.clone() }
            .execute(&who, &mut tx)
            .map_err(|error| format!("artifact bytes refused: {error}"))?;
        RegisterSmartContractCode { artifact_id, manifest }
            .execute(&who, &mut tx)
            .map_err(|error| format!("manifest refused: {error}"))?;
        tx.apply();
        block.boi_commit_world_overlay().map_err(|error| format!("{error:?}"))?;
        Ok(norito::json!({"codeHash": (verified.code_hash.to_string()), "bytes": (code.len() as u64)}))
    }

    /// Name the active code and encode the arguments of one contract call.
    pub fn boi_call(
        &self,
        address: &ContractAddress,
        entrypoint: &str,
        payload: Option<&Json>,
    ) -> Result<Executable, String> {
        self.boi_guard()?;
        let view = self.view();
        let hash = view
            .world()
            .contract_instances()
            .get(address)
            .copied()
            .ok_or("contract has no active instance")?;
        let id = ContractArtifactId::for_address(address, hash).map_err(|e| e.to_string())?;
        let manifest =
            view.world().contract_manifests().get(&id).ok_or("contract has no manifest")?;
        let descriptor = manifest
            .entrypoints
            .as_ref()
            .and_then(|all| all.iter().find(|e| e.name == entrypoint))
            .ok_or("entrypoint is absent")?;
        let arguments = match (&descriptor.argument_schema, payload) {
            (Some(schema), Some(payload)) => Some(
                ivm_abi::arguments::encode_argument_record_from_json(schema, payload)
                    .map_err(|error| format!("arguments: {error}"))?
                    .try_into()
                    .map_err(|error: iroha_data_model::transaction::executable::ContractArgumentRecordTooLarge| {
                        format!("arguments: {error:?}")
                    })?,
            ),
            (None, None) => None,
            _ => return Err("arguments do not match the entrypoint".into()),
        };
        Ok(Executable::ContractCall(ContractInvocation {
            contract_address: address.clone(),
            expected_code_hash: hash,
            entrypoint: entrypoint.to_owned(),
            arguments,
        }))
    }

    /// Execute one transaction body through the production Network attempt; keep it when it applies.
    pub fn boi_transaction(
        &self,
        authority: &AccountId,
        executable: Executable,
        gas_limit: Option<u64>,
    ) -> Result<Value, String> {
        self.boi_guard()?;
        let keys = throwaway();
        let build = |intent: FeePaymentIntent| {
            // The real authority's key is never used: this signature does not verify, and nothing
            // below signature admission reads it.
            let draft = TransactionBuilder::new(self.network_id, authority.clone(), intent)
                .with_executable(executable.clone());
            let signature =
                iroha_crypto::Signature::new(keys.private_key(), &draft.payload_hash_bytes());
            draft.build_with_signature(signature)
        };
        let mut header = self.boi_header()?;
        let (intent, charges) = {
            let view = self.view();
            let draft = build(FeePaymentIntent::authority(
                Vec::new(),
                gas_limit.and_then(NonZeroU64::new),
            ));
            let quote = crate::executor::quote_nexus_fee_admission_draft(
                view.world(),
                &view.nexus,
                &view.pipeline,
                &view.zk.gas,
                draft.payload(),
                header.creation_time_ms,
                Some(header.creation_time_ms),
                header.height().get(),
                None,
            )
            .map_err(|error| format!("fee quote refused: {error:?}"))?;
            (quote.recommended_intent, format!("{:?}", quote.quote.charges))
        };
        let signed = build(intent);
        let input = TransactionEntrypoint::External(signed);
        let root = MerkleTree::root_from_typed_leaves(std::iter::once(input.hash()));
        header = BlockHeader::new(
            header.height(),
            header.prev_block_hash(),
            root,
            u64::try_from(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|e| e.to_string())?
                    .as_millis(),
            )
            .map_err(|e| e.to_string())?
                + 1_000,
            0,
        );
        exec_witness::ensure_exec_witness_capture_available()?;
        let (mut block, (recording, routing, policy)) = self
            .block_with_owned_start_stages(
                header,
                |block| {
                    let recording = exec_witness::begin_exec_witness_capture()?;
                    block.bind_original_execution_recorder()?;
                    let accepted = AcceptedTransaction::new_unchecked_entrypoint(std::borrow::Cow::Borrowed(&input));
                    let (routing, policy) =
                        CapturedNetworkPolicyRoute::for_repair_rehearsal(block, &accepted)
                            .map_err(|error| error.to_string())?;
                    Ok::<_, String>((recording, routing, policy))
                },
                |_, captured| Ok(captured),
            )
            .map_err(|error| format!("overlay acquisition failed: {error:?}"))?;
        block.reserve_execution_outputs(1, root.map(Hash::from))?;
        let lifecycle_enabled = block.lifecycle_output_enabled()?;
        let plan = block.execution_output_plan.replace(ExecutionOutputPlanState::Running);
        let Some(ExecutionOutputPlanState::Reserved(mut plan)) = plan else {
            return Err("output reservation lost its owner".into());
        };
        let reservation = plan
            .budget
            .begin(lifecycle::empty(
                ExecutionOutputV1::network_output_limit_rejection(0),
                lifecycle_enabled,
            ))?;
        let mut cache = IvmCache::with_prepared_contract_cache(
            block.pipeline.cache_size,
            block.pipeline_ivm_prepared_cache.clone(),
        );
        let (output, _retained) = network::execute_network_attempt_with_amx(
            &mut block,
            &One(&input),
            &input,
            0,
            0,
            header.height().get(),
            routing,
            &policy,
            Ok(AcceptedTransaction::new_unchecked_entrypoint(std::borrow::Cow::Borrowed(&input))),
            None,
            false,
            reservation,
            &mut cache,
            None,
        )
        .map_err(|error| error.to_string())?;
        let applied = output.result().is_ok();
        let gas = block.gas_used_in_block;
        let result = norito::json::to_value(&output).map_err(|error| error.to_string())?;
        let error = output.result().as_ref().err().map(|reason| format!("{reason:?}"));
        // An applied attempt still has the World tail to write, so its carrier stays open. Nothing
        // here seals or certifies the output row.
        block.execution_output_plan =
            if applied { None } else { Some(ExecutionOutputPlanState::Poisoned) };
        drop(recording);
        if applied {
            block.boi_commit_world_overlay().map_err(|error| format!("commit: {error:?}"))?;
        } else {
            drop(block);
        }
        Ok(norito::json!({"applied": applied, "error": error, "gasUsed": gas,
            "feeQuote": charges, "output": result}))
    }

    /// Digests of what a rebind must not touch: every contract row, and every balance outside
    /// `fee_asset`; plus account, trigger and binding counts.
    pub fn boi_world_digest(&self, fee_asset: &str) -> Result<Value, String> {
        self.boi_guard()?;
        let view = self.view();
        let world = view.world();
        let mut rows = blake3::Hasher::new();
        let mut row_count = 0_u64;
        for (path, value) in world.smart_contract_state().iter() {
            rows.update(path.to_string().as_bytes());
            rows.update(&(value.len() as u64).to_le_bytes());
            rows.update(value);
            row_count += 1;
        }
        let mut assets = blake3::Hasher::new();
        let mut asset_count = 0_u64;
        for (id, value) in world.assets().iter() {
            let id = id.to_string();
            if !id.starts_with(fee_asset) {
                assets.update(format!("{id}={value:?}\n").as_bytes());
                asset_count += 1;
            }
        }
        Ok(norito::json!({"contractRows": row_count,
            "contractRowsDigest": (rows.finalize().to_hex().to_string()),
            "balances": asset_count, "balancesDigest": (assets.finalize().to_hex().to_string()),
            "accounts": (world.accounts().iter().count() as u64),
            "contracts": (world.contract_instances().iter().count() as u64),
            "triggers": (world.triggers().ids_iter().count() as u64)}))
    }

    /// Current balance of one Global bucket.
    pub fn boi_balance(&self, asset: &iroha_data_model::asset::AssetId) -> Result<String, String> {
        self.boi_guard()?;
        let view = self.view();
        Ok(view.world().asset(asset).map_or_else(
            |_| "absent".to_owned(),
            |entry| entry.value().as_ref().to_string(),
        ))
    }

    /// Cold World root of the temporary State.
    pub fn boi_world_root(&self) -> Result<String, String> {
        self.verify_world_state_accumulator()
            .map(|root| root.to_string())
            .map_err(|error| error.to_string())
    }
}

/// Typed instruction helper kept here so the binary needs no instruction JSON.
#[must_use]
pub fn boi_activation(address: ContractAddress, revision: u64, code_hash: Hash) -> InstructionBox {
    iroha_data_model::isi::smart_contract_code::ActivateContractInstance {
        contract_address: address,
        expected_revision: revision,
        code_hash,
    }
    .into()
}
/// Typed by-call trigger execution.
pub fn boi_execute_trigger(id: TriggerId, args: Json) -> InstructionBox {
    iroha_data_model::isi::ExecuteTrigger::new(id).with_args(args).into()
}

/// Propose (first signer) and approve (second signer) exactly one by-call trigger execution.
pub fn boi_multisig(
    network: &iroha_data_model::NetworkId,
    multisig: AccountId,
    nonce: u64,
    inner: Vec<InstructionBox>,
) -> Result<(InstructionBox, InstructionBox), String> {
    use iroha_executor_data_model::isi::multisig::{
        MultisigApprove, MultisigInstructionBox, MultisigProposalId, MultisigProposalNonce,
        MultisigPropose,
    };
    let hash = iroha_crypto::HashOf::new(&inner);
    let nonce = MultisigProposalNonce::new(Hash::new(nonce.to_le_bytes()).into())
        .map_err(|error| format!("invalid proposal nonce: {error:?}"))?;
    let proposal = MultisigProposalId::derive(network, &multisig, &nonce);
    let propose = MultisigPropose::new(multisig.clone(), nonce, inner, None);
    let approve = MultisigApprove::new(multisig, proposal, hash);
    Ok((
        MultisigInstructionBox::from(propose).into(),
        MultisigInstructionBox::from(approve).into(),
    ))
}

impl State {
    /// Stored bytes (hex) of the rows of one contract whose relative path starts with `prefix`.
    pub fn boi_rows(&self, address: &ContractAddress, prefix: &str) -> Result<Value, String> {
        self.boi_guard()?;
        let full = format!("{}{prefix}", state_prefix(address));
        let view = self.view();
        let mut out = std::collections::BTreeMap::new();
        for (path, value) in view.world().smart_contract_state().iter() {
            let text = path.to_string();
            if text.starts_with(&full) {
                out.insert(text[full.len() - prefix.len()..].to_owned(), hex::encode(value));
            }
        }
        Ok(norito::json!(out))
    }

    /// Names and payloads of the direct permissions of one account.
    pub fn boi_grants(&self, who: &AccountId) -> Result<Value, String> {
        self.boi_guard()?;
        let view = self.view();
        let grants: Vec<String> =
            view.world().account_permissions().get(who).map_or_else(Vec::new, |set| {
                set.iter().map(|p| format!("{} {}", p.name(), p.payload())).collect()
            });
        Ok(norito::json!(grants))
    }
}
