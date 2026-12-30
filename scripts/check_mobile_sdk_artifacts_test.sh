#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/.." && pwd -P)"
CHECK_SCRIPT="$SCRIPT_DIR/check_mobile_sdk_artifacts.sh"
HEADER_GATE="$ROOT_DIR/ci/check_connect_norito_bridge_header.sh"

fail() {
  printf '[mobile-sdk-artifacts-test] ERROR: %s\n' "$*" >&2
  exit 1
}

# setup-python may install outside the system paths. The fixtures must use
# the same isolated interpreter as the checker, including on hosted Linux.
override="${MOBILE_SDK_PYTHON_BINARY:-}"
if [[ -n "$override" ]]; then
  [[ "$override" == /* && -f "$override" && ! -L "$override" && -x "$override" ]] \
    || fail "MOBILE_SDK_PYTHON_BINARY must be an absolute canonical regular executable"
  candidates=("$override")
else
  candidates=(
    /opt/homebrew/bin/python3.12
    /opt/homebrew/opt/python@3.12/bin/python3.12
    /usr/local/bin/python3.12
    /usr/local/opt/python@3.12/bin/python3.12
    /usr/bin/python3.12
    /usr/bin/python3
  )
fi

TEST_PYTHON_BINARY=""
for candidate in "${candidates[@]}"; do
  [[ -f "$candidate" && -x "$candidate" ]] || continue
  if canonical="$(env -i PATH=/usr/bin:/bin HOME=/tmp TMPDIR=/tmp \
    "$candidate" -I -S -B -c '
import pathlib, sys
if sys.version_info[:2] != (3, 12) or not sys.flags.isolated:
    raise SystemExit(1)
print(pathlib.Path(sys.executable).resolve(strict=True))
' 2>/dev/null)"; then
    [[ "$canonical" == /* && -f "$canonical" && ! -L "$canonical" && -x "$canonical" ]] || continue
    [[ -z "$override" || "$override" == "$canonical" ]] \
      || fail "MOBILE_SDK_PYTHON_BINARY must already name its canonical executable"
    TEST_PYTHON_BINARY="$canonical"
    break
  fi
done
[[ -n "$TEST_PYTHON_BINARY" ]] || fail "pinned Python 3.12 is required (MOBILE_SDK_PYTHON_BINARY)"
export MOBILE_SDK_PYTHON_BINARY="$TEST_PYTHON_BINARY"

TEST_RUSTUP_BINARY="$(command -v rustup)" || fail "rustup is required"
TEST_RUSTUP_BINARY="$("$TEST_PYTHON_BINARY" -I -S -B -c \
  'import pathlib,sys; print(pathlib.Path(sys.argv[1]).resolve(strict=True))' \
  "$TEST_RUSTUP_BINARY")" || fail "rustup must resolve to a canonical executable"
[[ "$TEST_RUSTUP_BINARY" == /* && -f "$TEST_RUSTUP_BINARY" \
  && ! -L "$TEST_RUSTUP_BINARY" && -x "$TEST_RUSTUP_BINARY" ]] \
  || fail "rustup must be an absolute canonical non-symbolic executable"
export MOBILE_SDK_RUSTUP_BINARY="$TEST_RUSTUP_BINARY"

[[ -x "$CHECK_SCRIPT" ]] || fail "artifact checker is not executable"
[[ -x "$HEADER_GATE" ]] || fail "bridge-header gate is not executable"
bash -n "$CHECK_SCRIPT"
"$CHECK_SCRIPT" --help >/dev/null

# The sole current wallet ABI is required exactly; all other KAGEMUSHA exports
# remain refused by namespace, including previously unseen retired names.
if grep -Eq 'Java_org_hyperledger_iroha_sdk_offline_(probe_|wallet_)?Kagemusha[A-Za-z0-9_]*_native' "$CHECK_SCRIPT"; then
  fail "artifact checker must not enumerate retired KAGEMUSHA JNI exports"
fi
[[ "$(grep -Fc -- 'index(symbol, "connect_norito_kagemusha_") == 1 && !(symbol in current_c)' "$CHECK_SCRIPT")" == "1" ]] \
  || fail "artifact checker must reject the retired KAGEMUSHA C namespace exactly once"

wallet_symbols=(
  connect_norito_kagemusha_wallet_revision_v1
  connect_norito_kagemusha_spartan_install_v1
  connect_norito_kagemusha_spartan_begin_account_with_account_key_v1
  connect_norito_kagemusha_spartan_authorize_account_with_account_key_v1
  connect_norito_kagemusha_spartan_prepare_v1
  connect_norito_kagemusha_spartan_credit_status_v1
  connect_norito_kagemusha_spartan_epoch_v1
  connect_norito_kagemusha_spartan_activation_settlement_v1
  connect_norito_kagemusha_spartan_prepare_ledger_load_v1
  connect_norito_kagemusha_spartan_unload_settlement_v1
  connect_norito_kagemusha_spartan_issue_open_request_v1
  connect_norito_kagemusha_spartan_install_blacklist_v1
  connect_norito_kagemusha_spartan_confirm_v1
  connect_norito_kagemusha_spartan_time_v1
  connect_norito_kagemusha_spartan_execute_v1
  connect_norito_kagemusha_spartan_output_v1
  connect_norito_kagemusha_spartan_verify_payment_v1
  connect_norito_kagemusha_spartan_discard_v1
  connect_norito_kagemusha_wallet_open_begin_with_account_key_v1
  connect_norito_kagemusha_wallet_open_finish_with_account_key_v1
  connect_norito_kagemusha_wallet_open_cancel_v1
  connect_norito_kagemusha_wallet_close_v1
  connect_norito_kagemusha_wallet_activity_v1
  connect_norito_kagemusha_wallet_setup_v1
  connect_norito_kagemusha_wallet_enrollment_with_account_key_v1
  connect_norito_kagemusha_wallet_enrollment_refusal_v1
  connect_norito_kagemusha_wallet_execute_v1
  connect_norito_kagemusha_wallet_load_original_validate_v1
  connect_norito_kagemusha_wallet_request_status_v1
  connect_norito_kagemusha_wallet_retry_v1
  connect_norito_kagemusha_wallet_resume_v1
  connect_norito_kagemusha_wallet_fold_v1
  connect_norito_kagemusha_wallet_credit_status_v1
  connect_norito_kagemusha_wallet_snapshot_v1
  connect_norito_kagemusha_wallet_review_v1
  connect_norito_kagemusha_wallet_execute_reviewed_v1
  connect_norito_kagemusha_wallet_suffix_unload_status_v1
  connect_norito_kagemusha_wallet_suffix_unload_prepare_v1
  connect_norito_kagemusha_wallet_suffix_unload_resume_v1
  connect_norito_kagemusha_wallet_suffix_unload_execute_reviewed_v1
  connect_norito_kagemusha_wallet_suffix_unload_instruction_v1
  connect_norito_kagemusha_wallet_suffix_unload_attempt_outcome_v1
  connect_norito_kagemusha_wallet_suffix_unload_ingest_finality_v1
  connect_norito_kagemusha_wallet_suffix_unload_signed_wire_v1
  connect_norito_kagemusha_wallet_discard_review_v1
  connect_norito_kagemusha_wallet_installation_begin_v1
  connect_norito_kagemusha_wallet_installation_register_v1
  connect_norito_kagemusha_wallet_installation_close_v1
  connect_norito_kagemusha_wallet_registration_source_relocate_v1
)
for method in revision register registration_frame disclosure vote finish cancel close; do
  wallet_symbols+=("connect_norito_parliament_wallet_${method}_v1")
done
wallet_jni_symbols=()
for method in revision register registrationFrame disclosure vote finish cancel close; do
  wallet_jni_symbols+=("Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_${method}")
done
for method in proof_revision blinding_generate verifying_key_hashes derive prove verify \
  media_key_id voucher_key voucher_digest voucher_sign voucher_verify; do
  wallet_symbols+=("connect_norito_kaigi_${method}_v1")
done
for method in revision generateBlinding verifyingKeyHashes derive prove verify \
  mediaKeyId voucherPublicKey voucherDigest signVoucher verifyVoucher; do
  wallet_jni_symbols+=("Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_${method}")
done
for method in install installBlacklist creditStatus epoch activationSettlement unloadSettlement issueOpenRequest beginAccountWithAccountKey__J_3B_3B_3B_3B_3B authorizeAccountWithAccountKey__J_3B_3B prepare preparePq time confirm execute output verifyPayment verifyPqPayment discard; do
  wallet_jni_symbols+=("Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_${method}")
done
layout_jni_symbols=(
  Java_org_hyperledger_iroha_sdk_tx_norito_NativeInstructionLayoutBridge_nativeBridgeAbiVersion
  Java_org_hyperledger_iroha_sdk_tx_norito_NativeInstructionLayoutBridge_nativeTranscodeInstruction
)
for method in revision finalityBounds openBeginWithAccountKey__J_3B_3B_3B_3B_3B openFinishWithAccountKey__J_3B_3B openCancel close beginExchange endExchange activity call setup enrollmentWithAccountKey__JI_3B_3B_3B_3B_3_3B enrollmentRefusal execute snapshot review executeReviewed discardReview suffixUnloadStatus suffixUnloadPrepare suffixUnloadResume executeReviewedSuffixUnload suffixUnloadInstruction suffixUnloadAttemptOutcome suffixUnloadIngestFinality suffixUnloadSignedWire; do
  wallet_jni_symbols+=("Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletNativeV1_${method}")
done
for method in beginInstallation registerInstallation closeInstallation relocateRegistrationSource; do
  wallet_jni_symbols+=("Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletInstalledRuntimeNativeV1_${method}")
done
wallet_jni_symbols+=("Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletObservationNativeV1_observe")
load_original_jni_symbols=(
  Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletLoadOriginalNativeV1_validate
)
retired_auth_jni_symbols=(
  Java_org_hyperledger_iroha_sdk_crypto_keystore_NativeFirstDeviceAuthKeyJniV1_reserve
  Java_org_hyperledger_iroha_sdk_crypto_keystore_NativeFirstDeviceAuthKeyJniV1_restore
)
required_protocol_symbols=(
  connect_norito_decode_signed_transaction_json_v1
  connect_norito_sign_transaction_payload_v1
  connect_norito_transcode_instruction_v1
  connect_norito_private_settlement_auditor_capsule_response_verify_with_request_v1
  "${wallet_symbols[@]}"
)
required_protocol_block="$(sed -n '/^REQUIRED_PROTOCOL_C_SYMBOLS=(/,/^)/p' "$CHECK_SCRIPT")"
for symbol in "${required_protocol_symbols[@]}"; do
  [[ "$(grep -Fc -- "$symbol" <<<"$required_protocol_block")" == "1" ]] \
    || fail "artifact checker must require $symbol exactly once"
done

retired_auditor_capsule_verify_parts=(
  connect_norito_private_settlement_auditor_capsule_response
  verify
  v1
)
retired_symbols=(
  "${retired_auditor_capsule_verify_parts[0]}_${retired_auditor_capsule_verify_parts[1]}_${retired_auditor_capsule_verify_parts[2]}"
)
grep -Fq -- "RETIRED_KAGEMUSHA_C_PREFIX" "$CHECK_SCRIPT" \
  || fail "artifact checker does not reject the retired KAGEMUSHA C namespace"
required_block="$(sed -n '/^REQUIRED_PROTOCOL_C_SYMBOLS=(/,/^)/p' "$CHECK_SCRIPT")"
for symbol in "${retired_symbols[@]}"; do
  if grep -Fq -- "$symbol" <<<"$required_block"; then
    fail "artifact checker still requires retired symbol $symbol"
  fi
  if grep -Fq -- "$symbol" "$CHECK_SCRIPT"; then
    fail "artifact checker must construct retired symbols without publishing them literally"
  fi
done
grep -Fq -- 'RETIRED_AUDITOR_CAPSULE_VERIFY_PARTS' "$CHECK_SCRIPT" \
  || fail "artifact checker does not retain the retired auditor-capsule symbol guard"
grep -Fq -- '--verify-repository-provenance' "$CHECK_SCRIPT" \
  || fail "artifact checker does not require repository provenance verification"

# Exercise the actual Android binary-symbol gate against synthetic nm inventories.
# The gate source is extracted verbatim; a fake nm prints the fixture file it is
# given. Apple slices are not checked here: since 64c916d716 the checker passes
# --inspect-native-exports to validate_norito_bridge_xcframework.py, whose own
# tests cover each Mach-O architecture.
symbol_gate_dir="$(mktemp -d "${TMPDIR:-/tmp}/mobile-sdk-symbol-gate.XXXXXX")"
trap 'rm -rf "$symbol_gate_dir"' EXIT
{
  sed -n '/^REQUIRED_PROTOCOL_C_SYMBOLS=(/,/^RETIRED_KAGEMUSHA_C_PREFIX=/p' "$CHECK_SCRIPT"
  sed -n '/^check_android_binary_symbols() {/,/^}/p' "$CHECK_SCRIPT"
} >"$symbol_gate_dir/gate.sh"
grep -Fq 'check_android_binary_symbols() {' "$symbol_gate_dir/gate.sh" \
  || fail "artifact checker binary-symbol gate could not be extracted"
printf '#!/usr/bin/env bash\ncat "${!#}"\n' >"$symbol_gate_dir/nm"
chmod 0755 "$symbol_gate_dir/nm"
required_fixture_symbols=()
while IFS= read -r symbol; do
  required_fixture_symbols+=("$symbol")
done < <(bash -c 'source "$1"; printf "%s\n" "${REQUIRED_PROTOCOL_C_SYMBOLS[@]}"' gate "$symbol_gate_dir/gate.sh")
[[ "${#required_fixture_symbols[@]}" -gt 0 ]] || fail "required protocol symbols could not be read"
required_jni_fixture_symbols=("${layout_jni_symbols[@]}" "${wallet_jni_symbols[@]}" "${load_original_jni_symbols[@]}")
while IFS= read -r symbol; do
  required_jni_fixture_symbols+=("$symbol")
done < <(bash -c 'source "$1"; printf "%s\n" "${REQUIRED_PRIVACY_JNI_SYMBOLS[@]}"' gate "$symbol_gate_dir/gate.sh")
retired_offline_prefix="$(bash -c 'source "$1"; printf "%s" "$RETIRED_KAGEMUSHA_C_PREFIX"' gate "$symbol_gate_dir/gate.sh")"
[[ "$retired_offline_prefix" == connect_norito_*_ ]] || fail "retired offline prefix could not be read"

# Runs the gate on the required inventory plus the given extra exports. The
# gate prints each finding on stderr, so the output captured here includes it.
run_symbol_gate() {
  {
    printf '%s\n' "${required_fixture_symbols[@]}"
    printf '%s\n' "${required_jni_fixture_symbols[@]}"
    if [[ "$#" -gt 0 ]]; then
      printf '%s\n' "$@"
    fi
  } >"$symbol_gate_dir/binary"
  PATH="$symbol_gate_dir:$PATH" bash -c '
    set -euo pipefail
    FAILURES=0
    fail() { printf "%s\n" "$*"; FAILURES=1; }
    source "$1"
    check_android_binary_symbols "$2" fixture
    exit "$FAILURES"
  ' gate "$symbol_gate_dir/gate.sh" "$symbol_gate_dir/binary" 2>&1
}

if ! output="$(run_symbol_gate)"; then
  fail "binary-symbol gate rejected the exact protocol inventory: $output"
fi
# A leading underscore is removed before the C checks, so the Mach-O spellings
# are refused too.
for retired in \
  connect_norito_kagemusha_wallet_install_runtime_v1 \
  Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletInstalledRuntimeNativeV1_installRuntime \
  Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletEnrollmentNativeV1_enroll \
  connect_norito_kagemusha_wallet_sign_v1 \
  connect_norito_kagemusha_wallet_open_v2 \
  Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletNativeV1_sign \
  connect_norito_kagemusha_wallet_v1_validate \
  connect_norito_kagemusha_wallet_unknown_v1 \
  _connect_norito_kagemusha_wallet_commit_v2 \
  _connect_norito_kagemusha_wallet_commit_v1 \
  _connect_norito_kagemusha_core_coordinator_open_v1 \
  "${retired_offline_prefix}payment_validate" \
  "_${retired_offline_prefix}payment_validate" \
  Java_org_hyperledger_iroha_sdk_offline_KagemushaCoreCoordinatorJniV1_nativeOpenV1 \
  Java_org_hyperledger_iroha_sdk_offline_probe_KagemushaTestnetValueCreditJniV1_nativeCreditV1 \
  Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaReserveFinalityJniV1_nativeVerify \
  Java_org_hyperledger_iroha_sdk_offline_probe_Pixel6TestnetDiagnosticSelectionJniV1_nativeCreateV1; do
  if output="$(run_symbol_gate "$retired")"; then
    fail "binary-symbol gate accepted retired export: $retired"
  fi
  grep -Eq 'retired KAGEMUSHA (C|JNI) namespace' <<<"$output" \
    || fail "binary-symbol gate rejected $retired without naming the retired namespace"
done
retired=connect_norito_decode_signed_transaction_json
for spelling in "$retired" "_$retired"; do
  if output="$(run_symbol_gate "$spelling")"; then
    fail "binary-symbol gate accepted retired export: $spelling"
  fi
  grep -Fq "retired protocol symbol $retired" <<<"$output" || fail "missing retired decoder diagnostic"
done
for retired in "${retired_auth_jni_symbols[@]}"; do
  if output="$(run_symbol_gate "$retired")"; then
    fail "binary-symbol gate accepted retired first-device JNI export: $retired"
  fi
  grep -Fq "retired first-device JNI symbol $retired" <<<"$output" \
    || fail "binary-symbol gate rejected $retired without naming the retired first-device export"
done
retired_jni_symbols=()
for ((index = 0; index < 2048; index++)); do
  retired_jni_symbols+=("Java_org_hyperledger_iroha_sdk_offline_wallet_KagemushaWalletNativeV1_unknown${index}")
done
if output="$(run_symbol_gate "${retired_jni_symbols[@]}")"; then
  fail "binary-symbol gate accepted a large retired JNI inventory"
fi
grep -Fq 'retired KAGEMUSHA JNI namespace' <<<"$output" \
  || fail "binary-symbol gate did not identify the large retired JNI inventory"
complete_required_jni_symbols=("${required_jni_fixture_symbols[@]}")
for missing in "${complete_required_jni_symbols[@]}"; do
  required_jni_fixture_symbols=()
  for symbol in "${complete_required_jni_symbols[@]}"; do
    [[ "$symbol" == "$missing" ]] || required_jni_fixture_symbols+=("$symbol")
  done
  if output="$(run_symbol_gate)"; then
    fail "binary-symbol gate accepted missing JNI export $missing"
  fi
  grep -Fq "missing $missing" <<<"$output" \
    || fail "binary-symbol gate did not identify missing JNI export $missing"
done
required_jni_fixture_symbols=("${complete_required_jni_symbols[@]}")
complete_required_symbols=("${required_fixture_symbols[@]}")
required_fixture_symbols=("${complete_required_symbols[@]:1}")
if run_symbol_gate >/dev/null; then
  fail "binary-symbol gate accepted a missing required protocol export"
fi
required_fixture_symbols=("${complete_required_symbols[@]}")
for missing in "${wallet_symbols[@]}"; do
  required_fixture_symbols=()
  for symbol in "${complete_required_symbols[@]}"; do
    [[ "$symbol" == "$missing" ]] || required_fixture_symbols+=("$symbol")
  done
  if output="$(run_symbol_gate)"; then
    fail "binary-symbol gate accepted missing wallet export $missing"
  fi
  grep -Fq "missing $missing" <<<"$output" \
    || fail "binary-symbol gate did not identify missing wallet export $missing"
done
required_fixture_symbols=("${complete_required_symbols[@]}")

if MOBILE_SDK_REQUIRE_ANDROID_OUTPUTS=invalid "$CHECK_SCRIPT" --android-only >/dev/null 2>&1; then
  fail "artifact checker accepted an invalid Android-output policy"
fi

"$HEADER_GATE" --self-test
"$CHECK_SCRIPT" --root "$ROOT_DIR" --android-only
printf '[mobile-sdk-artifacts-test] first-release mobile SDK contract passed\n'
