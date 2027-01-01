//! Restart recovery of an already authorized pin between DA and Taikai publication.
//!
//! The one per-stream file is a lookup key, never authority. Recover the exact
//! operator-signed assignment and producer witnesses before touching coverage.

use super::*;
use crate::da::{persistence, source};
use iroha_data_model::taikai::TaikaiStreamBindingV1;
use iroha_fs::PrivateDirectory;
use std::time::Instant;

const PENDING: &str = "pending-pins";
const STAGING: &str = "pending-pin-staging";
// Four separators, lane, epoch, sequence, ticket and fingerprint in lowercase hex.
const BASE_ID_BYTES: usize = 4 + 8 + 16 + 16 + 64 + 64;

fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.to_string())
}

/// Longest wait for another step on the same stream. A request occupies a worker meanwhile, so
/// it gives up early and its publisher sends it again.
const GUARD_WAIT: Duration = Duration::from_secs(2);

/// Take the lock of one stream. The publication of a fragment and the removal of expired ones
/// each hold it for a short time, so they wait for each other. Call this on a blocking worker
/// and before taking the replay lifecycle lock: every other request needs that one too.
///
/// # Errors
/// `WouldBlock` if the stream stays busy.
pub(in crate::da) fn stream_guard(
    root: &Path,
    alias: &TaikaiAliasBinding,
) -> io::Result<TrmLineageGuard> {
    stream_guard_within(root, alias, GUARD_WAIT)
}

