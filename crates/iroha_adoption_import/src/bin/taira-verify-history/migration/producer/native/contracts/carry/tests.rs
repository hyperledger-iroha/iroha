//! Synthetic programs, authors and addresses. None of these keys belongs to a Taira account.
use super::*;
use iroha_core::smartcontracts::isi::triggers::set::ExecutableRef;
use iroha_crypto::{Algorithm, HashOf, KeyPair, Signature};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::BlockHeader,
    events::data::DataEventFilter,
    smart_contract::manifest::{ContractManifestSignaturePayload, ManifestProvenance},
    transaction::{ExecutableBatchItem, executable::ContractInvocation},
};
use iroha_model_base::topology::DataSpaceId;
use norito::json::JsonKeyCodec as _;

/// The three old stamps with the header length that carried each.
const OLD: [(usize, &str); 3] = [
    (
        49,
        "7531b45dd9d79aabc3a0f64ab30a053af847dfe248078cff839ab2e14e3261a7",
    ),
    (
        49,
        "cd18f9400b814b2b00724f6d3a077ef34a838c4b5be3f5f1c0663f45ec8ebc19",
    ),
    (
        48,
        "bdd5188fba28f664a4c672746934450ef1aa4a2e53fe3f3a5433ea0ff73dd849",
    ),
];
/// A program that the current compiler made.
const CURRENT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../kotodama_lang/src/samples/asset_ops.to"
));

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

fn stamped(byte: u8, header: usize, abi: &[u8]) -> Vec<u8> {
    let mut code = vec![byte; 160];
    code[..6].copy_from_slice(b"IVM\0\x01\x01");
    code[header - 33] = 1;
    code[header - 32..header].copy_from_slice(abi);
    code[header..header + 4].copy_from_slice(b"CNTR");
    code[header + 4..header + 8].copy_from_slice(&50u32.to_le_bytes());
    code[header + 8..header + 12].copy_from_slice(b"NRT0");
    code
}

fn program(byte: u8) -> Vec<u8> {
    let (header, abi) = OLD[usize::from(byte) % OLD.len()];
    stamped(byte, header, &hex::decode(abi).unwrap())
}

fn named(code: &[u8]) -> ContractArtifactId {
    ContractArtifactId::new(DataSpaceId::UNIVERSAL, contract_code_hash(code))
}

fn id(byte: u8) -> ContractArtifactId {
    named(&program(byte))
}

fn address(nonce: u64) -> ContractAddress {
    let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::new(b"synthetic carry network"),
    ));
    let deployer = AccountId::new(key(90).public_key().clone());
    ContractAddress::derive(&network, &deployer, nonce, DataSpaceId::UNIVERSAL).unwrap()
}

fn sign(seed: u8, body: &[u8]) -> ManifestProvenance {
    let pair = key(seed);
    ManifestProvenance {
        signer: pair.public_key().clone(),
        signature: Signature::try_new(pair.private_key(), body).unwrap(),
    }
}

/// The signed manifest row of one old program. Programs 1 and 2 share author 61.
fn old_manifest(byte: u8) -> String {
    let (_, abi) = OLD[usize::from(byte) % OLD.len()];
    let abi: [u8; 32] = hex::decode(abi).unwrap().try_into().unwrap();
    let payload = ContractManifestSignaturePayload {
        seiyaku_name: Some(format!("old{byte}")),
        code_hash: Some(id(byte).code_hash),
        abi_hash: Some(Hash::prehashed(abi)),
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        permissions: vec![],
        events: vec![],
        entrypoints: None,
        states: None,
        error_types: None,
        enum_types: vec![],
        error_messages: None,
        kotoba: None,
    };
    let proof = sign(author(byte), &norito::encode_canonical(&payload).unwrap());
    let mut body = json::to_json(&payload).unwrap();
    assert_eq!(body.pop(), Some('}'));
    format!(
        r#"{body},"provenance":{}}}"#,
        json::to_json(&proof).unwrap()
    )
}

