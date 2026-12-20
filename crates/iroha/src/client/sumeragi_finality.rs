// Embedded-certificate finality transport; no alternate decoding or conversion.

/// Maximum canonical finality response size for both transport and archived proof readers.
pub const SUMERAGI_FINALITY_RESPONSE_MAX_BYTES: usize =
    2 * iroha_data_model::sumeragi_finality::MAX_FINALITY_BLOCK_BYTES + 4 * 1024 * 1024;

// Advance only a private candidate. Both payment observers keep the cursor
// unpublished until durable custody accepts this exact checkpoint. A fresh
// successor supplies both results from its own authenticated graph. A same-height
// replacement must verify its own certificate. An enclosing decoder keeps both
// original verification passes, including cumulative charges and refusals.
fn verify_and_checkpoint(
    candidate: &mut iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier,
    proof: iroha_data_model::sumeragi_finality::SumeragiFinalityProof,
) -> Result<
    (
        iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
        SumeragiFinalityCheckpoint,
    ),
    iroha_data_model::sumeragi_finality::FinalityReadError,
> {
    let retained = candidate.authenticated_height() == Some(proof.height());
    if retained || norito::core::decode_limits_active() {
        let block = if retained {
            candidate.verify_retained_decision(&proof)?
        } else {
            candidate.verify(&proof)?
        };
        return Ok((block, candidate.export_checkpoint(&proof)?));
    }

    let witness = candidate.verify_checkpoint_witness(&proof)?;
    drop(proof);
    // Export must borrow this witness's original proof while it is alive.
    // The verifier retains only a weak reference, so the graph can move out.
    let checkpoint = candidate.export_checkpoint(witness.proof())?;
    Ok((Arc::unwrap_or_clone(witness).into_verified(), checkpoint))
}

/// Torii returned its explicit 503 for a provider discovery proof at the requested height.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("current certified provider discovery is unavailable")]
pub struct ProviderDiscoveryUnavailable;

fn current_proof_unavailable(response: &Response<Vec<u8>>, code: &str) -> Option<crate::ApiError> {
    if response.status() != StatusCode::SERVICE_UNAVAILABLE
        || !response.headers().contains_key(http::header::CONTENT_TYPE)
    {
        return None;
    }
    crate::ApiError::from_response(response).filter(|error| error.code() == code)
}

impl ProviderDiscoveryUnavailable {
    fn matches(response: &Response<Vec<u8>>) -> bool {
        current_proof_unavailable(response, "provider_discovery_unavailable").is_some()
    }
}

fn unavailable_custody_response(response: &Response<Vec<u8>>) -> Option<crate::Error> {
    current_proof_unavailable(response, "stream_token_custody_unavailable").map(|error| {
        crate::Error::Api {
            operation: "sorafs.stream_token_custody.read",
            error: Box::new(error),
        }
    })
}

#[cfg(test)]
#[test]
fn provider_discovery_unavailability_requires_the_exact_http_status_and_error_envelope() {
    let unavailable = ErrorEnvelope::new("provider_discovery_unavailable", "unavailable");
    let other = ErrorEnvelope::new("stream_token_custody_unavailable", "unavailable");
    for (media, body) in [
        (APPLICATION_NORITO, norito::to_bytes(&unavailable).unwrap()),
        (
            APPLICATION_JSON,
            norito::json::to_vec(&unavailable).unwrap(),
        ),
    ] {
        let mut response = Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(http::header::CONTENT_TYPE, media)
            .body(body)
            .unwrap();
        assert!(ProviderDiscoveryUnavailable::matches(&response));
        assert!(!unavailable_custody_response(&response).is_some());
        *response.status_mut() = StatusCode::BAD_REQUEST;
        assert!(!ProviderDiscoveryUnavailable::matches(&response));
        *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        *response.body_mut() = if media == APPLICATION_JSON {
            norito::json::to_vec(&other).unwrap()
        } else {
            norito::to_bytes(&other).unwrap()
        };
        assert!(!ProviderDiscoveryUnavailable::matches(&response));
        assert!(unavailable_custody_response(&response).is_some());
        *response.status_mut() = StatusCode::BAD_REQUEST;
        assert!(!unavailable_custody_response(&response).is_some());
        *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
        *response.body_mut() = b"provider_discovery_unavailable".to_vec();
        assert!(!unavailable_custody_response(&response).is_some());
        assert!(!ProviderDiscoveryUnavailable::matches(&response));
    }
}

/// One bounded finality response retaining its exact requested height, scope and deadline.
///
/// This is untrusted transport ownership, not authenticated finality. It has no public
/// constructor, byte accessor or codec implementation. Move it into an admitted native
/// worker with the original operation custody before decoding or verifying the proof.
pub struct SumeragiFinalityProofResponse {
    client: Client,
    response: Response<Vec<u8>>,
    height: NonZeroU64,
    scope: iroha_data_model::block::consensus::SumeragiRootScope,
}

impl std::fmt::Debug for SumeragiFinalityProofResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SumeragiFinalityProofResponse")
            .field("height", &self.height)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

