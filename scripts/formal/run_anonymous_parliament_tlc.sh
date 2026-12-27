#!/usr/bin/env bash
# Check only the anonymous family. Retain the exact models and TLC traces outside the tree.
set -euo pipefail
umask 077
root="$(cd "$(dirname "$0")/../.." && pwd -P)"
source "$root/scripts/formal/tlc_result_contract.sh"
jar="${TLA2TOOLS_JAR:?Set TLA2TOOLS_JAR to the absolute path of TLA2Tools 1.7.4}"
java="${JAVA_BIN:-java}"
expected=936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88
model=AnonymousParliamentV1

if [[ $jar != /* || ! -f $jar || -L $jar ]]; then
    echo 'Expected an absolute path to a regular TLA2Tools jar' >&2
    exit 2
fi
work="$(mktemp -d "${TMPDIR:-/tmp}/anonymous-parliament.XXXXXXXX")"
echo "TLC evidence in $work"
cd "$work"
cp "$jar" tla2tools.jar
python3 - "$expected" <<'PY'
import hashlib
from pathlib import Path
import sys

actual = hashlib.sha256(Path("tla2tools.jar").read_bytes()).hexdigest()
if actual != sys.argv[1]:
    raise SystemExit("TLA2Tools 1.7.4 checksum mismatch")
Path("tool.sha256").write_text(f"{actual}  tla2tools.jar\n")
PY
mkdir original
cp "$root/formal/sora_parliament/$model."{cfg,tla} original/
git -C "$root" rev-parse HEAD > source-commit

run_tlc() {
    local label="$1" expected_violation="$2" rc=0 log="$1/tlc.log"
    (cd "$label" && "$java" -Xmx320m -XX:ActiveProcessorCount=2 -XX:+UseParallelGC \
        -cp ../tla2tools.jar tlc2.TLC -workers 1 -fp 0 -seed 1 \
        -config "$model.cfg" "$model.tla") > "$log" 2>&1 || rc=$?
    echo "$rc" > "$label/tlc.exit"
    tlc_assert_exact_line "$label" "$log" "TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)"
    if [[ $label == original ]]; then
        tlc_assert_fixed_success "$label" "$log" "$rc"
        grep -E ', 0 states left on queue\.$' "$log"
    elif [[ $expected_violation == FrozenBoard ]]; then
        tlc_assert_action_property_violation "$label" "$log" "$rc" \
            "Error: Action property $expected_violation is violated."
    else
        [[ $rc == 12 ]] || tlc_contract_fail "$label" "$log" "Expected an invariant violation"
        tlc_assert_nonzero_state_space "$label" "$log"
        tlc_assert_exact_line "$label" "$log" "Error: Invariant $expected_violation is violated."
        tlc_assert_exact_line "$label" "$log" "$TLC_VIOLATION_BEHAVIOR_MARKER"
        [[ $(grep -Ec "$TLC_FAILURE_DIAGNOSTIC_PATTERN" "$log") == 2 ]] ||
            tlc_contract_fail "$label" "$log" "Unexpected additional diagnostics"
        tlc_assert_terminal "$label" "$log"
    fi
    echo "$label passed $expected_violation"
}

mutate() {
    local label="$1" invariant="$2"
    mkdir "$label"
    cp "original/$model.cfg" "$label/"
    python3 - "$model.tla" "$label" "$3" "$4" <<'PY'
from pathlib import Path
import sys

name, label, before, after = sys.argv[1:]
source = Path("original", name).read_text()
if before == after or source.count(before) != 1:
    raise SystemExit(f"{label} must change exactly one model expression")
Path(label, name).write_text(source.replace(before, after))
PY
    run_tlc "$label" "$invariant"
}

run_tlc original "bounded exploration"
mutate impersonation RegistrationBound 'actor = i' '(actor = i \/ s.reg # {})'
mutate shared_key RegistrationBound 'key \notin Keys(s.reg)' 'TRUE'
mutate two_seats RegistrationBound 'Cardinality(chosen) < 3' 'Cardinality(chosen) < 2'
mutate unseated RegistrationBound 'THEN reg \ {Pair(4)}' 'THEN reg'
mutate invalid_proof PublicCorpus 'scope = Scope /\ verified' 'scope = Scope'
mutate wrong_body PublicCorpus 'scope = Scope /\ verified' 'verified'
mutate duplicate PublicCorpus 'n \notin s.used' 'TRUE'
mutate stale_open SuccessorClock '!.deadline = at+2' '!.deadline = s.opened+2'
mutate late_ballot SuccessorClock 's.now < s.deadline' 's.now <= s.deadline'
mutate move_open FrozenBoard '!.now = s.deadline]' '!.now = s.deadline, !.opened = 0]'
mutate low_turnout DecisionSafety 'Len(corpus) < Later(3,q)' 'Len(corpus) < q'
mutate emergency DecisionSafety '~emergency \/ a >= q' 'TRUE'
mutate overlap AtomicConfirmation 'fresh == eligible \ Seats(s.seal)' 'fresh == ((eligible \ Seats(s.seal)) \ {22}) \cup {1}'
mutate oversized AtomicConfirmation '\/ ~fits \/ ~redrawLeft' '\/ ~redrawLeft'
mutate testing_effect DecisionSafety 's.phase = "Certified" /\ s.profile # "Testing"' 's.phase = "Certified"'
mutate leaked_effect DecisionSafety '!.effect = sameHead /\ applied' '!.effect = sameHead'
mutate free_redraw Lineage '!.spent = @+1, !.pulse' '!.spent = @, !.pulse'
mutate absent_pulse ExactPulse 's.pulse = Current' 'TRUE'
mutate split_root FindingSafety 'IF \E r \in {1,2} : Support(r) >= Quorum(3)' 'IF \E r \in {1,2} : Support(r) >= 1'
mutate uncharged PassBudget '!.left = @-Costs[i]' '!.left = @'
mutate missing_panel PauseSafety 'IF s.pulse THEN 2 ELSE @' '2'
mutate late_lift PauseSafety 'Before(s.hold,s.policy)' 'Before(s.hold,s.confirmation)'
cmp "original/$model.tla" "$root/formal/sora_parliament/$model.tla"
cmp "original/$model.cfg" "$root/formal/sora_parliament/$model.cfg"