fn author(byte: u8) -> u8 {
    if byte < 3 { 61 } else { 62 }
}

/// The current program with the manifest that admission derives, signed by this author.
fn new_manifest(seed: u8) -> ContractManifest {
    let mut manifest = ivm_artifact_admission::verify_contract_artifact(CURRENT)
        .unwrap()
        .manifest;
    let body = norito::encode_canonical(&manifest.signature_payload()).unwrap();
    manifest.provenance = Some(sign(seed, &body));
    manifest
}

fn supplied(byte: u8) -> Outcome {
    let manifest = new_manifest(author(byte));
    Outcome::AuthorSupplied(Box::new(
        Supplied::admit(id(byte), CURRENT.to_vec(), manifest).unwrap(),
    ))
}

fn callback() -> String {
    new_manifest(61).entrypoints.unwrap()[0].name.clone()
}

fn table(undo: &[(String, Option<String>)], rows: &[(String, String)]) -> String {
    let sorted = |mut rows: Vec<String>| {
        rows.sort();
        rows.join(",")
    };
    let undo = undo.iter().map(|(key, row)| {
        row.as_ref().map_or_else(
            || format!("{key}:null"),
            |row| format!(r#"{key}:{{"value":{row}}}"#),
        )
    });
    let rows = rows.iter().map(|(key, row)| format!("{key}:{row}"));
    format!(
        r#"{{"revert":{{{}}},"blocks":{{{}}}}}"#,
        sorted(undo.collect()),
        sorted(rows.collect())
    )
}

fn artifact_key(byte: u8) -> String {
    let mut key = String::new();
    id(byte).encode_json_key(&mut key);
    key
}

fn lifecycle(byte: u8, revision: u64) -> String {
    let owner = AccountId::new(key(70).public_key().clone());
    let mut row = ContractLifecycleControlV1::direct(owner.clone());
    row.active_code_hash = Some(id(byte).code_hash);
    row.retained_code_hash = Some(id(byte).code_hash);
    row.revision = revision;
    format!(
        r#"{{"subject":{},"lifecycle":{}}}"#,
        json::to_json(&owner).unwrap(),
        json::to_json(&row).unwrap()
    )
}

fn call(nonce: u64, byte: u8, entrypoint: &str) -> ContractInvocation {
    ContractInvocation {
        contract_address: address(nonce),
        expected_code_hash: id(byte).code_hash,
        entrypoint: entrypoint.to_owned(),
        arguments: None,
    }
}

fn action(executable: &ExecutableRef, recorded: &str) -> String {
    let owner = AccountId::new(key(70).public_key().clone());
    format!(
        r#"{{"executable":{},"repeats":{{"Indefinitely":null}},"authority":{},"filter":{},"retry_policy":null,"retry_state":null,"metadata":{{"__data_scope_authorization_v1":0,"contract_code_hash":"{recorded}"}}}}"#,
        json::to_json(executable).unwrap(),
        json::to_json(&owner).unwrap(),
        json::to_json(&DataEventFilter::Any).unwrap()
    )
}

/// One data trigger. Its previous row is the undo row.
fn trigger_set(row: &str, before: &str) -> String {
    let none = r#"{"revert":{},"blocks":{}}"#;
    format!(
        concat!(
            r#"{{"data_triggers":{{"revert":{{"restore":{{"value":{1}}}}},"blocks":{{"restore":{0}}}}},"#,
            r#""pipeline_triggers":{2},"time_triggers":{2},"by_call_triggers":{2},"#,
            r#""ids":{{"revert":{{"restore":{{"value":"Data"}}}},"blocks":{{"restore":"Data"}}}},"contracts":{2}}}"#
        ),
        row, before, none
    )
}

/// A source with programs 1 to 4. Address 1 moved from program 4 to program 1 in the
/// newest block, together with its trigger. Addresses 2 and 3 hold programs 2 and 3.
#[derive(Clone)]
struct Source {
    codes: String,
    manifests: String,
    instances: String,
    bindings: String,
    triggers: String,
}

impl Source {
    fn new() -> Self {
        let quoted = |nonce: u64| format!("\"{}\"", address(nonce));
        let hash = |byte: u8| json::to_json(&id(byte).code_hash).unwrap();
        let hex = |byte: u8| hex::encode(id(byte).code_hash.as_ref());
        let by_program = |row: fn(u8) -> String| -> Vec<_> {
            (1..5).map(|byte| (artifact_key(byte), row(byte))).collect()
        };
        let trigger = |byte: u8| {
            let run = ExecutableRef::ContractCall(call(1, byte, &callback()));
            action(&run, &hex(byte))
        };
        Self {
            codes: table(&[], &by_program(|b| json::to_json(&program(b)).unwrap())),
            manifests: table(&[], &by_program(old_manifest)),
            instances: table(
                &[(quoted(1), Some(hash(4)))],
                &[1, 2, 3].map(|n| (quoted(n), hash(u8::try_from(n).unwrap()))),
            ),
            bindings: table(
                &[(quoted(1), Some(lifecycle(4, 1)))],
                &[
                    (quoted(1), lifecycle(1, 2)),
                    (quoted(2), lifecycle(2, 1)),
                    (quoted(3), lifecycle(3, 1)),
                ],
            ),
            triggers: trigger_set(&trigger(1), &trigger(4)),
        }
    }

    fn tables(&self) -> Tables<'_> {
        Tables {
            codes: &self.codes,
            manifests: &self.manifests,
            instances: &self.instances,
            bindings: &self.bindings,
            triggers: &self.triggers,
        }
    }

    fn defaults(&self) -> Refusable<Outcomes> {
        retain_all(
            &self.codes,
            &self.manifests,
            &self.instances,
            &self.bindings,
        )
    }

    fn carry(&self, outcomes: &Outcomes) -> Refusable<Carried> {
        carry(self.tables(), &Addresses::new(), outcomes)
    }

    fn refusal(&self, outcomes: &Outcomes) -> (u32, Option<ContractArtifactId>) {
        let refusal = self.carry(outcomes).err().unwrap();
        (refusal.code, refusal.program)
    }
}

