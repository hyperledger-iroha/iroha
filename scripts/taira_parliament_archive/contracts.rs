//! File-only contract inventory for the signed admission history. Compiled by
//! check_authority.py using the same pinned libraries and archive as admissions.rs.
//! There is no contract execution, state mutation, signing or network interface.
//! Emissions describe events, not a complete log of host writes.
use super::*;
use iroha_allocation::AllocationBudget;
use iroha_core::smartcontracts::ivm::cache::{IvmCache, ProgramSummary};
use iroha_crypto::Algorithm;
use iroha_data_model::{
    isi::smart_contract_code::{
        ActivateContractInstance, CommitContractDeployment, FinalizeSmartContractCodeUpload,
        RegisterSmartContractCode, SMART_CONTRACT_CODE_CHUNK_BYTES, UploadSmartContractCodeChunk,
    },
    smart_contract::{
        ContractAddress, ContractArtifactId, contract_code_hash,
        entrypoint::{
            EntrypointArgumentRecordV1, entrypoint_argument_schema_hash_v1,
            entrypoint_return_schema_hash_v1,
        },
        event::ContractEmissionsV1,
        manifest::{ContractManifest, EntryPointKind},
    },
};
use norito::core::DecodeBudgetContext;

const PREFIX: &str = "iroha.instruction.v1::smart_contract_code::";
const ARCHIVED_ABI: &str = "cd18f9400b814b2b00724f6d3a077ef34a838c4b5be3f5f1c0663f45ec8ebc19";

enum Artifact {
    Checked(ProgramSummary),
    // The two originals predate the retained ABI. This is a refusal, not
    // a ProgramSummary, and never authorizes dispatch or syscall analysis.
    RefusedAbi,
}

// Only the exact owner-decoded instructions enter this set. The host constrains
// the instance-scoped contract permission syscall separately (executor.rs,
// ensure_contract_runtime_permission_mutation_allowed). A nested call still
// needs independent execution. Neither emissions nor access hints enumerate it.
fn indirect_surface(numbers: impl IntoIterator<Item = u32>) -> bool {
    use ivm::syscalls::*;
    let mut nested = false;
    for number in numbers {
        match number {
            SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION
            | SYSCALL_GRANT_ROLE
            | SYSCALL_REVOKE_ROLE
            | SYSCALL_GRANT_PERMISSION
            | SYSCALL_REVOKE_PERMISSION => panic!("unexpected authority-relevant syscall"),
            SYSCALL_CALL_CONTRACT => nested = true,
            _ => {}
        }
    }
    nested
}
pub(super) fn lifecycle(name: &str) -> bool {
    name.starts_with(PREFIX)
}

// Verify the original, provenance-free signing frame. Its type and alignment are
// part of the protocol. Do not hash a JSON export or a subset of the manifest.
fn verify_manifest(id: &ContractArtifactId, manifest: &ContractManifest) {
    assert!(manifest.code_hash == Some(id.code_hash) && manifest.abi_hash.is_some());
    let provenance = manifest.provenance.as_ref().expect("missing provenance");
    let budget = AllocationBudget::new(LIMIT);
    let mut counter = budget
        .try_reserve(DecodeBudgetContext::allocation_layout())
        .unwrap();
    let context = DecodeBudgetContext::from_reservation(
        norito::DecodeLimits::new(
            LIMIT,
            LIMIT,
            LIMIT,
            LIMIT,
            norito::core::MAX_VALUE_NESTING_DEPTH,
        ),
        &mut counter,
    )
    .unwrap();
    let payload = manifest
        .signature_payload_bytes(&context, LIMIT)
        .expect("manifest frame");
    let signature = &provenance.signature;
    let signer = &provenance.signer;
    match signer.try_algorithm().expect("signer suite") {
        Algorithm::Ed25519 => {
            iroha_crypto::ed25519_parse_signature(signature.payload()).unwrap();
        }
        suite @ (Algorithm::MlDsa | Algorithm::MlDsa87) => {
            iroha_crypto::mldsa_parse_signature(suite, signature.payload()).unwrap();
        }
        _ => panic!("unexpected manifest signer suite"),
    }
    assert!(signature.verify(signer, &payload).is_ok());
    let entries = manifest
        .entrypoints
        .as_deref()
        .expect("missing entrypoints");
    let names = entries
        .iter()
        .map(|entry| &entry.name)
        .collect::<BTreeSet<_>>();
    assert!(names.len() == entries.len() && !names.is_empty());
}

