#!/usr/bin/env bash
# Capture the programs Cargo selected, run the last-row test, and join its transcript to Lean.
set -euo pipefail
root=$(pwd -P)
# A retry of just the proof job consumes the receipt from the successful producer attempt.
attempt=$GITHUB_RUN_ATTEMPT
if [[ $1 == prove ]]; then attempt=${RS16_TEST_ATTEMPT:?missing producer attempt}; fi
name="sumeragi-last-row-$GITHUB_RUN_ID-$attempt"
receipt="$root/artifacts/$name"
programs="$RUNNER_TEMP/$name"
selector=rs16_last_row::observer_recovers_on_the_last_required_signed_row

check_source() {
  local head changes
  head=$(git rev-parse --verify HEAD)
  changes=$(git status --porcelain --untracked-files=normal)
  if [[ $head != "$GITHUB_SHA" || -n $changes ]]; then
    echo "Expected a clean checkout of $GITHUB_SHA for the signed-row evidence" >&2
    return 1
  fi
}

pin_program() {
  local stream=$1 target=$2 kind=$3 package=$4 source=$5 executable
  jq -esc --arg name "$target" --arg kind "$kind" --arg manifest "$root/$package/Cargo.toml" \
    --arg src "$root/$package/$source" '
      if .[-1] != {"reason": "build-finished", "success": true} then error("incomplete Cargo build") end
      | map(select(.reason == "compiler-artifact" and .manifest_path == $manifest and
          .target.name == $name and .target.kind == [$kind] and .target.src_path == $src and
          .profile.test == ($kind == "test") and (.executable | type) == "string" and
          (.executable as $exe | .filenames | index($exe) != null)))
      | if length == 1 then .[0] else error("expected exactly one Cargo artifact for " + $name) end
    ' "$stream" > "$receipt/$target.cargo.json"
  executable=$(jq -er '.executable' "$receipt/$target.cargo.json")
  install -m 0555 "$executable" "$programs/$target"
}

input_hashes() {
  (cd "$receipt" && sha256sum commit.txt binaries.sha256 iroha3d.cargo.json iroha.cargo.json \
    sumeragi.cargo.json discovery.txt libtest.log)
}

# Each invocation owns a single network and a separate discovery and execution transcript.
# Use explicit error returns so a failed size doesn't suppress later diagnostics.
run_case() {
  local kind=$1 n=$2 test_name=$3 discovery=$4 log=$5
  local f=$(((n - 1) / 3)) flags=(--exact)
  if ((n > 4)); then flags+=(--ignored); fi
  export IROHA_RS16_QUALIFICATION_COMMITTEE="$n"
  (cd integration_tests && "$programs/sumeragi" "$test_name" "${flags[@]}" \
    --list --format terse --color never) > "$discovery" || return 1
  printf '%s: test\n' "$test_name" | diff -u - "$discovery" || return 1
  (cd integration_tests && "$programs/sumeragi" "$test_name" "${flags[@]}" \
    --format pretty --color never --test-threads=1 --show-output) 2>&1 | tee "$log" || return 1
  # Concurrent worker logs can interrupt libtest's live status line. Its captured output,
  # successful test list and summary must agree with the ordered daemon observations.
  awk -v test_name="$test_name" -v kind="$kind" -v n="$n" -v f="$f" '
    $0 == "---- " test_name " stdout ----" { if (phase != 0) bad = 1; phase = 1 }
    /^RS16_LAST_ROW certified / {
      if (kind != "hold" || phase != 1 || $3 != "committee=" n) bad = 1
      phase = 2
    }
    /^RS16_LAST_ROW held / { if (phase != 2) bad = 1; phase = 3 }
    /^RS16_LAST_ROW recovered / { if (phase != 3) bad = 1; phase = 4 }
    /^RS16_VOTER_LOSS / {
      if (kind != "loss" || phase != 1 || $0 != "RS16_VOTER_LOSS committee=" n " stopped=" f " exact_signers=" (n-f) " height=2") bad = 1
      phase = 4
    }
    /^RS16_TRANSPORT_HOLD_CLEAN_EXITS/ {
      if (phase != 4 || $0 != "RS16_TRANSPORT_HOLD_CLEAN_EXITS " (n + (kind == "hold" ? 2 : f))) bad = 1
      phase = 5
    }
    $0 == "    " test_name { if (phase != 5) bad = 1; phase = 6 }
    /^test result:/ {
      if (phase != 6 || !/^test result: ok\. 1 passed; 0 failed; 0 ignored;/) bad = 1
      phase = 7
    }
    END { exit (bad || phase != 7) }
  ' "$log"
}