/// The source text with one program renamed in every spelling.
fn renamed(raw: &str, from: ContractArtifactId, to: ContractArtifactId) -> String {
    let literal = |id: ContractArtifactId| json::to_json(&id.code_hash).unwrap();
    raw.replace(&literal(from), &literal(to)).replace(
        &hex::encode(from.code_hash.as_ref()),
        &hex::encode(to.code_hash.as_ref()),
    )
}

#[test]
fn without_any_supplied_image_every_table_stays_the_source() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    let outcomes = source.defaults().unwrap();
    assert_eq!(outcomes[&id(4)], Outcome::RetainedUnbound);
    for byte in 1..4 {
        assert_eq!(outcomes[&id(byte)], Outcome::RetainedBoundRefused);
    }
    let carried = source.carry(&outcomes).unwrap();
    assert_eq!(carried.codes, source.codes);
    assert_eq!(carried.manifests, source.manifests);
    assert_eq!(carried.instances, source.instances);
    assert_eq!(carried.bindings, source.bindings);
    assert_eq!(carried.triggers, source.triggers);
    let summary = &carried.summary;
    assert_eq!(
        [
            summary.originals,
            summary.unbound,
            summary.refused,
            summary.supplied,
            summary.addresses,
            summary.detached_manifests
        ],
        [4, 1, 3, 0, 3, 0]
    );
    // The validators must see which trigger will reject the transactions that fire it.
    assert_eq!(
        summary.blocking_triggers,
        [BlockingTrigger {
            trigger: "restore".into(),
            store: "data_triggers".into(),
            address: address(1).to_string(),
            entrypoint: callback(),
        }]
    );
    assert_eq!(source.carry(&outcomes).unwrap().summary, *summary);
}

