//! Canonical `OVH` host custody and authenticated role checkpoints.
//!
//! A phase checkpoint is signed by the operator key admitted by the reset inventory.
//! It names both accounts on the pinned host and their custody roots. Transport authentication
//! cannot replace this signature, and a checkpoint cannot authorize another reset.

use super::*;
use iroha_crypto::{KeyPair, Signature};

pub(super) const NATIVE_EDGE_TARGET: &str = "x86_64-unknown-linux-gnu";
const HOST_PAIR_SCHEMA: &str = "iroha.taira.public-reset.host-pair.v1";
const CHECKPOINT_SCHEMA: &str = "iroha.taira.public-reset.host-phase-checkpoint.v1";
const CHECKPOINT_DOMAIN: &[u8] = b"iroha:taira:public-reset:host-phase-checkpoint:v1\0";
pub(super) const MAX_CHECKPOINT_BYTES: usize = 16 * 1024;

/// Verify every signature and predecessor, rather than trusting the final member alone.
pub(super) fn verify_checkpoint_chain(
    checkpoints: &[SignedHostPhaseV1],
    inventory: &InventoryV1,
    inventory_sha256: &str,
    authorization_sha256: &str,
    execution_expires_at_unix_ms: u64,
    required_phase: HostPhaseV1,
) -> Result<()> {
    if checkpoints.len() != usize::from(required_phase.sequence()) {
        return Err(eyre!(
            "cross-host phase requires its complete exact checkpoint chain"
        ));
    }
    for (index, checkpoint) in checkpoints.iter().enumerate() {
        checkpoint.verify(
            inventory,
            inventory_sha256,
            authorization_sha256,
            execution_expires_at_unix_ms,
            index.checked_sub(1).map(|previous| &checkpoints[previous]),
        )?;
    }
    if checkpoints.last().map(|checkpoint| checkpoint.claims.phase) != Some(required_phase) {
        return Err(eyre!("cross-host checkpoint chain ends at another phase"));
    }
    Ok(())
}

/// Embedded native owner helpers are identical in the guest and Linux CLI artifacts.
pub(super) fn helper_source_closure_sha256() -> String {
    let mut digest = Sha256::new();
    digest.update(b"iroha:taira:public-reset:native-helper-source:v1\0");
    for (name, source) in [
        (
            "taira_native_nginx_check.py",
            include_bytes!("../../../scripts/taira_native_nginx_check.py").as_slice(),
        ),
        (
            "taira_native_nginx_apply.py",
            include_bytes!("../../../scripts/taira_native_nginx_apply.py").as_slice(),
        ),
        (
            "taira_native_validator_routes.py",
            include_bytes!("../../../scripts/taira_native_validator_routes.py").as_slice(),
        ),
        (
            "taira_native_edge_completion.py",
            include_bytes!("../../../scripts/taira_native_edge_completion.py").as_slice(),
        ),
    ] {
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(
            u64::try_from(source.len())
                .expect("embedded source length fits u64")
                .to_be_bytes(),
        );
        digest.update(source);
    }
    hex::encode(digest.finalize())
}

/// One physical host's independently selected SSH identity and native custody.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct ResetHostV1 {
    pub(super) endpoint: HostSshRouteV1,
    pub(super) platform: PlatformV1,
    pub(super) owner_uid: u32,
    pub(super) owner_gid: u32,
    pub(super) owner_home: String,
    pub(super) custody_root: String,
    /// Independently installed same-platform dispatcher; candidate releases do not replace it.
    pub(super) dispatcher_path: String,
    pub(super) dispatcher_sha256: String,
    pub(super) guard_sha256: String,
    /// Native software custody key; its private material never leaves this physical host.
    pub(super) capture_public_key: String,
    /// Exact native interpreter capability; guest validators have no Python execution role.
    #[norito(required)]
    pub(super) native_python: Option<NativePythonRuntimeV1>,
}

/// Independently selected native Python image and its exact supported version.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct NativePythonRuntimeV1 {
    pub(super) schema: String,
    pub(super) executable: NativePublicFileV1,
    #[norito(json = "native_python_version")]
    pub(super) version: [u16; 3],
}

/// Exactly three numeric version components; no variable-sized wire owner.
mod native_python_version {
    use super::*;

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "Norito field adapters receive a borrowed field"
    )]
    pub(super) fn serialize(version: &[u16; 3], output: &mut String) {
        output.push('[');
        for (index, component) in version.iter().enumerate() {
            if index != 0 {
                output.push(',');
            }
            component.json_serialize(output);
        }
        output.push(']');
    }

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "Norito field adapters receive a borrowed field"
    )]
    pub(super) fn serialize_bounded(
        version: &[u16; 3],
        output: &mut dyn json::JsonWriteSink,
    ) -> std::result::Result<(), json::BoundedJsonError> {
        output.begin_container()?;
        output.push('[')?;
        for (index, component) in version.iter().enumerate() {
            if index != 0 {
                output.push(',')?;
            }
            component.json_serialize_to(output)?;
        }
        output.push(']')?;
        output.end_container();
        Ok(())
    }

    pub(super) fn deserialize(
        parser: &mut json::Parser<'_>,
    ) -> std::result::Result<[u16; 3], json::Error> {
        parser.expect(b'[')?;
        let major = u16::json_deserialize(parser)?;
        parser.expect(b',')?;
        let minor = u16::json_deserialize(parser)?;
        parser.expect(b',')?;
        let patch = u16::json_deserialize(parser)?;
        parser.expect(b']')?;
        Ok([major, minor, patch])
    }
}

impl NativePythonRuntimeV1 {
    pub(super) fn validate(&self, owner_uid: u32) -> Result<()> {
        let image = &self.executable.file;
        validate_absolute_normal_path(Path::new(&image.path), "native Python image")?;
        validate_lower_hex("native Python image digest", &self.executable.sha256, 64)?;
        if self.schema != "iroha.taira.public-reset.native-python-runtime.v1"
            || self.version[0] != 3
            || self.version[1] < 11
            || image.path.bytes().any(|byte| byte.is_ascii_whitespace())
            || !matches!(image.identity.uid, 0) && image.identity.uid != owner_uid
            || image.identity.links != 1
            || image.identity.size == 0
            || image.identity.size > 512 * 1024 * 1024
            || image.identity.mode & 0o7022 != 0
            || image.identity.mode & 0o111 == 0
        {
            return Err(eyre!(
                "native Python requires one exact safe executable image and supported version"
            ));
        }
        Ok(())
    }
}

/// Physical SSH route only; role upload guards and release programs are separate owners.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct HostSshRouteV1 {
    pub(super) hostname: String,
    pub(super) port: u16,
    /// Effective service owner. OVH SSH always authenticates as the fixed login.
    pub(super) user: String,
    pub(super) known_host_line_sha256: String,
    pub(super) host_identity_sha256: String,
}

