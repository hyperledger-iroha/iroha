//! Selected public routes and finite allowances for managed parent contexts.

use std::{collections::BTreeSet, time::Instant};

use iroha::config::Config;
use iroha_crypto::PublicKey;
use iroha_data_model::{account::AccountId, asset::AssetDefinitionId};
use iroha_model_base::peer::PeerId;
use iroha_primitives::numeric::Quantity;
use norito::{Decode, Encode};

use super::*;
use crate::verify::http::is_validator_endpoint_key;

/// Explicit endpoint hint for a native validator. It cannot grant voting membership.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_deploy::bootstrap::BootstrapPeerV1")]
pub struct BootstrapPeer {
    /// Exact node identity, independently checked against native certified committee state.
    pub node_id: PeerId,
    /// Canonical root present in the selected network's approved roots.
    pub torii_root: String,
}

/// Testnet faucet authority and explicit per-operation spending caps retained with the network.
/// These public values authorize no minting: the native prepared envelope and ledger execution
/// still enforce issuer custody, claim work, replay protection, funding and permissions.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_deploy::bootstrap::FaucetPolicyV1")]
pub struct FaucetPolicy {
    /// Exact approved root serving canonical native faucet routes.
    pub torii_root: String,
    /// Independently trusted single-signatory faucet issuer.
    pub issuer: AccountId,
    /// The issuer's key from the retained native faucet advertisement; validation binds it to
    /// `issuer` (`specs/account_id_commitment.md` section 6.2).
    pub issuer_public_key: PublicKey,
    /// Sole currency available for automatic fees and namespace rent.
    pub asset_definition_id: AssetDefinitionId,
    /// Exact positive allowance delivered by one faucet claim.
    pub amount: Quantity,
    /// Maximum aggregate fees for one managed parent transaction.
    pub max_operation_fee: Quantity,
    /// Maximum combined rent for the one-year SNS dataspace and owner account-alias leases.
    pub max_namespace_rent: Quantity,
}

/// Independently selected public build-registry schema and Torii locations on this network.
/// Provider endpoints and token signer custody must still come from authenticated current state.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_deploy::bootstrap::BuildRegistryPolicyV1")]
pub struct BuildRegistryPolicy {
    /// Approved parent Torii roots serving registry and provider-discovery evidence.
    pub torii_roots: Vec<String>,
}

pub(super) fn validate(metadata: &NetworkMetadata) -> Result<()> {
    iroha::config::resolve_account_chain_discriminant(
        None,
        Some(metadata.account_chain_discriminant),
    )
    .map_err(|_| BootstrapError::Invalid("invalid selected account address profile"))?;
    if metadata.peers.len() > crate::verify::finality::MAX_OBSERVATION_PEERS {
        return Err(BootstrapError::Invalid(
            "invalid selected committee endpoint count",
        ));
    }
    let mut peers = BTreeSet::new();
    for peer in &metadata.peers {
        if !is_validator_endpoint_key(&peer.node_id)
            || !peers.insert(&peer.node_id)
            || !metadata.torii_roots.contains(&peer.torii_root)
        {
            return Err(BootstrapError::Invalid(
                "invalid selected committee endpoint binding",
            ));
        }
    }
    if let Some(faucet) = &metadata.faucet {
        iroha::client::AccountFaucetPolicyV1::try_new(
            faucet.issuer.clone(),
            faucet.issuer_public_key.clone(),
            faucet.asset_definition_id.clone(),
            faucet.amount.clone(),
        )
        .map_err(|_| BootstrapError::Invalid("invalid selected faucet authority or allowance"))?;
        if !metadata.torii_roots.contains(&faucet.torii_root)
            || faucet.max_operation_fee.is_zero()
            || faucet.max_namespace_rent.is_zero()
            || faucet.max_operation_fee > faucet.amount
            || faucet.max_namespace_rent > faucet.amount
        {
            return Err(BootstrapError::Invalid(
                "invalid selected developer spending allowance",
            ));
        }
    }
    if let Some(registry) = &metadata.build_registry {
        let roots = registry.torii_roots.iter().collect::<BTreeSet<_>>();
        if roots.is_empty()
            || roots.len() != registry.torii_roots.len()
            || roots
                .iter()
                .any(|root| !metadata.torii_roots.contains(root))
        {
            return Err(BootstrapError::Invalid(
                "build registry must select distinct approved parent roots",
            ));
        }
    }
    Ok(())
}