/// A structurally checked HTTP candidate retaining the original request deadline.
/// It becomes authenticated only when the selected verifier admits its exact successor.
pub struct PreparedFinalityResponse {
    client: Client,
    candidate: iroha_data_model::sumeragi_finality::PreparedSumeragiProof,
}

impl PreparedFinalityResponse {
    /// Authenticate in prefix order, checking the original deadline before publishing.
    ///
    /// # Errors
    /// Refuses expiration or any chain, schedule, scope or availability mismatch.
    pub fn verify_next(
        self,
        verifier: &mut iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier,
    ) -> Result<(
        iroha_data_model::sumeragi_finality::SumeragiFinalityProof,
        iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
    )> {
        self.client.ensure_activation_evidence_deadline()?;
        self.candidate.verify_before_publish(verifier, || {
            self.client.ensure_activation_evidence_deadline()
        })
    }
}

impl SumeragiFinalityProofResponse {
    /// Consume the original bounded response through the canonical structural decoder.
    /// Committee, chain and execution authentication still require independent genesis.
    /// # Errors
    /// Original deadline, response/codec limit, exact-height or selected-scope refusal.
    pub fn decode_checked(
        self,
    ) -> Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof> {
        let proof = self.decode_envelope()?;
        proof.decode_checked(self.scope.into())?;
        self.client.ensure_activation_evidence_deadline()?;
        Ok(proof)
    }

    /// Check the bounded envelope and candidate proof independently of its predecessor.
    /// A caller with several ready heights can do this concurrently and admit them in order.
    ///
    /// # Errors
    /// Returns the original transport, deadline, height, codec or structural proof error.
    pub fn prepare_next(self) -> Result<PreparedFinalityResponse> {
        let candidate = self.decode_envelope()?.prepare(self.scope)?;
        self.client.ensure_activation_evidence_deadline()?;
        Ok(PreparedFinalityResponse {
            client: self.client,
            candidate,
        })
    }

    /// Authenticate the exact requested successor and return both its original proof and block.
    /// The contiguous verifier checks the embedded block, roots, committee and certificate in
    /// one pass. Its prefix advances only after the original request deadline check succeeds.
    ///
    /// # Errors
    /// Refuses a different scope, malformed response, wrong height, invalid proof or expired read.
    pub fn verify_next(
        self,
        verifier: &mut iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier,
    ) -> Result<(
        iroha_data_model::sumeragi_finality::SumeragiFinalityProof,
        iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
    )> {
        if self.scope != verifier.root_scope() {
            return Err(eyre!("finality response scope differs from the verifier"));
        }
        let proof = self.decode_envelope()?;
        let block = verifier
            .verify_before_publish(&proof, || self.client.ensure_activation_evidence_deadline())?;
        Ok((proof, block))
    }

    fn decode_envelope(
        &self,
    ) -> Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof> {
        self.client.ensure_activation_evidence_deadline()?;
        let proof: iroha_data_model::sumeragi_finality::SumeragiFinalityProof =
            Client::decode_canonical_norito_response(
                &self.response,
                SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
                "sumeragi.finality_proof.read",
            )?;
        if proof.height() != self.height.get() {
            return Err(eyre!(
                "current finality proof differs from requested height"
            ));
        }
        Ok(proof)
    }
}

/// One immutable node statement authenticated by the exact SDK read that produced it.
///
/// The SDK has checked canonical response framing, body consistency, the node signature and
/// the requested height, challenge, network and peer. This does not authenticate the embedded
/// chain or establish committee membership; consumers must independently verify both.
/// There is no public constructor or decoder. Borrowing cannot mutate the checked statement;
/// consuming it returns a raw statement and discards this authentication evidence.
///
/// ```compile_fail
/// use iroha::client::AuthenticatedFinalityAttestation;
/// use iroha_data_model::sumeragi_finality::SumeragiFinalityAttestation;
/// fn forge(attestation: SumeragiFinalityAttestation) -> AuthenticatedFinalityAttestation {
///     AuthenticatedFinalityAttestation { attestation }
/// }
/// ```
#[derive(Debug)]
pub struct AuthenticatedFinalityAttestation {
    attestation: iroha_data_model::sumeragi_finality::SumeragiFinalityAttestation,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
}

impl AuthenticatedFinalityAttestation {
    /// Independently selected root scope used by the exact authenticated SDK read.
    #[must_use]
    pub const fn root_scope(&self) -> iroha_data_model::block::consensus::SumeragiRootScope {
        self.root_scope
    }

    /// Borrow the unchanged authenticated statement, without granting chain or committee trust.
    #[must_use]
    pub fn attestation(&self) -> &iroha_data_model::sumeragi_finality::SumeragiFinalityAttestation {
        &self.attestation
    }

    /// Discard authentication provenance and return the raw statement.
    #[must_use]
    pub fn into_attestation(
        self,
    ) -> iroha_data_model::sumeragi_finality::SumeragiFinalityAttestation {
        self.attestation
    }
}