/// Four validator units and one independent edge account on the same OVH Linux host.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct ResetHostPairV1 {
    pub(super) schema: String,
    pub(super) provider: String,
    pub(super) validator_guest: ResetHostV1,
    pub(super) native_edge: ResetHostV1,
}

impl ResetHostPairV1 {
    pub(super) fn validate(&self) -> Result<()> {
        if self.schema != HOST_PAIR_SCHEMA || self.provider != "ovh" {
            return Err(eyre!("public-reset requires the canonical OVH host pair"));
        }
        self.validator_guest.validate(false)?;
        self.native_edge.validate(true)?;
        let validator = &self.validator_guest;
        let edge = &self.native_edge;
        if validator.endpoint.host_identity_sha256 != edge.endpoint.host_identity_sha256
            || validator.endpoint.known_host_line_sha256 != edge.endpoint.known_host_line_sha256
            || validator.endpoint.hostname != edge.endpoint.hostname
            || validator.endpoint.port != edge.endpoint.port
        {
            return Err(eyre!(
                "OVH validators and edge require the same pinned SSH host"
            ));
        }
        if validator.capture_public_key == edge.capture_public_key
            || validator.guard_sha256 == edge.guard_sha256
            || edge.owner_gid == 0
        {
            return Err(eyre!(
                "OVH validator and edge accounts require separate custody"
            ));
        }
        Ok(())
    }

    pub(super) fn digest(&self) -> Result<String> {
        self.validate()?;
        Ok(sha256_hex(json::to_json(self)?.as_bytes()))
    }

    /// Compare the immutable physical owners before admitting separately proven native upgrades.
    /// Dispatcher/guard digests are intentionally excluded here; callers must validate their
    /// successor through native captured custody and the signed candidate/transition receipt.
    pub(super) fn validate_physical_binding(&self, predecessor: &Self) -> Result<()> {
        self.validate()?;
        predecessor.validate()?;
        if self.provider != predecessor.provider {
            return Err(eyre!(
                "host successor changes the independently approved provider"
            ));
        }
        for (current, previous) in [
            (&self.validator_guest, &predecessor.validator_guest),
            (&self.native_edge, &predecessor.native_edge),
        ] {
            if json::to_json(&current.endpoint)? != json::to_json(&previous.endpoint)?
                || json::to_json(&current.platform)? != json::to_json(&previous.platform)?
                || current.owner_uid != previous.owner_uid
                || current.owner_gid != previous.owner_gid
                || current.owner_home != previous.owner_home
                || current.custody_root != previous.custody_root
                || current.dispatcher_path != previous.dispatcher_path
                || current.capture_public_key != previous.capture_public_key
                || current.native_python != previous.native_python
            {
                return Err(eyre!(
                    "host successor changes the immutable physical route, platform or software custodian"
                ));
            }
        }
        Ok(())
    }

    pub(super) fn validate_roles(&self, validators: &[ValidatorV1], edge: &EdgeV1) -> Result<()> {
        self.validate()?;
        if validators.len() != VALIDATOR_SLUGS.len() {
            return Err(eyre!("host pair requires the exact four validator roles"));
        }
        if validators[0].endpoint.upload_guard_sha256 != self.validator_guest.guard_sha256
            || edge.endpoint.upload_guard_sha256 != self.native_edge.guard_sha256
        {
            return Err(eyre!(
                "host custodian guard differs from its admitted coordinator role guard"
            ));
        }
        for (validator, slug) in validators.iter().zip(VALIDATOR_SLUGS) {
            if validator.slug != slug {
                return Err(eyre!(
                    "validator role order differs from the canonical host pair"
                ));
            }
            self.validator_guest.bind_endpoint(&validator.endpoint)?;
            if validator.platform.os != self.validator_guest.platform.os
                || validator.platform.arch != self.validator_guest.platform.arch
                || validator.platform.kvm_api_version
                    != self.validator_guest.platform.kvm_api_version
            {
                return Err(eyre!(
                    "validator platform differs from its admitted Linux guest"
                ));
            }
        }
        self.native_edge.bind_endpoint(&edge.endpoint)?;
        if edge.platform.os != self.native_edge.platform.os
            || edge.platform.arch != self.native_edge.platform.arch
            || edge.platform.kvm_api_version != 0
            || edge.reset_guard != format!("{}/taira-edge", self.native_edge.custody_root)
        {
            return Err(eyre!(
                "native edge platform or guard differs from its admitted Linux edge custodian"
            ));
        }
        Ok(())
    }
}

/// The nginx service runs under its own named account on the OVH host.
pub(super) fn valid_edge_user(name: &str) -> bool {
    !matches!(name, "root" | OVH_LOGIN)
        && name.len() <= 32
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'))
}

impl ResetHostV1 {
    fn validate(&self, native_edge: bool) -> Result<()> {
        let capture_key = PublicKey::from_str(&self.capture_public_key)?;
        if capture_key.try_algorithm()? != Algorithm::Ed25519 {
            return Err(eyre!(
                "host capture custody requires an independently admitted Ed25519 key"
            ));
        }
        validate_hostname(&self.endpoint.hostname)?;
        for (label, value) in [
            (
                "host known-host line",
                &self.endpoint.known_host_line_sha256,
            ),
            (
                "physical host identity",
                &self.endpoint.host_identity_sha256,
            ),
            ("native host guard", &self.guard_sha256),
            ("native dispatcher", &self.dispatcher_sha256),
        ] {
            validate_lower_hex(label, value, 64)?;
        }
        if self.endpoint.hostname != OVH_HOST || self.endpoint.port != OVH_PORT {
            return Err(eyre!("OVH requires the pinned host and port 2222"));
        }
        for path in [&self.owner_home, &self.custody_root, &self.dispatcher_path] {
            validate_absolute_normal_path(Path::new(path), "host custody path")?;
            if path.bytes().any(|c| c.is_ascii_whitespace()) {
                return Err(eyre!(
                    "native custody paths must be canonical without whitespace"
                ));
            }
        }
        if native_edge {
            self.native_python()?.validate(self.owner_uid)?;
            if self.platform.os != "linux"
                || self.platform.arch != "x86_64"
                || self.platform.kvm_api_version != 0
                || self.owner_uid == 0
                || !valid_edge_user(&self.endpoint.user)
                || self.owner_home != format!("/home/{}", self.endpoint.user)
                || self.custody_root
                    != format!(
                        "{}/.local/share/iroha/taira/public-reset-v1",
                        self.owner_home
                    )
                || self.dispatcher_path != format!("{}/dispatcher/iroha", self.custody_root)
            {
                return Err(eyre!(
                    "native edge requires a named Linux owner, Linux/x86_64 and exact private custody roots"
                ));
            }
        } else if self.native_python.is_some()
            || self.platform.os != "linux"
            || self.platform.arch != "x86_64"
            || !matches!(self.platform.kvm_api_version, 0 | 12)
            || self.owner_uid != 0
            || self.owner_gid != 0
            || self.endpoint.user != "root"
            || self.owner_home != "/root"
            || self.custody_root != "/data/taira-kusd/var/lib/taira/.public-reset-control-v1"
            || self.dispatcher_path != "/usr/local/libexec/iroha-taira-kusd-public-reset-v1"
        {
            return Err(eyre!(
                "validators require the root-owned Linux guest and exact dispatcher custody"
            ));
        }
        Ok(())
    }