fn stream_guard_within(
    root: &Path,
    alias: &TaikaiAliasBinding,
    wait: Duration,
) -> io::Result<TrmLineageGuard> {
    let started = Instant::now();
    loop {
        match TrmLineageGuard::new(root, alias) {
            Err((StatusCode::SERVICE_UNAVAILABLE, message)) => {
                if started.elapsed() >= wait {
                    return Err(io::Error::new(ErrorKind::WouldBlock, message));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            result => {
                return result
                    .map_err(|(_, message)| invalid(message))?
                    .ok_or_else(|| invalid("missing durable Taikai spool"));
            }
        }
    }
}

fn pending_directory(root: &Path) -> io::Result<Option<PrivateDirectory>> {
    match PrivateDirectory::open(root.join(TAIKAI_SPOOL_SUBDIR).join(PENDING)) {
        Ok(dir) => Ok(Some(dir)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn authenticated_envelope(
    envelope_bytes: &[u8],
    ssm: &[u8],
) -> io::Result<(TaikaiSegmentEnvelopeV1, TaikaiSsmOutcome)> {
    let envelope: TaikaiSegmentEnvelopeV1 = decode_from_bytes(envelope_bytes).map_err(invalid)?;
    let authenticated = validate_taikai_ssm(
        ssm,
        (
            &envelope.ingest.manifest_hash,
            &envelope.ingest.car.car_digest,
        ),
        envelope_bytes,
        envelope.segment_sequence,
    )
    .map_err(|(_, msg)| invalid(msg))?;
    Ok((envelope, authenticated))
}

/// A ready file can be visible before the journal unlink is durable. Prevent
/// an acknowledgement from removing the very files needed to finish recovery.
pub(super) fn require_anchorable(
    spool: &Path,
    base: &str,
    envelope: &[u8],
    ssm: &[u8],
) -> io::Result<()> {
    let (_, authenticated) = authenticated_envelope(envelope, ssm)?;
    let root = spool
        .parent()
        .ok_or_else(|| invalid("missing DA spool parent"))?;
    require_journal_cleared(root, &authenticated.alias_binding.name, base)
}

fn require_journal_cleared(root: &Path, stream_name: &str, base: &str) -> io::Result<()> {
    if let Some(dir) = pending_directory(root)? {
        if dir
            .read_optional(stream_name, BASE_ID_BYTES)?
            .is_some_and(|id| id.as_slice() == base.as_bytes())
        {
            return Err(io::Error::new(
                ErrorKind::WouldBlock,
                "Taikai pin publication is still pending",
            ));
        }
        dir.sync()?;
    }
    Ok(())
}

/// A single writer holds the stream lock through recovery, intent installation,
/// slot publication, lineage advancement and the final durable ready marker.
pub(super) fn recover_all(root: &Path, log: &DaReceiptLog) -> io::Result<()> {
    let Some(dir) = pending_directory(root)? else {
        return Ok(());
    };
    for entry in fs::read_dir(dir.path())? {
        let name = entry?.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| invalid("invalid Taikai stream name"))?;
        let mut hash = [0_u8; 32];
        hex::decode_to_slice(name, &mut hash).map_err(invalid)?;
        let binding = TaikaiStreamBindingV1::new(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed(hash),
        ));
        if binding.alias_binding().name != name {
            return Err(invalid("noncanonical pending Taikai stream name"));
        }
        // Every request on this stream repeats the recovery first. One damaged stream must
        // not keep the node and all other streams offline.
        if let Err(error) = recover_pin(root, binding, log) {
            iroha_logger::error!(stream = %name, %error, "cannot finish a Taikai publication; this stream accepts no media");
        }
    }
    Ok(())
}

/// Called before accepting another request on the same paid stream and at
/// startup. A failed write before pin installation leaves only a proposal.
pub(crate) fn recover_pin(
    root: &Path,
    stream: TaikaiStreamBindingV1,
    log: &DaReceiptLog,
) -> io::Result<()> {
    let Some(directory) = pending_directory(root)? else {
        return Ok(());
    };
    let alias = stream.alias_binding();
    if directory
        .read_optional(&alias.name, BASE_ID_BYTES)?
        .is_none()
    {
        return Ok(());
    }
    let mut guard = stream_guard(root, &alias)?;
    let Some(bytes) = directory.read_optional(&alias.name, BASE_ID_BYTES)? else {
        return Ok(());
    };
    let base = std::str::from_utf8(&bytes).map_err(invalid)?;
    let id = parse_taikai_artifact_base_id(base)?;
    if id.epoch != stream.epoch() || id.storage_ticket.as_bytes() != id.fingerprint.as_bytes() {
        return Err(invalid("invalid Taikai recovery coordinates"));
    }
    let lane_epoch = LaneEpoch::new(id.lane_id, id.epoch);
    let (_, receipt) = log
        .inspect_duplicate_receipt(lane_epoch, id.sequence, id.fingerprint, None)
        .map_err(invalid)?
        .ok_or_else(|| invalid("missing signed Taikai receipt"))?;
    let scope = persistence::load_da_pin_scope(
        root,
        id.lane_id,
        id.epoch,
        id.sequence,
        &id.storage_ticket,
        &id.fingerprint,
    )?;
    let (assignment, manifest) = log.load_taikai_pin_assignment(root, &scope, &receipt)?;
    // The replay epoch contains only a prefix. Check the full transaction
    // before either removing an interrupted proposal or resuming a pin.
    let opening = require_utf8(
        &assignment.transformed_metadata,
        "taikai.stream_transaction",
    )
    .map_err(|(_, message)| invalid(message))?;
    if opening != stream.transaction_hash.to_string() {
        return Err(invalid("pending pin belongs to a different Taikai stream"));
    }
    let digest = receipt
        .commitment_record(id.sequence, assignment.proof_scheme)
        .pin_scope_digest();
    let intent = match persistence::load_verified_da_pin_intent(
        root,
        id.lane_id,
        id.epoch,
        id.sequence,
        &id.storage_ticket,
        &id.fingerprint,
        &digest,
        |_| false,
    ) {
        Ok(Some(intent)) => intent,
        Ok(None) => return Err(invalid("missing verified Taikai pin")),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            // No producer-authorized intent was installed. Never infer one
            // from a receipt, even when all the media artifacts are present.
            directory.remove_private(&alias.name)?;
            return Ok(());
        }
        Err(err) => return Err(err),
    };
    let pin = intent.intent();
    if pin.pin_scope_authorization.scope != scope
        || pin.authorization.signatures.len() != 1
        || pin.pin_scope_authorization.signatures.len() != 1
        || scope
            .owner
            .bind_signer_key(&pin.authorization.signatures[0].signer)
            .is_err()
        || scope
            .owner
            .bind_signer_key(&pin.pin_scope_authorization.signatures[0].signer)
            .is_err()
    {
        return Err(invalid(
            "pending Taikai pin is not authorized by the publisher",
        ));
    }
    // Hold custody through marker publication. A finalized retirement leaves
    // only the historical routing obligation and must never revive a ticket.
    let retained = source::verify_retained(
        root,
        &manifest,
        receipt.manifest_hash.as_bytes(),
        receipt.queued_at_unix,
    )?;
    let publication = Pin {
        verified: &intent,
        metadata: &assignment.transformed_metadata,
        mode: Mode::Recovery {
            retained: retained.is_some(),
        },
    };
    publication.finish(root, &mut guard)?;
    directory.remove_private(&alias.name)?;
    Ok(())
}

struct Pin<'a> {
    verified: &'a persistence::VerifiedPinIntent,
    metadata: &'a ExtraMetadata,
    mode: Mode<'a>,
}

enum Mode<'a> {
    Authorize {
        metrics: (&'a MaybeTelemetry, &'a str),
    },
    Recovery {
        retained: bool,
    },
}

