#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail
umask 077

backend=${1:?usage: run.sh rocksdb|postgres|postgres-native BUILD-DIR [reuse|startup|failed-commit|three-of-four|legacy-burrow]}
case $backend in rocksdb|postgres|postgres-native) ;; *) exit 2 ;; esac
build=$(realpath "${2:?missing build directory}")
scenario=${3:-network}
case "$backend/$scenario" in */network|*/reuse|*/three-of-four|postgres/startup|postgres/failed-commit|postgres/legacy-burrow) ;; *) exit 2 ;; esac
for bin in bin/{irohad,iroha-cli} test_bin/upgrade_probe; do test -x "$build/$bin"; done

old=${OLD_IMAGE:-hyperledger/iroha:1.6.0}
here=$(dirname "$(realpath "$0")")
if [[ $scenario == legacy-burrow ]]; then
  old=${OLD_BURROW_IMAGE:-hyperledger/iroha-burrow@sha256:9a2f531d29b043e2df6db33042b3323b4f51654b842442e39f88905cc29fdd81}
fi
runtime=${RUNTIME_IMAGE:-ubuntu:26.04}
postgres=${POSTGRES_IMAGE:-postgres:16}
id=iroha-upgrade-$(cat /proc/sys/kernel/random/uuid)
work=$build/$id
mkdir -m 700 "$work"
echo "Workspace: $work"
net=$id
owned=(--label "iroha.upgrade=$id")
user="$(id -u):$(id -g)"
network_owned=false
writer=

cleanup() {
  local rc=$? cid
  trap - EXIT
  set +e
  if [[ -n $writer ]]; then
    kill "$writer" 2>/dev/null
    wait "$writer" 2>/dev/null
  fi
  for cid in $(docker ps -aq --filter "label=iroha.upgrade=$id"); do
    if (( rc != 0 )); then
      echo "=== $(docker inspect -f '{{.Name}}' "$cid") ===" >&2
      docker logs --tail 10 "$cid" >&2
    fi
    docker rm -fv "$cid" >/dev/null
  done
  if "$network_owned"; then docker network rm "$net" >/dev/null; fi
  rm -rf -- "$work"
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
docker network create --internal "${owned[@]}" "$net" >/dev/null
network_owned=true
base=(--pull=never "${owned[@]}" --network "$net")

dkr() { docker run "${base[@]}" "$@"; }
dkr --rm --name "$id-old-version" --entrypoint irohad "$old" --version
dkr --rm --name "$id-new-version" -v "$build/bin/irohad:/irohad:ro" \
    "$runtime" /irohad --version
docker image inspect -f '{{.Id}}' "$old" "$runtime"
sha256sum "$build/bin/irohad"

mkdir "$work/keys"
if [[ $scenario == legacy-burrow ]]; then
  cp "$here"/../../../example/{admin@test,node0}.{pub,priv} "$work/keys/"
else
  for n in 0 1 2 3; do
    echo "peer$n:$((11001+n))" >> "$work/keys/peers"
  done
  dkr --rm --name "$id-genesis" --user "$user" -w /keys \
      -v "$work/keys:/keys" -v "$build/bin/iroha-cli:/cli:ro" "$runtime" \
      /cli --genesis_block --peers_address=peers --key_path=.
fi
client=$id-client
dkr -d --name "$client" --user "$user" -w /keys -v "$work/keys:/keys:ro" \
    -v "$build/test_bin/upgrade_probe:/probe:ro" "$runtime" sleep infinity >/dev/null

if [[ $backend == postgres* ]]; then
  dkr -d --name "$id-pg" --network-alias pg -e POSTGRES_PASSWORD=fixture \
      "$postgres" -c max_connections=100 >/dev/null
  for ((i=0; i<60; i++)); do
    if docker exec "$id-pg" pg_isready -h 127.0.0.1 -U postgres >/dev/null; then break; fi
    sleep 1
  done
  docker exec "$id-pg" psql -U postgres -Atc 'select version()'
fi

for n in 0 1 2 3; do
  mkdir "$work/p$n"
  jq -n --arg backend "$backend" --argjson n "$n" '{
    torii_port:50051, internal_port:(11001+$n), max_proposal_size:1,
    vote_delay:50, mst_enable:false, mst_expiration_time:1440,
    proposal_creation_timeout:150, stale_stream_max_rounds:2
  } + (if $backend == "postgres" then {block_store_path:"/data/blocks"} else {} end)
    + (if $backend != "rocksdb" then {
    database:{type:"postgres",host:"pg",port:5432,user:"postgres",password:"fixture",
    "working database":("ledger"+($n|tostring)),"maintenance database":"postgres"}
  } else {database:{type:"rocksdb",path:"/data/rocks"}} end)' > "$work/p$n/config"
