//! Direct, accepted state-changing instructions in the fixed H1–21669 archive.
//! This is a receipt comparison. The complete VM, triggers and all other
//! implicit effects require authenticated World-state replay.
use super::*;
use archive::{fields, frame, number, one, payload, tag, vector};
use iroha_data_model::{
    isi::{
        CustomInstruction, GrantBox, InstructionBox, RegisterBox, RevokeBox, SetParameter,
        governance::{ProposeSccpRouteGovernance, RegisterCitizen},
    },
    parameter::system::Parameter,
    permission::Permission,
    transaction::{Executable, ExecutableBatchItem},
};
use iroha_executor_data_model::{
    isi::multisig::MultisigInstructionBox, permission::sccp::CanProposeSccpRouteGovernance,
};
use iroha_primitives::numeric::Quantity;
use sha2::{Digest, Sha256};

#[path = "contracts.rs"]
mod contracts;

const WINDOWS: [(u64, u64, &str); 5] = [
    (
        1,
        1,
        "0eb71c6a8e011f56350f8a4df34129d12657b5bee96b3ab08689cc00276cc2e7",
    ),
    (
        2,
        17890,
        "d05b0a0231fcaa20d00616b6c84fcd856908577eca482ab292a5d8a158096ed6",
    ),
    (
        17891,
        18071,
        "a99131c80bca3ab2222a0dd95e900742d86bf81fdb69084c7c58a10cafadad74",
    ),
    (
        18072,
        21446,
        "c358b6bd8f7d13769d50914a7e90430eaf28f6b786324709fb851a80a6e32c58",
    ),
    (
        21447,
        21669,
        "5515b180d423951db51dc50cb560f0bab52c81285ac94e4ae43c083ecebb2fc7",
    ),
];
const LIMIT: usize = 8 << 20;
const INSTALL: &str = "iroha.consensus.threshold-key-lifecycle.apply.v1";
const ADD: &str = "iroha.instruction.v1::governance::RegisterCitizen";
const DROP: &str = "iroha.instruction.v1::governance::UnregisterCitizen";
const PROPOSE: &str = "iroha.instruction.v1::governance::ProposeSccpRouteGovernance";
const CUSTOM: &str = "iroha.custom";
const SET: &str = "iroha.set_parameter";

fn relevant(name: &str) -> bool {
    matches!(
        name,
        INSTALL
            | ADD
            | DROP
            | PROPOSE
            | CUSTOM
            | SET
            | "iroha.grant"
            | "iroha.revoke"
            | "iroha.register"
            | "iroha.unregister"
    )
}

fn instruction(raw: &[u8]) -> (&str, &[u8]) {
    let [name, data] = fields(raw).try_into().unwrap();
    (std::str::from_utf8(one(name)).unwrap(), data)
}
fn typed<T: Decode + Encode>(data: &[u8]) -> T {
    let bytes = frame(data);
    let input = decode_adaptive::<T>(bytes).expect("instruction type");
    assert!(encode_adaptive(&input) == bytes);
    input
}
fn excluded(permission: &Permission) {
    let required: Permission = CanProposeSccpRouteGovernance.into();
    assert!(permission != &required);
}

// Genesis can register a citizen on behalf of its owner. Bind the original
// H1 owner set, excluding the genesis submitter and all later registrations.
fn genesis_keys(members: &BTreeMap<AccountId, Quantity>) -> String {
    let mut keys = BTreeSet::new();
    for member in members.keys() {
        let signer = member.try_signatory().expect("single-key genesis seat");
        assert!(matches!(
            signer.try_algorithm(),
            Ok(iroha_crypto::Algorithm::Ed25519)
        ));
        let key = hex::decode(signer.to_string()).expect("Ed25519 multihash");
        assert!(key.len() == 35 && key.starts_with(&[0xed, 1, 32]));
        assert!(keys.insert(key));
    }
    assert_eq!(keys.len(), 16);
    let mut digest = Sha256::new();
    for bytes in keys {
        digest.update(bytes);
    }
    hex::encode(digest.finalize())
}

