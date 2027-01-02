"""Production Kura storage owners and source rules consumed by the Sumeragi driver gate."""

import re

from sumeragi_rust_source import _scope

KURA = "crates/iroha_core/src/kura.rs"
DIRECTORY = "crates/iroha_core/src/kura"
DURABLE = f"{DIRECTORY}/durable_block_and_atomic_sidecar_io.rs"
WIRE = f"{DIRECTORY}/canonical_wire_identity.rs"
FSYNC = f"{DIRECTORY}/canonical_cache_and_outbox.rs"
EARLY = f"{DIRECTORY}/early_body.rs"

RULES = {
    "kuraConfirmMarker": (KURA, "BlockStore", "fn confirm_commit_marker("),
    "kuraSyncDue": (FSYNC, "FsyncState", "fn is_due("),
    "kuraHeightGuard": (DURABLE, "Kura", "fn validate_next_or_existing_block("),
    "kuraReadSyncedMarker": (KURA, "BlockStore", "fn read_synced_commit_marker("),
    "kuraSyncJournals": (KURA, "BlockStore", "fn sync_journals("),
    "kuraRefusedStore": (KURA, "BlockStore", "fn ensure_journal_syncs_succeeded("),
    "kuraExactWire": (WIRE, "Kura", "fn ensure_existing_block_wire_matches("),
}

WIRING = {
    "kuraStrictOpen": (KURA, "BlockStore", "fn prepare_strict_journals("),
    "kuraInitMarker": (KURA, "BlockStore", "fn init_commit_marker("),
    "kuraRecoverStage": (KURA, "BlockStore", "fn recover_da_block_rewrite_stage("),
    "kuraSyncDir": (f"{DIRECTORY}/file_error_support.rs", None, "fn sync_dir("),
    "kuraStoreBlock": (KURA, "Kura", "pub fn store_block("),
    "kuraStoreDurable": (DURABLE, "Kura", "fn store_block_durable("),
    "kuraAcquireAppend": (DURABLE, None, "fn acquire_for_append<G>("),
    "kuraPersistHeight": (DURABLE, "Kura", "fn persist_block_at_height_while_locked("),
    "kuraWireIdentity": (WIRE, "Kura", "fn canonical_block_wire_identity("),
    "kuraIsEvicted": (KURA, "BlockIndex", "fn is_evicted("),
    "kuraReadCount": (KURA, "BlockStore", "fn read_exact_durable_index_count("),
    "kuraAppendExtent": (KURA, "BlockStore", "fn finish_append_extent("),
    "kuraWriteHashExtent": (KURA, "BlockStore", "fn write_hash_extent("),
    "kuraAppendBatch": (KURA, "BlockStore", "fn append_block_batch_at<B:"),
    "kuraPruneTail": (f"{DIRECTORY}/prune_block_store_tail.rs", "BlockStore", "fn prune_durable("),
    "kuraFlushPending": (KURA, "BlockStore", "fn flush_pending_fsync("),
    "kuraCommitPending": (KURA, "BlockStore", "fn commit_pending_marker("),
    "kuraSyncTarget": (KURA, "BlockStore", "fn sync_target("),
    "kuraOrderBeforeMarker": (f"{DIRECTORY}/file_error_support.rs", None, "fn order_before_marker("),
    "kuraExpectedMarker": (KURA, "BlockStore", "fn commit_marker_for_count("),
    "kuraWriteMarker": (KURA, "BlockStore", "fn write_commit_marker_value("),
    "kuraReadMarker": (KURA, "BlockStore", "fn read_commit_marker("),
    "kuraReadSyncedMarker": (KURA, "BlockStore", "fn read_synced_commit_marker("),
    "kuraSyncMarker": (KURA, "BlockStore", "fn sync_commit_marker_file("),
    "kuraSyncMarkerAfter": (KURA, "BlockStore", "fn sync_commit_marker_file_after("),
    "kuraAppendStart": (KURA, "BlockStore", "fn append_start("),
    # A body written before its certificate stays above the committed journals until the
    # append compares its slot and writes the header and the certificate field.
    "kuraEarlyBegin": (EARLY, "Kura", "pub(crate) fn begin_early_body("),
    "kuraEarlyHelper": (EARLY, "Job", "fn run("),
    "kuraEarlySettle": (EARLY, "EarlyBodies", "pub(crate) fn settle("),
    "kuraEarlyWrite": (EARLY, "Kura", "pub(super) fn write_early_body("),
    "kuraEarlyPiece": (EARLY, "Kura", "fn write_early_piece("),
    "kuraEarlyAccount": (EARLY, "Kura", "fn account_early_change("),
    "kuraEarlyAbandon": (EARLY, "Kura", "pub(super) fn abandon_early_body("),
    "kuraEarlySync": (EARLY, "Kura", "fn sync_early_body("),
    "kuraEarlySlot": (EARLY, None, "struct Slot {"),
    "kuraEarlyPublished": (EARLY, "BlockStore", "pub(super) fn published_data_len("),
    "kuraEarlyReserve": (EARLY, "BlockStore", "fn reserve_early_body("),
    "kuraEarlyHolds": (EARLY, "BlockStore", "fn holds_early_body("),
    "kuraEarlyOpening": (EARLY, "BlockStore", "pub(super) fn early_opening("),
    "kuraEarlyMatch": (EARLY, "BlockStore", "pub(super) fn can_finish_early_body("),
    "kuraEarlyWithdraw": (EARLY, "BlockStore", "pub(super) fn withdraw_early_body("),
}