struct Upload {
    signer: AccountId,
    size: usize,
    bytes: Vec<u8>,
}
impl Upload {
    fn append(&mut self, signer: &AccountId, item: UploadSmartContractCodeChunk) {
        const UNIT: usize = SMART_CONTRACT_CODE_CHUNK_BYTES;
        assert!(&self.signer == signer && self.size as u64 == item.total_size);
        assert!(self.size <= LIMIT && self.bytes.len() < self.size);
        assert_eq!(self.size.div_ceil(UNIT), item.chunk_count as usize);
        assert_eq!(self.bytes.len(), item.chunk_index as usize * UNIT);
        assert_eq!(item.chunk.len(), (self.size - self.bytes.len()).min(UNIT));
        self.bytes.extend(item.chunk);
    }
    fn finish(self, signer: &AccountId, item: &FinalizeSmartContractCodeUpload) -> Artifact {
        assert!(&self.signer == signer && self.size as u64 == item.total_size);
        assert_eq!(
            self.size.div_ceil(SMART_CONTRACT_CODE_CHUNK_BYTES),
            item.chunk_count as usize
        );
        assert_eq!(self.bytes.len(), self.size);
        assert!(contract_code_hash(&self.bytes) == item.artifact_id.code_hash);
        // Exact native offline-profile discovery only. This does not establish
        // selection of a host profile at a particular historical World root.
        let Some(profile) = ivm::IvmProfileId::declared(&self.bytes) else {
            let Err(ivm::VMError::Trap(ivm::VmTrap::ArtifactAbiHashMismatch { expected, actual })) =
                ProgramSummary::from_artifact(&self.bytes)
            else {
                panic!("unexpected ABI admission result")
            };
            assert!(expected == ivm::IvmProfileId::BASELINE_ABI_V1.abi_hash());
            assert!(hex::encode(actual) == ARCHIVED_ABI);
            return Artifact::RefusedAbi;
        };
        assert!(profile == ivm::IvmProfileId::BASELINE_ABI_V1);
        let image = IvmCache::new()
            .summarize_program_for_profile(&self.bytes, profile)
            .expect("invalid program");
        assert!(image.code_hash == item.artifact_id.code_hash);
        Artifact::Checked(image)
    }
}

#[derive(Default)]
pub(super) struct Registry {
    pending: BTreeMap<ContractArtifactId, Upload>,
    uploaded: BTreeMap<ContractArtifactId, Artifact>,
    manifests: BTreeMap<ContractArtifactId, ContractManifest>,
    bindings: BTreeMap<ContractAddress, ContractArtifactId>,
    called: BTreeSet<(ContractAddress, ContractArtifactId)>,
    invoked: BTreeSet<(ContractArtifactId, usize)>,
    chunks: usize,
    rebindings: usize,
    batches: usize,
    pub(super) invocations: usize,
    emitted: usize,
    timer_emissions: usize,
    successful_timers: usize,
    arguments: usize,
    lifecycle_calls: usize,
    refused_calls: usize,
    nested_capable: BTreeSet<ContractArtifactId>,
    nested_capable_calls: usize,
}

impl Registry {
    pub(super) fn apply(
        &mut self,
        network: &NetworkId,
        signer: &AccountId,
        name: &str,
        raw: &[u8],
    ) {
        match name.strip_prefix(PREFIX).unwrap() {
            "UploadSmartContractCodeChunk" => {
                let item: UploadSmartContractCodeChunk = typed(raw);
                self.pending
                    .entry(item.artifact_id.clone())
                    .or_insert_with(|| Upload {
                        signer: signer.clone(),
                        size: item.total_size.try_into().unwrap(),
                        bytes: Vec::new(),
                    })
                    .append(signer, item);
                self.chunks += 1;
            }
            "FinalizeSmartContractCodeUpload" => {
                let item: FinalizeSmartContractCodeUpload = typed(raw);
                let image = self
                    .pending
                    .remove(&item.artifact_id)
                    .unwrap()
                    .finish(signer, &item);
                assert!(self.uploaded.insert(item.artifact_id, image).is_none());
            }
            "RegisterSmartContractCode" => {
                let item: RegisterSmartContractCode = typed(raw);
                verify_manifest(&item.artifact_id, &item.manifest);
                match &self.uploaded[&item.artifact_id] {
                    Artifact::Checked(image) => {
                        if indirect_surface(ivm::analysis::prepared_syscall_numbers(
                            image.prepared_contract(),
                        )) {
                            self.nested_capable.insert(item.artifact_id.clone());
                        }
                        assert!(
                            item.manifest
                                .same_signed_content(image.prepared_contract().manifest())
                        );
                        assert!(item.manifest.abi_hash == Some(image.abi_hash));
                    }
                    Artifact::RefusedAbi => {
                        assert!(
                            hex::encode(item.manifest.abi_hash.unwrap().as_ref()) == ARCHIVED_ABI
                        );
                    }
                }
                assert!(
                    self.manifests
                        .insert(item.artifact_id, item.manifest)
                        .is_none()
                );
            }
            "CommitContractDeployment" => {
                let item: CommitContractDeployment = typed(raw);
                let address = item.contract_address;
                let space = address.dataspace_id().unwrap();
                assert!(
                    address
                        == ContractAddress::derive(
                            network,
                            signer,
                            item.expected_deploy_nonce,
                            space
                        )
                        .unwrap()
                );
                let id = ContractArtifactId::new(space, item.code_hash);
                assert!(self.manifests.contains_key(&id));
                assert!(self.bindings.insert(address, id).is_none());
            }
            "ActivateContractInstance" => {
                let item: ActivateContractInstance = typed(raw);
                let address = item.contract_address;
                let id = ContractArtifactId::new(address.dataspace_id().unwrap(), item.code_hash);
                assert!(self.manifests.contains_key(&id));
                assert!(self.bindings.insert(address, id).is_some());
                self.rebindings += 1;
            }
            _ => panic!("unexpected contract lifecycle action"),
        }
    }

