//! Compare each validator's operator-authenticated status read and public readiness with signed genesis.
use super::*;
use iroha_data_model::sumeragi::BeaconHorizonStatusV1;
use iroha_model_base::peer::PeerId;

pub(super) struct Validators {
    seats: Vec<(iroha::client::Client, PeerId, u16)>,
    first_pulse: u64,
}

impl Validators {
    pub(super) fn new(
        directory: &Path,
        clients: &[iroha::client::Client],
        api: u16,
        first_pulse: u64,
    ) -> Result<Self> {
        ensure!(
            clients.len() == 4,
            "four validator observations are required"
        );
        let operator = {
            let bytes = iroha_fs::read_private(
                directory.join("runtime/operator-signer.key"),
                iroha_crypto::MAX_PRIVATE_KEY_FILE_BYTES,
            )?;
            let key: ExposedPrivateKey = std::str::from_utf8(&bytes)?
                .trim()
                .parse()
                .map_err(|_| eyre!("invalid fixture operator signing key"))?;
            KeyPair::from_private_key(key.0)?
        };
        let mut seats = Vec::with_capacity(4);
        for (index, client) in clients.iter().enumerate() {
            let peer = config(&directory.join(format!("peer{index}.toml")))?
                .common
                .peer
                .id;
            let mut builder = client.to_builder();
            builder.operator_key_pair = Some(operator.clone());
            seats.push((builder.build()?, peer, api + u16::try_from(index)?));
        }
        let distinct = seats
            .iter()
            .map(|(_, peer, _)| peer)
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(
            distinct.len() == 4,
            "beacon readiness requires four distinct validators"
        );
        Ok(Self { seats, first_pulse })
    }

    pub(super) async fn await_phase(
        &self,
        session: Option<[u8; 32]>,
        provider: bool,
        deadline: Instant,
    ) -> Result<()> {
        ensure!(
            !provider || session.is_some(),
            "a local signer must bind an installed session"
        );
        try_join_all(self.seats.iter().map(|(client, peer, port)| async move {
            let mut last = None;
            timeout_at(deadline, async {
                loop {
                    let client = client.with_request_deadline(deadline.into_std());
                    let status = read_on_dedicated_thread(move || {
                        let _profile = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
                        client.get_sumeragi_status()
                    }).await?;
                    ensure!(status.signer.as_ref() == Some(peer.public_key()) && !status.is_halted() && !status.abstaining && !status.unanchored,
                        "readiness observation is not from the expected active validator {peer}");
                    last = status.beacon_horizon;
                    if last.is_some_and(|horizon| phase_matches(horizon, self.first_pulse, session, provider)) {
                        break;
                    }
                    sleep(Duration::from_millis(200)).await;
                }
                ready(*port, if provider { 200 } else { 503 }, deadline).await
            }).await.wrap_err_with(|| format!("validator {peer} did not reach the expected beacon phase; last horizon {last:?}"))?
        })).await?;
        Ok(())
    }
}

fn phase_matches(
    horizon: BeaconHorizonStatusV1,
    first_pulse: u64,
    session: Option<[u8; 32]>,
    provider: bool,
) -> bool {
    // Once all providers are online, the queued catalog transaction can pass the first pulse
    // before this process polls. When it does, the horizon may already name the next one.
    let pulse_matches = if provider {
        horizon
            .next_required_pulse_height
            .is_none_or(|height| height >= first_pulse)
    } else {
        horizon.next_required_pulse_height == Some(first_pulse)
    };
    pulse_matches
        && horizon.epoch_length_blocks == epoch_retention::EPOCH_LENGTH
        && horizon.active_session_id == session
        && horizon.session_covers_next_pulse
            == (session.is_some() && horizon.next_required_pulse_height.is_some())
        && horizon.local_provider_ready == provider
}

#[test]
fn pulse_horizon_distinguishes_installation_from_local_custody() {
    let session = [7; 32];
    let first = epoch_retention::EPOCH_LENGTH - 1;
    let fresh = BeaconHorizonStatusV1 {
        epoch_length_blocks: epoch_retention::EPOCH_LENGTH,
        next_required_pulse_height: Some(first),
        active_session_id: None,
        session_covers_next_pulse: false,
        local_provider_ready: false,
    };
    assert!(phase_matches(fresh, first, None, false));
    let installed = BeaconHorizonStatusV1 {
        active_session_id: Some(session),
        session_covers_next_pulse: true,
        ..fresh
    };
    assert!(!phase_matches(installed, first, None, false));
    assert!(phase_matches(installed, first, Some(session), false));
    assert!(!phase_matches(installed, first, Some(session), true));
    let active = BeaconHorizonStatusV1 {
        local_provider_ready: true,
        ..installed
    };
    assert!(!phase_matches(active, first, Some(session), false));
    assert!(phase_matches(active, first, Some(session), true));
    assert!(!phase_matches(active, first, Some([8; 32]), true));
    assert!(!phase_matches(
        BeaconHorizonStatusV1 {
            next_required_pulse_height: Some(first + 1),
            ..fresh
        },
        first,
        None,
        false
    ));
    assert!(!phase_matches(
        BeaconHorizonStatusV1 {
            session_covers_next_pulse: false,
            ..active
        },
        first,
        Some(session),
        true
    ));
}
