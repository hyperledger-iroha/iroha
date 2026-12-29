//! Verified contract interfaces, exact-target invocation and retained-call recovery.

use super::{DeveloperWorkspace, ManagedNetwork, ManagedStore};
use color_eyre::eyre::{Result, ensure, eyre};
pub use iroha_contract_deploy::call::parse_contract_arguments;
use iroha_contract_deploy::{
    CompletedContract,
    call::{ContractCallPending, ContractCallService},
};
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    smart_contract::{
        ContractAlias,
        manifest::{EntrypointDescriptor, StateDescriptor},
    },
};
use iroha_deploy::managed::{
    Error, ManagedContractCallOptions, ManagedContractCallReport, ManagedContractView,
    ManagedContractViewRequest,
};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Execution gas for desktop views and calls, matching Kagami's default budget.
const CONTRACT_GAS_LIMIT: u64 = 1_500_000;
/// Fixed window for a new signature, never refreshed on resume.
const CALL_SIGNING_WINDOW_MS: u64 = 60_000;

/// Authenticated local interface for the selected deployment. Rechecked before invocation.
#[derive(Debug)]
pub struct ContractInstance {
    /// Source-level contract name.
    pub name: String,
    /// Selected alias for this instance.
    pub alias: String,
    /// Address the alias resolved to during inspection.
    pub address: String,
    /// Complete verified artifact identity.
    pub code_hash: String,
    /// Exact deployment transaction, suitable for ledger lookup.
    pub deployment_hash: String,
    /// Native fee asset of the managed execution root.
    pub fee_asset: String,
    /// Public selectors and schemas in the verified artifact.
    pub entrypoints: Vec<EntrypointDescriptor>,
    /// Declared storage keys and types. Values require an explicit view.
    pub states: Vec<StateDescriptor>,
}

#[cfg(any(test, feature = "test"))]
impl ContractInstance {
    /// Compile a real interface for headless forms, with deliberately non-ledger identities.
    ///
    /// # Errors
    /// Returns the compiler's source diagnostic if the fixture is invalid.
    pub fn test_interface(source: &str) -> Result<Self, String> {
        let (_, manifest) =
            kotodama_lang::compiler::Compiler::new().compile_source_with_manifest(source)?;
        Ok(Self {
            name: manifest.seiyaku_name.unwrap_or_default(),
            alias: "test::universal".into(),
            address: "test-address".into(),
            code_hash: manifest
                .code_hash
                .map(|hash| hash.to_string())
                .unwrap_or_default(),
            deployment_hash: "test-deployment".into(),
            fee_asset: "test-asset".into(),
            entrypoints: manifest.entrypoints.unwrap_or_default(),
            states: manifest.states.unwrap_or_default(),
        })
    }
}

/// Exact original invocation retained by the native call service. No new signature is needed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallRecovery {
    /// Owner-private path to the authenticated operation.
    pub journal: PathBuf,
    /// Original alias, independent of any subsequent deployment.
    pub alias: String,
    /// Immutable invocation address.
    pub address: String,
    /// Exact original selector.
    pub entrypoint: String,
    /// Named arguments from the signature-bound intent.
    pub arguments: String,
    /// Aggregate maxima in each authorized asset, including any self-grant.
    pub fee_limits: String,
    /// Original signed self-grant hash, when present.
    pub grant_hash: Option<String>,
    /// Original signed call hash. A prior grant might still be pending.
    pub hash: String,
}