    pub(super) fn calls(
        &mut self,
        signer: &AccountId,
        items: &[ExecutableBatchItem],
        indexes: &[usize],
        events: &ContractEmissionsV1,
    ) {
        self.batches += 1;
        let mut direct = BTreeSet::new();
        for &index in indexes {
            let ExecutableBatchItem::ContractCall(call) = &items[index] else {
                panic!("invocation index is not a contract call")
            };
            let address = &call.contract_address;
            let id = &self.bindings[address];
            assert!(id.code_hash == call.expected_code_hash);
            self.nested_capable_calls += usize::from(self.nested_capable.contains(id));
            let manifest = &self.manifests[id];
            let (ordinal, entry) = manifest
                .entrypoints
                .as_ref()
                .unwrap()
                .iter()
                .enumerate()
                .find(|(_, entry)| entry.name == call.entrypoint)
                .expect("entrypoint not in signed manifest");
            match &self.uploaded[id] {
                Artifact::Checked(image) => {
                    let contract = image.prepared_contract();
                    assert!(contract.entrypoint_pc(&entry.name).is_some());
                    assert!(
                        contract.entrypoint_requires_private_inputs(&entry.name) == Some(false)
                    );
                }
                Artifact::RefusedAbi => self.refused_calls += 1,
            }
            // Owner callable_contract_entrypoint_authorization permits top-level
            // lifecycle calls and rejects View entrypoints in transactions.
            match entry.kind {
                EntryPointKind::Kotoage => {}
                EntryPointKind::Hajimari | EntryPointKind::Kaizen => self.lifecycle_calls += 1,
                EntryPointKind::View => panic!("read-only invocation"),
            }
            match (&entry.argument_schema, &call.arguments) {
                (None, None) => assert!(entry.params.is_empty()),
                (Some(schema), Some(bytes)) => {
                    let record: EntrypointArgumentRecordV1 =
                        norito::decode_canonical(bytes.as_bytes()).expect("argument frame");
                    assert!(
                        record.schema_hash
                            == entrypoint_argument_schema_hash_v1(
                                &norito::encode_canonical(schema).unwrap()
                            )
                    );
                    assert!(schema.validate() && schema.validate_atoms(&record.atoms));
                    self.arguments += 1;
                }
                _ => panic!("argument schema mismatch"),
            }
            self.invocations += 1;
            self.called.insert((address.clone(), id.clone()));
            self.invoked.insert((id.clone(), ordinal));
            direct.insert((address, ordinal));
        }
        for event in events.iter() {
            assert!(&event.caller == signer);
            let ordinal = event.entrypoint as usize;
            assert!(direct.contains(&(&event.contract, ordinal)));
        }
        self.declarations(events);
        self.emitted += events.len();
    }

    // Timers have no external signer. The signed result commits the event and
    // action hash. A trigger's use-time authority still requires original State.
    pub(super) fn timer(&mut self, events: &ContractEmissionsV1) {
        self.declarations(events);
        self.timer_emissions += events.len();
        self.successful_timers += 1;
    }

    fn declarations(&self, events: &ContractEmissionsV1) {
        for event in events.iter() {
            let ordinal = event.entrypoint as usize;
            let id = &self.bindings[&event.contract];
            assert!(id.code_hash == event.code_hash);
            let manifest = &self.manifests[id];
            assert!(!matches!(
                manifest.entrypoints.as_ref().unwrap()[ordinal].kind,
                EntryPointKind::View
            ));
            assert!(manifest.events.get(event.event as usize) == Some(&event.definition));
            let schema = &event.definition.payload_type;
            assert!(
                event.payload.schema_hash
                    == entrypoint_return_schema_hash_v1(&norito::encode_canonical(schema).unwrap())
            );
            assert!(schema.validate() && schema.validate_atoms(&event.payload.atoms));
        }
    }