#[derive(Default)]
struct History {
    checked: usize,
    failed: usize,
    grants: usize,
    revokes: usize,
    registrations: usize,
    parameters: usize,
    contracts: contracts::Registry,
    custom: usize,
    installed: usize,
    genesis_parameters: usize,
    proposals: usize,
    members: BTreeMap<AccountId, Quantity>,
    indirect: usize,
    multisig_accounts: BTreeSet<AccountId>,
    trigger_steps: usize,
    scheduled: usize,
}
impl History {
    fn trace(
        &mut self,
        raw: &[u8],
    ) -> Option<iroha_data_model::smart_contract::event::ContractEmissionsV1> {
        use iroha_data_model::transaction::TransactionResult;
        let result: TransactionResult = decode_adaptive(raw).expect("typed execution result");
        assert!(encode_adaptive(&result) == raw);
        let Ok(steps) = &result.0 else {
            assert!(result.3.is_empty());
            return None;
        };
        for step in steps {
            self.trigger_steps += 1;
            for item in step.instructions.0.iter() {
                let encoded = encode_adaptive(item);
                let (name, _) = instruction(&encoded);
                assert!(!relevant(name) && !contracts::lifecycle(name));
            }
        }
        Some(result.3)
    }
    fn apply(
        &mut self,
        h: u64,
        signer: &AccountId,
        name: &str,
        raw: &[u8],
        floor: &Quantity,
        depth: usize,
    ) {
        assert!(depth <= 8);
        match name {
            ADD => {
                let item: RegisterCitizen = typed(raw);
                assert!(h < 17891 && &item.amount >= floor);
                assert!(self.members.insert(item.owner, item.amount).is_none());
            }
            DROP | "iroha.unregister" => panic!("unexpected deregistration"),
            "iroha.grant" => {
                match typed::<GrantBox>(raw) {
                    GrantBox::Permission(g) => excluded(&g.object),
                    GrantBox::RolePermission(g) => excluded(&g.object),
                    GrantBox::Role(_) => {}
                }
                self.grants += 1;
            }
            "iroha.revoke" => {
                match typed::<RevokeBox>(raw) {
                    RevokeBox::Permission(g) => excluded(&g.object),
                    RevokeBox::RolePermission(g) => excluded(&g.object),
                    RevokeBox::Role(_) => {}
                }
                self.revokes += 1;
            }
            "iroha.register" => {
                let registration: RegisterBox = typed(raw);
                if let RegisterBox::Role(role) = &registration {
                    for permission in role.object.inner.permissions.iter() {
                        excluded(permission);
                    }
                }
                self.registrations += 1;
            }
            SET => {
                let input: SetParameter = typed(raw);
                if let Parameter::Custom(custom) = input.inner() {
                    let id = custom.id.to_string();
                    assert!(!matches!(
                        id.as_str(),
                        "sccp_test_network_operator"
                            | "governance.citizenship_bond_amount"
                            | "gov.citizenship_bond_amount"
                    ));
                }
                self.parameters += 1;
                if h == 1 {
                    self.genesis_parameters += 1;
                }
            }
            CUSTOM => {
                let input: CustomInstruction = typed(raw);
                self.custom += 1;
                match MultisigInstructionBox::try_from(&input.payload) {
                    Ok(MultisigInstructionBox::Propose(proposal)) => {
                        for item in &proposal.instructions {
                            let encoded = encode_adaptive(item);
                            let (name, raw) = instruction(&encoded);
                            assert!(!contracts::lifecycle(name));
                            if relevant(name) {
                                // Proposal contents do not become effects by being
                                // submitted. Exclude changes of interest even if a
                                // later approval were to execute this proposal.
                                match name {
                                    ADD | DROP => panic!("nested citizenship instruction"),
                                    INSTALL | PROPOSE => panic!("nested governance authority"),
                                    "iroha.unregister" => panic!("nested unregister instruction"),
                                    "iroha.grant" | "iroha.revoke" | "iroha.register" | SET
                                    | CUSTOM => {}
                                    _ => panic!("unexpected nested instruction"),
                                }
                                let mut nested = History::default();
                                nested.apply(h, signer, name, raw, floor, depth + 1);
                                self.multisig_accounts.extend(nested.multisig_accounts);
                                self.indirect += 1;
                            }
                        }
                    }
                    Ok(MultisigInstructionBox::Register(register)) => {
                        self.multisig_accounts.insert(register.account);
                    }
                    Ok(_) => {}
                    Err(_) => panic!("unknown custom input"),
                }
            }
            INSTALL => {
                assert_eq!(h, 5);
                self.installed += 1;
            }
            PROPOSE => {
                let _: ProposeSccpRouteGovernance = typed(raw);
                assert_eq!(h, [17891, 21447][self.proposals]);
                assert!(
                    self.members
                        .get(signer)
                        .is_some_and(|amount| amount >= floor)
                );
                self.proposals += 1;
            }
            _ => panic!("out of scope"),
        }
    }
    fn transaction(
        &mut self,
        h: u64,
        input: &[u8],
        network: &NetworkId,
        floor: &Quantity,
        events: &iroha_data_model::smart_contract::event::ContractEmissionsV1,
    ) {
        if tag(input) == 4 {
            assert!(events.is_empty());
            return;
        }
        assert_eq!(tag(input), 0);
        let request = fields(fields(one(&input[4..]))[1]);
        assert_eq!(request.len(), 9);
        let executable = request[3];
        let mode = tag(executable);
        assert!(matches!(mode, 0 | 4));
        let mut selected = Vec::new();
        let mut calls = Vec::new();
        let entries = vector(one(&executable[4..]));
        for (index, item) in entries.iter().enumerate() {
            let entry = if mode == 0 {
                *item
            } else {
                match tag(item) {
                    0 => one(&item[4..]),
                    1 => {
                        calls.push(index);
                        continue;
                    }
                    _ => panic!("unknown batch item"),
                }
            };
            let (name, raw) = instruction(entry);
            if relevant(name) || contracts::lifecycle(name) {
                selected.push((index, entry, name, raw));
            }
        }
        if calls.is_empty() {
            assert!(events.is_empty());
        }
        if selected.is_empty() && calls.is_empty() {
            return;
        }
        let entry: TransactionEntrypoint = decode_adaptive(input).expect("signed direct input");
        assert!(encode_adaptive(&entry) == input);
        let TransactionEntrypoint::External(tx) = entry else {
            panic!("expected external")
        };
        assert!(if h == 1 {
            tx.network_id().is_none()
        } else {
            tx.network_id() == Some(network)
        });
        tx.verify_signature().expect("authority signature");
        self.checked += 1;
        if !calls.is_empty() {
            let Executable::Batch(items) = tx.instructions() else {
                panic!("contract transaction outside mixed batch")
            };
            self.contracts.calls(tx.authority(), items, &calls, events);
        }
        for (index, wire, name, raw) in selected {
            let item: &InstructionBox = match tx.instructions() {
                Executable::Instructions(items) => &items[index],
                Executable::Batch(items) => {
                    let ExecutableBatchItem::Instruction(item) = &items[index] else {
                        panic!("unbound batch item")
                    };
                    item
                }
                _ => panic!("unbound executable"),
            };
            assert!(encode_adaptive(item) == wire);
            if contracts::lifecycle(name) {
                // This archive has no transactions interleaving calls and upgrades.
                assert!(calls.is_empty());
                self.contracts.apply(network, tx.authority(), name, raw);
            } else {
                self.apply(h, tx.authority(), name, raw, floor, 0);
            }
        }
    }