    pub(super) fn native_python(&self) -> Result<&NativePythonRuntimeV1> {
        self.native_python
            .as_ref()
            .ok_or_else(|| eyre!("native edge requires its explicit native Python capability"))
    }

    fn bind_endpoint(&self, endpoint: &EndpointV1) -> Result<()> {
        if endpoint.hostname != self.endpoint.hostname
            || endpoint.port != self.endpoint.port
            || endpoint.user != self.endpoint.user
            || endpoint.known_host_line_sha256 != self.endpoint.known_host_line_sha256
            || endpoint.host_identity_sha256 != self.endpoint.host_identity_sha256
        {
            return Err(eyre!(
                "role SSH route differs from its independently admitted physical host"
            ));
        }
        // Upload guards are role-specific; the host guard is a separate custodian.
        Ok(())
    }
}

/// Ordered cross-account decisions. Local effects remain owned by each native journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(tag = "kind", content = "value", deny_unknown_fields)]
pub(super) enum HostPhaseV1 {
    #[norito(rename = "candidate_frontier")]
    CandidateFrontier,
    #[norito(rename = "native_edge_ready")]
    NativeEdgeReady,
    #[norito(rename = "deployment_proven")]
    DeploymentProven,
}

impl HostPhaseV1 {
    pub(super) const fn sequence(self) -> u8 {
        match self {
            Self::CandidateFrontier => 1,
            Self::NativeEdgeReady => 2,
            Self::DeploymentProven => 3,
        }
    }
}

/// Bounded immutable evidence enabling exactly one cross-host transition.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct HostPhaseClaimsV1 {
    pub(super) schema: String,
    pub(super) phase: HostPhaseV1,
    pub(super) deployment_id: String,
    pub(super) inventory_sha256: String,
    pub(super) authorization_sha256: String,
    pub(super) authorization_nonce: String,
    pub(super) host_pair_sha256: String,
    pub(super) guest_host_identity_sha256: String,
    pub(super) native_edge_host_identity_sha256: String,
    pub(super) guest_custody_root: String,
    pub(super) native_edge_custody_root: String,
    pub(super) source_commit: String,
    pub(super) next_genesis_hash: String,
    pub(super) evidence_sha256: String,
    /// Null only for the first checkpoint. Subsequent phases bind the exact predecessor.
    #[norito(required)]
    pub(super) predecessor_sha256: Option<String>,
    pub(super) execution_expires_at_unix_ms: u64,
}

/// Authenticated checkpoint; its signer is the operator already signed into the inventory.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct SignedHostPhaseV1 {
    pub(super) claims: HostPhaseClaimsV1,
    pub(super) signature_hex: String,
}

impl SignedHostPhaseV1 {
    pub(super) fn sign(claims: HostPhaseClaimsV1, operator: &KeyPair) -> Result<Self> {
        if operator.public_key().try_algorithm()? != Algorithm::Ed25519 {
            return Err(eyre!(
                "cross-host checkpoint signer must be the admitted Ed25519 operator"
            ));
        }
        let signature = Signature::try_new(operator.private_key(), &checkpoint_message(&claims)?)
            .map_err(|_| eyre!("host phase checkpoint signing failed"))?;
        Ok(Self {
            claims,
            signature_hex: hex::encode(signature.payload()),
        })
    }

    pub(super) fn digest(&self) -> Result<String> {
        let bytes = json::to_json(self)?;
        if bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(eyre!(
                "signed host checkpoint exceeds its finite wire bound"
            ));
        }
        Ok(sha256_hex(bytes.as_bytes()))
    }

    pub(super) fn verify(
        &self,
        inventory: &InventoryV1,
        inventory_sha256: &str,
        authorization_sha256: &str,
        execution_expires_at_unix_ms: u64,
        predecessor: Option<&SignedHostPhaseV1>,
    ) -> Result<()> {
        let claims = &self.claims;
        let hosts = &inventory.hosts;
        if claims.schema != CHECKPOINT_SCHEMA
            || claims.deployment_id != inventory.deployment_id
            || claims.inventory_sha256 != inventory_sha256
            || claims.authorization_sha256 != authorization_sha256
            || claims.authorization_nonce != inventory.authorization_nonce
            || claims.host_pair_sha256 != hosts.digest()?
            || claims.guest_host_identity_sha256
                != hosts.validator_guest.endpoint.host_identity_sha256
            || claims.native_edge_host_identity_sha256
                != hosts.native_edge.endpoint.host_identity_sha256
            || claims.guest_custody_root != hosts.validator_guest.custody_root
            || claims.native_edge_custody_root != hosts.native_edge.custody_root
            || claims.source_commit != inventory.revision.commit
            || claims.next_genesis_hash != inventory.next_genesis_hash
            || claims.execution_expires_at_unix_ms != execution_expires_at_unix_ms
        {
            return Err(eyre!(
                "signed checkpoint differs from the admitted host pair, inventory or authorization"
            ));
        }
        validate_lower_hex("checkpoint evidence", &claims.evidence_sha256, 64)?;
        match (claims.phase, predecessor, &claims.predecessor_sha256) {
            (HostPhaseV1::CandidateFrontier, None, None) => {}
            (phase, Some(previous), Some(digest))
                if phase.sequence() == previous.claims.phase.sequence() + 1
                    && digest == &previous.digest()? => {}
            _ => {
                return Err(eyre!(
                    "host phase checkpoint does not extend the exact ordered predecessor"
                ));
            }
        }
        validate_lower_hex("checkpoint signature", &self.signature_hex, 128)?;
        let signature = ed25519_parse_signature(&hex::decode(&self.signature_hex)?)?;
        let public_key = PublicKey::from_str(&inventory.operator_public_key)?;
        if public_key.try_algorithm()? != Algorithm::Ed25519 {
            return Err(eyre!(
                "cross-host checkpoint verifier requires the admitted Ed25519 operator"
            ));
        }
        verify_signature_for_admission(&signature, &public_key, &checkpoint_message(claims)?)
            .wrap_err("host phase checkpoint signature verification failed")?;
        self.digest()?;
        Ok(())
    }
}

fn checkpoint_message(claims: &HostPhaseClaimsV1) -> Result<Vec<u8>> {
    let body = json::to_json(claims)?;
    if body.len() > MAX_CHECKPOINT_BYTES - CHECKPOINT_DOMAIN.len() {
        return Err(eyre!(
            "host phase claims exceed their finite signature bound"
        ));
    }
    let mut message = Vec::with_capacity(CHECKPOINT_DOMAIN.len() + body.len());
    message.extend_from_slice(CHECKPOINT_DOMAIN);
    message.extend_from_slice(body.as_bytes());
    Ok(message)
}

