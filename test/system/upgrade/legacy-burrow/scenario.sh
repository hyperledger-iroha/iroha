# SPDX-License-Identifier: Apache-2.0
# Sourced by ../run.sh on its isolated PostgreSQL network.
singleton=52dce86ca4bc09cda24f224fd261d9f3ae4c57ca253aebd48bcb26372c37b8f8
multi=a3ad57a0b7cb75a87af9da5744dfb3ce6c124a1c3e9107006618b417ebd90829
addr1=2D011976FF29BFF015ACA28A2D18B51353A5F0F5
addr2=40725E65AC8FD55C92FED54C5B57BBF002571F87
aa=$(printf '%064x' 170)
bb=$(printf '%064x' 187)

check_receipt() {
  local tx=$1 contract=$2 address=$3
  shift 3
  probe receipt 0 "$tx" | jq -ce --arg c "$contract" --arg a "$address" '
      select(.engineReceipts == [{commandIndex:1, caller:"admin@test",
          contractAddress:$c, logs:[{address:$a, data:"ab", topics:$ARGS.positional}]}])' \
      --args "$@"
}
sql() {
  docker exec "$id-pg" psql -X -v ON_ERROR_STOP=1 -At -U postgres -d "$db" -c "$1"
}
positions="SELECT count(*) FROM information_schema.columns WHERE table_schema='public'
  AND table_name='burrow_tx_logs_topics' AND column_name='topic_index'"
rows='SELECT log_idx, topic FROM burrow_tx_logs_topics ORDER BY log_idx, topic'
data=$work/p0
cp "$data/config" "$data/base-config"
configure_store() {
  db=$1
  jq --arg db "$db" '.database."working database"=$db | .block_store_path=("/data/"+$db)' \
      "$data/base-config" > "$data/config"
}
for height in 2 3; do
  configure_store "legacy$height"
  mkdir "$data/$db"
  for ((h=1; h<=height; h++)); do
    cp "$here/legacy-burrow/$(printf '%016d' "$h")" "$data/$db/"
  done
  start_node 0 old-store
  tx=$singleton balance=1.00
  if [[ $height == 3 ]]; then tx=$multi balance=2.00; fi
  tip=$(wait_snapshot 0 90 "$height" "$balance" "$tx")
  check_receipt "$singleton" "$addr1" "$addr1" "$aa"
  stop_node 0
  [[ $(sql "$positions") == 0 ]]

  if [[ $height == 2 ]]; then
    start_node 0 restart
    assert_snapshot "$tip" 0 90 2 1.00 "$tx"
    assert_no_replay 0
    check_receipt "$tx" "$addr1" "${addr1,,}" "$aa"
    [[ $(sql 'SELECT topic_index FROM burrow_tx_logs_topics') == 0 ]]
    stop_node 0
    echo "REUSE legacy Burrow $tip"
  else
    before=$(sql "$rows")
    [[ $(sql 'SELECT count(*) FROM (SELECT log_idx FROM burrow_tx_logs_topics
            GROUP BY log_idx HAVING count(*)=2) logs') == 1 ]]
    start_node 0 restart --exit_after_init
    [[ $(timeout 60 docker wait "$id-p0") == 1 ]]
    docker logs "$id-p0" > "$work/refusal" 2>&1
    grep -F 'Ambiguous legacy Burrow topic order' "$work/refusal"
    docker rm -v "$id-p0" >/dev/null
    [[ $(sql "$positions") == 0 && $(sql "$rows") == "$before" ]]

    # Replay only on a separate copy. Assert the order of the LOG2 opcode,
    # not whatever order PostgreSQL happened to return on the old machine.
    cp -a "$data/$db" "$data/replayed"
    configure_store replayed
    start_node 0 replay
    assert_snapshot "$tip" 0 90 3 2.00 "$tx"
    check_receipt "$singleton" "$addr1" "${addr1,,}" "$aa"
    check_receipt "$tx" "$addr2" "${addr2,,}" "$bb" "$aa"
    stop_node 0
    echo "CANONICAL REPLAY legacy Burrow $tip"
  fi
done