impl Client {
    /// Read current provider discovery and authenticate it against an independently selected block.
    ///
    /// The caller supplies its qualified native World schema and a fresh finality
    /// decision. Neither the endpoint nor this response can select those trust inputs.
    /// This returns no download token and grants no account spending authority.
    /// # Errors
    /// Invalid selectors, bounded transport/codec failure, stale or substituted
    /// native state, revoked admission, or a mismatched/invalid provider advert.
    pub fn get_provider_discovery(
        &self,
        provider: iroha_data_model::sorafs::capacity::ProviderId,
        native_schema: impl iroha_data_model::sumeragi_finality::WorldStateSchemaPolicyV1,
        block: &iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
        now_unix_seconds: u64,
    ) -> Result<iroha_data_model::sorafs::provider_admission::discovery::VerifiedProviderDiscoveryV1>
    {
        let proof = self.read_provider_discovery_frame(provider, block)?;
        let verified = proof.verify(
            self.network_id,
            provider,
            native_schema.select_schema(proof.world.schema_hash)?,
            block,
            now_unix_seconds,
        )?;
        self.ensure_activation_evidence_deadline()?;
        Ok(verified)
    }

    /// Read the explicitly admitted account-download policy and current native token signer.
    /// The caller supplies its independently qualified schema and fresh certified decision.
    /// # Errors
    /// Refuses missing policy, expired/revoked custody, wrong exact scope, or bounded transport failure.
    pub fn get_account_read_provider_discovery(
        &self, provider: iroha_data_model::sorafs::capacity::ProviderId,
        native_schema: impl iroha_data_model::sumeragi_finality::WorldStateSchemaPolicyV1,
        block: &iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
        now_unix_ms: u64,
    ) -> Result<iroha_data_model::sorafs::provider_admission::discovery::account_read::VerifiedAccountReadProviderV1>{
        self.get_account_read_provider_discovery_with_custody_originals(
            provider,
            native_schema,
            block,
            now_unix_ms,
        )
        .map(|(discovery, _)| discovery)
    }

    /// Authenticate the bounded account-read discovery and retain its original custody projection.
    /// The returned World, owner and native record are moved from the same physical response.
    /// An independent custody consumer must verify this projection against its own selected
    /// owner, full signer binding, qualified schema and certified decision.
    /// # Errors
    /// A transport, response bound, admission, custody, scope or deadline check refused.
    pub fn get_account_read_provider_discovery_with_custody_originals(
        &self,
        provider: iroha_data_model::sorafs::capacity::ProviderId,
        native_schema: impl iroha_data_model::sumeragi_finality::WorldStateSchemaPolicyV1,
        block: &iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
        now_unix_ms: u64,
    ) -> Result<(
        iroha_data_model::sorafs::provider_admission::discovery::account_read::VerifiedAccountReadProviderV1,
        iroha_data_model::sorafs::stream_token_custody::proof::StreamTokenCustodyProofV1,
    )>{
        use iroha_data_model::sorafs::stream_token_custody::proof::StreamTokenCustodyProofV1;

        let proof = self.read_provider_discovery_frame(provider, block)?;
        let verified = proof.verify_account_read(
            self.chain.as_ref(),
            self.network_id,
            provider,
            native_schema.select_schema(proof.world.schema_hash)?,
            block,
            now_unix_ms,
        )?;
        self.ensure_activation_evidence_deadline()?;
        Ok((
            verified,
            StreamTokenCustodyProofV1 {
                world: proof.world,
                owner: proof.owner,
                current: proof.stream_token,
            },
        ))
    }

    /// Read current native `StreamToken` control for an independently selected signer binding.
    ///
    /// The caller supplies the complete expected binding, qualified World schema and fresh
    /// certified decision. This reuses the bounded provider-discovery transport and returns only
    /// authenticated control evidence. Unenrolled, expired and revoked custody remain readable;
    /// policy and revocation must be checked separately before enrollment or signing. No signing,
    /// enrollment, token, provider or account spending authority is granted by this read.
    ///
    /// # Errors
    /// Rejects invalid independent selectors before transport, exceeded request deadlines or
    /// response bounds, noncanonical evidence, wrong exact binding, stale/substituted control,
    /// and failed provider admission or advertisement verification.
    pub fn get_stream_token_custody_control(
        &self,
        provider: iroha_data_model::sorafs::capacity::ProviderId,
        expected_binding: &sorafs_manifest::signer::custody::SignerCustodyBindingV1,
        native_schema: impl iroha_data_model::sumeragi_finality::WorldStateSchemaPolicyV1,
        block: &iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
        now_unix_ms: u64,
    ) -> Result<iroha_data_model::sorafs::provider_admission::discovery::stream_token_control::VerifiedStreamTokenCustodyControlV1>{
        use sorafs_manifest::signer::protocol::{SignerPurposeBindingV1, SignerRoleV1};
        expected_binding.validate()?;
        if expected_binding.chain_id != self.chain.to_string()
            || expected_binding.network_id != *self.network_id.as_bytes()
            || expected_binding.role != SignerRoleV1::StreamToken
            || expected_binding.purpose
                != (SignerPurposeBindingV1::StreamToken {
                    provider_id: *provider.as_bytes(),
                })
        {
            return Err(eyre!(
                "stream-token control requires an independent binding on this chain, network and provider"
            ));
        }
        let proof = self.read_provider_discovery_frame(provider, block)?;
        let verified = proof.verify_stream_token_custody_control(
            self.network_id,
            provider,
            native_schema.select_schema(proof.world.schema_hash)?,
            expected_binding,
            block,
            now_unix_ms,
        )?;
        self.ensure_activation_evidence_deadline()?;
        Ok(verified)
    }

