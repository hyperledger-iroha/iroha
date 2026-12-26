import Iroha.Isi.Musubi.Family

/-! Catalog entries of the Musubi registry (the pin outbox registers its own). -/

namespace Iroha.Isi.Musubi

isi "iroha.musubi.v1.namespace_binding.register" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RegisterMusubiNamespaceBindingV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn namespace_owner_and_generation(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn ensure_admitted("]
  model := Bind.exec
  characterization := [Bind.ok_iff]
  effects := [Bind.within]
  authority := [Bind.authority]
  invariant := [Bind.immutable, Bind.sound]

isi "iroha.musubi.v1.archive.register" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RegisterMusubiArchiveV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn validate_seed_ingress_receipt(", "crates/iroha_data_model/src/musubi/archive_validation.rs::fn validate_archive_registration_fields("]
  model := RegisterArchive.exec
  characterization := [RegisterArchive.ok_iff]
  effects := [RegisterArchive.within]
  authority := [RegisterArchive.authority]
  invariant := [RegisterArchive.immutable, RegisterArchive.sound]

isi "iroha.musubi.v1.provider_bundle_attestation.register" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RegisterMusubiProviderBundleAttestationV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::pub(crate) fn validate_provider_bundle_attestation(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::pub(crate) fn ensure_archive_manager(", "crates/iroha_core/src/smartcontracts/isi/musubi/replication_binding.rs::pub fn validate_replication_order_archive_binding<"]
  model := RegisterAttestation.exec
  characterization := [RegisterAttestation.ok_iff]
  effects := [RegisterAttestation.within]
  authority := [RegisterAttestation.authority]
  invariant := [RegisterAttestation.immutable, RegisterAttestation.sound]

isi "iroha.musubi.v1.archive_location.add" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for AddMusubiArchiveLocationV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn validate_sorafs_location(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn bind_location_reverse_indices(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn validate_exact_archive_location_replay(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::pub(crate) fn refresh_musubi_locations(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn refresh_archive_availability(", "crates/iroha_core/src/smartcontracts/isi/musubi/current_providers.rs::pub fn try_current_location_providers<"]
  model := AddLocation.exec
  characterization := [AddLocation.ok_iff]
  effects := [AddLocation.within]
  authority := [AddLocation.authority]
  invariant := [AddLocation.kept, AddLocation.no_reuse, AddLocation.sound]

isi "iroha.musubi.v1.archive_location.retire" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RetireMusubiArchiveLocationV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::pub(crate) fn ensure_locations_may_be_invalidated(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn retire_location_reverse_indices("]
  model := RetireLocation.exec
  characterization := [RetireLocation.ok_iff]
  effects := [RetireLocation.within]
  authority := [RetireLocation.authority]
  invariant := [RetireLocation.quorum, RetireLocation.kept, RetireLocation.sound]

isi "iroha.musubi.v1.release.publish" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for PublishMusubiReleaseV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn validate_publication_archive_evidence(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn validate_publication_snapshot_history(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn validate_resolution_proof(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn validate_namespace_claim_authority_classified(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn plan_archive_reverse_reference("]
  model := Publish.exec
  characterization := [Publish.ok_iff]
  effects := [Publish.within]
  authority := [Publish.authority]
  invariant := [Publish.immutable, Publish.owned, Publish.sound]

isi "iroha.musubi.v1.release_yank.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for SetMusubiReleaseYankV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn refresh_directory_for_package("]
  model := SetYank.exec
  characterization := [SetYank.ok_iff]
  effects := [SetYank.within]
  authority := [SetYank.authority]
  invariant := [SetYank.immutable, SetYank.sound]

isi "iroha.musubi.v1.package_metadata.set" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for SetMusubiPackageMetadataV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn ensure_package_capability("]
  model := SetMetadata.exec
  characterization := [SetMetadata.ok_iff]
  effects := [SetMetadata.within]
  authority := [SetMetadata.authority]
  invariant := [SetMetadata.monotone, SetMetadata.sound]

isi "iroha.musubi.v1.package_member.invite" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for InviteMusubiPackageMaintainerV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn plan_package_governance_advance(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn active_pending_invitation_count(", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn ensure_package_owner("]
  model := Invite.exec
  characterization := [Invite.ok_iff]
  effects := [Invite.within]
  authority := [Invite.authority]
  invariant := [Invite.owned, Invite.fresh, Invite.sound]

isi "iroha.musubi.v1.package_member.accept" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for AcceptMusubiPackageMaintainerV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn plan_package_governance_advance("]
  model := Accept.exec
  characterization := [Accept.ok_iff]
  effects := [Accept.within]
  authority := [Accept.authority]
  invariant := [Accept.owned, Accept.sound]

isi "iroha.musubi.v1.package_member.invitation.revoke" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RevokeMusubiPackageMaintainerInvitationV1"]
  model := RevokeInvite.exec
  characterization := [RevokeInvite.ok_iff]
  effects := [RevokeInvite.within]
  authority := [RevokeInvite.authority]
  invariant := [RevokeInvite.owned, RevokeInvite.sound]

isi "iroha.musubi.v1.package_member.set_role" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for SetMusubiPackageMaintainerRoleV1", "crates/iroha_data_model/src/musubi.rs::impl MusubiPackageRecordV1 {"]
  model := SetRole.exec
  characterization := [SetRole.ok_iff]
  effects := [SetRole.within]
  authority := [SetRole.authority]
  invariant := [SetRole.owned, SetRole.sound]

isi "iroha.musubi.v1.package_member.remove" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RemoveMusubiPackageMaintainerV1", "crates/iroha_data_model/src/musubi.rs::impl MusubiPackageRecordV1 {"]
  model := Remove.exec
  characterization := [Remove.ok_iff]
  effects := [Remove.within]
  authority := [Remove.authority]
  invariant := [Remove.owned, Remove.sound]
  property := [Remove.rejoin_counterexample, Remove.offers_survive_counterexample]

isi "iroha.musubi.v1.alias.register" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for RegisterMusubiAliasV1", "crates/iroha_core/src/smartcontracts/isi/musubi.rs::fn package_has_active_release(", "crates/iroha_data_model/src/musubi.rs::pub fn price_for("]
  model := RegisterAlias.exec
  characterization := [RegisterAlias.ok_iff]
  effects := [RegisterAlias.within]
  authority := [RegisterAlias.authority]
  conservation := [RegisterAlias.conserves]
  invariant := [RegisterAlias.immutable, RegisterAlias.sound]

isi "iroha.musubi.v1.release_digest.assert" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/musubi.rs::impl Execute for AssertMusubiReleaseDigestV1"]
  model := Assert.exec
  characterization := [Assert.ok_iff]
  effects := [Assert.within]
  authority := [Assert.permissionless]

end Iroha.Isi.Musubi
