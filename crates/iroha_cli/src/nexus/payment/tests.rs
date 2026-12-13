//! CLI capability selection and receiver-owned receipt/inbox controls with genuine native QCs.
use super::*;
use clap::Parser;
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    account::AccountId,
    asset::AssetBalanceScope,
    block::{BlockSignatures, builder::BlockBuilder},
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettlementId,
        SettlementInstructionBox,
    },
    testing::native_finality::NativeFinalityFixture,
    transaction::TransactionBuilder,
};
use iroha_model_base::metadata::Metadata;
use sha2::{Digest, Sha256};
use std::io::Write as _;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[test]
fn payment_commands_require_original_trust_and_distinguish_authorizations() {
    let base = [
        "--intent",
        "intent.json",
        "--journals",
        "journals",
        "--finality-key-file",
        "private.key",
        "--signed-genesis",
        "genesis.nrt",
        "--trust-pins",
        "pins.json",
    ];
    let parse = |name: &str, rest: &[&str]| {
        Cli::try_parse_from(
            ["payment", name]
                .into_iter()
                .chain(base)
                .chain(rest.iter().copied()),
        )
    };
    let Command::Submit {
        payment: defaults,
        retry_rejected_step: false,
    } = parse("submit", &[]).unwrap().command
    else {
        panic!("submit command expected");
    };
    assert_eq!(defaults.finality_key_file, PathBuf::from("private.key"));
    assert_eq!(defaults.max_proof_reads.get(), 64);
    assert!(defaults.terms.fee_asset.is_none());
    assert!(parse("submit", &["--max-fee", "1"]).is_err());
    assert!(parse("submit", &["--fee-asset", "66owaQmAQMuHxPzxUN3bqZ6FJfDa"]).is_err());
    let Command::Submit {
        payment: selected, ..
    } = parse(
        "submit",
        &[
            "--fee-asset",
            "66owaQmAQMuHxPzxUN3bqZ6FJfDa",
            "--max-fee",
            "1.5",
        ],
    )
    .unwrap()
    .command
    else {
        panic!("submit command expected")
    };
    assert_eq!(selected.terms.max_fee.unwrap().to_string(), "1.5");
    assert!(parse("submit", &["--max-proof-reads", "0"]).is_err());
    assert!(parse("submit", &["--wait-ms", "0"]).is_err());
    assert!(parse("resume", &[]).is_err());
    assert!(parse("recover", &[]).is_err());
    let id = "71".repeat(32);
    assert!(matches!(
        parse("submit", &["--retry-rejected-step"]).unwrap().command,
        Command::Submit {
            retry_rejected_step: true,
            ..
        }
    ));
    for name in ["resume", "recover"] {
        assert!(parse(name, &["--workflow-id", &id, "--retry-rejected-step"]).is_err());
    }
    assert!(parse("workflow-id", &[]).is_err());
    assert!(matches!(
        Cli::try_parse_from(["payment", "workflow-id", "--intent", "intent.json"])
            .unwrap()
            .command,
        Command::WorkflowId(_)
    ));
    assert!(matches!(
        parse("resume", &["--workflow-id", &id, "--retransmit"])
            .unwrap()
            .command,
        Command::Resume(ResumeArgs {
            retransmit: true,
            ..
        })
    ));
    assert!(parse("recover", &["--workflow-id", &id, "--retransmit"]).is_err());
    assert!(parse("submit", &["--retransmit"]).is_err());
    assert!(parse("recover", &["--workflow-id", "short"]).is_err());
    assert!(
        Cli::try_parse_from([
            "payment",
            "submit",
            "--intent",
            "intent.json",
            "--journals",
            "journals"
        ])
        .is_err()
    );
    assert_eq!(
        workflow_id(&id).unwrap(),
        WorkflowId::from_bytes([0x71; 32])
    );
    let mut output = Vec::new();
    let payer = crate::Args::try_parse_from(
        ["iroha", "app", "nexus", "payment", "submit"]
            .into_iter()
            .chain(base),
    )
    .unwrap();
    assert!(crate::run_local_payment_credit(&payer, &mut output).is_none());
    assert!(!payer.command.allows_fallback_config());
    assert!(!payer.command.allows_fallback_config_in_machine_mode());
}

