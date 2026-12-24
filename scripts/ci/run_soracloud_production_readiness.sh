#!/usr/bin/env bash

set -uo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
HOST_OS="$(uname -s)" || exit 1
PROFILE="focused"
OUT_DIR="${ROOT_DIR}/dist/soracloud-production-readiness-$(date -u +%Y%m%dT%H%M%SZ)"
GUEST_ASSETS_DIR=""
SKIP_GUEST=0
SKIP_INTEGRATION=0
PROMETHEUS_URL=""
PROMETHEUS_JOB="iroha"
# A step that is stopped early gets this long to clean up before SIGKILL.
STEP_CLEANUP_SECONDS=10
STEP_TIMEOUT_SECONDS="${SORACLOUD_READINESS_STEP_TIMEOUT_SECONDS:-7200}"
CARGO_TARGET_DIR_OVERRIDE="${SORACLOUD_READINESS_CARGO_TARGET_DIR:-}"
ISOLATE_CARGO_TARGET=0

usage() {
  cat <<'USAGE' >&2
Usage: scripts/ci/run_soracloud_production_readiness.sh [options]

Options:
  --profile focused|full|load       focused runs crate-local gates; full adds real guests and multi-peer live flows; load runs route + multi-peer load gates
  --out DIR                         report output directory (default: dist/soracloud-production-readiness-<timestamp>)
  --step-timeout-seconds SECONDS    timeout each gate after SECONDS (default: 7200; use 0 to disable)
  --cargo-target-dir DIR            run Cargo gates with this CARGO_TARGET_DIR
  --isolate-cargo-target            run Cargo gates under OUT_DIR/cargo-target to avoid workspace lock contention
  --guest-assets-dir DIR            use guest images already prepared by prepare_inrou_portable_guest_assets.py; the full profile otherwise downloads and prepares them under the output directory
  --skip-guest-qualification        skip the real guest qualification even in full profile
  --skip-integration                skip multi-peer integration tests
  --prometheus-url URL              in full/load profile, check that this Prometheus server watches the deployment's SoraCloud nodes
  --prometheus-job NAME             scrape job of those nodes (default: iroha)
  -h, --help                        show this help
USAGE
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --profile)
      [ "$#" -ge 2 ] || { echo "ERROR: --profile requires a value" >&2; exit 2; }
      PROFILE="$2"
      shift 2
      ;;
    --out)
      [ "$#" -ge 2 ] || { echo "ERROR: --out requires a directory" >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    --step-timeout-seconds)
      [ "$#" -ge 2 ] || { echo "ERROR: --step-timeout-seconds requires a value" >&2; exit 2; }
      STEP_TIMEOUT_SECONDS="$2"
      shift 2
      ;;
    --cargo-target-dir)
      [ "$#" -ge 2 ] || { echo "ERROR: --cargo-target-dir requires a directory" >&2; exit 2; }
      CARGO_TARGET_DIR_OVERRIDE="$2"
      shift 2
      ;;
    --isolate-cargo-target)
      ISOLATE_CARGO_TARGET=1
      shift
      ;;
    --guest-assets-dir)
      [ "$#" -ge 2 ] || { echo "ERROR: --guest-assets-dir requires a directory" >&2; exit 2; }
      GUEST_ASSETS_DIR="$2"
      shift 2
      ;;
    --skip-guest-qualification)
      SKIP_GUEST=1
      shift
      ;;
    --skip-integration)
      SKIP_INTEGRATION=1
      shift
      ;;
    --prometheus-url)
      [ "$#" -ge 2 ] || { echo "ERROR: --prometheus-url requires a URL" >&2; exit 2; }
      PROMETHEUS_URL="$2"
      shift 2
      ;;
    --prometheus-job)
      [ "$#" -ge 2 ] || { echo "ERROR: --prometheus-job requires a name" >&2; exit 2; }
      PROMETHEUS_JOB="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "ERROR: unknown option: $1" >&2
      usage
      exit 2
      ;;
  esac
done

case "$PROFILE" in
  focused|full|load) ;;
  *)
    echo "ERROR: unknown profile: $PROFILE" >&2
    usage
    exit 2
    ;;