/// Exact native file metadata. Only independently owned public content receives a digest.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct NativeFileIdentityV1 {
    pub(super) device: u64,
    pub(super) inode: u64,
    pub(super) uid: u32,
    pub(super) gid: u32,
    pub(super) mode: u16,
    pub(super) links: u64,
    pub(super) size: u64,
    pub(super) mtime_ns: u64,
    pub(super) ctime_ns: u64,
}

/// Metadata-only native input: this type cannot represent a hash of private configuration.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct NativeObservedFileV1 {
    pub(super) path: String,
    pub(super) identity: NativeFileIdentityV1,
}

/// Independently owned public metadata or rendered include, bounded and retained natively.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct NativePublicFileV1 {
    pub(super) file: NativeObservedFileV1,
    pub(super) sha256: String,
}

/// Exact native nginx process identity; a PID alone cannot authorize a reload.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct NativeNginxMasterV1 {
    pub(super) pid: u32,
    pub(super) uid: u32,
    pub(super) start_ticks: u64,
    pub(super) boot_id: String,
    pub(super) executable: String,
}

/// Prior public include and journal belonging to one admitted native publisher.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct NativeOwnedPublicationV1 {
    pub(super) operation_id: String,
    pub(super) journal: NativePublicFileV1,
    pub(super) publication: NativePublicFileV1,
}

/// A publication-only incumbent cannot stand in for a completed distributed reset.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(tag = "kind", content = "value", deny_unknown_fields)]
#[expect(
    clippy::large_enum_variant,
    reason = "The bounded signed receipt is decoded as one value and keeps its flat Norito representation"
)]
pub(super) enum NativeEdgeCompletionProvenanceV1 {
    #[norito(rename = "publication_only")]
    PublicationOnly { publication_operation_id: String },
    #[norito(rename = "reset_terminal")]
    ResetTerminal {
        status: String,
        progress: NativePublicFileV1,
        completion_receipt: NativePublicFileV1,
        checkpoints: Vec<NativePublicFileV1>,
        #[norito(required)]
        global_proof: Option<NativePublicFileV1>,
        #[norito(required)]
        global_proof_predecessor: Option<NativePublicFileV1>,
    },
}

/// Independently captured native edge; Linux runtime capture never supplies these fields.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct NativeEdgeCaptureClaimsV1 {
    pub(super) schema: String,
    pub(super) host_pair_sha256: String,
    pub(super) host_identity_sha256: String,
    pub(super) owner_uid: u32,
    pub(super) owner_gid: u32,
    pub(super) custody_root: String,
    pub(super) retained_inventory_sha256: String,
    pub(super) authorization_sha256: String,
    pub(super) authorization_nonce: String,
    pub(super) next_genesis_hash: String,
    pub(super) release: EdgeAdmittedReleaseV1,
    pub(super) dispatcher: NativePublicFileV1,
    pub(super) native_guard: NativePublicFileV1,
    pub(super) nginx: NativeObservedFileV1,
    pub(super) main_configuration: NativeObservedFileV1,
    pub(super) master: NativeNginxMasterV1,
    pub(super) owned_publication: NativeOwnedPublicationV1,
    pub(super) completion: NativeEdgeCompletionProvenanceV1,
    pub(super) helper_source_closure_sha256: String,
    pub(super) captured_at_unix_ms: u64,
}

/// Native software custody signature over the complete edge predecessor capture.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct SignedNativeEdgeCaptureV1 {
    pub(super) claims: NativeEdgeCaptureClaimsV1,
    pub(super) signature_hex: String,
}

impl SignedNativeEdgeCaptureV1 {
    #[cfg(any(test, all(target_os = "linux", target_arch = "x86_64")))]
    pub(super) fn sign(claims: NativeEdgeCaptureClaimsV1, native_key: &KeyPair) -> Result<Self> {
        if native_key.public_key().try_algorithm()? != Algorithm::Ed25519 {
            return Err(eyre!(
                "native capture signer must be the admitted Ed25519 software custodian"
            ));
        }
        let body = json::to_json(&claims)?;
        if body.len() > 64 * 1024 {
            return Err(eyre!("native capture exceeds its finite signature bound"));
        }
        let mut message = b"iroha:taira:public-reset:native-edge-capture:v1\0".to_vec();
        message.extend_from_slice(body.as_bytes());
        let signature = Signature::try_new(native_key.private_key(), &message)
            .map_err(|_| eyre!("native software custody signing failed"))?;
        Ok(Self {
            claims,
            signature_hex: hex::encode(signature.payload()),
        })
    }

