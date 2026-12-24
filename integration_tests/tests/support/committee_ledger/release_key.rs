//! One threshold-release key generated for one hidden Parliament ballot.
//!
//! The four dealers run in this process with operating-system randomness, so the ceremony
//! proves the public installation and release rules, not independent custody of the shares.

use super::*;
use iroha::{
    crypto::Signature,
    data_model::{
        governance::types::TleKeySessionId,
        isi::consensus_keys::{
            ThresholdKeyLifecycleActionV1, ThresholdKeyLifecycleCertificateV1,
            ThresholdKeyLifecycleSignatureV1,
        },
    },
};
use iroha_core::state::{
    THRESHOLD_KEY_LIFECYCLE_CERTIFICATE_VERSION_V1,
    threshold_key_lifecycle_certificate_preimage_v1, verify_threshold_key_lifecycle_certificate_v1,
};
use iroha_core_timed_ovn::tle::{TleFinalReleaseSignatureV1, ValidatedTleKeySessionV1};
use iroha_crypto::{
    threshold_bls::{
        AdaptiveThresholdBlsParameters, AdaptiveThresholdBlsSecretShare, DasRenDealerSecret,
        ThresholdBlsSession, TleReleasePurpose,
    },
    tle::TleReleaseIdentityV1,
};
use rand::{TryRng as _, rngs::SysRng};

const EVENT_DOMAIN: &[u8] = b"iroha.integration.validation-fee-ballot.release-key.v1\0";

/// Public session and the seats' shares, held only in memory.
pub struct ReleaseKey {
    session: ValidatedTleKeySessionV1,
    shares: Vec<AdaptiveThresholdBlsSecretShare<TleReleasePurpose>>,
}

fn random_identifier() -> Result<[u8; 32]> {
    let mut bytes = [0_u8; 32];
    SysRng.try_fill_bytes(&mut bytes)?;
    ensure!(
        bytes != [0; 32],
        "operating-system randomness returned zeros"
    );
    Ok(bytes)
}