#[test]
fn every_stored_program_needs_exactly_one_possible_decision() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    let defaults = source.defaults().unwrap();
    let with = |byte: u8, outcome: Outcome| {
        let mut changed = defaults.clone();
        changed.insert(id(byte), outcome);
        source.refusal(&changed)
    };
    let mut missing = defaults.clone();
    missing.remove(&id(2));
    assert_eq!(source.refusal(&missing), (1631, Some(id(2))));
    assert_eq!(
        with(9, Outcome::RetainedUnbound),
        (1631, Some(id(9))),
        "an invented program"
    );
    assert_eq!(with(4, Outcome::RetainedBoundRefused), (1633, Some(id(4))));
    assert_eq!(with(1, Outcome::RetainedUnbound), (1633, Some(id(1))));
    assert_eq!(with(4, supplied(4)), (1633, Some(id(4))));
}

#[test]
fn a_supplied_image_changes_only_the_program_hashes_of_its_addresses() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    let mut outcomes = source.defaults().unwrap();
    outcomes.insert(id(1), supplied(1));
    let carried = source.carry(&outcomes).unwrap();
    let new = named(CURRENT);
    // Owner, revision, subject, filter and authority are the source's bytes. The undo rows
    // still name program 4, which stays stored.
    assert_eq!(carried.instances, renamed(&source.instances, id(1), new));
    assert_eq!(carried.bindings, renamed(&source.bindings, id(1), new));
    assert_eq!(carried.triggers, renamed(&source.triggers, id(1), new));
    assert_ne!(carried.triggers, source.triggers);
    let codes = read(&carried.codes).unwrap();
    assert!(!codes.current.contains_key(&id(1)));
    assert_eq!(codes.current[&new], json::to_json(CURRENT).unwrap());
    assert!(codes.undo.is_empty());
    let manifests = read(&carried.manifests).unwrap();
    assert_eq!(
        manifests.current[&new],
        json::to_json(&new_manifest(61)).unwrap()
    );
    for byte in 2..5 {
        assert_eq!(
            codes.current[&id(byte)],
            json::to_json(&program(byte)).unwrap()
        );
        assert_eq!(manifests.current[&id(byte)], old_manifest(byte));
    }
    assert_eq!(carried.summary.supplied, 1);
    assert_eq!(carried.summary.refused, 2);
    assert!(carried.summary.blocking_triggers.is_empty());
    assert_ne!(
        carried.summary.sha256,
        source
            .carry(&source.defaults().unwrap())
            .unwrap()
            .summary
            .sha256
    );
}