    pub(super) fn verify(
        &self,
        hosts: &ResetHostPairV1,
        retained_inventory_sha256: &str,
        authorization_sha256: &str,
        authorization_nonce: &str,
        next_genesis_hash: &str,
    ) -> Result<()> {
        hosts.validate()?;
        let host = &hosts.native_edge;
        let claims = &self.claims;
        if claims.schema != "iroha.taira.public-reset.native-edge-capture.v1"
            || claims.host_pair_sha256 != hosts.digest()?
            || claims.host_identity_sha256 != host.endpoint.host_identity_sha256
            || claims.owner_uid != host.owner_uid
            || claims.owner_gid != host.owner_gid
            || claims.custody_root != host.custody_root
            || claims.retained_inventory_sha256 != retained_inventory_sha256
            || claims.authorization_sha256 != authorization_sha256
            || claims.authorization_nonce != authorization_nonce
            || claims.next_genesis_hash != next_genesis_hash
            || claims.dispatcher.file.path != host.dispatcher_path
            || claims.dispatcher.sha256 != host.dispatcher_sha256
            || claims.native_guard.file.path
                != format!("{}/taira-edge/guard.json", host.custody_root)
            || claims.native_guard.sha256 != host.guard_sha256
            || claims.native_guard.file.identity.uid != host.owner_uid
            || claims.native_guard.file.identity.mode != 0o600
            || claims.master.uid != host.owner_uid
            || claims.master.executable != claims.nginx.path
            || claims.master.pid < 2
            || claims.master.start_ticks == 0
            || host::validate_boot_id(&claims.master.boot_id).is_err()
            || claims.captured_at_unix_ms == 0
        {
            return Err(eyre!(
                "native edge capture differs from the admitted host, predecessor or custodian"
            ));
        }
        if claims.helper_source_closure_sha256 != helper_source_closure_sha256() {
            return Err(eyre!(
                "native edge capture names another maintained helper source closure"
            ));
        }
        validate_lower_hex("native edge predecessor commit", &claims.release.commit, 40)?;
        validate_lower_hex(
            "native edge predecessor CLI",
            &claims.release.cli_sha256,
            64,
        )?;
        validate_lower_hex(
            "native edge predecessor public config",
            &claims.release.config_sha256,
            64,
        )?;
        if claims.release.release_root
            != format!(
                "{}/.local/share/iroha/taira/edge/releases/{}",
                host.owner_home, claims.release.commit
            )
            || claims.release.config_sha256 != claims.owned_publication.publication.sha256
        {
            return Err(eyre!(
                "native edge predecessor release or public publication binding differs"
            ));
        }
        validate_lower_hex(
            "native publisher operation",
            &claims.owned_publication.operation_id,
            32,
        )?;
        match &claims.completion {
            NativeEdgeCompletionProvenanceV1::PublicationOnly {
                publication_operation_id,
            } if publication_operation_id == &claims.owned_publication.operation_id => {}
            NativeEdgeCompletionProvenanceV1::ResetTerminal {
                status,
                progress,
                completion_receipt,
                checkpoints,
                global_proof,
                global_proof_predecessor,
            } => {
                let terminal_root = format!(
                    "{}/taira-edge/operations/{}",
                    host.custody_root, authorization_sha256
                );
                let proven = matches!(status.as_str(), "sealed" | "cleaned");
                if !(proven || status == "rolled_back")
                    || proven != global_proof.is_some()
                    || proven != global_proof_predecessor.is_some()
                    || (proven && checkpoints.len() != 3)
                    || (!proven && checkpoints.len() > 2)
                {
                    return Err(eyre!(
                        "native terminal provenance lacks the exact distributed proof boundary"
                    ));
                }
                for reference in std::iter::once(progress)
                    .chain(std::iter::once(completion_receipt))
                    .chain(checkpoints.iter())
                    .chain(global_proof.iter())
                    .chain(global_proof_predecessor.iter())
                {
                    reference.validate_public(host.owner_uid)?;
                    if reference.file.identity.uid != host.owner_uid
                        || reference.file.identity.mode != 0o600
                        || reference.file.identity.size > 64 * 1024
                        || !Path::new(&reference.file.path).starts_with(&terminal_root)
                    {
                        return Err(eyre!(
                            "native terminal proof escaped its bounded per-authorization custody"
                        ));
                    }
                }
                if global_proof.as_ref().is_some_and(|proof| {
                    proof.file.path != format!("{terminal_root}/global-proof.json")
                }) {
                    return Err(eyre!("native terminal fence has another anchored pathname"));
                }
                if global_proof_predecessor.as_ref().is_some_and(|proof| {
                    proof.file.path != format!("{terminal_root}/global-proof-predecessor.json")
                }) {
                    return Err(eyre!(
                        "native terminal pre-fence snapshot has another anchored pathname"
                    ));
                }
            }
            _ => return Err(eyre!("native publication provenance names another owner")),
        }
        for reference in [
            &claims.dispatcher,
            &claims.native_guard,
            &claims.owned_publication.journal,
            &claims.owned_publication.publication,
        ] {
            reference.validate_public(host.owner_uid)?;
        }
        for reference in [&claims.nginx, &claims.main_configuration] {
            reference.validate_metadata(host.owner_uid)?;
        }
        validate_lower_hex("native capture signature", &self.signature_hex, 128)?;
        let signature = ed25519_parse_signature(&hex::decode(&self.signature_hex)?)?;
        let public_key = PublicKey::from_str(&host.capture_public_key)?;
        let body = json::to_json(claims)?;
        if body.len() > 64 * 1024 {
            return Err(eyre!("native edge capture exceeded its finite wire bound"));
        }
        let mut message = b"iroha:taira:public-reset:native-edge-capture:v1\0".to_vec();
        message.extend_from_slice(body.as_bytes());
        verify_signature_for_admission(&signature, &public_key, &message)
            .wrap_err("native edge capture software custody signature verification failed")
    }
}

impl NativeObservedFileV1 {
    pub(super) fn validate_metadata(&self, owner_uid: u32) -> Result<()> {
        validate_absolute_normal_path(Path::new(&self.path), "native captured file")?;
        let identity = &self.identity;
        if !matches!(identity.uid, 0) && identity.uid != owner_uid
            || identity.mode & 0o022 != 0
            || identity.mode & !0o777 != 0
            || identity.links != 1
            || identity.inode == 0
        {
            return Err(eyre!(
                "native captured file has unsafe owner, mode or link identity"
            ));
        }
        Ok(())
    }
}

impl NativePublicFileV1 {
    pub(super) fn validate_public(&self, owner_uid: u32) -> Result<()> {
        self.file.validate_metadata(owner_uid)?;
        validate_lower_hex("native public file SHA-256", &self.sha256, 64)?;
        if self.file.identity.size == 0 || self.file.identity.size > 512 * 1024 * 1024 {
            return Err(eyre!(
                "native public file exceeds the admitted finite artifact bound"
            ));
        }
        Ok(())
    }
}

/// Source- and host-bound Linux release authorization from the independently trusted owner.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct NativeEdgeCandidateClaimsV1 {
    pub(super) schema: String,
    pub(super) commit: String,
    pub(super) tree: String,
    pub(super) cargo_lock_sha256: String,
    pub(super) source_closure_sha256: String,
    pub(super) target: String,
    pub(super) host_pair_sha256: String,
    pub(super) iroha_cli: ArtifactV1,
    /// Already admitted native guard, captured on the edge after its native dispatcher preparation.
    pub(super) native_guard: NativePublicFileV1,
    pub(super) helper_source_closure_sha256: String,
}

/// Native candidate authorization cannot be replaced by an unsigned path or Linux import.
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct SignedNativeEdgeCandidateV1 {
    pub(super) claims: NativeEdgeCandidateClaimsV1,
    pub(super) signature_hex: String,
}

#[cfg(any(target_os = "linux", test))]
impl SignedNativeEdgeCandidateV1 {
    #[cfg(any(test, all(target_os = "linux", target_arch = "x86_64")))]
    pub(super) fn sign(claims: NativeEdgeCandidateClaimsV1, owner: &KeyPair) -> Result<Self> {
        if owner.public_key().try_algorithm()? != Algorithm::Ed25519 {
            return Err(eyre!(
                "native candidate signer must be the independent Ed25519 release owner"
            ));
        }
        let body = json::to_json(&claims)?;
        if body.len() > 16 * 1024 {
            return Err(eyre!("native candidate exceeds its finite signature bound"));
        }
        let mut message = b"iroha:taira:public-reset:native-edge-candidate:v1\0".to_vec();
        message.extend_from_slice(body.as_bytes());
        let signature = Signature::try_new(owner.private_key(), &message)
            .map_err(|_| eyre!("native Linux release owner signing failed"))?;
        Ok(Self {
            claims,
            signature_hex: hex::encode(signature.payload()),
        })
    }