    fn block(&mut self, h: u64, raw: &[u8], network: &NetworkId, floor: &Quantity) {
        let [header, wire, _] = fields(payload(raw)).try_into().unwrap();
        assert_eq!(number(fields(header)[0]), h);
        assert_eq!(number(&wire[..8]) as usize, wire.len() - 8);
        assert_eq!(wire[8], 1);
        let [_, body, result, _] = fields(payload(&wire[9..])).try_into().unwrap();
        let body = fields(body);
        assert!(body[0] == header && result[0] == 1);
        let txs = vector(body[1]);
        let mut accepted = vec![None; txs.len()];
        for event in vector(fields(one(&result[1..]))[0]) {
            let kind = tag(event);
            if kind == 6 {
                continue;
            }
            let inner = one(&event[4..]);
            if kind == 5 {
                use iroha_data_model::block::execution_output::ExecutionOutputV1;
                let output: ExecutionOutputV1 = decode_adaptive(event).expect("typed timer output");
                assert!(encode_adaptive(&output) == event);
                assert!(matches!(output, ExecutionOutputV1::TimeWithLifecycle(_)));
                // Time rows have their own pre-body invocation and no network input.
                assert!(
                    output
                        .validate_structure(h, &[] as &[TransactionEntrypoint])
                        .is_ok()
                );
                self.scheduled += 1;
                let timer = fields(inner)[0];
                if let Some(events) = self.trace(fields(timer)[1]) {
                    self.contracts.timer(&events);
                }
                continue;
            }
            let record = match kind {
                0 => inner,
                3 => fields(inner)[0],
                _ => panic!("unexpected output"),
            };
            let [pos, res, _] = fields(record).try_into().unwrap();
            let ok = self.trace(res);
            assert!(accepted[tag(pos) as usize].replace(ok).is_none());
        }
        for (input, status) in txs.into_iter().zip(accepted) {
            if let Some(events) = status.unwrap() {
                self.transaction(h, input, network, floor, &events);
            } else {
                self.failed += 1;
            }
        }
    }
}