impl DeveloperWorkspace {
    /// Load a deployed instance from an authenticated current receipt and its exact artifact.
    ///
    /// # Errors
    /// Returns the original deployment diagnostic if current alias or artifact checks fail.
    pub fn inspect_contract(
        &self,
        network: &ManagedNetwork,
        alias: &str,
    ) -> Result<ContractInstance> {
        self.validate_action_network(network)?;
        let _profile = ChainDiscriminantGuard::enter(network.address_discriminant());
        let alias: ContractAlias = alias.trim().parse()?;
        let deployed = self
            .deployment_runtime(network)
            .current_deployment(&alias)?;
        let receipt = deployed.contract.receipt();
        let manifest = deployed.contract.manifest()?;
        let target =
            ManagedStore::open(&self.root)?.capture_deployment(&network.prepared.context)?;
        let instance = ContractInstance {
            name: manifest.seiyaku_name.unwrap_or_else(|| alias.to_string()),
            alias: alias.to_string(),
            address: receipt.contract_address.to_string(),
            code_hash: receipt.code_hash.to_string(),
            deployment_hash: receipt.commit.hash.clone(),
            fee_asset: target.fee_asset()?.to_string(),
            entrypoints: manifest.entrypoints.unwrap_or_default(),
            states: manifest.states.unwrap_or_default(),
        };
        network.validate()?;
        Ok(instance)
    }

    fn current_contract(
        &self,
        network: &ManagedNetwork,
        expected: &ContractInstance,
    ) -> Result<CompletedContract> {
        self.validate_action_network(network)?;
        let deployed = self
            .deployment_runtime(network)
            .current_deployment(&expected.alias.parse()?)?;
        let receipt = deployed.contract.receipt();
        ensure!(
            expected.address == receipt.contract_address.to_string()
                && expected.code_hash == receipt.code_hash.to_string()
                && expected.deployment_hash == receipt.commit.hash,
            "The deployment changed. Refresh the contract and review its current interface."
        );
        Ok(deployed.contract)
    }

    /// Read one view of the instance the developer inspected. No call is signed.
    ///
    /// # Errors
    /// Rejects a changed deployment, wrong-kind selector, invalid arguments or an unverified read.
    pub fn view_contract(
        &self,
        network: &ManagedNetwork,
        instance: &ContractInstance,
        entrypoint: &str,
        arguments: &str,
    ) -> Result<ManagedContractView> {
        let _profile = ChainDiscriminantGuard::enter(network.address_discriminant());
        let request = ManagedContractViewRequest::parse(
            entrypoint.to_owned(),
            arguments,
            CONTRACT_GAS_LIMIT,
        )?;
        let contract = self.current_contract(network, instance)?;
        let view = ManagedStore::open(&self.root)?.view_contract(
            &network.prepared.context,
            &contract,
            request,
        )?;
        network.validate()?;
        Ok(view)
    }

    /// Make one bounded call to the inspected instance under the reviewed aggregate fee cap.
    ///
    /// # Errors
    /// Rejects stale targets, invalid arguments or cap, unresolved earlier work, and native failures.
    pub fn call_contract(
        &self,
        network: &ManagedNetwork,
        instance: &ContractInstance,
        entrypoint: &str,
        arguments: &str,
        max_fee: &str,
    ) -> Result<ManagedContractCallReport> {
        let _profile = ChainDiscriminantGuard::enter(network.address_discriminant());
        let request = ManagedContractViewRequest::parse(
            entrypoint.to_owned(),
            arguments,
            CONTRACT_GAS_LIMIT,
        )?;
        let max_fee: iroha_primitives::numeric::Quantity = max_fee
            .trim()
            .parse()
            .map_err(|_| eyre!("maximum fee must be a positive number"))?;
        ensure!(!max_fee.is_zero(), "maximum fee must be positive");
        let contract = self.current_contract(network, instance)?;
        let store = ManagedStore::open(&self.root)?;
        let context = &network.prepared.context;
        ensure!(
            store.capture_deployment(context)?.fee_asset()?.to_string() == instance.fee_asset,
            "Fee asset changed. Refresh this contract before approving a call."
        );
        let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
        Ok(store.call_contract(
            context,
            &contract,
            &request.entrypoint,
            request.arguments,
            ManagedContractCallOptions {
                max_fee,
                signing_deadline_unix_ms: now.saturating_add(CALL_SIGNING_WINDOW_MS),
                gas_limit: request.gas_limit,
                prepare_only: false,
                readback: None,
            },
        )?)
    }