    pub(super) fn verify(
        &self,
        hosts: &ResetHostPairV1,
        commit: &str,
        tree: &str,
        cargo_lock_sha256: &str,
        source_closure_sha256: &str,
        trusted: &TrustedKeyV1,
    ) -> Result<()> {
        hosts.validate()?;
        let claims = &self.claims;
        let native = &hosts.native_edge;
        let cli = &claims.iroha_cli;
        if claims.schema != "iroha.taira.public-reset.native-edge-candidate.v1"
            || claims.commit != commit
            || claims.tree != tree
            || claims.cargo_lock_sha256 != cargo_lock_sha256
            || claims.source_closure_sha256 != source_closure_sha256
            || claims.target != NATIVE_EDGE_TARGET
            || cli.target != NATIVE_EDGE_TARGET
            || claims.host_pair_sha256 != hosts.digest()?
            || claims.helper_source_closure_sha256 != helper_source_closure_sha256()
            || cli.role != "iroha_cli"
            || cli.source_commit != commit
            || cli.sha256 != native.dispatcher_sha256
            || cli.mode != 0o755
            || cli.size < 64
            || cli.size > 512 * 1024 * 1024
            || cli.remote_path
                != format!(
                    "{}/.local/share/iroha/taira/edge/releases/{commit}/bin/iroha",
                    native.owner_home
                )
            || claims.native_guard.file.path
                != format!("{}/taira-edge/guard.json", native.custody_root)
            || claims.native_guard.sha256 != native.guard_sha256
            || claims.native_guard.file.identity.uid != native.owner_uid
            || claims.native_guard.file.identity.mode != 0o600
        {
            return Err(eyre!(
                "native Linux candidate differs from the signed source, target or prepared Linux edge custodian"
            ));
        }
        validate_absolute_normal_path(
            Path::new(&cli.local_path),
            "native candidate public projection",
        )?;
        validate_lower_hex("native candidate artifact SHA-256", &cli.sha256, 64)?;
        claims.native_guard.validate_public(native.owner_uid)?;
        validate_lower_hex("native candidate signature", &self.signature_hex, 128)?;
        let key = PublicKey::from_str(&trusted.public_key)?;
        if trusted.schema != TRUSTED_KEY_SCHEMA_V1 || key.try_algorithm()? != Algorithm::Ed25519 {
            return Err(eyre!(
                "native candidate requires the independent Ed25519 reset authorization owner"
            ));
        }
        let signature = ed25519_parse_signature(&hex::decode(&self.signature_hex)?)?;
        let body = json::to_json(claims)?;
        if body.len() > 16 * 1024 {
            return Err(eyre!(
                "native candidate exceeds its finite owner signature bound"
            ));
        }
        let mut message = b"iroha:taira:public-reset:native-edge-candidate:v1\0".to_vec();
        message.extend_from_slice(body.as_bytes());
        verify_signature_for_admission(&signature, &key, &message)
            .wrap_err("native Linux candidate owner authorization verification failed")
    }
}

#[cfg(test)]
pub(super) fn fixture_pair() -> ResetHostPairV1 {
    let endpoint = |native: bool| HostSshRouteV1 {
        hostname: OVH_HOST.into(),
        port: OVH_PORT,
        user: if native { "taira" } else { "root" }.into(),
        known_host_line_sha256: "b".repeat(64),
        host_identity_sha256: "d".repeat(64),
    };
    ResetHostPairV1 {
        schema: HOST_PAIR_SCHEMA.into(),
        provider: "ovh".into(),
        validator_guest: ResetHostV1 {
            endpoint: endpoint(false),
            platform: PlatformV1 {
                os: "linux".into(),
                arch: "x86_64".into(),
                kvm_api_version: 12,
            },
            owner_uid: 0,
            owner_gid: 0,
            owner_home: "/root".into(),
            custody_root: "/data/taira-kusd/var/lib/taira/.public-reset-control-v1".into(),
            dispatcher_path: "/usr/local/libexec/iroha-taira-kusd-public-reset-v1".into(),
            dispatcher_sha256: "f".repeat(64),
            guard_sha256: "e".repeat(64),
            capture_public_key: KeyPair::from_seed(
                b"guest-native-capture".to_vec(),
                Algorithm::Ed25519,
            )
            .public_key()
            .to_string(),
            native_python: None,
        },
        native_edge: ResetHostV1 {
            endpoint: endpoint(true),
            platform: PlatformV1 {
                os: "linux".into(),
                arch: "x86_64".into(),
                kvm_api_version: 0,
            },
            owner_uid: 501,
            owner_gid: 20,
            owner_home: "/home/taira".into(),
            custody_root: "/home/taira/.local/share/iroha/taira/public-reset-v1".into(),
            dispatcher_path:
                "/home/taira/.local/share/iroha/taira/public-reset-v1/dispatcher/iroha".into(),
            dispatcher_sha256: "1".repeat(64),
            guard_sha256: "2".repeat(64),
            capture_public_key: KeyPair::from_seed(
                b"edge-native-capture".to_vec(),
                Algorithm::Ed25519,
            )
            .public_key()
            .to_string(),
            native_python: Some(NativePythonRuntimeV1 {
                schema: "iroha.taira.public-reset.native-python-runtime.v1".into(),
                executable: NativePublicFileV1 {
                    file: NativeObservedFileV1 {
                        path: "/usr/bin/python3.14".into(),
                        identity: NativeFileIdentityV1 {
                            device: 1,
                            inode: 32,
                            uid: 501,
                            gid: 20,
                            mode: 0o755,
                            links: 1,
                            size: 4096,
                            mtime_ns: 1,
                            ctime_ns: 1,
                        },
                    },
                    sha256: "3".repeat(64),
                },
                version: [3, 14, 8],
            }),
        },
    }
}