/// Commit the pin only after rechecking the stream floor and every occupied
/// slot under the stream's lock. Early receipt preparation cannot reserve a media slot.
pub(in crate::da) fn publish_segment(
    guard: &mut TrmLineageGuard,
    intent: &persistence::VerifiedPinIntent,
    metadata: &ExtraMetadata,
    metrics: (&MaybeTelemetry, &str),
) -> io::Result<()> {
    let root = guard.manifest_store_dir.clone();
    let pin = Pin {
        verified: intent,
        metadata,
        mode: Mode::Authorize { metrics },
    };
    // Every step stays ordered after the one before it, so an interruption leaves the same
    // journal as separate flushes would. The publisher hears of the result after the flush.
    iroha_fs::durable_commit(|| pin.finish(&root, guard), |error| error)
}

impl Pin<'_> {
    fn finish(&self, spool_dir: &Path, guard: &mut TrmLineageGuard) -> io::Result<()> {
        let scope = &self.verified.intent().pin_scope_authorization.scope;
        let metadata = self.metadata;
        let invalid = |(_, msg): (StatusCode, String)| io::Error::new(ErrorKind::InvalidData, msg);
        let submitted = metadata
            .items
            .iter()
            .find(|entry| entry.key == META_TAIKAI_SSM)
            .ok_or_else(|| {
                io::Error::new(ErrorKind::InvalidData, "missing Taikai signing manifest")
            })?;
        let checkpoint = metadata
            .items
            .iter()
            .find(|entry| entry.key == META_TAIKAI_TRM);
        let (lane_id, epoch, sequence) = (scope.lane_id, scope.epoch, scope.sequence);
        let storage_ticket = &scope.storage_ticket;
        let fingerprint = &ReplayFingerprint::from(*storage_ticket.as_bytes());
        let base_id =
            taikai_artifact_base_id(lane_id, epoch, sequence, storage_ticket, fingerprint);
        let dir = spool_dir.join(TAIKAI_SPOOL_SUBDIR);
        validate_taikai_spool_dir_no_follow(&dir)?;
        let publication = window::Publication::new(
            spool_dir,
            scope,
            &submitted.value,
            checkpoint.map(|entry| entry.value.as_slice()),
        )?;
        let confirmed = publication.confirmed()?;
        let retired = matches!(self.mode, Mode::Recovery { retained: false });
        if confirmed && let Mode::Authorize { .. } = self.mode {
            // A concurrent request could have passed preflight before the
            // original writer stopped between confirmation and readiness.
            require_journal_cleared(spool_dir, &guard.alias_name, &base_id)?;
            // Acknowledgement may already have removed any subset of the anchor
            // files. An exact completed retry must never recreate those files.
            let existing = persistence::load_verified_da_pin_intent(
                spool_dir,
                lane_id,
                epoch,
                sequence,
                storage_ticket,
                fingerprint,
                self.verified.commitment_digest(),
                |_| false,
            )?;
            if existing.as_ref() != Some(self.verified) {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "confirmed Taikai pin intent changed",
                ));
            }
            return Ok(());
        }
        let envelope_bytes = read_regular_taikai_file_bounded(
            &dir.join(format!("taikai-envelope-{base_id}.norito")),
            "Taikai envelope",
            TAIKAI_ANCHOR_ENVELOPE_MAX_BYTES,
        )?;
        let ssm = read_regular_taikai_file_bounded(
            &dir.join(format!("taikai-ssm-{base_id}.norito")),
            "Taikai signing manifest",
            TAIKAI_ANCHOR_SSM_MAX_BYTES,
        )?;
        let (envelope, authenticated) = authenticated_envelope(&envelope_bytes, &ssm)?;
        if ssm != submitted.value
            || authenticated.alias_binding.namespace != guard.alias_namespace
            || authenticated.alias_binding.name != guard.alias_name
            || authenticated.publisher_account != scope.owner
            || scope.manifest_hash.as_bytes() != envelope.ingest.manifest_hash.as_bytes()
            || &envelope.ingest.storage_ticket != storage_ticket
        {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "spooled Taikai envelope differs from the paid pin scope",
            ));
        }
        if let Some(trm) = checkpoint {
            validate_existing_trm_retry_artifact(
                spool_dir,
                lane_id,
                epoch,
                sequence,
                storage_ticket,
                fingerprint,
                &trm.value,
            )?;
        }
        if matches!(self.mode, Mode::Recovery { .. }) {
            // Indexes are derived exclusively from the authenticated envelope.
            // Reject conflicting bytes, and restore a missing companion.
            let indexes = json::to_json_pretty(&envelope.indexes()).map_err(io::Error::other)?;
            persist_indexes(
                spool_dir,
                lane_id,
                epoch,
                sequence,
                storage_ticket,
                fingerprint,
                indexes.as_bytes(),
            )?;
        }

        let rotation = if let Some(trm) = checkpoint {
            let routing: TaikaiRoutingManifestV1 = decode_from_bytes(&trm.value)
                .map_err(|err| io::Error::new(ErrorKind::InvalidData, err.to_string()))?;
            if routing.alias_binding != authenticated.alias_binding {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "routing checkpoint belongs to a different stream",
                ));
            }
            let digest = hex::encode(blake3_hash(&trm.value).as_bytes());
            let validation = guard
                .validate_ingest_retry(
                    &routing,
                    &digest,
                    lane_id,
                    epoch,
                    sequence,
                    storage_ticket,
                    fingerprint,
                    &trm.value,
                )
                .map_err(invalid)?;
            // A competing fragment may have won the slot after the initial
            // preflight. Freeze and check all coverage before advancing lineage.
            window::validate_window(spool_dir, &routing, &envelope)?;

            if validation.records_alias_rotation() {
                Some((routing, digest))
            } else {
                // The head already moved. Its predecessor cannot be recovered
                // by generating a new hint from the current head.
                let hint = read_regular_taikai_file_bounded(
                    &dir.join(format!("{TAIKAI_LINEAGE_HINT_PREFIX}-{base_id}.json")),
                    "Taikai lineage hint JSON",
                    TAIKAI_ANCHOR_LINEAGE_MAX_BYTES,
                )?;
                let hint: Value = json::from_slice(&hint).map_err(io::Error::other)?;
                if hint.get("alias_name").and_then(Value::as_str) != Some(&guard.alias_name)
                    || hint.get("alias_namespace").and_then(Value::as_str)
                        != Some(&guard.alias_namespace)
                {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "Taikai lineage hint belongs to a different stream",
                    ));
                }
                None
            }
        } else {
            TrmLineageGuard::require_open_sequence(
                guard.previous.as_ref(),
                envelope.segment_sequence,
            )?;
            window::validate_segment(spool_dir, &authenticated.alias_binding, &envelope)?;
            None
        };
        if let Mode::Authorize { .. } = self.mode {
            require_retained_position(
                spool_dir,
                LaneEpoch::new(lane_id, epoch),
                envelope.segment_sequence,
            )?;
        }

        let journal = if let Mode::Authorize { .. } = self.mode {
            let directory = PrivateDirectory::open_or_create(dir.join(PENDING))?;
            // A racing request may have started after our preflight. Only
            // the original publication can resume its own interrupted write.
            window::write_evidence(
                &dir.join(STAGING),
                storage_ticket.as_bytes()[0],
                &directory,
                &guard.alias_name,
                base_id.as_bytes(),
            )?;
            persistence::store_da_pin_intent(
                spool_dir,
                self.verified,
                self.verified.commitment_digest(),
                lane_id,
                epoch,
                sequence,
                storage_ticket,
                fingerprint,
            )?;
            Some(directory)
        } else {
            None
        };
        window::store_segment(spool_dir, &authenticated.alias_binding, &envelope)?;
        if let Some((routing, digest)) = rotation {
            guard
                .persist_lineage_hint(lane_id, epoch, sequence, storage_ticket, fingerprint)
                .map_err(invalid)?;
            guard
                .commit_ingest(
                    routing.segment_window,
                    &digest,
                    lane_id,
                    epoch,
                    sequence,
                    storage_ticket,
                    fingerprint,
                )
                .map_err(invalid)?;

            if let Mode::Authorize {
                metrics: (telemetry, cluster_label),
                ..
            } = self.mode
            {
                record_taikai_alias_rotation_event(telemetry, cluster_label, &routing, &digest);
            }
        }
        // Remote viewers and finalized-time reclamation both find the fragment here.
        {
            let manifest =
                persistence::load_manifest_artifact_from_spool(spool_dir, storage_ticket)?;
            let mut transaction = [0; 32];
            hex::decode_to_slice(&guard.alias_name, &mut transaction).map_err(io::Error::other)?;
            published::store(
                spool_dir,
                &transaction,
                &iroha_torii_shared::da::taikai::TaikaiFragmentV1 {
                    sequence,
                    manifest: manifest.bytes,
                    envelope: envelope_bytes,
                    signing_manifest: ssm,
                },
            )?;
        }
        if !retired {
            publication.commit()?;
        }
        persist_anchor_ready(
            spool_dir,
            lane_id,
            epoch,
            sequence,
            storage_ticket,
            fingerprint,
            checkpoint.is_some(),
        )?;
        if let Some(directory) = journal {
            directory.remove_private(&guard.alias_name)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_publication_waits_for_the_removal_of_expired_media() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let hash = iroha_crypto::Hash::new(b"opening");
        let alias = TaikaiStreamBindingV1::new(iroha_crypto::HashOf::from_untyped_unchecked(hash))
            .alias_binding();
        let held = stream_guard(&path, &alias).unwrap();
        // The publisher hears that it can try again, not that its fragment is wrong.
        let busy = stream_guard_within(&path, &alias, Duration::from_millis(20))
            .err()
            .unwrap();
        assert_eq!(busy.kind(), ErrorKind::WouldBlock);
        std::thread::scope(|scope| {
            let (started, waiting) = std::sync::mpsc::channel();
            let (path, alias) = (&path, &alias);
            let next = scope.spawn(move || {
                started.send(()).unwrap();
                stream_guard_within(path, alias, Duration::from_secs(60)).map(drop)
            });
            waiting.recv().unwrap();
            std::thread::sleep(Duration::from_millis(50));
            assert!(!next.is_finished());
            drop(held);
            next.join().unwrap().unwrap();
        });
    }
}