    /// Recover the address slot's unresolved operation after reopening Mochi.
    ///
    /// # Errors
    /// An inaccessible, changed or unauthenticated slot cannot be presented for recovery.
    pub fn pending_call(
        &self,
        network: &ManagedNetwork,
        instance: &ContractInstance,
    ) -> Result<Option<CallRecovery>> {
        self.validate_action_network(network)?;
        let _profile = ChainDiscriminantGuard::enter(network.address_discriminant());
        let pending = ManagedStore::open(&self.root)?
            .pending_contract_call(&network.prepared.context, &instance.address.parse()?)?;
        pending
            .map(|journal| self.inspect_call(network, &journal))
            .transpose()
    }

    /// Inspect a retained signed operation directly, even if its alias now targets other code.
    ///
    /// # Errors
    /// Refuses a changed network, signer, operation ID or retained call.
    pub fn inspect_call(&self, network: &ManagedNetwork, journal: &Path) -> Result<CallRecovery> {
        self.validate_action_network(network)?;
        let _profile = ChainDiscriminantGuard::enter(network.address_discriminant());
        let prepared = ContractCallService::new(network.config.clone())?.retained_call(journal)?;
        ensure!(
            journal.file_name().and_then(|name| name.to_str())
                == Some(prepared.operation_id()?.as_str()),
            "The journal name does not match the signed operation."
        );
        let (grant, call) = prepared.transaction_hashes();
        let recovery = CallRecovery {
            journal: journal.to_owned(),
            alias: prepared.contract_alias().to_string(),
            address: prepared.contract_address().to_string(),
            entrypoint: prepared.entrypoint().to_owned(),
            arguments: prepared
                .arguments()
                .map(norito::json::to_string)
                .transpose()?
                .unwrap_or_else(|| "{}".into()),
            fee_limits: prepared
                .authorization()
                .max_total_fees
                .iter()
                .map(|(asset, amount)| format!("{amount} {asset}"))
                .collect::<Vec<_>>()
                .join(", "),
            grant_hash: grant.map(str::to_owned),
            hash: call.to_owned(),
        };
        network.validate()?;
        Ok(recovery)
    }

    /// Extract a pending operation from a typed native error without parsing a display string.
    #[must_use]
    pub fn pending_call_journal(error: &color_eyre::Report) -> Option<&Path> {
        match error.downcast_ref::<Error>()? {
            Error::ContractCall { journal, source }
                if source.downcast_ref::<ContractCallPending>().is_some() =>
            {
                Some(journal)
            }
            _ => None,
        }
    }

    /// Resume the exact reviewed operation, preserving attempted hashes and original fee limits.
    ///
    /// # Errors
    /// Returns the native recovery diagnostic if the original operation cannot be authenticated
    /// or confirmed. An unresolved result never starts another call.
    pub fn resume_call(
        &self,
        network: &ManagedNetwork,
        original: &CallRecovery,
    ) -> Result<ManagedContractCallReport> {
        ensure!(
            &self.inspect_call(network, &original.journal)? == original,
            "The retained call differs from the reviewed operation."
        );
        Ok(ManagedStore::open(&self.root)?.resume_contract_call(
            &network.prepared.context,
            &original.journal,
            None,
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_requires_a_typed_pending_operation() {
        let journal = PathBuf::from("original");
        let pending = ContractCallPending {
            hash: "signed-hash".into(),
            stage: "entrypoint-grant".into(),
            source: eyre!("unknown"),
        };
        let error = color_eyre::Report::new(Error::ContractCall {
            journal: journal.clone(),
            source: pending.into(),
        });
        assert_eq!(
            DeveloperWorkspace::pending_call_journal(&error),
            Some(journal.as_path())
        );
        assert_eq!(
            DeveloperWorkspace::pending_call_journal(&eyre!(error.to_string())),
            None
        );
        let failed = color_eyre::Report::new(Error::ContractCall {
            journal,
            source: eyre!("rejected"),
        });
        assert_eq!(DeveloperWorkspace::pending_call_journal(&failed), None);
    }
}
