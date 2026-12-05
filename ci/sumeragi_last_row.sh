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
    # Cargo normally runs the test with the package root as its working directory.
    (cd integration_tests && "$programs/sumeragi" "$selector" --exact --list --format terse --color never) \
      > "$receipt/discovery.txt"
    printf '%s: test\n' "$selector" | diff -u - "$receipt/discovery.txt"
    (cd integration_tests && "$programs/sumeragi" "$selector" --exact --format pretty --color never \
      --test-threads=1 --show-output) 2>&1 | tee "$receipt/libtest.log"
    # Concurrent worker logs can interrupt libtest's live status line.
    test "$(grep -Fxc -- "---- $selector stdout ----" "$receipt/libtest.log")" -eq 1
    test "$(grep -Fxc -- "    $selector" "$receipt/libtest.log")" -eq 1
    test "$(grep -c '^test result:' "$receipt/libtest.log")" -eq 1
    test "$(grep -Ec '^test result: ok\. 1 passed; 0 failed; 0 ignored;' "$receipt/libtest.log")" -eq 1
    for phase in certified held recovered; do
      test "$(grep -c "^RS16_LAST_ROW $phase " "$receipt/libtest.log")" -eq 1
    done
    (cd "$programs" && sha256sum --check "$receipt/binaries.sha256")
    input_hashes > "$receipt/inputs.sha256"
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
  *) echo "usage: $0 {build-daemons|run|prove}" >&2; exit 2 ;;
esac
check_source
