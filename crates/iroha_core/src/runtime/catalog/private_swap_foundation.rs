//! The one optional universal foundation for a newly signed priced-settlement network.
//!
//! A custom parameter is only a commitment to the exact compiled selection. Installation
//! additionally requires the original authenticated global genesis and its pristine overlay.

use super::*;
use iroha_data_model::parameter::CustomParameter;
use iroha_primitives::json::Json;

/// Original-genesis parameter name. Its ownership depends on the publication history.
pub(crate) const PRIVATE_SWAP_FOUNDATION_ID: &str = "runtime_private_swap_foundation_v1";

#[derive(Clone, Debug)]
pub(crate) struct PrivateSwapFoundation {
    pub(crate) implementation: DefinitionId,
    pub(crate) selection: RootSelectionV1,
    pub(crate) identity: SelectionId,
    pub(crate) definitions: BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    pub(crate) parameter: CustomParameter,
}

impl ReleaseCatalog {
    pub(super) fn compile_private_swap_foundation(&mut self) -> Result<(), CatalogError> {
        let module = additions::PRIVATE_SWAP.module;
        if let Some(entry) = self.additions.iter().find(|entry| entry.module == module) {
            let (selection, definitions) = self.build_foundation(&[module])?;
            let identity = selection.id()?;
            let parameter = CustomParameter::new(
                PRIVATE_SWAP_FOUNDATION_ID
                    .parse()
                    .expect("static foundation name"),
                Json::try_new(hex::encode(identity.0))
                    .map_err(|e| CatalogError::Parameters(e.to_string()))?,
            );
            self.private_swap_foundation = Some(PrivateSwapFoundation {
                implementation: entry.implementation,
                selection,
                identity,
                definitions,
                parameter,
            });
        }
        Ok(())
    }

    pub(crate) fn private_swap_foundation(&self) -> Result<&PrivateSwapFoundation, CatalogError> {
        self.private_swap_foundation
            .as_ref()
            .ok_or_else(|| CatalogError::Addition {
                module: additions::PRIVATE_SWAP.module.into(),
                reason: "no compiled private swap foundation".into(),
            })
    }
}

/// Canonical parameter for signing into an original global genesis to select the
/// baseline plus the isolated private swap module. Omit it for the default baseline.
/// It cannot activate or change a running network.
///
/// # Errors
/// Returns an error if the release cannot compile the closed foundation.
pub fn private_swap_genesis_parameter_v1() -> Result<CustomParameter, CatalogError> {
    Ok(release_catalog()?
        .private_swap_foundation()?
        .parameter
        .clone())
}