    /// Read native custody presence or absence without requiring admission or an advertisement.
    ///
    /// The caller independently selects the exact owner, complete signer binding, qualified
    /// native World schema and fresh certified decision. An absent record is authenticated
    /// against the complete World; HTTP absence or failure never means unconfigured custody.
    /// This grants no enrollment, current-use, token or account spending authority.
    /// # Errors
    /// Invalid independent scope before dispatch, expired deadline, bounded transport/codec
    /// failure, concealed state, changed owner, substituted binding or native preimages.
    pub fn get_stream_token_custody_state(
        &self,
        provider: iroha_data_model::sorafs::capacity::ProviderId,
        expected_owner: &iroha_data_model::account::AccountId,
        expected_binding: &sorafs_manifest::signer::custody::SignerCustodyBindingV1,
        native_schema: impl iroha_data_model::sumeragi_finality::WorldStateSchemaPolicyV1,
        block: &iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
    ) -> Result<
        iroha_data_model::sorafs::stream_token_custody::proof::VerifiedStreamTokenCustodyStateV1,
    > {
        self.get_stream_token_custody_state_with_proof(
            provider,
            expected_owner,
            expected_binding,
            native_schema,
            block,
        )
        .map(|(current, _)| current)
    }

    /// Read and verify current custody, returning the exact canonical response frame as well.
    /// A consumer retaining an original execution cut can reverify this frame against its
    /// independently authenticated checkpoint after the network advances.
    ///
    /// # Errors
    /// Returns the same scope, deadline, response and proof errors as
    /// [`Self::get_stream_token_custody_state`].
    pub fn get_stream_token_custody_state_with_proof(
        &self,
        provider: iroha_data_model::sorafs::capacity::ProviderId,
        expected_owner: &iroha_data_model::account::AccountId,
        expected_binding: &sorafs_manifest::signer::custody::SignerCustodyBindingV1,
        native_schema: impl iroha_data_model::sumeragi_finality::WorldStateSchemaPolicyV1,
        block: &iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
    ) -> Result<(
        iroha_data_model::sorafs::stream_token_custody::proof::VerifiedStreamTokenCustodyStateV1,
        Vec<u8>,
    )> {
        use iroha_data_model::sorafs::stream_token_custody::proof::{
            MAX_STREAM_TOKEN_CUSTODY_PROOF_BYTES_V1, StreamTokenCustodyProofV1,
        };
        use sorafs_manifest::signer::protocol::{SignerPurposeBindingV1, SignerRoleV1};
        expected_binding.validate()?;
        block.verify_global_scope(self.network_id, self.chain.as_ref())?;
        if provider.as_bytes() == &[0; 32]
            || block.height() < 2
            || block.commitment().schedule.current.network_id != self.network_id
            || expected_binding.chain_id != self.chain.to_string()
            || expected_binding.network_id != *self.network_id.as_bytes()
            || expected_binding.role != SignerRoleV1::StreamToken
            || expected_binding.purpose
                != (SignerPurposeBindingV1::StreamToken {
                    provider_id: *provider.as_bytes(),
                })
        {
            return Err(eyre!(
                "custody state requires independently selected scope on this chain and network"
            ));
        }
        self.ensure_data_model_compatibility()?;
        let path = iroha_torii_shared::route_catalog::sorafs::STREAM_TOKEN_CUSTODY
            .path()
            .replace("{provider_id}", &hex::encode(provider.as_bytes()))
            .replace("{height}", &block.height().to_string());
        let response = self.send_activation_evidence_read(
            &path,
            MAX_STREAM_TOKEN_CUSTODY_PROOF_BYTES_V1,
            None,
            ActivationEvidenceReadAuth::Public,
        )?;
        let body = Self::bounded_norito_response_body(
            &response,
            StatusCode::OK,
            MAX_STREAM_TOKEN_CUSTODY_PROOF_BYTES_V1,
            "Failed to get native custody state",
        )
        .map_err(|error| {
            if !norito::core::decode_limits_active()
                && response.body().len() <= MAX_STREAM_TOKEN_CUSTODY_PROOF_BYTES_V1
                && let Some(unavailable) = unavailable_custody_response(&response)
            {
                error.wrap_err(unavailable)
            } else {
                error
            }
        })?;
        let proof = StreamTokenCustodyProofV1::decode_frame(body)?;
        let verified = proof.verify(
            self.network_id,
            provider,
            expected_owner,
            expected_binding,
            native_schema,
            block,
        )?;
        self.ensure_activation_evidence_deadline()?;
        Ok((verified, response.into_body()))
    }

