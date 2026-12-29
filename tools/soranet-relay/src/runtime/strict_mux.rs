//! Connects the lanes of a strict circuit to the relay's services.

use tokio::sync::OwnedMutexGuard;

use super::{live_circuit::SharedVpnCircuit, strict_lane::StrictLanes, *};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StrictService {
    Measurement,
    Exit,
    Vpn,
}

/// The service behind a channel and the only class it may use.
fn strict_service(channel: MuxChannel) -> Option<(AuthenticatedCellClass, StrictService)> {
    match channel {
        MuxChannel::Cover => None,
        MuxChannel::Measurement => {
            Some((AuthenticatedCellClass::Control, StrictService::Measurement))
        }
        MuxChannel::Vpn => Some((AuthenticatedCellClass::Interactive, StrictService::Vpn)),
        MuxChannel::Application | MuxChannel::Exit => {
            Some((AuthenticatedCellClass::Bulk, StrictService::Exit))
        }
    }
}

impl RelayRuntime {
    /// Serve every lane until the circuit ends, then stop and join the workers.
    ///
    /// A relay that stops lets this run until its drain time is over. An earlier end would show
    /// an observer when the lanes were no longer in use.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn serve_strict_mux(
        transport: StrictMuxTransport,
        connection: Connection,
        measurement_resources: MonitorCircuitResources,
        exit_resources: ExitStreamResources,
        remote: SocketAddr,
        mut vpn: Option<SharedVpnCircuit>,
    ) {
        let StrictMuxTransport {
            outbound,
            mut inbound,
            maximum_lanes,
        } = transport;
        let mut lanes = StrictLanes::new(outbound, maximum_lanes);
        let refusal: Option<&[u8]> = loop {
            let delivery = tokio::select! {
                delivery = lanes.next(&mut inbound) => match delivery {
                    Ok(Some(delivery)) => delivery,
                    // The transport has ended and closed the connection.
                    Ok(None) => break None,
                    Err(error) => {
                        warn!(%error, "strict lane failed");
                        break Some(b"strict lane failed");
                    }
                },
                stream = connection.accept_bi() => {
                    if let Ok((mut send, mut recv)) = stream {
                        let _ = send.reset(VarInt::from_u32(STRICT_CONSTANT_RATE_CLOSE_CODE));
                        let _ = recv.stop(VarInt::from_u32(STRICT_CONSTANT_RATE_CLOSE_CODE));
                    }
                    break Some(b"unscheduled stream forbidden in strict mode");
                }
                stream = connection.accept_uni() => {
                    if let Ok(mut recv) = stream {
                        let _ = recv.stop(VarInt::from_u32(STRICT_CONSTANT_RATE_CLOSE_CODE));
                    }
                    break Some(b"unscheduled stream forbidden in strict mode");
                }
            };
            if delivery.frame.flags.is_open() {
                let key = (delivery.frame.channel, delivery.frame.lane_id);
                let class = delivery.frame.class;
                let Some((expected, service)) = strict_service(key.0) else {
                    unreachable!("the codec consumes cover")
                };
                if class != expected {
                    break Some(b"strict lane has the wrong class");
                }
                let opened = match service {
                    StrictService::Measurement => {
                        let resources = measurement_resources.clone();
                        lanes.open(key, class, move |io| async move {
                            Self::process_measurement_stream(
                                io,
                                resources.performance,
                                resources.relay_id,
                                resources.incentives,
                                resources.privacy,
                                resources.privacy_events,
                                resources.mode,
                                resources.compliance,
                                remote,
                            )
                            .await
                            .map_err(io::Error::other)
                        })
                    }
                    StrictService::Exit => {
                        let resources = exit_resources.clone();
                        lanes.open(key, class, move |io| async move {
                            let (mut recv, mut send) = tokio::io::split(io);
                            // The authenticated Exit channel has a distinct proof domain. The
                            // general Application channel must never authorize a Kaigi ticket.
                            let path = (key.0 == MuxChannel::Exit)
                                .then_some(KaigiRoutePathV1::StrictExit(key.1));
                            Self::process_exit_stream(
                                &resources, &mut send, &mut recv, remote, path,
                            )
                            .await
                            .map_err(|error| {
                                record_exit_stream_refusal(&resources, remote, &error);
                                io::Error::other(error)
                            })
                        })
                    }
                    StrictService::Vpn => {
                        // One admission authorizes one VPN lane.
                        let Some(vpn) = vpn.take() else {
                            break Some(b"strict VPN lane is not authorized");
                        };
                        lanes.open(key, class, move |io| serve_vpn_lane(vpn, io))
                    }
                };
                if let Err(error) = opened {
                    warn!(%error, "strict lane refused");
                    break Some(b"strict lane refused");
                }
            }
            if let Err(error) = lanes.route(delivery) {
                warn!(%error, "strict lane routing failed");
                break Some(b"strict lane routing failed");
            }
        };
        if let Some(reason) = refusal {
            connection.close(VarInt::from_u32(STRICT_CONSTANT_RATE_CLOSE_CODE), reason);
        }
        lanes.shutdown().await;
    }
}

/// Serve the only VPN lane of a circuit, and free its paid session.
pub(super) async fn serve_vpn_lane(vpn: SharedVpnCircuit, io: DuplexStream) -> io::Result<()> {
    let mut lane = VpnLane(Some(vpn.lock_owned().await));
    if let Some(circuit) = &mut lane.0 {
        let end = circuit.serve(VpnTunnelIo::Strict(io)).await;
        circuit.finish().await;
        debug!(reason = end.reason(), "strict VPN lane ended");
    }
    lane.0 = None;
    Ok(())
}

/// The paid session of a lane that is being served.
///
/// The circuit goes on after its lane, and the next circuit of the session must not wait for the
/// end of this one. A RESET drops the handler of the lane at any point, so the session is freed
/// when this value is dropped.
struct VpnLane(Option<OwnedMutexGuard<VpnCircuit>>);

impl Drop for VpnLane {
    fn drop(&mut self) {
        if let Some(mut circuit) = self.0.take() {
            // The task keeps the lock, so the end of the circuit waits for these records.
            tokio::spawn(async move { circuit.finish().await });
        }
    }
}

#[test]
fn every_payload_channel_has_one_service_and_class() {
    for (channel, expected) in [
        (MuxChannel::Cover, None),
        (
            MuxChannel::Measurement,
            Some((AuthenticatedCellClass::Control, StrictService::Measurement)),
        ),
        (
            MuxChannel::Vpn,
            Some((AuthenticatedCellClass::Interactive, StrictService::Vpn)),
        ),
        (
            MuxChannel::Application,
            Some((AuthenticatedCellClass::Bulk, StrictService::Exit)),
        ),
        (
            MuxChannel::Exit,
            Some((AuthenticatedCellClass::Bulk, StrictService::Exit)),
        ),
    ] {
        assert_eq!(strict_service(channel), expected, "{channel:?}");
    }
}