#[test]
fn two_originals_of_one_author_can_share_an_image() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut source = Source::new();
    let mut outcomes = source.defaults().unwrap();
    outcomes.insert(id(1), supplied(1));
    outcomes.insert(id(2), supplied(2));
    let carried = source.carry(&outcomes).unwrap();
    let codes = read(&carried.codes).unwrap();
    assert_eq!(codes.current.len(), 3);
    assert!(codes.undo.is_empty());
    // Program 1 arrived in the newest block and program 2 did not. The shared image must
    // survive an undo, because address 2 needs it there.
    let arrived = |byte: u8| format!(r#"{{"revert":{{{}:null}}"#, artifact_key(byte));
    source.codes = source.codes.replacen(r#"{"revert":{}"#, &arrived(1), 1);
    // The previous rows of address 1 name program 4, so the source stays consistent.
    let codes = read(&source.carry(&outcomes).unwrap().codes).unwrap();
    assert!(codes.undo.is_empty());
    // Alone, the image of program 1 did not exist before the newest block either.
    outcomes.insert(id(2), Outcome::RetainedBoundRefused);
    let codes = read(&source.carry(&outcomes).unwrap().codes).unwrap();
    assert_eq!(codes.undo, BTreeMap::from([(named(CURRENT), None)]));
}

#[test]
fn only_the_admitted_image_and_signature_of_the_original_author_are_used() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    let admit = |code: &[u8], manifest: ContractManifest| {
        let refused = Supplied::admit(id(3), code.to_vec(), manifest)
            .err()
            .unwrap();
        assert_eq!(refused.program, Some(id(3)));
        refused.code
    };
    let mut changed = CURRENT.to_vec();
    *changed.last_mut().unwrap() ^= 1;
    assert_ne!(changed, CURRENT);
    assert!(matches!(admit(&changed, new_manifest(62)), 1634 | 1635));
    // No program of the old network can come back as a supplied image.
    assert_eq!(admit(&program(3), new_manifest(62)), 1634);
    let mut unsigned = new_manifest(62);
    let proof = unsigned.provenance.take();
    assert_eq!(admit(CURRENT, unsigned.clone()), 1635);
    unsigned.seiyaku_name = Some("another".into());
    unsigned.provenance = proof;
    assert_eq!(admit(CURRENT, unsigned), 1635);
    let mut foreign = new_manifest(62);
    foreign.provenance = Some(sign(62, b"another message"));
    assert_eq!(admit(CURRENT, foreign), 1635);
    // A valid image signed by somebody else is refused, even with a valid signature.
    let other = Supplied::admit(id(3), CURRENT.to_vec(), new_manifest(61)).unwrap();
    let mut outcomes = source.defaults().unwrap();
    outcomes.insert(id(3), Outcome::AuthorSupplied(Box::new(other)));
    assert_eq!(source.refusal(&outcomes), (1643, Some(id(3))));
}

#[test]
fn an_unknown_stamp_refuses_the_cut_and_names_the_program() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    for (header, abi) in [(48, [7; 32]), (49, [7; 32])] {
        let code = stamped(9, header, &abi);
        let mut key = String::new();
        named(&code).encode_json_key(&mut key);
        let mut rows: Vec<_> = (1..5)
            .map(|b| (artifact_key(b), json::to_json(&program(b)).unwrap()))
            .collect();
        rows.push((key.clone(), json::to_json(&code).unwrap()));
        let mut with = source.clone();
        with.codes = table(&[], &rows);
        let manifests: Vec<_> = (1..5).map(|b| (artifact_key(b), old_manifest(b))).collect();
        let published = [manifests, vec![(key.clone(), "{}".to_owned())]].concat();
        with.manifests = table(&[], &published);
        let refusal = with.defaults().err().unwrap();
        assert_eq!((refusal.code, refusal.program), (1272, Some(named(&code))));
        assert!(
            refusal
                .to_string()
                .contains(&hex::encode(named(&code).code_hash.as_ref()))
        );
        // A program that the newest block removed counts as well.
        rows.pop();
        with.codes = table(&[(key, Some(json::to_json(&code).unwrap()))], &rows);
        assert_eq!(with.defaults().err().unwrap().program, Some(named(&code)));
        // The cut goes on only if nobody published the program.
        with.manifests.clone_from(&source.manifests);
        assert_eq!(with.defaults().unwrap(), source.defaults().unwrap());
    }
    // The known stamps belong to one header length each.
    let moved = stamped(9, 49, &hex::decode(OLD[2].1).unwrap());
    assert_eq!(identity(named(&moved), &moved), Err(1272));
    for byte in 1..5 {
        assert!(identity(id(byte), &program(byte)).is_ok());
        assert_eq!(identity(id(byte), &program(byte + 1)), Err(1271));
        assert_eq!(identity(id(byte), &program(byte)[..57]), Err(1271));
    }
}