#[cfg(test)]
pub(super) fn fixture_native_edge_capture(
    hosts: &ResetHostPairV1,
    release: EdgeAdmittedReleaseV1,
    inventory_sha256: &str,
    authorization_sha256: &str,
    nonce: &str,
    genesis_hash: &str,
) -> SignedNativeEdgeCaptureV1 {
    let host = &hosts.native_edge;
    let public = |path: String, sha256: String, mode: u16, inode: u64| NativePublicFileV1 {
        file: NativeObservedFileV1 {
            path,
            identity: NativeFileIdentityV1 {
                device: 1,
                inode,
                uid: host.owner_uid,
                gid: host.owner_gid,
                mode,
                links: 1,
                size: 64,
                mtime_ns: 1,
                ctime_ns: 1,
            },
        },
        sha256,
    };
    let operation_id = "a".repeat(32);
    let publication = public(
        "/etc/nginx/conf.d/taira-public-validator-listeners.conf".into(),
        release.config_sha256.clone(),
        0o640,
        4,
    );
    let claims = NativeEdgeCaptureClaimsV1 {
        schema: "iroha.taira.public-reset.native-edge-capture.v1".into(),
        host_pair_sha256: hosts.digest().unwrap(),
        host_identity_sha256: host.endpoint.host_identity_sha256.clone(),
        owner_uid: host.owner_uid,
        owner_gid: host.owner_gid,
        custody_root: host.custody_root.clone(),
        retained_inventory_sha256: inventory_sha256.into(),
        authorization_sha256: authorization_sha256.into(),
        authorization_nonce: nonce.into(),
        next_genesis_hash: genesis_hash.into(),
        release,
        dispatcher: public(
            host.dispatcher_path.clone(),
            host.dispatcher_sha256.clone(),
            0o755,
            1,
        ),
        native_guard: public(
            format!("{}/taira-edge/guard.json", host.custody_root),
            host.guard_sha256.clone(),
            0o600,
            9,
        ),
        nginx: public("/usr/sbin/nginx".into(), "b".repeat(64), 0o755, 2).file,
        main_configuration: public("/etc/nginx/nginx.conf".into(), "c".repeat(64), 0o644, 3).file,
        master: NativeNginxMasterV1 {
            pid: 1024,
            uid: host.owner_uid,
            start_ticks: 40_500,
            boot_id: "10812763-b9ce-4456-85ec-6af7fc77d376".into(),
            executable: "/usr/sbin/nginx".into(),
        },
        owned_publication: NativeOwnedPublicationV1 {
            journal: public(
                format!("/etc/nginx/.taira-native-nginx-apply-{operation_id}.receipt.ndjson"),
                "d".repeat(64),
                0o600,
                5,
            ),
            operation_id: operation_id.clone(),
            publication,
        },
        completion: NativeEdgeCompletionProvenanceV1::PublicationOnly {
            publication_operation_id: operation_id,
        },
        helper_source_closure_sha256: helper_source_closure_sha256(),
        captured_at_unix_ms: 123_000,
    };
    SignedNativeEdgeCaptureV1::sign(
        claims,
        &KeyPair::from_seed(b"edge-native-capture".to_vec(), Algorithm::Ed25519),
    )
    .unwrap()
}