    fn read_provider_discovery_frame(
        &self,
        provider: iroha_data_model::sorafs::capacity::ProviderId,
        block: &iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock,
    ) -> Result<iroha_data_model::sorafs::provider_admission::discovery::ProviderDiscoveryProofV1>
    {
        use iroha_data_model::sorafs::provider_admission::discovery::{
            MAX_PROVIDER_DISCOVERY_BYTES_V1, ProviderDiscoveryProofV1,
        };
        if provider.as_bytes() == &[0; 32]
            || block.height() < 2
            || block.commitment().schedule.current.network_id != self.network_id
        {
            return Err(eyre!(
                "provider discovery requires a nonzero provider and an independently verified block on this network"
            ));
        }
        self.ensure_data_model_compatibility()?;
        let path = iroha_torii_shared::route_catalog::sorafs::PROVIDER_DISCOVERY
            .path()
            .replace("{provider_id}", &hex::encode(provider.as_bytes()))
            .replace("{height}", &block.height().to_string());
        let response = self.send_activation_evidence_read(
            &path,
            MAX_PROVIDER_DISCOVERY_BYTES_V1,
            None,
            ActivationEvidenceReadAuth::Public,
        )?;
        let body = Self::bounded_norito_response_body(
            &response,
            StatusCode::OK,
            MAX_PROVIDER_DISCOVERY_BYTES_V1,
            "Failed to get provider discovery",
        )
        .map_err(|error| {
            if !norito::core::decode_limits_active()
                && response.body().len() <= MAX_PROVIDER_DISCOVERY_BYTES_V1
                && ProviderDiscoveryUnavailable::matches(&response)
            {
                error.wrap_err(ProviderDiscoveryUnavailable)
            } else {
                error
            }
        })?;
        ProviderDiscoveryProofV1::decode_frame(body).map_err(Into::into)
    }

