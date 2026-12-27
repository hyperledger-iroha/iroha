//! A separate candidate for native Soracles reads and authenticated block time.
//! Compiling its identity must never attest support, alter a predecessor or enable execution.

use super::*;
use crate::smartcontracts::ivm::profile::ResolvedIvmProfile;

impl ReleaseCatalog {
    pub(super) fn compile_oracle_profile(&mut self) -> Result<(), CatalogError> {
        let fail = || CatalogError::UnresolvedSchema("Soracles host ABI and metering");
        let profile = ResolvedIvmProfile::of_policy(ivm::SyscallPolicy::AbiV1Oracle);
        let abi_hash = ivm_abi::syscalls::oracle_reading_abi_hash().ok_or_else(fail)?;
        let metering = ivm::gas::schedule_hash_for_policy(ivm::SyscallPolicy::AbiV1Oracle)
            .ok_or_else(fail)?
            .into();
        let descriptor = DefinitionDescriptorV1::HostProfile(HostProfileDescriptorV1 {
            abi_version: 1,
            abi_hash,
            metering,
        });
        // Fail before publishing if the implementation disagrees with the descriptor or
        // if this candidate would claim any installed or already advertised identity.
        let id = descriptor.id()?;
        if id == DefinitionId([0; 32])
            || profile.definition_id() != id
            || self.definitions.contains_key(&id)
        {
            return Err(fail());
        }
        self.oracle_candidate = Some(self.publish(descriptor)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oracle_host_is_reviewable_but_neither_advertised_nor_selectable() {
        let catalog = release_catalog().expect("release catalog");
        let id = catalog.oracle_candidate.expect("oracle candidate");
        let profile = ResolvedIvmProfile::of_policy(ivm::SyscallPolicy::AbiV1Oracle);
        let DefinitionDescriptorV1::HostProfile(host) = &catalog.definitions[&id] else {
            panic!("expected a host definition");
        };
        assert_eq!(profile.definition_id(), id);
        assert_eq!(host.abi_version, 1);
        assert_eq!(host.abi_hash, profile.abi());
        assert_eq!(host.metering, profile.metering_id());
        assert_ne!(host.metering, <[u8; 32]>::from(ivm::gas::schedule_hash()));
        assert!(!catalog.baseline_definitions.contains(&id));
        assert!(!catalog.baseline.active.contains(&id));
        assert!(!catalog.executes_definition(&id));
        assert!(!crate::runtime::attestation::release_host_profiles(catalog).contains(&id));
        assert_eq!(catalog.unsupported(&catalog.baseline), None);
        let mut requested = catalog.baseline.clone();
        requested.active.push(id);
        requested.active.sort();
        assert_eq!(catalog.unsupported(&requested), Some(id));
    }
}