#[test]
fn both_address_tables_must_agree_in_both_images() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    let check = |change: fn(&mut Source)| {
        let mut changed = source.clone();
        change(&mut changed);
        changed.defaults().err().unwrap().code
    };
    let literal = |byte: u8| json::to_json(&id(byte).code_hash).unwrap();
    assert!(source.instances.contains(&literal(4)));
    // The current rows disagree.
    assert_eq!(
        check(|s| {
            let of = |byte: u8| json::to_json(&id(byte).code_hash).unwrap();
            s.instances = s.instances.replacen(&of(3), &of(2), 1);
        }),
        1278
    );
    // Only the rows before the newest block disagree.
    assert_eq!(
        check(|s| {
            let of = |byte: u8| json::to_json(&id(byte).code_hash).unwrap();
            s.instances = s.instances.replacen(&of(4), &of(3), 1);
        }),
        1278
    );
    // An address uses a program that is not stored.
    let without = |absent: u8, row: fn(u8) -> String| {
        let rows = (1..5).filter(|byte| *byte != absent);
        table(
            &[],
            &rows.map(|b| (artifact_key(b), row(b))).collect::<Vec<_>>(),
        )
    };
    let code = |byte: u8| json::to_json(&program(byte)).unwrap();
    let refusal = |codes: String, manifests: String| {
        let source = Source {
            codes,
            manifests,
            ..source.clone()
        };
        let refusal = source.defaults().err().unwrap();
        // The complete conversion gives the same answer.
        assert_eq!(
            source.refusal(&Outcomes::new()),
            (refusal.code, refusal.program)
        );
        (refusal.code, refusal.program)
    };
    assert_eq!(
        refusal(without(3, code), without(3, old_manifest)),
        (1278, Some(id(3)))
    );
    // A program without a manifest is refused by its name if an address uses it, also if the
    // address left it in the newest block. The old network could not make such an address.
    for byte in [3, 4] {
        assert_eq!(
            refusal(source.codes.clone(), without(byte, old_manifest)),
            (1279, Some(id(byte)))
        );
    }
    // A manifest without its program is never left out.
    for byte in 1..5 {
        assert_eq!(
            refusal(without(byte, code), source.manifests.clone()),
            (1273, Some(id(byte)))
        );
    }
}

#[test]
fn only_a_program_without_a_manifest_stays_in_the_archive() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    let outcomes = source.defaults().unwrap();
    let whole = source.carry(&outcomes).unwrap();
    assert_eq!(
        without_manifest(&source.codes, &source.manifests).unwrap(),
        []
    );
    // Its format does not matter, because nobody can ever run it.
    for code in [program(9), stamped(9, 48, &[7; 32])] {
        let mut key = String::new();
        named(&code).encode_json_key(&mut key);
        let row = json::to_json(&code).unwrap();
        let mut rows: Vec<_> = (1..5)
            .map(|b| (artifact_key(b), json::to_json(&program(b)).unwrap()))
            .collect();
        let gone = table(&[(key.clone(), Some(row.clone()))], &rows);
        rows.push((key.clone(), row.clone()));
        // The row is in both images, or only after the newest block, or only before it.
        for (codes, undo) in [
            (table(&[], &rows), false),
            (table(&[(key.clone(), None)], &rows), false),
            (gone, true),
        ] {
            let left = without_manifest(&codes, &source.manifests).unwrap();
            let expected = Unpublished {
                key: json::from_str(&key).unwrap(),
                row: row.clone(),
                undo,
            };
            assert_eq!(left, [expected]);
            let with = Source {
                codes,
                ..source.clone()
            };
            assert_eq!(with.defaults().unwrap(), outcomes);
            let carried = with.carry(&outcomes).unwrap();
            assert_eq!(carried.codes, source.codes);
            assert_eq!(carried.manifests, source.manifests);
            assert_eq!(carried.summary, whole.summary);
        }
    }
}