esac

case "$STEP_TIMEOUT_SECONDS" in
  ''|*[!0-9]*)
    echo "ERROR: --step-timeout-seconds must be a non-negative integer" >&2
    exit 2
    ;;
esac

# Keep every log and report relative to the caller, even when a step changes directory.
mkdir -p "$OUT_DIR/logs" || exit 1
OUT_DIR="$(cd "$OUT_DIR" && pwd)" || exit 1

if [ "$ISOLATE_CARGO_TARGET" -eq 1 ] && [ -z "$CARGO_TARGET_DIR_OVERRIDE" ]; then
  CARGO_TARGET_DIR_OVERRIDE="${OUT_DIR}/cargo-target"
fi
if [ -n "$CARGO_TARGET_DIR_OVERRIDE" ]; then
  mkdir -p "$CARGO_TARGET_DIR_OVERRIDE" || exit 1
  CARGO_TARGET_DIR_OVERRIDE="$(cd "$CARGO_TARGET_DIR_OVERRIDE" && pwd)" || exit 1
  export CARGO_TARGET_DIR="$CARGO_TARGET_DIR_OVERRIDE"
fi

REPORT="${OUT_DIR}/soracloud_production_readiness.md"
TSV="${OUT_DIR}/soracloud_production_readiness.tsv"
: > "$REPORT" || exit 1
printf "step\tstatus\tduration_seconds\tlog\n" > "$TSV" || exit 1

cat > "$REPORT" <<EOF
# Soracloud Production Readiness