impl ReleaseKey {
    /// Run the adaptive ceremony for one exact ordered committee.
    pub fn generate(network_id: NetworkId, roster: &[PeerId]) -> Result<Self> {
        let seats = u16::try_from(roster.len())?;
        let faults = (seats - 1) / 3;
        ensure!(
            exact_quorum(roster.len()).is_ok()
                && roster.iter().collect::<BTreeSet<_>>().len() == roster.len(),
            "release key requires one exact committee"
        );
        let session = ThresholdBlsSession::<TleReleasePurpose>::new(
            *network_id.as_bytes(),
            random_identifier()?,
            global_threshold_beacon_roster_hash_v1(roster),
            seats,
            faults + 1,
        )?;
        let parameters = AdaptiveThresholdBlsParameters::derive(&session)?;
        let dealers = (1..=seats)
            .map(|dealer| {
                DasRenDealerSecret::generate_with_rng(&parameters, dealer, &mut SysRng)
                    .map_err(Into::into)
            })
            .collect::<Result<Vec<_>>>()?;
        let (secrets, commitments): (Vec<_>, Vec<_>) = dealers.into_iter().unzip();
        let event: [u8; 32] =
            Hash::new_from_chunks(&[EVENT_DOMAIN, network_id.as_bytes(), &random_identifier()?])
                .into();
        let session = ValidatedTleKeySessionV1::from_qualified_dealers(
            session,
            &commitments,
            &(1..=seats).collect::<Vec<_>>(),
            event,
        )?;
        let shares = (1..=seats)
            .map(|seat| {
                let contributions = secrets
                    .iter()
                    .zip(&commitments)
                    .map(|(secret, commitment)| secret.private_share(&parameters, commitment, seat))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                AdaptiveThresholdBlsSecretShare::from_dealer_shares(
                    session.transcript(),
                    &contributions,
                )
                .map_err(Into::into)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { session, shares })
    }

    /// Return the validated public session every node must install.
    pub const fn session(&self) -> &ValidatedTleKeySessionV1 {
        &self.session
    }

    /// Return the public session identifier.
    pub const fn id(&self) -> TleKeySessionId {
        self.session.public_state().key_session_id
    }

    /// Assemble the committee-quorum certificate that installs this key at one exact height.
    pub fn installation(
        &self,
        network_id: NetworkId,
        roster: &[PeerId],
        signers: &[KeyPair],
        active: Option<TleKeySessionId>,
        effective_height: u64,
    ) -> Result<ApplyThresholdKeyLifecycleCertificateV1> {
        let quorum = exact_quorum(roster.len())?;
        ensure!(
            signers.len() == roster.len()
                && signers
                    .iter()
                    .zip(roster)
                    .all(|(key, peer)| key.public_key() == peer.public_key()),
            "release key certificate requires the exact ordered committee keys"
        );
        let state = self.session.public_state();
        let mut certificate = ThresholdKeyLifecycleCertificateV1 {
            version: THRESHOLD_KEY_LIFECYCLE_CERTIFICATE_VERSION_V1,
            action: ThresholdKeyLifecycleActionV1::InstallParliamentTleKey,
            expected_active_session_id: active.map(TleKeySessionId::into_bytes),
            effective_height,
            network_id,
            roster_hash: global_threshold_beacon_roster_hash_v1(roster),
            committee_size: u16::try_from(roster.len())?,
            quorum: u16::try_from(quorum)?,
            session_id: state.key_session_id.into_bytes(),
            transcript_hash: state.transcript_hash,
            public_state: norito::encode_canonical(state)?,
            signatures: Vec::new(),
        };
        let preimage = threshold_key_lifecycle_certificate_preimage_v1(&certificate)
            .map_err(|error| eyre!("release key certificate preimage: {error:?}"))?;
        certificate.signatures = signers
            .iter()
            .take(usize::try_from(quorum)?)
            .enumerate()
            .map(|(index, key)| {
                Ok(ThresholdKeyLifecycleSignatureV1 {
                    signer_index: u16::try_from(index)?,
                    signature: Signature::try_new(key.private_key(), &preimage)?,
                })
            })
            .collect::<Result<_>>()?;
        verify_threshold_key_lifecycle_certificate_v1(
            &certificate,
            &network_id,
            effective_height,
            roster,
        )
        .map_err(|error| eyre!("release key certificate is not acceptable: {error:?}"))?;
        Ok(ApplyThresholdKeyLifecycleCertificateV1 { certificate })
    }

    /// Combine exactly one threshold of seat signatures over a matured release identity.
    pub fn release(
        &self,
        identity: &TleReleaseIdentityV1,
        finalized_height: u64,
    ) -> Result<TleFinalReleaseSignatureV1> {
        let payload = identity.payload_bytes();
        let threshold = usize::from(self.session.public_state().threshold);
        let partials = self
            .shares
            .iter()
            .take(threshold)
            .map(|share| {
                let signature = share.sign_payload(self.session.transcript(), &payload)?;
                self.session
                    .encode_partial_release(identity, finalized_height, &signature)
                    .map_err(Into::into)
            })
            .collect::<Result<Vec<_>>>()?;
        let release =
            self.session
                .combine_partial_releases(identity, finalized_height, &partials)?;
        self.session
            .verify_final_release(identity, finalized_height, &release)?;
        Ok(release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn committee() -> Result<(NetworkId, Vec<PeerId>, Vec<KeyPair>)> {
        let keys = (0..4)
            .map(|seat| {
                KeyPair::try_from_seed(
                    format!("release-key-seat-{seat}").into_bytes(),
                    iroha::crypto::Algorithm::BlsNormal,
                )
                .map_err(Into::into)
            })
            .collect::<Result<Vec<_>>>()?;
        let roster = keys
            .iter()
            .map(|key| PeerId::new(key.public_key().clone()))
            .collect();
        let network = NetworkId::from_genesis_hash(iroha::crypto::HashOf::from_untyped_unchecked(
            Hash::prehashed([0x5A; 32]),
        ));
        Ok((network, roster, keys))
    }

    #[test]
    fn installation_binds_height_predecessor_and_exact_committee() -> Result<()> {
        let (network, roster, keys) = committee()?;
        let key = ReleaseKey::generate(network, &roster)?;
        let next = ReleaseKey::generate(network, &roster)?;
        assert_ne!(key.id(), next.id(), "each ballot needs its own session");
        let install = next.installation(network, &roster, &keys, Some(key.id()), 9)?;
        assert_eq!(install.certificate.signatures.len(), 3);
        assert_eq!(
            install.certificate.expected_active_session_id,
            Some(key.id().into_bytes())
        );
        assert!(
            verify_threshold_key_lifecycle_certificate_v1(
                &install.certificate,
                &network,
                10,
                &roster,
            )
            .is_err(),
            "the certificate is valid at one height only"
        );
        let mut reordered = keys;
        reordered.swap(0, 1);
        assert!(
            next.installation(network, &roster, &reordered, None, 9)
                .is_err()
        );
        assert!(ReleaseKey::generate(network, &roster[..3]).is_err());
        Ok(())
    }
}