#[test]
fn a_program_whose_manifest_came_in_the_newest_block_goes_on() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    let rows: Vec<_> = (1..5).map(|b| (artifact_key(b), old_manifest(b))).collect();
    // The image before that block has the program alone.
    let late = Source {
        manifests: table(&[(artifact_key(1), None)], &rows),
        ..source.clone()
    };
    assert_ne!(late.manifests, source.manifests);
    assert_eq!(without_manifest(&late.codes, &late.manifests).unwrap(), []);
    let mut outcomes = late.defaults().unwrap();
    assert_eq!(outcomes, source.defaults().unwrap());
    let carried = late.carry(&outcomes).unwrap();
    assert_eq!(carried.codes, source.codes);
    assert_eq!(carried.manifests, late.manifests);
    // A supplied image takes both places: it was there before, and its manifest was not.
    outcomes.insert(id(1), supplied(1));
    let carried = late.carry(&outcomes).unwrap();
    assert!(read(&carried.codes).unwrap().undo.is_empty());
    assert_eq!(
        read(&carried.manifests).unwrap().undo,
        BTreeMap::from([(named(CURRENT), None)])
    );
}

#[test]
fn a_supplied_image_must_serve_the_triggers_of_its_addresses() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut source = Source::new();
    let mut outcomes = source.defaults().unwrap();
    outcomes.insert(id(1), supplied(1));
    let hex = hex::encode(id(1).code_hash.as_ref());
    let set = |executable: ExecutableRef, recorded: &str| {
        let row = action(&executable, recorded);
        trigger_set(&row, &row)
    };
    source.triggers = set(ExecutableRef::ContractCall(call(1, 1, "absent")), &hex);
    assert_eq!(source.refusal(&outcomes), (1642, Some(id(1))));
    let run = ExecutableRef::ContractCall(call(1, 1, &callback()));
    source.triggers = set(run, &hex::encode(id(2).code_hash.as_ref()));
    assert_eq!(source.refusal(&outcomes), (1640, Some(id(1))));
    let batch = vec![ExecutableBatchItem::ContractCall(call(1, 1, &callback()))];
    source.triggers = set(ExecutableRef::Batch(batch.into()), &hex);
    assert_eq!(source.refusal(&outcomes), (1641, Some(id(1))));
    // Without a supplied image the same trigger is simply kept.
    let defaults = source.defaults().unwrap();
    let carried = source.carry(&defaults).unwrap();
    assert_eq!(carried.triggers, source.triggers);
    assert_eq!(carried.summary.blocking_triggers.len(), 1);
}