#[test]
fn recovery_selects_only_the_exact_workflow() {
    let original = WorkflowId::from_bytes([7; 32]);
    let other = WorkflowId::from_bytes([8; 32]);
    for retry_rejected_step in [false, true] {
        Action::Submit {
            retry_rejected_step,
        }
        .validate(original)
        .unwrap();
    }
    for action in [
        Action::Resume {
            original,
            retransmit: false,
        },
        Action::Resume {
            original,
            retransmit: true,
        },
        Action::Recover { original },
    ] {
        assert!(action.validate(other).is_err());
        action.validate(original).unwrap();
    }
}

#[derive(Default)]
struct Receiver {
    output: Vec<Value>,
}
impl RunContext for Receiver {
    fn config(&self) -> &iroha::config::Config {
        panic!("receiver credit must not use payer configuration")
    }
    fn has_client_config(&self) -> bool {
        false
    }
    fn transaction_metadata(&self) -> Option<&Metadata> {
        None
    }
    fn input_instructions(&self) -> bool {
        false
    }
    fn output_instructions(&self) -> bool {
        false
    }
    fn i18n(&self) -> &crate::Localizer {
        panic!("not used by receipt verification")
    }
    fn print_data<T: norito::json::JsonSerialize + ?Sized>(&mut self, data: &T) -> Result<()> {
        self.output.push(norito::json::to_value(data)?);
        Ok(())
    }
    fn println(&mut self, _: impl std::fmt::Display) -> Result<()> {
        panic!("typed output only")
    }
}

struct Fixture {
    root: tempfile::TempDir,
    args: CreditArgs,
    intent: SettleAtomic,
    transaction_hash: HashOf<SignedTransaction>,
}
fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let mut native = NativeFinalityFixture::start("cli-receiver-payment");
    let signer = KeyPair::try_from_seed(vec![41; 32], Algorithm::Ed25519).unwrap();
    let payer = AccountId::new(signer.public_key().clone());
    let receiver = AccountId::new(
        KeyPair::try_from_seed(vec![42; 32], Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone(),
    );
    let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let intent = SettleAtomic::new(
        native.network_id(),
        SettlementId::new(payer.clone(), "cli_payment".parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::with_scope(asset.clone(), payer.clone(), AssetBalanceScope::Global),
            recipient: receiver.clone(),
            quantity: Quantity::from(7_u32),
        }])
        .unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(100).unwrap(),
        Metadata::default(),
    );
    let header = native.next_header();
    let mut builder = TransactionBuilder::new(
        native.network_id(),
        payer,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([SettlementInstructionBox::Atomic(intent.clone())]);
    builder.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let transaction = builder.sign(signer.private_key());
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(transaction.clone());
    let mut block = builder.build(BlockSignatures::default());
    // The fixture certifies a synthetic output with a genuine four-validator quorum.
    NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
    let entrypoint = block.network_entrypoint_at(0).unwrap().clone();
    let output = block.execution_outputs()[0].clone();
    let evidence = CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block.network_input_proof(0).unwrap(),
        entrypoint,
        output_hash: HashOf::new(&output),
        output_proof: block.output_proof(0).unwrap(),
        output,
    };
    let proof = native.certify(block);
    let signed_genesis = root.path().join("genesis.nrt");
    let wire = native.genesis().encode_wire().unwrap();
    std::fs::write(&signed_genesis, &wire).unwrap();
    let selected = native.verifier();
    let epoch = selected.initial_epoch();
    let pins = norito::json!({"chain_id": (native.chain_id()), "network_id": (native.network_id()),
        "genesis_hash": (native.genesis().hash()), "signed_genesis_sha256": (hex::encode(Sha256::digest(&wire))),
        "genesis_public_key": (signer.public_key().clone()), "roster": (epoch.committee.iter().map(|member| member.validator.clone()).collect::<Vec<_>>()),
        "mode": (epoch.mode)});
    let trust_pins = root.path().join("pins.json");
    std::fs::write(&trust_pins, norito::json::to_vec(&pins).unwrap()).unwrap();
    let intent_path = root.path().join("intent.json");
    std::fs::write(&intent_path, norito::json::to_vec(&intent).unwrap()).unwrap();
    let evidence_path = root.path().join("evidence.nrt");
    std::fs::write(&evidence_path, norito::encode_canonical(&evidence).unwrap()).unwrap();
    let proofs = [native.genesis_proof(), &proof]
        .into_iter()
        .enumerate()
        .map(|(index, proof)| {
            let path = root.path().join(format!("proof-{index}.nrt"));
            std::fs::write(&path, norito::encode_canonical(proof).unwrap()).unwrap();
            path
        })
        .collect();
    let args = CreditArgs {
        intent: intent_path,
        trust: TrustArgs {
            signed_genesis,
            trust_pins,
        },
        proofs,
        evidence: evidence_path,
        transaction_hash: None,
        max_proof_reads: NonZeroU16::new(2).unwrap(),
        inbox: root.path().join("inbox"),
        customer: "customer_7".parse().unwrap(),
        destination: AssetId::with_scope(asset, receiver, AssetBalanceScope::Global),
    };
    Fixture {
        root,
        args,
        intent,
        transaction_hash: transaction.hash(),
    }
}