check_source
case "$1" in
  build-daemons)
    mkdir -p "$root/artifacts"
    mkdir -m 0700 "$receipt" "$programs"
    git rev-parse --verify HEAD > "$receipt/commit.txt"
    cargo build --locked --release -p irohad --bin iroha3d -p iroha_cli --bin iroha \
      --message-format=json-render-diagnostics > "$programs/release.jsonl"
    pin_program "$programs/release.jsonl" iroha3d bin crates/irohad/bins src/bin/iroha3d.rs
    pin_program "$programs/release.jsonl" iroha bin crates/iroha_cli/bins src/bin/iroha.rs
    (cd "$programs" && sha256sum iroha3d iroha) > "$receipt/binaries.sha256"
    ;;
  run)
    test "$(cat "$receipt/commit.txt")" = "$GITHUB_SHA"
    cargo test --locked -p integration_tests --test sumeragi --no-run \
      --message-format=json-render-diagnostics > "$programs/harness.jsonl"
    pin_program "$programs/harness.jsonl" sumeragi test integration_tests tests/sumeragi.rs
    (cd "$programs" && sha256sum sumeragi) >> "$receipt/binaries.sha256"
    (cd "$programs" && sha256sum --check "$receipt/binaries.sha256")
    export TEST_NETWORK_BIN_IROHAD="$programs/iroha3d" TEST_NETWORK_BIN_IROHA="$programs/iroha"
    run_case hold 4 "$selector" "$receipt/discovery.txt" "$receipt/libtest.log"
    (cd "$programs" && sha256sum --check "$receipt/binaries.sha256")
    input_hashes > "$receipt/inputs.sha256"
    ;;
  committees)
    input_hashes | diff -u "$receipt/inputs.sha256" -
    test "$(cat "$receipt/commit.txt")" = "$GITHUB_SHA"
    (cd "$programs" && sha256sum --check "$receipt/binaries.sha256")
    export TEST_NETWORK_BIN_IROHAD="$programs/iroha3d" TEST_NETWORK_BIN_IROHA="$programs/iroha"
    matrix="$receipt/committees"
    mkdir -m 0700 "$matrix"
    failed=0
    for ((n = 4; n <= 31; n += 3)); do
      loss=rs16_validator_loss::production_committee_recovers_signed_rows_after_exact_quorum_finality
      if ((n == 4)); then
        # The four-validator hold is already bound to the original Lean input above.
        loss=rs16_validator_loss::four_voters_recover_signed_rows_after_exact_quorum_finality
      else
        run_case hold "$n" rs16_last_row::production_committee_recovers_on_the_last_required_signed_row \
          "$matrix/hold-$n.txt" "$matrix/hold-$n.log" || failed=1
      fi
      run_case loss "$n" "$loss" "$matrix/loss-$n.txt" "$matrix/loss-$n.log" || failed=1
    done
    (cd "$programs" && sha256sum --check "$receipt/binaries.sha256")
    test "$failed" = 0
    (cd "$matrix" && sha256sum *.txt *.log) > "$receipt/committees.sha256"
    ;;
  prove)
    input_hashes | diff -u "$receipt/inputs.sha256" -
    test "$(cat "$receipt/commit.txt")" = "$GITHUB_SHA"
    (
      set -x
      lean --version
      (cd formal/lean && lake build Sumeragi.Availability && lake env leanchecker Sumeragi.Availability)
      python3 -B scripts/formal/sumeragi_contract.py --check-availability
      for rules in availability weight workspace encoder return scalar avx2 neon kernel field driver; do
        python3 -B "scripts/formal/sumeragi_${rules}_refinement.py" --check
      done
      python3 -B scripts/formal/sumeragi_daemon_replay.py --transcript "$receipt/libtest.log"
    ) 2>&1 | tee "$receipt/proof.log"
    ;;
  *) echo "usage: $0 {build-daemons|run|committees|prove}" >&2; exit 2 ;;
esac
check_source