#[test]
fn a_target_must_hold_exactly_the_carried_rows() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let source = Source::new();
    let mut outcomes = source.defaults().unwrap();
    outcomes.insert(id(1), supplied(1));
    let carried = source.carry(&outcomes).unwrap();
    // The first block changes none of these tables, so it leaves no undo row.
    let settled = |raw: &str| {
        let rows = fields(raw, 0..raw.len()).unwrap();
        format!(
            r#"{{"revert":{{}},"blocks":{}}}"#,
            &raw[member(&rows, "blocks").unwrap()]
        )
    };
    let stores = fields(&carried.triggers, 0..carried.triggers.len()).unwrap();
    let triggers: Vec<_> = stores
        .into_iter()
        .map(|(name, span)| format!(r#""{name}":{}"#, settled(&carried.triggers[span])))
        .collect();
    let target = Source {
        codes: settled(&carried.codes),
        manifests: settled(&carried.manifests),
        instances: settled(&carried.instances),
        bindings: settled(&carried.bindings),
        triggers: format!("{{{}}}", triggers.join(",")),
    };
    assert_eq!(verify(&carried, target.tables()), Ok(()));
    assert_eq!(verify(&carried, source.tables()), Err(1644));
    let unsettled = Source {
        instances: carried.instances.clone(),
        ..target.clone()
    };
    assert_eq!(verify(&carried, unsettled.tables()), Err(1644));
    let old = source.carry(&source.defaults().unwrap()).unwrap();
    let changes: [fn(&mut Source, &Carried); 5] = [
        |s, c| s.codes = c.codes.clone(),
        |s, c| s.manifests = c.manifests.clone(),
        |s, c| s.instances = c.instances.clone(),
        |s, c| s.bindings = c.bindings.clone(),
        |s, c| s.triggers = c.triggers.clone(),
    ];
    for change in changes {
        let mut mixed = target.clone();
        change(&mut mixed, &old);
        assert_eq!(verify(&carried, mixed.tables()), Err(1644));
    }
}

/// Rules that name programs 1 and 2, as revision `number` of the sponsor program `retail`.
fn sponsor_revision(number: u64, effect: &str, kind: &str) -> String {
    let named = |nonce: u64, byte: u8| {
        format!(
            r#"{{"kind":"{kind}","value":{{"contract_address":"{}","code_hash":{},"entrypoints":["pay"]}}}}"#,
            address(nonce),
            json::to_json(&id(byte).code_hash).unwrap()
        )
    };
    let native = r#"{"kind":"native_instruction","value":{"wire_id":"iroha.transfer"}}"#;
    format!(
        r#""r{number}":{{"program_id":{{"sponsor":"payer","name":"retail"}},"revision":{number},"rules":[{{"id":"calls","effect":{{"effect":"{effect}","value":null}},"selectors":[{native},{},{}]}}]}}"#,
        named(1, 1),
        named(2, 2)
    )
}

fn sponsor_tables(program: &str, revisions: &[String]) -> [String; 2] {
    [
        format!(
            r#"{{"revert":{{}},"blocks":{{"payer/retail":{{"id":{{"sponsor":"payer","name":"retail"}}{program}}}}}}}"#
        ),
        format!(r#"{{"revert":{{}},"blocks":{{{}}}}}"#, revisions.join(",")),
    ]
}

#[test]
fn a_supplied_image_names_every_effective_sponsor_rule_that_it_ends() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut outcomes = Source::new().defaults().unwrap();
    let revisions = [
        sponsor_revision(1, "allow", "contract_call"),
        sponsor_revision(2, "allow", "enrolled_multisig_contract_call"),
        sponsor_revision(3, "deny", "contract_call"),
        sponsor_revision(4, "allow", "contract_call"),
    ];
    let [programs, rows] = sponsor_tables(
        r#","active_revision":2,"staged_revision":3,"scheduled_activation":{"revision":3,"activate_at_height":9}"#,
        &revisions,
    );
    // No image, so every rule still matches its program.
    assert_eq!(
        stopped_sponsorships(&programs, &rows, &outcomes).unwrap(),
        []
    );
    outcomes.insert(id(1), supplied(1));
    let line = |revision: u64, effect: &str| StoppedSponsorship {
        address: address(1).to_string(),
        sponsor: "payer".into(),
        program: "retail".into(),
        revision,
        effect: effect.into(),
    };
    // Revision 1 is retired and revision 4 was never staged. Address 2 has no image.
    assert_eq!(
        stopped_sponsorships(&programs, &rows, &outcomes).unwrap(),
        [line(2, "allow"), line(3, "deny")]
    );
    // A scheduled revision counts even if it is not staged any more.
    let [programs, _] = sponsor_tables(
        r#","active_revision":null,"scheduled_activation":{"revision":4,"activate_at_height":9}"#,
        &revisions,
    );
    assert_eq!(
        stopped_sponsorships(&programs, &rows, &outcomes).unwrap(),
        [line(4, "allow")]
    );
}

#[test]
fn an_unreadable_sponsor_rule_is_refused_and_never_skipped() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let outcomes = Source::new().defaults().unwrap();
    let refusal = |program: &str, revision: String| {
        let [programs, rows] = sponsor_tables(program, &[revision]);
        stopped_sponsorships(&programs, &rows, &outcomes)
            .unwrap_err()
            .code
    };
    let active = r#","active_revision":1"#;
    let good = sponsor_revision(1, "allow", "contract_call");
    assert_eq!(
        refusal(active, sponsor_revision(1, "allow", "new_kind")),
        1646
    );
    assert_eq!(
        refusal(active, good.replace("\"selectors\"", "\"others\"")),
        1645
    );
    assert_eq!(refusal(active, good.replace("irohac1", "irohab1")), 1645);
    // The program refers to a revision that the table does not hold.
    assert_eq!(refusal(r#","active_revision":7"#, good), 1645);
}