#[test]
fn receiver_verifies_without_payer_credentials_and_credits_exactly_once() {
    let fixture = fixture();
    let mut context = Receiver::default();
    let mut args = fixture.args;
    let mut cli = crate::Args::try_parse_from([
        "iroha",
        "--machine",
        "app",
        "nexus",
        "payment",
        "credit",
        "--intent",
        args.intent.to_str().unwrap(),
        "--signed-genesis",
        args.trust.signed_genesis.to_str().unwrap(),
        "--trust-pins",
        args.trust.trust_pins.to_str().unwrap(),
        "--proof",
        args.proofs[0].to_str().unwrap(),
        "--proof",
        args.proofs[1].to_str().unwrap(),
        "--evidence",
        args.evidence.to_str().unwrap(),
        "--inbox",
        args.inbox.to_str().unwrap(),
        "--customer",
        "customer_7",
        "--destination",
        &args.destination.to_string(),
    ])
    .unwrap();
    let mut output = Vec::new();
    cli.fee_payment.fee_payer = Some(crate::FeePayerArg::Authority);
    assert!(
        crate::run_local_payment_credit(&cli, &mut output)
            .unwrap()
            .is_err()
    );
    assert!(output.is_empty());
    assert!(!args.inbox.exists());
    cli.fee_payment.fee_payer = None;
    crate::run_local_payment_credit(&cli, &mut output)
        .unwrap()
        .unwrap();
    context
        .output
        .push(norito::json::from_slice(&output).unwrap());
    // Dispatch through the ordinary command facade and reverify the complete duplicate.
    args.transaction_hash = Some(fixture.transaction_hash);
    Command::Credit(args).run(&mut context).unwrap();
    assert_eq!(context.output[0]["new_credit"], Value::Bool(true));
    assert_eq!(context.output[1]["new_credit"], Value::Bool(false));
    assert_eq!(context.output[0]["receipt"], context.output[1]["receipt"]);
    assert!(fixture.root.path().join("inbox").is_dir());
}

#[test]
fn substituted_network_terms_hash_or_prefix_cannot_create_receiver_credit() {
    for change in 0..7 {
        let mut fixture = fixture();
        let mut context = Receiver::default();
        match change {
            0 => {
                fixture.intent.network_id = NetworkId::from_genesis_hash(
                    HashOf::from_untyped_unchecked(Hash::new(b"foreign")),
                );
            }
            1 => {
                fixture.intent.metadata.insert(
                    "changed".parse().unwrap(),
                    iroha_primitives::json::Json::new(true),
                );
            }
            2 => {
                fixture.args.transaction_hash =
                    Some(HashOf::from_untyped_unchecked(Hash::new(b"other-carrier")));
            }
            3 => {
                fixture.args.proofs.reverse();
            }
            4 => fixture.args.max_proof_reads = NonZeroU16::new(1).unwrap(),
            5 => {
                let path = &fixture.args.evidence;
                let mut evidence: CommittedTransaction =
                    norito::decode_canonical(&std::fs::read(path).unwrap()).unwrap();
                evidence.block_hash = HashOf::from_untyped_unchecked(Hash::new(b"other-block"));
                std::fs::write(path, norito::encode_canonical(&evidence).unwrap()).unwrap();
            }
            _ => {
                let mut pins: Value = norito::json::from_slice(
                    &std::fs::read(&fixture.args.trust.trust_pins).unwrap(),
                )
                .unwrap();
                pins.as_object_mut().unwrap().insert(
                    "signed_genesis_sha256".into(),
                    Value::String("00".repeat(32)),
                );
                std::fs::write(
                    &fixture.args.trust.trust_pins,
                    norito::json::to_vec(&pins).unwrap(),
                )
                .unwrap();
            }
        }
        std::fs::write(
            &fixture.args.intent,
            norito::json::to_vec(&fixture.intent).unwrap(),
        )
        .unwrap();
        let inbox = fixture.args.inbox.clone();
        assert!(Command::Credit(fixture.args).run(&mut context).is_err());
        assert!(!inbox.exists());
        assert!(context.output.is_empty());
    }
}