- Profile: \`${PROFILE}\`
- Started: \`$(date -u +%Y-%m-%dT%H:%M:%SZ)\`
- Workspace: \`${ROOT_DIR}\`
- Step timeout seconds: \`${STEP_TIMEOUT_SECONDS}\`
- Cargo target dir: \`${CARGO_TARGET_DIR:-workspace default}\`
- Prometheus: \`${PROMETHEUS_URL:-not provided}\`

EOF

FAILED=0
BLOCKED=0
INTERRUPTED=0
STEP_INDEX=0
STEP_PID=""
OPEN_BLOCKERS=()
SKIPPED_STEPS=()

slugify() {
  printf '%s' "$1" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9]+/-/g; s/^-//; s/-$//'
}

shell_quote() {
  printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\"'\"'/g")"
}

quote_input_path() {
  case "$1" in
    ''|/*) shell_quote "$1" ;;
    *) shell_quote "$PWD/$1" ;;
  esac
}

record_step() {
  local label="$1"
  local status="$2"
  local duration="$3"
  local log_path="$4"
  printf "%s\t%s\t%s\t%s\n" "$label" "$status" "$duration" "$log_path" >> "$TSV" || exit 1
  {
    printf "## %s\n\n" "$label"
    printf '%s\n' "- Status: \`${status}\`"
    printf '%s\n' "- Duration: \`${duration}s\`"
    printf '%s\n\n' "- Log: \`${log_path}\`"
  } >> "$REPORT" || exit 1
}

# The step runs in a session of its own. When it takes too long, or when this runner is told to stop,
# its process group gets the signal and STEP_CLEANUP_SECONDS to clean up, and is then killed.
# Further signals do not shorten that time. The next step starts when the whole group has ended.
supervise_step() {
  cd "$ROOT_DIR" || exit 1
  exec python3 - "$STEP_TIMEOUT_SECONDS" "$STEP_CLEANUP_SECONDS" "$1" <<'PY'
import os
import signal
import subprocess
import sys
import time

timeout_seconds, cleanup_seconds = map(int, sys.argv[1:3])
received = []
for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
    signal.signal(number, lambda number, _frame: received.append(number))
process = subprocess.Popen(["bash", "-lc", sys.argv[3]], start_new_session=True)
started = time.monotonic()
while True:
    try:
        raise SystemExit(process.wait(timeout=0.2))
    except subprocess.TimeoutExpired:
        pass
    if received:
        number, status = received[0], 128 + received[0]
        reason = f"was stopped by {signal.Signals(number).name}"
        break
    if timeout_seconds and time.monotonic() - started >= timeout_seconds:
        number, status = signal.SIGTERM, 124
        reason = f"timed out after {timeout_seconds}s"
        break


def group_ends_within(seconds, number):
    """Send `number` to the step's process group until it is empty, for at most `seconds`."""
    deadline = time.monotonic() + seconds
    while True:
        process.poll()
        try:
            os.killpg(process.pid, number)
        except ProcessLookupError:
            return True
        except PermissionError:
            pass  # macOS reports this while only exited members are left.
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.05)


print(
    f"ERROR: step {reason}; its process group has {cleanup_seconds}s to clean up",
    file=sys.stderr,
    flush=True,
)
try:
    os.killpg(process.pid, number)
except (ProcessLookupError, PermissionError):
    pass
# The step's shell can end while a descendant that ignores the signal still holds a build lock
# or a port that the next step needs. Wait for the whole group, not only for the shell.
if not group_ends_within(cleanup_seconds, 0) and not group_ends_within(10, signal.SIGKILL):
    print("ERROR: a process of the stopped step may still be running", file=sys.stderr)
raise SystemExit(status)
PY
}

interrupt() {
  INTERRUPTED="$1"
  # The first signal already ends the run. A later one must not cut the cleanup or the report short.
  trap '' HUP INT TERM
  # SIGTERM also ends a supervisor that has not started its step yet. It may ignore SIGINT then.
  [ -z "$STEP_PID" ] || kill -TERM "$STEP_PID" 2>/dev/null
}
trap 'interrupt 129' HUP
trap 'interrupt 130' INT
trap 'interrupt 143' TERM

run_step() {
  local label="$1"
  local command="$2"
  STEP_INDEX=$((STEP_INDEX + 1))
  local slug
  slug="$(slugify "$label")"
  local log_path
  printf -v log_path '%s/logs/%02d-%s.log' "$OUT_DIR" "$STEP_INDEX" "$slug"
  local start
  start="$(date -u +%s)"
  printf '+ %s\n\n' "$command" > "$log_path" || exit 1
  local status=0
  if [ "$INTERRUPTED" -eq 0 ]; then
    supervise_step "$command" >> "$log_path" 2>&1 &
    STEP_PID=$!
    # A trapped signal ends `wait` early, while the step still cleans up.
    while :; do
      wait "$STEP_PID"
      status=$?
      kill -0 "$STEP_PID" 2>/dev/null || break
    done
    STEP_PID=""
  fi
  local end
  end="$(date -u +%s)"
  local duration=$((end - start))
  if [ "$INTERRUPTED" -ne 0 ]; then
    FAILED=1
    record_step "$label" "interrupted(${INTERRUPTED})" "$duration" "$log_path"
    finish_report
  elif [ "$status" -eq 0 ]; then
    record_step "$label" "pass" "$duration" "$log_path"
  else
    FAILED=1
    record_step "$label" "fail(${status})" "$duration" "$log_path"
  fi
}

skip_step() {
  local label="$1"
  local reason="$2"
  STEP_INDEX=$((STEP_INDEX + 1))
  local slug
  slug="$(slugify "$label")"
  local log_path
  printf -v log_path '%s/logs/%02d-%s.log' "$OUT_DIR" "$STEP_INDEX" "$slug"
  printf '%s\n' "$reason" > "$log_path"
  SKIPPED_STEPS+=("${label}: ${reason}")
  record_step "$label" "skipped" "0" "$log_path"
}

block_step() {
  local label="$1"
  local reason="$2"
  STEP_INDEX=$((STEP_INDEX + 1))
  local slug
  slug="$(slugify "$label")"
  local log_path
  printf -v log_path '%s/logs/%02d-%s.log' "$OUT_DIR" "$STEP_INDEX" "$slug"
  printf '%s\n' "$reason" > "$log_path"
  BLOCKED=1
  OPEN_BLOCKERS+=("${label}: ${reason}")
  record_step "$label" "blocked" "0" "$log_path"
}

run_focused_gates() {
  run_step "config production posture" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_config --lib -- soracloud_runtime_"
  run_step "config fixture posture" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_config --test iroha_config_integration -- fixtures::"
  run_step "torii signed mutation route pressure" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_torii --lib --features app_api,telemetry -- soracloud_signed_mutation_"
  run_step "torii public runtime route pressure" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_torii --lib --features app_api,telemetry -- \
        soracloud_public_runtime_rate_and_inflight_limits_fail_closed"
  run_step "runtime implementation hard cut" \
    "test ! -e crates/irohad/src/soracloud_runtime_stub.rs && {
       rg --no-config -n 'soracloud_runtime_stub|stub_runtime_' crates/irohad/src crates/irohad/Cargo.toml
       test \$? -eq 1
     }"
  run_step "runtime manager posture" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p irohad_lib --lib -- manager_config_"
  run_step "full-term cost and replica egress allocation" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_data_model --lib -- hosted_minimum_prepaid \
        lease_slot_windows_partition revision_rollover reporting_rollover"
  run_step "service grants, quota and restoration" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_core --lib -- \
        initial_executor_soracloud_service_grant initial_executor_soracloud_release_scope \
        initial_executor_soracloud_lease_usage service_lease_usage_is_reporter_scoped \
        service_runtime_mutations_require_exact_validator_placement soracloud_service_lease_replay_tests \
        terminal_usage_ inrou_runtime_restore_requires_an_open_reporter inrou_restore_ inrou_reserved_slots \
        inrou_revision_reporter_capacity inrou_rollover_ replay_rollover_ atomic_inrou_upgrade \
        service_upgrade_restores_admission_time model_weight_consumption_restores \
        rollback_soracloud_model_weight_updates soracloud_uploaded_model_finalize_uses wallet_approval_rechecks_rebound \
        record_agent_autonomy_execution_is_exactly_once_and_audited inrou_heartbeat_skips inrou_routing_index"
  run_step "ordered writes and exact revision ingress" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_torii --lib --features app_api,telemetry -- \
        soracloud_public_ordered_mailbox soracloud_public_split_app hosted_http_ \
        hosted_http_readiness_and_ingress_ignore_delayed_health_after_rollback control_plane_snapshot_"
  run_step "private preseed protocol and durable admission" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p sorafs_manifest -p sorafs_node --lib -- operator_preseed"
  run_step "offline bootstrap and helper verification" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p sorafs_node --bin sorafs-node --test pin_workflows -- preseed"
  run_step "CLI and SoraFS preseed interoperability" \
    "python3 scripts/ci/run_soracloud_test_gate.py --preseed-interop"
  run_step "rolling publication and readiness" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_cli_lib --lib -- availability_tests \
        availability_projects_competing_leases app_preseed_counts_all_inrou_slots inrou_lease_projection \
        rolling_preseed live_store_pins inrou_preseed_drop_cleanup_is_bounded \
        inrou_preseed_cleanup_kills_descendant_after_group_leader_exit generated_inrou_terms \
        wait_ignores_previous_healthy wait_has_a_finite_deadline inrou_upgrade_budget inrou_readiness \
        app_release_runs_build_and_then_deploys_split_app"
  run_step "worker custody, lease disks and terminal usage" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p irohad_lib --lib -- live_preseed inrou_v1_hosted_capacity \
        inrou_lease_storage_refuses_to_shadow_revision_private_disks \
        build_inrou_user_data_never_formats_existing_portable_block_mounts \
        build_inrou_user_data_projects_isolated_portable_block_mounts operator_preseed_guest_artifact \
        shutdown_unpublishes_local_plans reconcile_task_ends_only_after shutdown_budget_covers \
        ensure_inrou_portable_root_disk_is_a_standalone_authenticated_copy \
        inrou_host_command_capture_caps_output_and_enforces_deadline inrou_handoff_ reporter_target_epoch_ \
        inrou_unmarked_lease_disks inrou_lease_disk_format_requires_this_boot portable_vm_qemu_args_attach_seed \
        ensure_inrou_portable_lease_disks inrou_failed_preflight inrou_lease_disk_binding \
        hosted_http_readiness_requires_guest inrou_bridge_caps_unconfirmed inrou_bridge_splits_remaining \
        inrou_restart_reserves_uncommitted inrou_hosts_at_different_committed_heights inrou_slot_waits_for_a_foreign \
        inrou_placement_reconcile_accepts_inactive inrou_stale_application_preseed startup_retry_without_hosting \
        fenced_inrou_restart submit_http_service_runtime_state_retries durable_inrou_egress"
  run_step "guest start, fault isolation and startup custody" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p irohad_lib --lib -- \
        a_booting_guest_is_probed a_booting_guest_ends_with a_guest_that_never_gets_ready \
        a_guest_whose_disks_fail a_guest_that_loses_its_bridge a_guest_that_stops_answering \
        a_guest_that_cannot_be_proven_dead a_failed_launch_whose_end_is_unproven a_failed_launch_waits_longer \
        a_failed_service_stops_but_keeps a_lost_local_counter_fails_only a_contradictory_ledger_row_fails_only \
        a_contradictory_usage_counter_fails_only an_unreadable_egress_record a_replaced_program_file \
        a_shutdown_ends_the_preparation a_shutdown_stops_an_extraction unproven_startup_custody_reports \
        a_validator_starts_while_an_earlier_guest a_custody_check_has_the_manager \
        the_reconcile_task_checks_unproven_custody inrou_validator_preflight_fences \
        every_lease_of_the_ledger_counts_once"
  run_step "metered egress and storage of ended leases" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p irohad_lib --lib -- \
        an_inrou_window_is_spent a_probe_that_loses_its_metering a_terminal_report_waits small_inrou_responses \
        a_descriptor_on_a_filesystem a_guest_needs_free_space inrou_storage::"
  run_step "orphaned worker custody and reclaim" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p iroha_inrou_owner --lib -- \
        slot:: command:: custody:: workers:: firewall:: reclaim::"
  if [ "$HOST_OS" = Linux ]; then
    run_step "Linux worker launch and network isolation" \
      "python3 scripts/ci/run_soracloud_test_gate.py -p irohad_lib --lib -- \
        inrou_stock_self_exec_custody_predicate_is_exact inrou_external_test_wrapper_cannot_arm_stock_self_exec \
        bubblewrap_surface_unshares_every_mandatory_namespace private_network_table_accepts_only_loopback \
        launch_barrier_refuses_release_before_child_spawn anonymous_launch_barrier_requires_exact_gate_and_ack_tokens \
        inrou_owner_firewall_setup_drains_preexisting_public_connections"
  else
    skip_step "Linux worker launch and network isolation" "These component tests compile only on Linux."
  fi
}

run_guest_gate() {
  local label="stock-daemon guest qualification"
  if [ "$SKIP_GUEST" -eq 1 ]; then
    block_step "$label" "--skip-guest-qualification was set; full production readiness requires real guests started by a stock daemon."
    return
  fi
  if [ "$HOST_OS" != Linux ]; then
    block_step "$label" "Real guests need a root Linux/KVM x86_64 host. No local check replaces them."
    return
  fi
  local assets
  if [ -n "$GUEST_ASSETS_DIR" ]; then
    assets="--guest-assets-dir $(quote_input_path "$GUEST_ASSETS_DIR")"
  else
    assets="--prepare-guest-assets --guest-assets-dir $(quote_input_path "$OUT_DIR/guest-assets")"
  fi
  # The harness must stop four hosting validators, which run in sessions of their own. `exec` makes
  # it the group leader, so that this step waits for it and not for the shell. The time covers its
  # own limits one after another: a start script that still runs (60 s), four validators (100 s
  # each), four owner slots (60 s each) and two listings of the filter rules (30 s each).
  STEP_CLEANUP_SECONDS=900
  run_step "$label" \
    "exec python3 scripts/inrou_guest_qualification.py $assets \
        --evidence $(quote_input_path "$OUT_DIR/inrou-guest-qualification.json")"
  STEP_CLEANUP_SECONDS=10
}

run_integration_load_gates() {
  if [ "$SKIP_INTEGRATION" -eq 1 ]; then
    block_step "multi-peer soracloud integration load" "--skip-integration was set; full/load readiness requires live multi-peer Soracloud gates."
    return
  fi
  run_step "multi-peer soracloud status control plane" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p integration_tests --test core_api -- iroha_cli::soracloud_status_uses_live_torii_control_plane"
  run_step "multi-peer soracloud mutation rollout" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p integration_tests --test core_api -- iroha_cli::soracloud_mutations_use_live_torii_control_plane"
  run_step "multi-peer soracloud training model lifecycle" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p integration_tests --test core_api -- \
        iroha_cli::soracloud_training_and_model_weight_lifecycle_use_live_torii_control_plane"
  run_step "multi-peer soracloud hf shared lease proration" \
    "python3 scripts/ci/run_soracloud_test_gate.py -p integration_tests --test core_api -- \
        iroha_cli::soracloud_hf_shared_lease_prorates_refunds_across_multiple_accounts"
}

run_observability_gate() {
  run_step "SoraCloud alert rules" \
    "/bin/bash scripts/check_prometheus_rules.sh --test dashboards/alerts/tests/soracloud_rules.test.yml"
  local label="deployment is observed"
  if [ -z "$PROMETHEUS_URL" ]; then
    block_step "$label" "No --prometheus-url was provided; public rollout readiness requires a Prometheus server that scrapes every SoraCloud node and evaluates dashboards/alerts/soracloud_rules.yml."
    return
  fi
  run_step "$label" \
    "python3 scripts/ci/check_soracloud_observability.py --prometheus-url $(printf '%q' "$PROMETHEUS_URL") \
        --job $(printf '%q' "$PROMETHEUS_JOB") --out $(quote_input_path "$OUT_DIR/observability.json")"
}

finish_report() {
  if [ "$PROFILE" = full ]; then
    SCOPE_NOTE="A public Taira cutover needs its own evidence; this local runner does not execute or satisfy it."
  else
    SCOPE_NOTE="Real guests on a Linux/KVM host and a public Taira cutover need their own evidence; this profile does not execute or satisfy them."
  fi

  {
    printf "## Summary\n\n"
    if [ "$INTERRUPTED" -ne 0 ]; then
      printf "The runner was stopped before profile \`%s\` was complete. It proves nothing.\n" "$PROFILE"
    elif [ "$FAILED" -eq 0 ] && [ "$BLOCKED" -eq 0 ]; then
      printf "Local Soracloud/Inrou readiness profile \`%s\` passed.\n" "$PROFILE"
    elif [ "$FAILED" -eq 0 ]; then
      printf "All runnable Soracloud readiness gates passed for profile \`%s\`, but production readiness is blocked by missing required gates.\n" "$PROFILE"
    else
      printf "One or more Soracloud production readiness gates failed for profile \`%s\`. Inspect the logs above.\n" "$PROFILE"
    fi
    printf "\n%s\n" "$SCOPE_NOTE"
    if [ "$BLOCKED" -ne 0 ]; then
      printf "\n### Open Blockers\n\n"
      for blocker in "${OPEN_BLOCKERS[@]}"; do
        printf -- "- %s\n" "$blocker"
      done
    fi
    if [ "${#SKIPPED_STEPS[@]}" -ne 0 ]; then
      printf "\n### Skipped Steps\n\n"
      for skipped in "${SKIPPED_STEPS[@]}"; do
        printf -- "- %s\n" "$skipped"
      done
    fi
    printf "\n- TSV: \`%s\`\n" "$TSV"
  } >> "$REPORT" || exit 1

  printf 'Soracloud readiness report: %s\n' "$REPORT"
  printf 'Soracloud readiness TSV: %s\n' "$TSV"

  [ "$INTERRUPTED" -eq 0 ] || exit "$INTERRUPTED"
  if [ "$FAILED" -ne 0 ] || [ "$BLOCKED" -ne 0 ]; then
    exit 1
  fi
  exit 0
}

run_focused_gates

case "$PROFILE" in
  focused)
    ;;
  full)
    run_guest_gate
    run_integration_load_gates
    run_observability_gate
    ;;
  load)
    run_integration_load_gates
    run_observability_gate
    ;;
esac

finish_report