ATTRIBUTES = {
    "kuraAppendBatch": "#[allow(clippy::too_many_lines)]",
    "kuraEarlySlot": "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
}

ARMS = {
    "kuraMarkerReadback": ("kuraCommitPending", "if readback.as_ref() == Some(&expected_marker) {"),
}

STATEMENTS = {
    "kuraCleanRestart": ("kuraStrictOpen", "self.validate_commit_marker_tip(&marker, marker.count)", 3),
    "kuraAuditRestart": ("kuraInitMarker", "Kura::validate_committed_block_prefix(self, &hashes, None)", 2),
    "kuraStageRestart": ("kuraRecoverStage", "self.confirm_commit_marker(&marker)", 5),
    "kuraSyncSequence": ("kuraFlushPending", "if let Err(error) = self.sync_journals()", 6),
    "kuraAppendRefuses": ("kuraAppendBatch", "self.ensure_journal_syncs_succeeded()", 1),
    "kuraMarkerRefuses": ("kuraWriteMarker", "self.ensure_journal_syncs_succeeded()", 1),
    "kuraPruneRefuses": ("kuraPruneTail", "self.ensure_journal_syncs_succeeded()", 1),
    "kuraPushStored": ("kuraStoreDurable", "block_data.push((block_hash,", 1),
}

BINDING_TOKENS = {
    "kuraModule": ("crates/iroha_core/src/lib.rs",
                   "#[cfg_attr(test, deny(clippy::large_stack_arrays))] pub mod kura;"),
    "kuraEvictedSlot": (KURA, "const EVICTED_BLOCK_START: u64 = u64::MAX;"),
    "kuraEarlyModule": (KURA, "mod early_body;"),
}

def check_includes(text: str, masked: str) -> None:
    """Check top-level unconditional include!s with their original literal paths.

    The owner's lexical mask blanks out string literals. Compare the literal path
    against the original tokens only after locating the actual macro in code.
    """
    expected = {f"kura/{name}.rs" for name in (
        "file_error_support", "canonical_cache_and_outbox", "canonical_wire_identity", "durable_block_and_atomic_sidecar_io",
    )}
    found = []
    for call in re.finditer(r'\binclude\s*!\s*\(\s*"([^"]+)"\s*\)\s*;', text):
        if call[1] not in expected or masked[call.start():call.start() + 7] != "include":
            continue
        groups, boundary = _scope(masked, call.start())
        if groups or masked[boundary:call.start()].strip():
            raise ValueError(f"{KURA}: non-module or conditional storage include {call[1]}")
        found.append(call[1])
    if sorted(found) != sorted(expected):
        raise ValueError(f"{KURA}: missing or duplicated Kura storage source binding")