    pub(super) fn report(&self, members: &BTreeMap<AccountId, Quantity>) -> Value {
        assert!(self.pending.is_empty());
        assert_eq!(
            (self.chunks, self.uploaded.len(), self.manifests.len()),
            (24, 10, 10)
        );
        assert_eq!((self.bindings.len(), self.rebindings), (11, 2));
        assert_eq!((self.invocations, self.emitted), (15493, 25542));
        assert_eq!((self.successful_timers, self.timer_emissions), (6, 16));
        assert_eq!(
            (self.batches, self.arguments, self.lifecycle_calls),
            (9888, 15484, 5)
        );
        assert_eq!(
            (
                self.refused_calls,
                self.nested_capable.len(),
                self.nested_capable_calls
            ),
            (4273, 1, 11092)
        );
        let artifacts = self
            .called
            .iter()
            .map(|(_, id)| id)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            (artifacts.len(), self.called.len(), self.invoked.len()),
            (6, 9, 179)
        );
        let subjects = self
            .bindings
            .keys()
            .map(ContractAddress::subject_id)
            .collect::<BTreeSet<_>>();
        assert_eq!(subjects.len(), self.bindings.len());
        assert!(
            subjects
                .iter()
                .all(|subject| !members.contains_key(subject))
        );
        // Digest the ordered manifest set with fixed-size per-registration hashes.
        // Neither participants nor the original call arguments leave the verifier.
        let mut digest = Sha256::new();
        let refused = self
            .uploaded
            .values()
            .filter(|entry| matches!(entry, Artifact::RefusedAbi))
            .count();
        assert_eq!(refused, 2);
        for (id, manifest) in &self.manifests {
            digest.update(Sha256::digest(encode_adaptive(id)));
            digest.update(Sha256::digest(encode_adaptive(manifest)));
        }
        json!({"signed_manifests":(self.manifests.len()),"registry_sha256":(hex::encode(digest.finalize())),
            "uploaded_chunks":(self.chunks),"deployed_subjects":(subjects.len()),"citizen_subject_overlap":0,
            "rebindings":(self.rebindings),"invoked_artifacts":(artifacts.len()),"invoked_address_artifact_pairs":(self.called.len()),
            "invoked_artifact_entrypoint_pairs":(self.invoked.len()),"signed_batches":(self.batches),
            "argument_records":(self.arguments),"lifecycle_calls":(self.lifecycle_calls),
            "executable_admission_complete":false,"refused_artifacts":(refused),"refused_abi":(ARCHIVED_ABI),
            "calls_on_refused_abi":(self.refused_calls),"verified_embedded_manifests":(self.uploaded.len()-refused),
            "scanned_artifacts_with_generic_grant_revoke_or_execute_instruction":0,
            "scanned_artifacts_with_nested_call":(self.nested_capable.len()),
            "calls_to_artifacts_with_nested_call":(self.nested_capable_calls),
            "direct_emissions":(self.emitted),"timer_emissions":(self.timer_emissions),
            "successful_timers":(self.successful_timers),"complete_vm_write_trace":false})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm::syscalls::*;
    #[test]
    fn scanner_distinguishes_explicit_scoped_and_nested_calls() {
        assert!(!indirect_surface([
            SYSCALL_STATE_SET,
            SYSCALL_GRANT_CONTRACT_PERMISSION
        ]));
        assert!(indirect_surface([
            SYSCALL_CALL_CONTRACT,
            SYSCALL_GRANT_CONTRACT_PERMISSION
        ]));
        for number in [
            SYSCALL_REVOKE_ROLE,
            SYSCALL_GRANT_ROLE,
            SYSCALL_GRANT_PERMISSION,
            SYSCALL_REVOKE_PERMISSION,
            SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION,
        ] {
            assert!(
                std::panic::catch_unwind(|| indirect_surface([SYSCALL_CALL_CONTRACT, number]))
                    .is_err()
            );
        }
    }
    #[test]
    fn unsupported_historical_abi_does_not_select_any_profile() {
        let hash: [u8; 32] = hex::decode(ARCHIVED_ABI).unwrap().try_into().unwrap();
        assert!(ivm::IvmProfileId::of_abi_hash(&hash).is_none());
    }
    #[test]
    fn all_lifecycle_actions_enter_the_pinned_parser() {
        assert!(lifecycle(&format!("{PREFIX}DeactivateContractInstance")));
        assert!(lifecycle(&format!("{PREFIX}FutureInstruction")));
        assert!(!lifecycle(&format!(
            "iroha.log.{PREFIX}ActivateContractInstance"
        )));
    }
}