    /// Probe the original genesis tip under a caller-authenticated current genesis verifier.
    /// A successful node signature authenticates that node's observed genesis execution;
    /// callers requiring quorum readiness must collect independently selected nodes.
    ///
    /// # Errors
    /// Invalid independent inputs, elapsed deadline, transport, signature, root or instance mismatch.
    pub fn poll_sumeragi_genesis_readiness(
        &self,
        challenge: [u8; 32],
        expected_node: &iroha_model_base::peer::PeerId,
        trusted: &iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier,
        deadline: std::time::Instant,
    ) -> Result<GenesisFinalityReadiness> {
        if challenge == [0; 32]
            || expected_node.public_key().try_algorithm()? != iroha_crypto::Algorithm::BlsNormal
        {
            return Err(eyre!(
                "genesis readiness requires a nonzero challenge and selected BLS node"
            ));
        }
        let deadline = self
            .http_transport
            .deadline()
            .map_or(deadline, |prior| prior.min(deadline));
        Self::ensure_genesis_readiness_deadline(deadline)?;
        let client = self.with_request_deadline(deadline);
        client.ensure_data_model_compatibility()?;
        let path = iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY_ATTESTATION
            .path()
            .replace("{height}", "1");
        let response = client.send_activation_evidence_read(
            &path,
            SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
            Some(challenge),
            ActivationEvidenceReadAuth::Public,
        )?;
        Self::ensure_genesis_readiness_deadline(deadline)?;
        if response.status() != StatusCode::OK {
            let failure = Self::decode_finality_attestation_failure(
                &response,
                Some(1),
                challenge,
                expected_node,
                self.network_id,
            )?;
            Self::ensure_genesis_readiness_deadline(deadline)?;
            return Ok(GenesisFinalityReadiness::NotReady(failure.reason));
        }
        let attestation: iroha_data_model::sumeragi_finality::SumeragiFinalityAttestation =
            Self::decode_canonical_norito_response(
                &response,
                SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
                "sumeragi.genesis_readiness.read",
            )?;
        attestation.verify(trusted.root_scope().into())?;
        let body = &attestation.body;
        if body.challenge != challenge
            || body.node_id != *expected_node
            || body.network_id != self.network_id
            || body.status.instance != trusted.instance().0
            || body.finality_proof.height() != 1
        {
            return Err(eyre!(
                "genesis readiness differs from selected request, network or instance"
            ));
        }
        let mut candidate = trusted.clone();
        candidate.verify(&body.genesis_finality_proof)?;
        candidate.verify_same_decision(&body.genesis_finality_proof, &body.finality_proof)?;
        Self::ensure_genesis_readiness_deadline(deadline)?;
        Ok(GenesisFinalityReadiness::Ready(Box::new(attestation)))
    }
    /// Read and authenticate the selected node's fresh current-consensus tip statement.
    /// `expected_scope` comes from the caller's independently authenticated signed genesis.
    /// The caller's independently anchored verifier must authenticate the embedded chain.
    /// `expected_scope` must be selected from that verifier, never from the returned header.
    ///
    /// # Errors
    /// Bounded transport/codec failure, malformed proof, invalid node signature or wrong request binding.
    pub fn get_sumeragi_finality_attestation(
        &self,
        height: NonZeroU64,
        challenge: [u8; 32],
        expected_node: &iroha_model_base::peer::PeerId,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<AuthenticatedFinalityAttestation> {
        self.read_sumeragi_finality_attestation(
            Some(height),
            challenge,
            expected_node,
            expected_scope,
        )
    }

    /// Authenticate the selected validator's signed durable tip at capture time.
    /// The caller independently verifies its chain and quorum against its original genesis.
    ///
    /// # Errors
    /// Rejects transport, deadlines, malformed proofs and incorrect scope, peer, network or challenge.
    pub fn get_latest_sumeragi_finality_attestation(
        &self,
        challenge: [u8; 32],
        expected_node: &iroha_model_base::peer::PeerId,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<AuthenticatedFinalityAttestation> {
        self.read_sumeragi_finality_attestation(None, challenge, expected_node, expected_scope)
    }

    fn read_sumeragi_finality_attestation(
        &self,
        height: Option<NonZeroU64>,
        challenge: [u8; 32],
        expected_node: &iroha_model_base::peer::PeerId,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<AuthenticatedFinalityAttestation> {
        if challenge == [0; 32] {
            return Err(eyre!("finality challenge must be nonzero"));
        }
        self.ensure_data_model_compatibility()?;
        use iroha_torii_shared::route_catalog::sumeragi;
        let path = match height {
            Some(height) => sumeragi::BRIDGE_FINALITY_ATTESTATION
                .path()
                .replace("{height}", &height.to_string()),
            None => sumeragi::BRIDGE_FINALITY_ATTESTATION_LATEST
                .path()
                .to_owned(),
        };
        let response = self.send_activation_evidence_read(
            &path,
            SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
            Some(challenge),
            ActivationEvidenceReadAuth::Public,
        )?;
        if response.status() != StatusCode::OK {
            if height.is_none() && norito::core::decode_limits_active() {
                return Err(eyre!(
                    "durable-tip attestation unavailable (HTTP {})",
                    response.status()
                ));
            }
            let failure = Self::decode_finality_attestation_failure(
                &response,
                height.map(NonZeroU64::get),
                challenge,
                expected_node,
                self.network_id,
            )?;
            if let Some(progress) = failure.tip_mismatch {
                return Err(BridgeFinalityAttestationTipMismatch::from_response(
                    progress,
                    NonZeroU64::new(failure.height).ok_or_else(|| eyre!("zero failure height"))?,
                    challenge,
                    expected_node,
                    self.network_id,
                )?
                .into());
            }
            return Err(eyre!(
                "current finality attestation unavailable: {}",
                failure.reason.as_str()
            ));
        }
        let attestation: iroha_data_model::sumeragi_finality::SumeragiFinalityAttestation =
            Self::decode_canonical_norito_response(
                &response,
                SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
                "sumeragi.finality_attestation.read",
            )?;
        attestation.verify(expected_scope.into())?;
        if attestation.body.challenge != challenge
            || attestation.body.node_id != *expected_node
            || attestation.body.network_id != self.network_id
            || height.is_some_and(|height| attestation.body.status.committed_height != height.get())
        {
            return Err(eyre!(
                "current finality attestation differs from exact request bindings"
            ));
        }
        self.ensure_activation_evidence_deadline()?;
        Ok(AuthenticatedFinalityAttestation {
            attestation,
            root_scope: expected_scope,
        })
    }

    /// Fetch one canonical current proof without choosing a trust root from the response.
    /// The caller supplies `expected_scope` from independently authenticated signed genesis;
    /// a structural certificate check does not authenticate its candidate committee.
    ///
    /// # Errors
    /// Bounded transport/codec error, wrong height or malformed current certificate.
    pub fn get_sumeragi_finality_proof(
        &self,
        height: NonZeroU64,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof> {
        self.read_sumeragi_finality_proof_response(height, expected_scope)?
            .decode_checked()
    }

    /// Fetch bounded finality evidence for the selected height and root scope. The response
    /// retains the request deadline for structural decoding or contiguous verification.
    ///
    /// # Errors
    /// Original compatibility, deadline or bounded transport failure.
    pub fn read_sumeragi_finality_proof_response(
        &self,
        height: NonZeroU64,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<SumeragiFinalityProofResponse> {
        self.ensure_data_model_compatibility()?;
        let path = iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY
            .path()
            .replace("{height}", &height.get().to_string());
        let response = self.send_activation_evidence_read(
            &path,
            SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
            None,
            ActivationEvidenceReadAuth::Public,
        )?;
        Ok(SumeragiFinalityProofResponse {
            client: self.clone(),
            response,
            height,
            scope: expected_scope,
        })
    }

    /// Fetch the same structurally checked proof using this context's async transport.
    /// The caller still authenticates its committee and execution from independent genesis.
    ///
    /// # Errors
    /// Original deadline, bounded transport or codec refusal, wrong height, or malformed
    /// certificate structure under the selected scope. These errors do not establish
    /// ledger rejection; exact root and committee authentication remain with the verifier.
    pub async fn get_sumeragi_finality_proof_async(
        &self,
        height: NonZeroU64,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof> {
        let response = self
            .read_sumeragi_finality_proof_response_async(height, expected_scope)
            .await?;
        response.decode_checked()
    }

    /// Read bounded untrusted finality bytes without decoding on the async caller's stack.
    /// The returned owner fixes this read's height, independently selected scope and deadline;
    /// consume it inside the original admitted native worker before authenticating finality.
    /// # Errors
    /// Original compatibility, deadline or bounded asynchronous transport failure.
    pub async fn read_sumeragi_finality_proof_response_async(
        &self,
        height: NonZeroU64,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<SumeragiFinalityProofResponse> {
        self.ensure_query_compatibility().await?;
        let path = iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY
            .path()
            .replace("{height}", &height.get().to_string());
        let response = self
            .send_activation_evidence_read_async(
                &path,
                SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
                None,
                ActivationEvidenceReadAuth::Public,
            )
            .await?;
        Ok(SumeragiFinalityProofResponse {
            client: self.clone(),
            response,
            height,
            scope: expected_scope,
        })
    }

    /// Fetch 1 to 64 consecutive canonical full proofs under this client's original deadline.
    ///
    /// This returns structural evidence, not an authenticated committee or trust root.
    /// The caller selects `expected_scope` from its independent signed genesis or authenticated root.
    /// Consumers must authenticate the complete history from their independent signed
    /// genesis, which also supplies `expected_scope`. One interval uses the existing response/codec ceiling; it cannot multiply
    /// that ceiling by its row count or fall back to per-height requests.
    ///
    /// # Errors
    /// Invalid range before dispatch, original deadline/transport/codec refusal,
    /// oversized or noncanonical response, missing/reordered rows or invalid certificates.
    pub fn get_sumeragi_finality_interval(
        &self,
        from: NonZeroU64,
        to: NonZeroU64,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<Vec<iroha_data_model::sumeragi_finality::SumeragiFinalityProof>> {
        let count = to
            .get()
            .checked_sub(from.get())
            .and_then(|count| count.checked_add(1))
            .filter(|count| *count <= 64)
            .ok_or_else(|| eyre!("finality interval requires 1 to 64 consecutive heights"))?;
        self.ensure_activation_evidence_deadline()?;
        self.ensure_data_model_compatibility()?;
        let path = iroha_torii_shared::route_catalog::sumeragi::BRIDGE_FINALITY_INTERVAL
            .path()
            .replace("{from}", &from.get().to_string())
            .replace("{to}", &to.get().to_string());
        let response = self.send_activation_evidence_read(
            &path,
            SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
            None,
            ActivationEvidenceReadAuth::Public,
        )?;
        let proofs: Vec<iroha_data_model::sumeragi_finality::SumeragiFinalityProof> =
            Self::decode_canonical_norito_response(
                &response,
                SUMERAGI_FINALITY_RESPONSE_MAX_BYTES,
                "sumeragi.finality_interval.read",
            )?;
        if u64::try_from(proofs.len())? != count {
            return Err(eyre!("finality interval differs from requested row count"));
        }
        for (index, proof) in proofs.iter().enumerate() {
            self.ensure_activation_evidence_deadline()?;
            if proof.height() != from.get() + u64::try_from(index)? {
                return Err(eyre!(
                    "finality interval differs from requested consecutive heights"
                ));
            }
            proof.decode_checked(expected_scope.into())?;
        }
        self.ensure_activation_evidence_deadline()?;
        Ok(proofs)
    }

    /// Fetch this child's compact registration using the retained owner listener token.
    ///
    /// The bounded response must match this client's child network and chain label and the
    /// caller's independently selected parent/dataspace scope. This does not establish trust:
    /// compare the entire registration with the retained signed-genesis registration before
    /// authorizing it on the parent. No private genesis or transaction body is transported.
    ///
    /// # Errors
    /// Invalid scope, HTTP/media/deadline/size failure, malformed registration, or scope,
    /// network, or child-chain substitution.
    pub fn get_private_root_registration(
        &self,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Result<iroha_data_model::private_dataspace::PrivateDataspaceRegistration> {
        use iroha_data_model::{
            block::consensus::SumeragiRootScope,
            private_dataspace::{
                MAX_PRIVATE_DATASPACE_REGISTRATION_BYTES, PrivateDataspaceRegistration,
            },
        };
        if !matches!(expected_scope, SumeragiRootScope::Dataspace { .. })
            || expected_scope.validate().is_err()
        {
            return Err(eyre!(
                "private-root registration requires an exact private scope"
            ));
        }
        self.ensure_data_model_compatibility()?;
        let response = self.send_activation_evidence_read(
            iroha_torii_shared::route_catalog::sumeragi::PRIVATE_ROOT_REGISTRATION.path(),
            MAX_PRIVATE_DATASPACE_REGISTRATION_BYTES,
            None,
            ActivationEvidenceReadAuth::Public,
        )?;
        let body = Self::bounded_norito_response_body(
            &response,
            StatusCode::OK,
            MAX_PRIVATE_DATASPACE_REGISTRATION_BYTES,
            "Failed to get private root registration",
        )?;
        let registration = PrivateDataspaceRegistration::decode(body)?;
        if registration.child_network_id != self.network_id
            || registration.child_chain_id != self.chain
            || registration.scope != expected_scope
        {
            return Err(eyre!(
                "private-root registration substitutes the selected child or scope"
            ));
        }
        self.ensure_activation_evidence_deadline()?;
        Ok(registration)
    }

    /// Fetch one bounded compact anchor using this child's retained owner listener token.
    ///
    /// This checks the exact selected parent/dataspace, child network, and claimed height.
    /// Transport grants no finality authority: apply the result to the independently authorized
    /// `PrivateDataspaceAnchorState` to authenticate its quorum and contiguous ancestry.
    ///
    /// # Errors
    /// Invalid scope/genesis height, HTTP/media/deadline/size failure, malformed public
    /// certificate, private-body witness, or requested binding substitution.
    pub fn get_private_root_anchor(
        &self,
        expected_scope: iroha_data_model::block::consensus::SumeragiRootScope,
        height: NonZeroU64,
    ) -> Result<iroha_data_model::private_dataspace::PrivateDataspaceAnchor> {
        use iroha_data_model::{
            block::consensus::SumeragiRootScope,
            private_dataspace::{MAX_PRIVATE_DATASPACE_ANCHOR_BYTES, PrivateDataspaceAnchor},
        };
        let SumeragiRootScope::Dataspace {
            parent_network_id,
            dataspace_id,
        } = expected_scope
        else {
            return Err(eyre!("private-root anchor requires an exact private scope"));
        };
        if expected_scope.validate().is_err() || height.get() < 2 {
            return Err(eyre!(
                "private-root anchor requires a nonzero dataspace and non-genesis height"
            ));
        }
        self.ensure_data_model_compatibility()?;
        let path = iroha_torii_shared::route_catalog::sumeragi::PRIVATE_ROOT_ANCHOR
            .path()
            .replace("{height}", &height.get().to_string());
        let response = self.send_activation_evidence_read(
            &path,
            MAX_PRIVATE_DATASPACE_ANCHOR_BYTES,
            None,
            ActivationEvidenceReadAuth::Public,
        )?;
        let body = Self::bounded_norito_response_body(
            &response,
            StatusCode::OK,
            MAX_PRIVATE_DATASPACE_ANCHOR_BYTES,
            "Failed to get private root anchor",
        )?;
        let anchor = PrivateDataspaceAnchor::decode(body)?;
        if anchor.child_network_id != self.network_id
            || anchor.parent_network_id != parent_network_id
            || anchor.dataspace_id != dataspace_id
            || anchor.height()? != height.get()
        {
            return Err(eyre!(
                "private-root anchor substitutes the selected child, scope, or height"
            ));
        }
        self.ensure_activation_evidence_deadline()?;
        Ok(anchor)
    }

    /// Fetch one bounded private-root record proof from its global parent.
    ///
    /// The response is structurally validated and bound to this client's parent network,
    /// the exact dataspace, and the requested carrier height. Transport does not authenticate
    /// finality: the recipient must independently authenticate the parent block, then call
    /// `proof.verify(dataspace_id, &verified_parent_block)` before trusting the record.
    ///
    /// # Errors
    /// Invalid selector, transport or media-type failure, oversized/noncanonical proof,
    /// malformed record, or substituted parent network, dataspace, or carrier height.
    pub fn get_private_dataspace_record_proof(
        &self,
        dataspace_id: iroha_model_base::topology::DataSpaceId,
        height: NonZeroU64,
    ) -> Result<iroha_data_model::private_dataspace::PrivateDataspaceRecordProof> {
        use iroha_data_model::private_dataspace::{
            MAX_PRIVATE_DATASPACE_RECORD_PROOF_BYTES, PrivateDataspaceRecordProof,
        };
        if dataspace_id == iroha_model_base::topology::DataSpaceId::UNIVERSAL || height.get() < 2 {
            return Err(eyre!(
                "private-root record proof requires a nonzero dataspace and non-genesis carrier"
            ));
        }
        self.ensure_data_model_compatibility()?;
        let path = iroha_torii_shared::route_catalog::sumeragi::PRIVATE_DATASPACE_RECORD_PROOF
            .path()
            .replace("{dataspace_id}", &dataspace_id.as_u64().to_string())
            .replace("{height}", &height.get().to_string());
        let response = self.send_activation_evidence_read(
            &path,
            MAX_PRIVATE_DATASPACE_RECORD_PROOF_BYTES,
            None,
            ActivationEvidenceReadAuth::Public,
        )?;
        let body = Self::bounded_norito_response_body(
            &response,
            StatusCode::OK,
            MAX_PRIVATE_DATASPACE_RECORD_PROOF_BYTES,
            "Failed to get private dataspace record proof",
        )?;
        let proof = PrivateDataspaceRecordProof::decode(body)?;
        if proof.parent_network_id != self.network_id
            || proof.parent_height != height.get()
            || proof.record.dataspace_id != dataspace_id
        {
            return Err(eyre!(
                "private-root record proof substitutes the requested parent, dataspace, or height"
            ));
        }
        self.ensure_activation_evidence_deadline()?;
        Ok(proof)
    }

    /// Fetch and admit the immediate successor into the caller's independently anchored prefix.
    ///
    /// # Errors
    /// Fetch failure, invalid certificate, wrong committee or discontinuous certified chain.
    pub fn get_next_sumeragi_finality_proof(
        &self,
        height: NonZeroU64,
        verifier: &mut iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier,
    ) -> Result<iroha_data_model::sumeragi_finality::SumeragiFinalityProof> {
        self.read_sumeragi_finality_proof_response(height, verifier.root_scope())?
            .verify_next(verifier)
            .map(|(proof, _)| proof)
    }
}