#[test]
fn finality_key_requires_exact_private_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let signer = iroha_crypto::PrivateKey::from_bytes(Algorithm::Ed25519, &[33; 32]).unwrap();
    for length in [31, 32, 33] {
        let path = directory.path().join(format!("key-{length}"));
        let mut file = iroha_fs::RetainedFile::create_new_private(&path).unwrap();
        file.file_mut().write_all(&vec![17; length]).unwrap();
        drop(file);
        if length == 32 {
            assert_eq!(*finality_key(&path, &signer).unwrap(), [17; 32]);
            let reused =
                iroha_crypto::PrivateKey::from_bytes(Algorithm::Ed25519, &[17; 32]).unwrap();
            assert!(finality_key(&path, &reused).is_err());
        } else {
            assert!(finality_key(&path, &signer).is_err());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let private = directory.path().join("key-32");
        let link = directory.path().join("link");
        std::os::unix::fs::symlink(&private, &link).unwrap();
        assert!(finality_key(&link, &signer).is_err());
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(finality_key(&private, &signer).is_err());
    }
}

#[test]
fn payer_binds_the_fee_limit_and_rejects_a_different_journal_before_network_io() {
    let fixture = fixture();
    let private = fixture.root.path().join("key");
    let mut file = iroha_fs::RetainedFile::create_new_private(&private).unwrap();
    file.file_mut().write_all(&[75; 32]).unwrap();
    drop(file);
    let mut args = PaymentArgs {
        terms: PaymentTerms {
            intent: fixture.args.intent,
            fee_asset: Some("66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap()),
            max_fee: Some(Quantity::zero()),
        },
        trust: fixture.args.trust,
        journals: fixture.root.path().join("journals"),
        finality_key_file: private,
        max_proof_reads: NonZeroU16::new(4).unwrap(),
        wait_ms: NonZeroU64::new(750),
    };
    let fees = FeePaymentIntent::authority(Vec::new(), None);
    assert!(args.terms.request(fees.clone()).is_err());
    args.terms.max_fee = Some(Quantity::one());
    let request = args.terms.request(fees).unwrap();
    assert_eq!(request.intent(), &fixture.intent);
    assert_eq!(
        request.fee_payment().charge_limits(),
        &[FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            args.terms.fee_asset.clone().unwrap(),
            Quantity::one()
        )]
    );
    let mut context = crate::tests::test_context(crate::CliOutputFormat::Json);
    context.fee_payment.fee_payer = Some(crate::FeePayerArg::Authority);
    context.config.network_id = fixture.intent.network_id;
    context.config.chain = "cli-receiver-payment".parse().unwrap();
    context.config.key_pair = KeyPair::try_from_seed(vec![41; 32], Algorithm::Ed25519).unwrap();
    context.config.account = fixture.intent.settlement_id.owner().clone();
    let offline_id = context
        .client_from_config()
        .unwrap()
        .account_client()
        .unwrap()
        .native_payment_workflow_id(&request)
        .unwrap();
    let identify = || {
        Cli::try_parse_from([
            "payment",
            "workflow-id",
            "--intent",
            args.terms.intent.to_str().unwrap(),
            "--fee-asset",
            "66owaQmAQMuHxPzxUN3bqZ6FJfDa",
            "--max-fee",
            "1",
        ])
        .unwrap()
        .command
    };
    // Recover lost stdout with only original terms. Do not create journals or open the key.
    for _ in 0..2 {
        identify().run(&mut context).unwrap();
        let output: Value = norito::json::from_slice(&context.write).unwrap();
        assert_eq!(
            output,
            norito::json!({"workflow_id": (offline_id.to_hex())})
        );
        context.write.clear();
        assert!(!args.journals.exists());
    }
    let err = Command::Resume(ResumeArgs {
        original: RecoverArgs {
            payment: args,
            workflow_id: WorkflowId::from_bytes([0x72; 32]),
        },
        retransmit: true,
    })
    .run(&mut context)
    .unwrap_err();
    assert!(err.to_string().contains("original workflow ID"), "{err:?}");
    assert!(context.write.is_empty());
    assert!(!fixture.root.path().join("journals").exists());
}