impl AuthenticatedBootstrap {
    /// Select the network's preferred public wallet context without constructing credentials.
    /// A managed wallet imports the retained child owner through its native custody API.
    ///
    /// # Errors
    /// The selected chain/profile/endpoint cannot form a canonical SDK wallet context.
    pub fn wallet_network(&self) -> Result<iroha_wallet::WalletNetwork> {
        let metadata = self.metadata();
        iroha_wallet::WalletNetwork::new(
            metadata.network_id,
            metadata
                .chain_id
                .parse()
                .map_err(|_| BootstrapError::Invalid("invalid selected parent chain"))?,
            metadata.torii_roots[0]
                .parse()
                .map_err(|_| BootstrapError::Invalid("invalid selected parent endpoint"))?,
            metadata.account_chain_discriminant,
        )
        .map_err(|_| BootstrapError::Invalid("selected parent wallet context is inconsistent"))
    }

    /// Obtain finite automatic registration/anchoring fees from the authenticated testnet policy.
    /// A deployment without this policy needs an explicitly funded context; it cannot silently
    /// use a queried faucet authority or authorize unlimited charges.
    ///
    /// # Errors
    /// No authenticated faucet allowance is installed or the scheduling deadline elapsed.
    pub fn private_operation_options(
        &self,
        deadline: Instant,
    ) -> Result<iroha_wallet::operations::BoundedTransactionOptions> {
        let faucet = self
            .metadata()
            .faucet
            .as_ref()
            .ok_or(BootstrapError::Invalid(
                "selected network metadata has no automatic funding allowance",
            ))?;
        if Instant::now() >= deadline {
            return Err(BootstrapError::Invalid("parent operation deadline elapsed"));
        }
        Ok(iroha_wallet::operations::BoundedTransactionOptions {
            fee_payment: iroha_data_model::transaction::FeePaymentIntent::authority(vec![], None),
            max_total_fees: [(
                faucet.asset_definition_id.clone(),
                faucet.max_operation_fee.clone(),
            )]
            .into_iter()
            .collect(),
            deadline,
        })
    }

    /// Construct selected parent contexts without forwarding transport credentials.
    ///
    /// The supplied wallet already targets one approved parent root. Its child listener token,
    /// Basic Auth and arbitrary operator credentials cannot be copied to other endpoints.
    /// The generated clients retain only this exact parent's signer and native SDK defaults.
    /// Fresh committee readiness still requires [`ParentFinalityStore::observe`].
    ///
    /// # Errors
    /// Rejects changed network/profile, any transport credentials, unapproved wallet endpoint,
    /// an exhausted deadline, or an invalid endpoint/client before observation.
    pub fn parent_http_source(
        &self,
        config: &Config,
        deadline: Instant,
    ) -> std::result::Result<
        crate::verify::http::HttpFinalitySource,
        crate::verify::http::HttpFinalityError,
    > {
        use crate::verify::http::HttpFinalityError;
        let metadata = self.metadata();
        if config.network_id != metadata.network_id
            || config.chain.to_string() != metadata.chain_id
            || config.account_chain_discriminant != metadata.account_chain_discriminant
            || config.api_token.is_some()
            || config.basic_auth.is_some()
            || !metadata
                .torii_roots
                .iter()
                .any(|root| root == config.torii_api_url.as_str())
        {
            return Err(HttpFinalityError::Invalid(
                "wallet differs from selected public parent context",
            ));
        }
        let make_client = |root: &str| {
            let mut selected = config.clone();
            selected.torii_api_url = root
                .parse()
                .map_err(|_| HttpFinalityError::Invalid("selected parent endpoint"))?;
            iroha::client::Client::builder(selected)
                .build()
                .map_err(|_| HttpFinalityError::Invalid("selected parent SDK context"))
        };
        let proofs = metadata
            .torii_roots
            .iter()
            .map(|root| make_client(root))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let peers = metadata
            .peers
            .iter()
            .map(|peer| Ok((peer.node_id.clone(), make_client(&peer.torii_root)?)))
            .collect::<std::result::Result<Vec<_>, HttpFinalityError>>()?;
        self.http_source(proofs, peers, deadline)
    }
}

#[cfg(test)]
mod tests;
