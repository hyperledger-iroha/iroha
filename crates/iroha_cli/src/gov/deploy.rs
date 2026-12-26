//! Governance deployment CLI helpers.
use super::shared::{
    compute_proposal_id, decode_hex32, print_with_summary, resolve_contract_address_target,
};
use crate::{
    Run, RunContext,
    json_utils::{json_array, json_object, json_value},
};
use eyre::{Result, eyre};
use iroha::client::Client;
use iroha::data_model::{
    governance::types::{AbiVersion, ContractAbiHash, ContractCodeHash},
    isi::{InstructionBox, SetParameter, governance::ProposeDeployContract},
    parameter::{CustomParameterId, Parameter, custom::CustomParameter},
};
use iroha_core::smartcontracts::code::{
    PROTECTED_CONTRACT_NAMESPACES_PARAMETER, validate_protected_contract_namespaces,
};
#[derive(clap::Args, Debug)]
pub struct ProposeDeployArgs {
    /// Contract address to deploy to
    #[arg(long, conflicts_with = "contract_alias")]
    pub contract_address: Option<String>,
    /// Contract alias to deploy to; the configured node resolves it to an address
    #[arg(long, conflicts_with = "contract_address")]
    pub contract_alias: Option<String>,
    /// Code hash of the contract artifact (64 hexadecimal characters)
    #[arg(long)]
    pub code_hash: String,
    /// ABI hash the artifact was built against (64 hexadecimal characters)
    #[arg(long)]
    pub abi_hash: String,
    /// ABI version; only 1 exists
    #[arg(long, default_value = "1")]
    pub abi_version: u16,
}
impl Run for ProposeDeployArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        if self.abi_version != 1 {
            return Err(eyre!(
                "unsupported --abi-version {}: only 1 exists",
                self.abi_version
            ));
        }
        let code_hash = decode_hex32(&self.code_hash)?;
        let abi_hash = decode_hex32(&self.abi_hash)?;
        let client: Client = context.client_from_config()?;
        let contract_address = resolve_contract_address_target(
            &client,
            self.contract_address.as_deref(),
            self.contract_alias.as_deref(),
        )?;
        let proposal_id = compute_proposal_id(
            client.account(),
            &contract_address,
            &code_hash,
            &abi_hash,
            None,
        );
        let instruction = ProposeDeployContract {
            contract_address: contract_address.clone(),
            code_hash: ContractCodeHash::new(code_hash),
            abi_hash: ContractAbiHash::new(abi_hash),
            abi_version: AbiVersion::new(self.abi_version),
            manifest_provenance: None,
        };
        let metadata = context.transaction_metadata().cloned().unwrap_or_default();
        context.submit_with_receipt_fields(
            vec![InstructionBox::from(instruction)],
            metadata,
            true,
            None,
            &[
                ("proposal_id", hex::encode(proposal_id)),
                ("contract_address", contract_address.to_string()),
            ],
        )
    }
}
/// Build the one instruction that replaces the protected-namespace policy.
///
/// The list is checked before anything is signed, with the rule Core applies when it reads the
/// policy back.
fn protected_namespaces_instruction(namespaces: &[String]) -> Result<InstructionBox> {
    validate_protected_contract_namespaces(namespaces)
        .map_err(|error| eyre!("invalid --namespaces: {error}"))?;
    let id = CustomParameterId::new(PROTECTED_CONTRACT_NAMESPACES_PARAMETER.parse()?);
    let payload = iroha_primitives::json::Json::from(json_value(namespaces)?);
    Ok(SetParameter::new(Parameter::Custom(CustomParameter::new(id, payload))).into())
}
#[derive(clap::Args, Debug)]
pub struct ProtectedSetArgs {
    /// Complete new list, comma-separated without spaces (e.g., universal,dataspace:7)
    #[arg(long)]
    pub namespaces: String,
}
impl Run for ProtectedSetArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let namespaces: Vec<String> = self.namespaces.split(',').map(str::to_owned).collect();
        context.finish(vec![protected_namespaces_instruction(&namespaces)?])
    }
}
#[derive(clap::Args, Debug)]
pub struct ProtectedClearArgs {}
impl Run for ProtectedClearArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        context.finish(vec![protected_namespaces_instruction(&[])?])
    }
}
#[derive(clap::Args, Debug)]
pub struct ProtectedGetArgs {}
impl Run for ProtectedGetArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let value = client.get_gov_protected_namespaces_json()?;
        let found = value
            .get("found")
            .and_then(norito::json::Value::as_bool)
            .unwrap_or(false);
        let count = value
            .get("namespaces")
            .and_then(|v| v.as_array())
            .map_or(0, Vec::len);
        let summary = Some(format!("protected get: found={found} count={count}"));
        print_with_summary(context, summary, &value)
    }
}
#[derive(clap::Args, Debug)]
pub struct DeployMetaArgs {
    #[arg(long, conflicts_with = "contract_alias")]
    pub contract_address: Option<String>,
    #[arg(long, conflicts_with = "contract_address")]
    pub contract_alias: Option<String>,
    /// Optional validator account IDs (canonical I105 account literals) authorizing the deployment alongside the authority.
    #[arg(long = "approver", value_name = "ACCOUNT")]
    pub approvers: Vec<String>,
}
impl Run for DeployMetaArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let client: Client = context.client_from_config()?;
        let contract_address = resolve_contract_address_target(
            &client,
            self.contract_address.as_deref(),
            self.contract_alias.as_deref(),
        )?;
        let mut pairs = vec![("gov_contract_address", json_value(&contract_address)?)];
        if !self.approvers.is_empty() {
            let mut accounts = Vec::with_capacity(self.approvers.len());
            for (idx, raw) in self.approvers.iter().enumerate() {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(eyre!(format!("--approver[{idx}] must not be blank")));
                }
                let account = crate::resolve_account_id(context, trimmed)
                    .map_err(|err| eyre!("invalid --approver[{idx}] `{trimmed}`: {err}"))?;
                accounts.push(account.to_string());
            }
            pairs.push(("gov_manifest_approvers", json_array(accounts)?));
        }
        let obj = json_object(pairs)?;
        context.print_data(&obj)?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use blake3::Hasher as Blake3Hasher;
    use iroha::config::Config;
    use iroha::crypto::{Algorithm, KeyPair};
    use iroha::data_model::{
        account::AccountId,
        transaction::{Executable, IvmBytecode},
    };
    use iroha_i18n::{Bundle, Language, Localizer};
    use iroha_model_base::chain::ChainId;
    use iroha_model_base::metadata::Metadata;
    use norito::json::JsonSerialize;
    use url::Url;
    struct TestContext {
        cfg: Config,
        printed: Vec<norito::json::Value>,
        submitted: Vec<Vec<InstructionBox>>,
        receipt_fields: Vec<(&'static str, String)>,
        lines: Vec<String>,
        i18n: Localizer,
    }
    impl TestContext {
        fn new() -> Self {
            let key_pair = fixture_key_pair(vec![0xA5; 32]);
            let account = AccountId::new(key_pair.public_key().clone());
            let cfg = Config {
                chain: ChainId::from("00000000-0000-0000-0000-000000000000"),
                network_id:
                    "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
                        .parse()
                        .expect("network id"),
                account,
                account_chain_discriminant:
                    iroha_config::parameters::defaults::common::chain_discriminant(),
                key_pair,
                basic_auth: None,
                api_token: None,
                http_transport_policy: iroha::config::HttpTransportPolicy::Ordinary,
                torii_api_url: Url::parse("http://127.0.0.1/").unwrap(),
                torii_request_timeout: iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT,
                transaction_ttl: iroha::config::DEFAULT_TRANSACTION_TIME_TO_LIVE,
                transaction_status_timeout: iroha::config::DEFAULT_TRANSACTION_STATUS_TIMEOUT,
                transaction_add_nonce: iroha::config::DEFAULT_TRANSACTION_NONCE,
                sorafs_alias_cache: crate::config_utils::default_alias_cache_policy(),
                sorafs_anonymity_policy: crate::config_utils::default_anonymity_policy(),
                sorafs_rollout_phase: crate::config_utils::default_rollout_phase(),
            };
            Self {
                cfg,
                printed: Vec::new(),
                submitted: Vec::new(),
                receipt_fields: Vec::new(),
                lines: Vec::new(),
                i18n: Localizer::new(Bundle::Cli, Language::English),
            }
        }
    }
    fn fixture_key_pair(seed: Vec<u8>) -> KeyPair {
        KeyPair::try_from_seed(seed, Algorithm::Ed25519)
            .expect("fixture seed must derive a valid keypair")
    }
    #[test]
    fn fixture_key_pair_uses_checked_seed_derivation() {
        assert_eq!(
            fixture_key_pair(vec![0xA6; 32]).algorithm(),
            Algorithm::Ed25519
        );
        assert!(
            KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
            "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
        );
    }
    impl RunContext for TestContext {
        fn config(&self) -> &Config {
            &self.cfg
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
        fn i18n(&self) -> &Localizer {
            &self.i18n
        }
        fn print_data<T>(&mut self, data: &T) -> Result<()>
        where
            T: JsonSerialize + ?Sized,
        {
            self.printed.push(norito::json::to_value(data)?);
            Ok(())
        }
        fn println(&mut self, data: impl std::fmt::Display) -> Result<()> {
            self.lines.push(data.to_string());
            Ok(())
        }
        fn submit_with_metadata(
            &mut self,
            instructions: impl Into<Executable>,
            _metadata: Metadata,
            _wait_for_confirmation: bool,
        ) -> Result<()> {
            self.submit(instructions)
        }
        fn submit_with_receipt_fields(
            &mut self,
            instructions: impl Into<Executable>,
            _metadata: Metadata,
            wait_for_confirmation: bool,
            _gas_limit: Option<u64>,
            fields: &[(&'static str, String)],
        ) -> Result<()> {
            assert!(wait_for_confirmation, "the chain's refusal must surface");
            self.receipt_fields = fields.to_vec();
            self.submit(instructions)
        }
        fn submit(&mut self, instructions: impl Into<Executable>) -> Result<()> {
            match instructions.into() {
                Executable::Instructions(instructions) => {
                    self.submitted.push(instructions.into_vec());
                    Ok(())
                }
                Executable::ContractCall(_) => {
                    eyre::bail!("unexpected contract-call submission in test context")
                }
                Executable::Ivm(IvmBytecode { .. }) => {
                    eyre::bail!("unexpected IVM bytecode submission in test context")
                }
                Executable::IvmProved(_) => {
                    eyre::bail!("unexpected proved IVM submission in test context")
                }
                Executable::Batch(_) => {
                    eyre::bail!("unexpected mixed executable batch submission in test context")
                }
            }
        }
    }
    fn propose_deploy_args() -> ProposeDeployArgs {
        ProposeDeployArgs {
            contract_address: Some(
                "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw".into(),
            ),
            contract_alias: None,
            code_hash: "00".repeat(32),
            abi_hash: "11".repeat(32),
            abi_version: 1,
        }
    }
    #[test]
    fn deploy_propose_submits_exactly_the_requested_proposal() {
        let mut ctx = TestContext::new();
        propose_deploy_args().run(&mut ctx).expect("propose run");
        let contract_address: iroha::data_model::smart_contract::ContractAddress =
            "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw"
                .parse()
                .expect("contract address");
        let expected = ProposeDeployContract {
            contract_address: contract_address.clone(),
            code_hash: ContractCodeHash::new([0x00; 32]),
            abi_hash: ContractAbiHash::new([0x11; 32]),
            abi_version: AbiVersion::new(1),
            manifest_provenance: None,
        };
        assert_eq!(ctx.submitted, vec![vec![InstructionBox::from(expected)]]);
        let proposal_id = compute_proposal_id(
            &ctx.cfg.account,
            &contract_address,
            &[0x00; 32],
            &[0x11; 32],
            None,
        );
        assert_eq!(
            ctx.receipt_fields,
            [
                ("proposal_id", hex::encode(proposal_id)),
                ("contract_address", contract_address.to_string()),
            ]
        );
        assert!(
            ctx.printed.is_empty() && ctx.lines.is_empty(),
            "the receipt is the command's only output"
        );
    }
    #[test]
    fn deploy_propose_submits_nothing_for_invalid_input() {
        let invalid: [(&str, fn(&mut ProposeDeployArgs)); 4] = [
            ("--abi-version", |args| args.abi_version = 2),
            ("--contract-address", |args| {
                args.contract_address = Some("not-an-address".into());
            }),
            ("exactly one contract target", |args| {
                args.contract_address = None;
            }),
            ("hex", |args| args.code_hash = "00".into()),
        ];
        for (reason, change) in invalid {
            let mut ctx = TestContext::new();
            let mut args = propose_deploy_args();
            change(&mut args);
            let error = args
                .run(&mut ctx)
                .expect_err("invalid input must be refused")
                .to_string();
            assert!(error.contains(reason), "expected {reason}: {error}");
            assert!(ctx.submitted.is_empty() && ctx.lines.is_empty(), "{reason}");
        }
    }
    /// The policy Core reads back from the one instruction `ctx` submitted.
    fn submitted_policy(ctx: &TestContext) -> Option<Vec<String>> {
        assert!(
            ctx.printed.is_empty(),
            "only the submission pipeline may report a result"
        );
        let [transaction] = ctx.submitted.as_slice() else {
            panic!("expected one submission, got {:?}", ctx.submitted);
        };
        let [instruction] = transaction.as_slice() else {
            panic!("expected one instruction, got {transaction:?}");
        };
        let set = instruction
            .as_any()
            .downcast_ref::<SetParameter>()
            .expect("SetParameter instruction");
        let mut parameters = iroha::data_model::parameter::Parameters::default();
        parameters.set_parameter(set.inner().clone());
        iroha_core::smartcontracts::code::protected_contract_namespaces(&parameters)
            .expect("canonical policy")
    }
    #[test]
    fn protected_set_submits_the_policy_that_core_reads_back() {
        let mut ctx = TestContext::new();
        ProtectedSetArgs {
            namespaces: "universal,dataspace:7".into(),
        }
        .run(&mut ctx)
        .expect("protected set run");
        assert_eq!(
            submitted_policy(&ctx),
            Some(vec!["universal".to_owned(), "dataspace:7".to_owned()])
        );
    }
    #[test]
    fn protected_clear_submits_an_empty_policy() {
        let mut ctx = TestContext::new();
        ProtectedClearArgs {}
            .run(&mut ctx)
            .expect("protected clear run");
        assert_eq!(submitted_policy(&ctx), Some(Vec::new()));
    }
    #[test]
    fn protected_set_submits_nothing_for_a_list_core_would_reject() {
        for (namespaces, reason) in [
            ("", "namespaces[0]"),
            (",", "namespaces[0]"),
            ("apps,", "namespaces[1]"),
            ("apps, system", "namespaces[1]"),
            ("syst\u{e8}m", "namespaces[0]"),
            ("apps,apps", "duplicate namespace `apps`"),
        ] {
            let mut ctx = TestContext::new();
            let error = ProtectedSetArgs {
                namespaces: namespaces.into(),
            }
            .run(&mut ctx)
            .expect_err("malformed policy must be rejected")
            .to_string();
            assert!(
                error.contains("invalid --namespaces") && error.contains(reason),
                "unexpected error for {namespaces:?}: {error}"
            );
            assert!(ctx.submitted.is_empty(), "submitted {namespaces:?}");
            assert!(ctx.printed.is_empty(), "printed for {namespaces:?}");
        }
    }
    #[test]
    fn deploy_meta_args_outputs_expected_keys() {
        let mut ctx = TestContext::new();
        let args = DeployMetaArgs {
            contract_address: Some(
                "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw".into(),
            ),
            contract_alias: None,
            approvers: Vec::new(),
        };
        args.run(&mut ctx).expect("deploy-meta run");
        assert_eq!(ctx.printed.len(), 1);
        let value = &ctx.printed[0];
        assert_eq!(
            value.get("gov_contract_address").and_then(|v| v.as_str()),
            Some("irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw")
        );
        assert!(value.get("gov_manifest_approvers").is_none());
    }
    #[test]
    fn deploy_meta_args_accepts_manifest_approvers() {
        let mut ctx = TestContext::new();
        let validator = sample_account_string("validator");
        let bob = sample_account_string("bob");
        let args = DeployMetaArgs {
            contract_address: Some(
                "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw".into(),
            ),
            contract_alias: None,
            approvers: vec![validator.clone(), format!("   {bob}   ")],
        };
        args.run(&mut ctx).expect("deploy-meta run");
        let value = &ctx.printed[0];
        let approvers = value
            .get("gov_manifest_approvers")
            .and_then(|v| v.as_array())
            .expect("manifest approver array");
        let collected: Vec<_> = approvers
            .iter()
            .map(|entry| entry.as_str().unwrap_or(""))
            .collect();
        assert_eq!(collected, vec![validator, bob]);
    }
    #[test]
    fn deploy_meta_args_rejects_invalid_approver() {
        let mut ctx = TestContext::new();
        let args = DeployMetaArgs {
            contract_address: Some(
                "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw".into(),
            ),
            contract_alias: None,
            approvers: vec!["not-an-id".into()],
        };
        let err = args
            .run(&mut ctx)
            .expect_err("invalid approver should fail");
        assert!(
            err.to_string().contains("invalid --approver[0]"),
            "unexpected error: {err}"
        );
    }
    #[test]
    fn deploy_meta_args_rejects_legacy_approver_with_domain_suffix() {
        let mut ctx = TestContext::new();
        let args = DeployMetaArgs {
            contract_address: Some(
                "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw".into(),
            ),
            contract_alias: None,
            approvers: vec!["alice@invalid-domain".into()],
        };
        let err = args
            .run(&mut ctx)
            .expect_err("legacy approver literal should fail");
        assert!(
            err.to_string().contains("must not include '@domain'"),
            "unexpected error: {err}"
        );
    }
    fn sample_account_string(name: &str) -> String {
        let mut hasher = Blake3Hasher::new();
        hasher.update(b"gov-deploy-account");
        hasher.update(name.as_bytes());
        let digest = hasher.finalize();
        let key_pair = fixture_key_pair(digest.as_bytes().to_vec());
        AccountId::new(key_pair.public_key().clone()).to_string()
    }
}