pub fn verify(
    archive: &Path,
    network: &NetworkId,
    floor: &Quantity,
    rows: &KeyedStateRowsV1,
    windows: &BTreeMap<u64, archive::Window>,
) -> Value {
    let mut history = History::default();
    let mut public_key_set_sha256 = None;
    for (lo, hi, expected) in WINDOWS {
        let path = |h| archive.join(format!("{h}.norito"));
        let mut digest = Sha256::new();
        let mut hashes = Vec::new();
        for h in lo..=hi {
            let hash = Sha256::digest(read_file(&path(h), LIMIT));
            digest.update(hash);
            hashes.push(hash);
        }
        assert_eq!(hex::encode(digest.finalize()), expected);
        for (h, hash) in (lo..=hi).zip(hashes) {
            let raw = read_file(&path(h), LIMIT);
            assert!(Sha256::digest(&raw) == hash);
            history.block(h, &raw, network, floor);
            if h == 1 {
                assert_eq!(history.members.len(), 16);
                public_key_set_sha256 = Some(genesis_keys(&history.members));
            }
        }
    }
    assert_eq!(
        (history.installed, history.failed, history.proposals),
        (1, 127, 2)
    );
    assert_eq!(
        (history.grants, history.revokes, history.registrations),
        (5994, 1, 1098)
    );
    assert_eq!(
        (
            history.members.len(),
            history.genesis_parameters,
            history.parameters
        ),
        (22, 42, 50)
    );
    assert!(
        history
            .members
            .keys()
            .all(|id| !history.multisig_accounts.contains(id))
    );
    for (row, h) in rows.rows.iter().zip([21669_u64, 18071]) {
        let bytes = row.value.as_deref().unwrap();
        let attempt: Enacted = decode_adaptive(bytes).unwrap();
        assert!(
            encode_adaptive(&attempt) == bytes
                && row.position.table == "world.parliament_anonymous_attempts"
        );
        assert!(row.position.key == encode_adaptive(&attempt.attempt.id));
        assert_eq!(attempt.attempt.risk_tier, RiskTierV1::Constitutional);
        let proposal: ProposalKind = decode_adaptive(&windows[&h].proposal).unwrap();
        assert!(
            ProposalContentId::derive_checked_v1(&proposal).unwrap()
                == attempt.attempt.proposal_content_id
        );
        assert!(matches!(proposal, ProposalKind::SccpRouteGovernance(_)));
        assert!(attempt.attempt.has_canonical_id());
        let [generation] = attempt.generations.as_slice() else {
            panic!("expected one initial draw")
        };
        assert!(generation.candidates().iter().eq(history.members.keys()));
        assert!(
            history
                .members
                .values()
                .all(|amount| amount >= &attempt.policy.sortition_policy.minimum_citizenship_bond)
        );
        rules::verify(&attempt, network, &windows[&h]);
        check_seals(&attempt, network, h);
    }
    let contracts = history.contracts.report(&history.members);
    json!({"checked_signed_inputs":(history.checked),"grants":(history.grants),"revokes":(history.revokes),
        "public_key_set_sha256":(public_key_set_sha256.unwrap()),
        "registrations":(history.registrations),"citizens":(history.members.len()),"genesis_parameters":(history.genesis_parameters),
        "parameter_writes":(history.parameters),"contract_calls":(history.contracts.invocations),
        "contracts":(contracts),"custom":(history.custom),
        "multisig_proposed_writes_checked":(history.indirect),"proposals_above_or_at_authenticated_floor":(history.proposals),
        "trigger_steps":(history.trigger_steps),"scheduled":(history.scheduled),"matching_candidate_pools":2,
        "historical_world_continuity":false})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authority_relevant_classes_include_nested_and_retirement_paths() {
        for name in [
            ADD,
            DROP,
            PROPOSE,
            CUSTOM,
            INSTALL,
            SET,
            "iroha.register",
            "iroha.unregister",
            "iroha.grant",
            "iroha.revoke",
        ] {
            assert!(relevant(name));
        }
        assert!(!relevant("iroha.chain.keepalive.v1"));
    }

    #[test]
    #[should_panic]
    fn an_exact_sccp_permission_cannot_enter_the_citizenship_only_history() {
        let token: Permission = CanProposeSccpRouteGovernance.into();
        excluded(&token);
    }

    #[test]
    fn instructions_are_not_interpreted_from_free_text() {
        assert!(std::panic::catch_unwind(|| instruction(ADD.as_bytes())).is_err());
        let forged = encode_adaptive(&("iroha.log".to_owned(), ADD.as_bytes().to_vec()));
        let (name, _) = instruction(&forged);
        assert!(!relevant(name));
    }
}