#[cfg(test)]
pub(super) fn fixture_native_edge_candidate(
    hosts: &ResetHostPairV1,
    revision: &RevisionV1,
    cli_local_path: String,
) -> SignedNativeEdgeCandidateV1 {
    let host = &hosts.native_edge;
    let claims = NativeEdgeCandidateClaimsV1 {
        schema: "iroha.taira.public-reset.native-edge-candidate.v1".into(),
        commit: revision.commit.clone(),
        tree: revision.tree.clone(),
        cargo_lock_sha256: revision.cargo_lock_sha256.clone(),
        source_closure_sha256: revision.source_closure_sha256.clone(),
        target: NATIVE_EDGE_TARGET.into(),
        host_pair_sha256: hosts.digest().unwrap(),
        iroha_cli: ArtifactV1 {
            role: "iroha_cli".into(),
            local_path: cli_local_path,
            remote_path: format!(
                "{}/.local/share/iroha/taira/edge/releases/{}/bin/iroha",
                host.owner_home, revision.commit
            ),
            sha256: host.dispatcher_sha256.clone(),
            size: 64,
            mode: 0o755,
            source_commit: revision.commit.clone(),
            target: NATIVE_EDGE_TARGET.into(),
        },
        native_guard: NativePublicFileV1 {
            file: NativeObservedFileV1 {
                path: format!("{}/taira-edge/guard.json", host.custody_root),
                identity: NativeFileIdentityV1 {
                    device: 1,
                    inode: 9,
                    uid: host.owner_uid,
                    gid: host.owner_gid,
                    mode: 0o600,
                    links: 1,
                    size: 64,
                    mtime_ns: 1,
                    ctime_ns: 1,
                },
            },
            sha256: host.guard_sha256.clone(),
        },
        helper_source_closure_sha256: helper_source_closure_sha256(),
    };
    SignedNativeEdgeCandidateV1::sign(
        claims,
        &KeyPair::from_seed(b"native-candidate-owner".to_vec(), Algorithm::Ed25519),
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_python_requires_explicit_supported_safe_image_and_guest_null() {
        let pair = fixture_pair();
        pair.validate().unwrap();
        for mutation in 0..8 {
            let mut changed = pair.clone();
            let runtime = changed.native_edge.native_python.as_mut().unwrap();
            match mutation {
                0 => runtime.version = [3, 9, 6],
                1 => runtime.version = [4, 0, 0],
                2 => runtime.executable.file.identity.mode = 0o777,
                3 => runtime.executable.file.identity.mode = 0o4755,
                4 => runtime.executable.file.identity.links = 2,
                5 => runtime.executable.file.identity.uid = 502,
                6 => changed.native_edge.native_python = None,
                _ => {
                    changed.validator_guest.native_python =
                        changed.native_edge.native_python.clone()
                }
            }
            assert!(changed.validate().is_err(), "runtime mutation {mutation}");
        }
        let mut value = json::to_value(&pair).unwrap();
        value
            .get_mut("native_edge")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("native_python");
        assert!(json::from_value::<ResetHostPairV1>(value).is_err());
        let runtime = pair.native_edge.native_python.as_ref().unwrap();
        let wire = json::to_json(runtime).unwrap();
        assert!(wire.contains("\"version\":[3,14,8]"));
        assert_eq!(
            json::from_str::<NativePythonRuntimeV1>(&wire).unwrap(),
            *runtime
        );
        for version in ["[]", "[3,14]", "[3,14,8,0]", "\"030e08\"", "[3,14,65536]"] {
            assert!(
                json::from_str::<NativePythonRuntimeV1>(&wire.replace("[3,14,8]", version))
                    .is_err()
            );
        }
    }

    #[test]
    fn native_python_substitution_changes_signed_host_identity() {
        let pair = fixture_pair();
        let mut changed = pair.clone();
        changed
            .native_edge
            .native_python
            .as_mut()
            .unwrap()
            .executable
            .sha256 = "4".repeat(64);
        assert_ne!(pair.digest().unwrap(), changed.digest().unwrap());
        assert!(changed.validate_physical_binding(&pair).is_err());
        let (mut inventory, _, signed) = checkpoint(HostPhaseV1::CandidateFrontier, None);
        inventory
            .hosts
            .native_edge
            .native_python
            .as_mut()
            .unwrap()
            .version = [3, 14, 9];
        assert!(
            signed
                .verify(&inventory, &"2".repeat(64), &"3".repeat(64), 123_000, None)
                .is_err()
        );
    }

    fn checkpoint(
        phase: HostPhaseV1,
        previous: Option<&SignedHostPhaseV1>,
    ) -> (InventoryV1, KeyPair, SignedHostPhaseV1) {
        let mut inventory = sample_inventory_fixture();
        let key = KeyPair::from_seed(b"host-pair-phase-fixture".to_vec(), Algorithm::Ed25519);
        inventory.operator_public_key = key.public_key().to_string();
        let hosts = &inventory.hosts;
        let claims = HostPhaseClaimsV1 {
            schema: CHECKPOINT_SCHEMA.into(),
            phase,
            deployment_id: inventory.deployment_id.clone(),
            inventory_sha256: "2".repeat(64),
            authorization_sha256: "3".repeat(64),
            authorization_nonce: inventory.authorization_nonce.clone(),
            host_pair_sha256: hosts.digest().unwrap(),
            guest_host_identity_sha256: hosts.validator_guest.endpoint.host_identity_sha256.clone(),
            native_edge_host_identity_sha256: hosts
                .native_edge
                .endpoint
                .host_identity_sha256
                .clone(),
            guest_custody_root: hosts.validator_guest.custody_root.clone(),
            native_edge_custody_root: hosts.native_edge.custody_root.clone(),
            source_commit: inventory.revision.commit.clone(),
            next_genesis_hash: inventory.next_genesis_hash.clone(),
            evidence_sha256: "4".repeat(64),
            predecessor_sha256: previous.map(|p| p.digest().unwrap()),
            execution_expires_at_unix_ms: 123_000,
        };
        let signed = SignedHostPhaseV1::sign(claims, &key).unwrap();
        (inventory, key, signed)
    }

    #[test]
    fn ovh_edge_service_requires_an_unprivileged_canonical_name() {
        for valid in ["taira", "edge_1", "nginx-svc"] {
            assert!(valid_edge_user(valid));
        }
        for invalid in [
            "",
            "root",
            "ubuntu",
            "-opt",
            "Edge",
            "user name",
            "u;id",
            &"a".repeat(33),
        ] {
            assert!(!valid_edge_user(invalid));
        }
    }

    #[test]
    fn ovh_requires_one_pinned_machine_and_independent_accounts() {
        let pair = sample_inventory_fixture().hosts;
        pair.validate().unwrap();
        for mutation in 0..15 {
            let mut changed = pair.clone();
            match mutation {
                0 => changed.provider = "macstadium-dublin".into(),
                1 => changed.native_edge.platform.os = "macos".into(),
                2 => changed.native_edge.owner_uid = 0,
                3 => {
                    changed.native_edge.custody_root = changed.validator_guest.custody_root.clone()
                }
                4 => changed.native_edge.endpoint.host_identity_sha256 = "5".repeat(64),
                5 => changed.native_edge.endpoint.known_host_line_sha256 = "6".repeat(64),
                6 => changed.native_edge.endpoint.hostname = "other.example.org".into(),
                7 => {
                    changed.native_edge.capture_public_key =
                        changed.validator_guest.capture_public_key.clone()
                }
                8 => {
                    changed.native_edge.guard_sha256 = changed.validator_guest.guard_sha256.clone()
                }
                9 => changed.native_edge.platform.arch = "aarch64".into(),
                10 => changed.validator_guest.platform.arch = "aarch64".into(),
                11 => changed.native_edge.owner_gid = 0,
                12 => {
                    let edge = &mut changed.native_edge;
                    edge.endpoint.user = OVH_LOGIN.into();
                    edge.owner_home = format!("/home/{OVH_LOGIN}");
                    edge.custody_root = format!(
                        "{}/.local/share/iroha/taira/public-reset-v1",
                        edge.owner_home
                    );
                    edge.dispatcher_path = format!("{}/dispatcher/iroha", edge.custody_root);
                }
                13 => {
                    changed.native_edge.endpoint.port = 22;
                    changed.validator_guest.endpoint.port = 22;
                }
                _ => {
                    changed.native_edge.endpoint.hostname = "other.example.org".into();
                    changed.validator_guest.endpoint.hostname = "other.example.org".into();
                }
            }
            assert!(changed.validate().is_err());
        }
    }

    #[test]
    fn signed_frontier_is_bound_to_both_hosts_custody_and_reset_identity() {
        let (inventory, _, signed) = checkpoint(HostPhaseV1::CandidateFrontier, None);
        signed
            .verify(&inventory, &"2".repeat(64), &"3".repeat(64), 123_000, None)
            .unwrap();
        for mutation in 0..5 {
            let mut changed = signed.clone();
            match mutation {
                0 => changed.claims.native_edge_host_identity_sha256 = "5".repeat(64),
                1 => changed.claims.guest_custody_root.push_str("/foreign"),
                2 => changed.claims.authorization_nonce.push('x'),
                3 => changed.claims.evidence_sha256 = "6".repeat(64),
                _ => changed.signature_hex = "0".repeat(128),
            }
            assert!(
                changed
                    .verify(&inventory, &"2".repeat(64), &"3".repeat(64), 123_000, None)
                    .is_err()
            );
        }
    }

    #[test]
    fn native_cutover_and_global_proof_require_the_exact_ordered_checkpoint_chain() {
        let (inventory, _, first) = checkpoint(HostPhaseV1::CandidateFrontier, None);
        let (_, _, second) = checkpoint(HostPhaseV1::NativeEdgeReady, Some(&first));
        let (_, _, third) = checkpoint(HostPhaseV1::DeploymentProven, Some(&second));
        let complete = vec![first.clone(), second.clone(), third.clone()];
        verify_checkpoint_chain(
            &complete,
            &inventory,
            &"2".repeat(64),
            &"3".repeat(64),
            123_000,
            HostPhaseV1::DeploymentProven,
        )
        .unwrap();
        assert!(
            verify_checkpoint_chain(
                &complete[1..],
                &inventory,
                &"2".repeat(64),
                &"3".repeat(64),
                123_000,
                HostPhaseV1::DeploymentProven
            )
            .is_err()
        );
        second
            .verify(
                &inventory,
                &"2".repeat(64),
                &"3".repeat(64),
                123_000,
                Some(&first),
            )
            .unwrap();
        third
            .verify(
                &inventory,
                &"2".repeat(64),
                &"3".repeat(64),
                123_000,
                Some(&second),
            )
            .unwrap();
        assert!(
            second
                .verify(&inventory, &"2".repeat(64), &"3".repeat(64), 123_000, None)
                .is_err()
        );
        assert!(
            third
                .verify(
                    &inventory,
                    &"2".repeat(64),
                    &"3".repeat(64),
                    123_000,
                    Some(&first)
                )
                .is_err()
        );
        let mut foreign = first.clone();
        foreign.claims.evidence_sha256 = "7".repeat(64);
        assert!(
            second
                .verify(
                    &inventory,
                    &"2".repeat(64),
                    &"3".repeat(64),
                    123_000,
                    Some(&foreign)
                )
                .is_err()
        );
        let (_, key, mut corrupted) = checkpoint(HostPhaseV1::CandidateFrontier, None);
        corrupted.signature_hex = "0".repeat(128);
        // Re-sign valid descendants over the invalid predecessor's bytes: every
        // member still requires its own signature, not just a matching digest.
        let mut descendant_claims = second.claims.clone();
        descendant_claims.predecessor_sha256 = Some(corrupted.digest().unwrap());
        let descendant = SignedHostPhaseV1::sign(descendant_claims, &key).unwrap();
        assert!(
            verify_checkpoint_chain(
                &[corrupted, descendant],
                &inventory,
                &"2".repeat(64),
                &"3".repeat(64),
                123_000,
                HostPhaseV1::NativeEdgeReady
            )
            .is_err()
        );
    }
}