done

proxy_args=()
peer3_data=$work/p3
start_node() {
  local n=$1 phase=$2 image=$runtime entry=/irohad
  local data="$work/p$n"
  if [[ $n == 3 ]]; then data=$peer3_data; fi
  local -a args=() mounts=(-v "$build/bin/irohad:/irohad:ro")
  case $phase in
    old) image=$old; entry=irohad; mounts=(); args=(--genesis_block=/keys/genesis.block) ;;
    old-store) image=$old; entry=irohad; mounts=() ;;
    replay) if [[ $backend != postgres-native ]]; then args=(--drop_state); fi ;;
    restart) ;;
    *) return 2 ;;
  esac
  local -a alias=(--network-alias "peer$n")
  if (( ${#proxy_args[@]} )); then alias=(); fi
  dkr -d --name "$id-p$n" "${alias[@]}" --network-alias "real$n" \
      --user "$user" -w /data -v "$data:/data" -v "$work/keys:/keys:ro" \
      "${mounts[@]}" "${proxy_args[@]}" --entrypoint "$entry" "$image" \
      --config=/data/config --keypair_name="/keys/node$n" "${args[@]}" "${@:3}" >/dev/null
}
stop_node() {
  docker stop -t 25 "$id-p$1" >/dev/null
  [[ $(docker inspect -f '{{.State.ExitCode}}' "$id-p$1") == 0 ]]
  docker rm -v "$id-p$1" >/dev/null
}
start_standby() {
  local phase=$1 db
  peer3_data="$work/standby_$phase"
  cp -a --reflink=auto "$work/p3" "$peer3_data"
  if [[ $backend == postgres* ]]; then
    db=$(jq -r '.database."working database"' "$work/p3/config")
    docker exec "$id-pg" psql -X -v ON_ERROR_STOP=1 -U postgres \
        -c "CREATE DATABASE standby_$phase TEMPLATE $db" >/dev/null
    jq --arg db "standby_$phase" '.database."working database"=$db' \
        "$work/p3/config" > "$peer3_data/config"
  fi
  start_node 3 "$phase"
}
stop_standby() {
  stop_node 3
  peer3_data=$work/p3
}
probe() { timeout 12 docker exec "$client" /probe "$1" "real$2" 50051 "${@:3}"; }
wait_ready() {
  local n=$1
  for ((i=0; i<90; i++)); do
    [[ $(docker inspect -f '{{.State.Running}}' "$id-p$n") == true ]] || return 1
    if docker exec "$client" bash -c "exec 3<>/dev/tcp/real$n/50051" 2>/dev/null; then return; fi
    sleep 1
  done
  return 1
}
wait_snapshot() {
  local n=$1 end=$((SECONDS + $2)) value
  shift 2
  while (( SECONDS < end )); do
    if value=$(probe snapshot "$n" "$@" 2>"$work/last-error"); then
      echo "$value"; return
    fi
    [[ $(docker inspect -f '{{.State.Running}}' "$id-p$n") == true ]] || break
    sleep 1
  done
  cat "$work/last-error" >&2
  return 1
}
assert_snapshot() {
  local actual
  actual=$(wait_snapshot "$2" "$3" "${@:4}")
  if [[ $actual != "$1" ]]; then
    printf 'peer %s: expected %s, got %s\n' "$2" "$1" "$actual" >&2
    return 1
  fi
}
assert_no_replay() {
  docker logs "$id-p$1" > "$work/reuse-log" 2>&1
  grep -Fq '[Init] => storage' "$work/reuse-log"
  if grep -F 'Applying block: height' "$work/reuse-log"; then
    echo "Expected existing WSV, not a replay" >&2
    return 1
  fi
}

if [[ $scenario == legacy-burrow ]]; then
  source "$here/legacy-burrow/scenario.sh"
  exit 0
fi

for n in 0 1 2 3; do start_node "$n" old; done
for n in 0 1 2 3; do wait_ready "$n"; done
seed=$(probe send 0 1)
initial=$(wait_snapshot 0 90 2 1.00 "$seed")
for n in 1 2 3; do assert_snapshot "$initial" "$n" 90 2 1.00 "$seed"; done
echo "OLD $backend $initial"
for n in 0 1 2 3; do stop_node "$n"; done

if [[ $scenario == network || $scenario == reuse ]]; then
  # Start the candidate directly on a stopped old store. Peer 3's separate
  # old store stays untouched for the rebuild/catch-up phases below.
  start_node 0 restart
  assert_snapshot "$initial" 0 90 2 1.00 "$seed"
  assert_no_replay 0
  echo "REUSE $backend $initial"
  stop_node 0
  if [[ $scenario == reuse ]]; then exit 0; fi
fi

if [[ $backend == postgres-native ]]; then
  # With PG-native blocks, --drop_state would drop the working database
  # *including* its blocks table. Leave the source blocks in place and
  # seed fresh candidate schema/WSV at the original genesis, offline.
  for n in 0 1 2 3; do
    data="$work/p$n"
    jq --arg db "candidate$n" '.database."working database"=$db' \
        "$data/config" > "$data/new-config"
    mv "$data/new-config" "$data/config"
    dkr --rm --name "$id-schema$n" --user "$user" -w /data \
        -v "$data:/data" -v "$work/keys:/keys:ro" \
        -v "$build/bin/irohad:/irohad:ro" "$runtime" /irohad --exit_after_init \
        --config=/data/config --genesis_block=/keys/genesis.block \
        --keypair_name="/keys/node$n" > "$work/schema-log" || { cat "$work/schema-log"; exit 1; }
    docker exec "$id-pg" pg_dump -U postgres -d "ledger$n" -a -t public.blocks > "$work/old-blocks.sql"
    { echo 'TRUNCATE public.blocks;'; cat "$work/old-blocks.sql"; } |
        docker exec -i "$id-pg" psql -X -q -1 -v ON_ERROR_STOP=1 \
            -U postgres -d "candidate$n"
  done
fi

if [[ $scenario == startup ]]; then
  # Withhold the bytes of an otherwise unchanged block file. Once the
  # internal server is bound, the next reader is run() on its main thread,
  # immediately before it can enqueue the first round switch.
  gated_start() {
    local n=$1 phase=$2 callback=$3 block="$work/p$1/blocks/0000000000000002"
    local observed=false read_no i
    mv "$block" "$block.saved"
    mkfifo "$block"
    start_node "$n" "$phase"
    for ((read_no=0; read_no<20; read_no++)); do
      # Start a bounded writer handshake. Roll the pathname to a fresh FIFO
      # before releasing its bytes so two distinct reads cannot coalesce.
      rm -f "$work/open" "$work/release"
      timeout 180 bash -c '
        exec 3>"$1"
        touch "$2/open"
        while [[ ! -e $2/release ]]; do sleep .02; done
        cat "$1.saved" >&3
      ' _ "$block" "$work" &
      writer=$!
      for ((i=0; i<200; i++)); do
        [[ ! -e $work/open ]] || break
        sleep .05
      done
      test -e "$work/open"
      docker logs "$id-p$n" > "$work/startup-log" 2>&1
      if grep -Fq 'Internal server bound on port' "$work/startup-log"; then
        if grep -Fq 'onCollaborationOutcome' "$work/startup-log"; then exit 1; fi
        "$callback" "$n"
        ln "$block.saved" "$block.next"
        observed=true
      else
        mkfifo "$block.next"
      fi
      mv -T "$block.next" "$block"
      touch "$work/release"
      wait "$writer"
      writer=
      if "$observed"; then break; fi
    done
    "$observed"
    rm "$block.saved"
  }
  wait_log() {
    local n=$1 pattern=$2 end=$((SECONDS + 45))
    while (( SECONDS < end )); do
      docker logs "$id-p$n" > "$work/log$n" 2>&1
      if grep -Em1 "$pattern" "$work/log$n"; then return; fi
      [[ $(docker inspect -f '{{.State.Running}}' "$id-p$n") == true ]] || break
      sleep .2
    done
    echo "peer$n did not log: $pattern" >&2
    return 1
  }
  fixture_votes() {
    docker exec "$client" /probe startup "$mode"
    wait_log "$1" "\\| $expected "
    if grep -E 'at handleDifferent|\| COMMIT ' "$work/log$1"; then exit 1; fi
  }
  for mode in nil reject; do
    phase=restart expected=REJECT
    [[ $mode == nil ]] && { phase=replay; expected=EMPTY; }
    gated_start 3 "$phase" fixture_votes
    assert_snapshot "$initial" 3 30 2 1.00 "$seed"
    echo "STARTUP $mode $initial"
    stop_node 3
  done

  # In the rest of the test there is no YAC client or relay. Only the four
  # validators have YAC traffic; the client uses Torii for one ordinary tx.
  round='Round: \[block=3, reject=0\]'
  vote() {
    local key
    key=$(cat "$work/keys/node$1.pub")
    wait_log "$1" "votingStep got vote: .*${3:-$round}, hashes=VoteHashes: \\[proposal=$2, block=$2\\].*publicKey=$key"
  }
  first_verdict() {
    wait_log "$1" "\\| $2 "
    # Another real round may follow immediately. Check the first outcome,
    # not a later matching line or the target's own post-startup round.
    awk -v verdict="$2" '
      /at handleDifferent|onCollaborationOutcome/ {exit 1}
      /\| (REJECT|EMPTY|COMMIT) / {found=1; exit !index($0, "| " verdict " ")}
      END {if (!found) exit 1}' "$work/log$1"
  }
  real_nil() {
    local peer proof reject_round
    start_node 0 replay --verbosity=debug
    for peer in 1 2; do start_node "$peer" replay; done
    first_verdict "$1" EMPTY
    proof=$(grep -Em1 'Vote with round Round: \[block=3, reject=[0-9]+\] and hashes \(, \) inserted, votes in storage \[3/4\]' "$work/log$1")
    echo "$proof"
    reject_round=$(sed -E 's/.*reject=([0-9]+)\].*/\1/' <<< "$proof")
    for peer in 0 1 2; do vote "$peer" '' "Round: \\[block=3, reject=$reject_round\\]"; done
  }
  gated_start 3 restart real_nil
  assert_snapshot "$initial" 3 30 2 1.00 "$seed"
  echo "LIVE STARTUP nil $initial"

  # Keep the actual round issuer online so the two later starters can get a
  # proposal after the first two have voted nil. The unchanged tip gives the
  # same initial-round ordering permutation at the next startup.
  issuer_line=$(wait_log 0 "For $round, using OS on peer: .*address=peer[0-3]:")
  issuer=$(sed -E 's/.*address=peer([0-3]):.*/\1/' <<< "$issuer_line")
  for peer in 0 1 2 3; do stop_node "$peer"; done
  target=$(( (issuer + 1) % 4 ))
  start_node "$issuer" restart
  start_node "$target" restart
  vote "$issuer" ''
  vote "$target" ''
  wait_log "$issuer" "Vote with round $round and hashes \\(, \\) inserted, votes in storage \\[2/4\\]"
  stop_node "$target"
  tx=$(probe send "$issuer" 1)
  wait_log "$issuer" 'onBatches => collection size = 1'

  real_reject() {
    local peer line hash proposal block_hash common=
    for peer in 0 1 2 3; do
      if [[ $peer == "$target" || $peer == "$issuer" ]]; then continue; fi
      start_node "$peer" restart
      line=$(vote "$peer" '[0-9a-f]{64}')
      echo "$line"
      hash=$(sed -E 's/.*hashes=VoteHashes: \[proposal=([0-9a-f]+), block=([0-9a-f]+)\].*/\1:\2/' <<< "$line")
      proposal=${hash%:*} block_hash=${hash#*:}
      if [[ -n $common ]]; then
        [[ $hash == "$common" ]]
      else
        # Two nil votes and one proposal cannot decide this four-voter
        # round. Observe this before starting the final real validator.
        wait_log "$issuer" "Vote with round $round and hashes \\($proposal, $block_hash\\) inserted, votes in storage \\[1/4\\]"
        if grep -E '\| (REJECT|EMPTY|COMMIT) ' "$work/log$issuer"; then exit 1; fi
      fi
      common=$hash
    done
    first_verdict "$1" REJECT
    grep -m1 -F 'Proposal reject' "$work/log$1"
    grep -Em1 "Vote with round $round and hashes \\(, \\) inserted, votes in storage \\[2/4\\]" "$work/log$1"
    grep -Em1 "Vote with round $round and hashes \\($proposal, $block_hash\\) inserted, votes in storage \\[2/4\\]" "$work/log$1"
  }
  gated_start "$target" restart real_reject
  final=$(wait_snapshot "$issuer" 60 3 2.00 "$tx")
  assert_snapshot "$final" "$target" 60 3 2.00 "$tx"
  echo "LIVE STARTUP reject receiver=peer$target issuer=peer$issuer $final"
  exit 0
fi

# The networked processes resume from old blocks, without a genesis,
# overwrite, or version-check bypass. Keep peer3 offline at height 2.
for n in 0 1 2; do start_node "$n" replay; done
for n in 0 1 2; do assert_snapshot "$initial" "$n" 90 2 1.00 "$seed"; done
echo "REPLAY $backend $initial"

if [[ $scenario == failed-commit ]]; then
  start_node 3 replay
  assert_snapshot "$initial" 3 90 2 1.00 "$seed"
  # Raise at COMMIT, not at command validation. Hold the fault until both
  # halves of the disagreement have been independently observed.
  sql() { docker exec -i "$id-pg" psql -X -v ON_ERROR_STOP=1 -At -U postgres -d ledger3 "$@"; }
  sql <<'SQL'
CREATE TABLE fixture_fault (armed boolean);
INSERT INTO fixture_fault VALUES (true);
CREATE FUNCTION fixture_fail_commit() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.height = 3 AND EXISTS (SELECT 1 FROM fixture_fault) THEN
    RAISE EXCEPTION 'fixture deferred WSV commit failed';
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER fixture_commit AFTER INSERT OR UPDATE ON top_block_info
DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION fixture_fail_commit();
SQL
  tx=$(probe send 0 1)
  reference=$(wait_snapshot 0 90 3 2.00 "$tx")
  for ((i=0; i<100; i++)); do
    docker logs "$id-p3" > "$work/fault-log" 2>&1
    if grep -Fq 'fixture deferred WSV commit failed' "$work/fault-log"; then break; fi
    sleep .1
  done
  grep -m1 -F 'fixture deferred WSV commit failed' "$work/fault-log"
  file="$work/p3/blocks/0000000000000003"
  test -s "$file"
  persisted=$(jq -r '.blockV1.payload.height' "$file")
  applied=$(sql -c 'SELECT height FROM top_block_info')
  echo "FAULT persistent block=$persisted applied=$applied"
  [[ $persisted == 3 && $applied == 2 ]]
  sql -c 'DELETE FROM fixture_fault'
  # Without restart or resubmission, catch-up must repair the transient
  # mismatch. A matching block file alone is never sufficient for success.
  if ! assert_snapshot "$reference" 3 45 3 2.00 "$tx"; then
    docker logs "$id-p3" 2>&1 | awk '/file already exists|Failed to insert block/{if (++n<=3) print}'
    exit 1
  fi
  echo "REPAIRED $reference"
  exit 0
fi

# Starting at height 2, the 1,000-block commit window ends at 1002.
gap=1003
end=$((2 + gap))
balance="$((1 + gap)).00"
if [[ $scenario == network ]]; then
  start_standby replay
  assert_snapshot "$initial" 3 90 2 1.00 "$seed"
fi
# Torii submission acknowledges admission, not commitment. This fixture
# tests catch-up, not ingress throughput: drain each window on the source
# before submitting more, without retrying or replacing any transaction.
for ((sent=0; sent<gap; sent+=count)); do
  count=$((gap - sent))
  if (( count > 32 )); then count=32; fi
  probe send 0 "$count" >"$work/window"
  [[ $(wc -l < "$work/window") == "$count" ]]
  cat "$work/window" >> "$work/hashes"
  last=$(tail -1 "$work/window")
  reference=$(wait_snapshot 0 90 "$((2 + sent + count))" "$((1 + sent + count)).00" "$last")
done
[[ $(sort -u "$work/hashes" | wc -l) == "$gap" ]]
for n in 1 2; do assert_snapshot "$reference" "$n" 90 "$end" "$balance" "$last"; done
if [[ $scenario == network ]]; then
  assert_snapshot "$reference" 3 90 "$end" "$balance" "$last"
  stop_standby
fi
echo "IDLE SOURCE $backend $reference"

dkr -d --name "$id-proxy" --network-alias peer3 -v "$build/test_bin/upgrade_probe:/probe:ro" \
    "$runtime" /probe proxy >/dev/null
for ((i=0; i<30; i++)); do
  if [[ $(docker logs "$id-proxy") == READY ]]; then break; fi
  sleep 1
done
[[ $(docker logs "$id-proxy") == READY ]]
proxy_ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$id-proxy")
for n in 0 1 2; do proxy_args+=(--add-host "peer$n:$proxy_ip"); done
start_node 3 replay
# No submissions after the source reached the target. Observe both initial
# peer fallback and a successful *new* retrieval past the chunk boundary.
assert_snapshot "$reference" 3 180 "$end" "$balance" "$last"
docker logs "$id-proxy" > "$work/fetches"
cat "$work/fetches"
awk '$1=="REFUSE" && $3==3 {bad=$2}
     $1=="SERVE" && $3==3 && bad && $2!=bad {fallback=1}
     $1=="SERVE" && $3==1003 && $2!=bad {chunk=1}
     END {exit !(fallback && chunk)}' "$work/fetches"
docker logs "$id-p3" 2>&1 | awk '
  /at handleDifferent/ {failed=0}
  /fixture: unavailable source/ {failed=1}
  /Applying block: height 3,/ && failed {switched=1}
  END {exit !switched}'
echo "CAUGHT UP $backend $reference"
stop_node 3
docker rm -fv "$id-proxy" >/dev/null
proxy_args=()
start_node 3 restart
assert_snapshot "$reference" 3 90 "$end" "$balance" "$last"
assert_snapshot "$reference" 0 30 "$end" "$balance" "$last"
# Recheck the old transaction from the restarted daemon's persistent index.
wait_snapshot 3 30 "$end" "$balance" "$seed"
echo "RESTART $backend $reference"

# Independently exercise an ordinary (unproxied) idle rejoin. The last
# transaction is committed on all three sources *while peer3 is offline*.
stop_node 3
if [[ $scenario == network ]]; then
  start_standby restart
  assert_snapshot "$reference" 3 90 "$end" "$balance" "$last"
fi
final_tx=$(probe send 0 1)
end=$((end + 1))
balance="$((2 + gap)).00"
direct=$(wait_snapshot 0 90 "$end" "$balance" "$final_tx")
for n in 1 2; do assert_snapshot "$direct" "$n" 90 "$end" "$balance" "$final_tx"; done
if [[ $scenario == network ]]; then
  assert_snapshot "$direct" 3 90 "$end" "$balance" "$final_tx"
  stop_standby
fi
start_node 3 restart
assert_snapshot "$direct" 3 180 "$end" "$balance" "$final_tx"
echo "DIRECT IDLE REJOIN $backend $direct"
