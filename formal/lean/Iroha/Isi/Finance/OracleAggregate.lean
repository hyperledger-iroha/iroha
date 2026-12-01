import Iroha.Isi.Finance.OracleMoney
import Iroha.Isi.Finance.OracleAggregationMath

/-! Ordered aggregation, per-provider economics and bounded history. Emission of FeedProcessed
and operational timing are omitted. The buffered map is consumed before any monetary leg. -/

namespace Iroha.Isi.Finance.Oracle.Money

private theorem exUnit (p : Unit → Prop) : (∃ u, p u) ↔ p () :=
  ⟨fun ⟨(), h⟩ => h, fun h => ⟨(), h⟩⟩
open Iroha.Isi.Asset

def freshWindow (s : Oracle.State) (f : Feed) (slot : UInt64) (request : Digest) : Bool :=
  (retained s ⟨f.id,f.version,slot,request⟩).isNone &&
    (latest s f.id - slot.toNat ≤ f.replayWindow.val.toNat)

def windowRows (w : Window) := (w.observations.map Prod.snd).mergeSort (fun l r => l.provider.id ≤ r.provider.id)

def outcomeEntries : Outcome → List Entry | .success _ es => es | .error _ => []

def classes (f : Feed) (os : List Observation) (out : Outcome) : List (AccountId × Class) :=
  let es := outcomeEntries out
  let ids := ((os.map Observation.provider ++ es.map Entry.provider ++ f.providers).eraseDups).mergeSort
    (fun l r => l.id ≤ r.id)
  ids.map fun a =>
    let cls := match es.reverse.find? (fun r => r.provider == a) with
      | some e => if e.outlier then Class.outlier else .inlier
      | none => match os.reverse.find? (fun o => o.provider == a) with
        | some o => match o.outcome with | .inl _ => .inlier | .inr _ => .error
        | none => .noShow
    (a,cls)

def chargeAll (c : Codec) (k : WindowKey) (s : State) (f : Feed) (os : List Observation) (out : Outcome) :
    Prog State Unit :=
  seq ((classes f os out).map fun (a,cls) => economicsLeg c k a cls (price s.economics cls))

theorem chargeAll_within (c k s f os out) : (chargeAll c k s f os out).Within Effects.transfers := by
  apply Prog.Within.seq
  intro p hp
  obtain ⟨⟨a,cls⟩,_,rfl⟩ := List.mem_map.mp hp
  exact economicsLeg_within .. 

def removeWindow (s : State) (k : WindowKey) : State := {s with windows := put s.windows k none}

def storeReport (s : State) (feed : String) (r : History) : State :=
  let rows := historyFor s.toState feed ++ [r]
  {s with history := put s.history feed (some (rows.drop (rows.length-s.depth.val.toNat)))}

structure Aggregate where
  feed : String
  slot : UInt64
  request : Digest
  evidence : List Digest

def blockReport (s : State) (f : Feed) (x : Aggregate) (out : Outcome) : History :=
  ⟨f.id,f.version,x.slot,x.request,out,s.now,x.evidence⟩

def Aggregate.exec (mode : Bool) (c : Codec) (a : AccountId) (x : Aggregate) : Prog State Unit := do
  let w ← view
  let f ← expect (w.fam.feeds x.feed) .notFound
  require (f.providers.contains a) .unauthorized
  require (freshWindow w.fam.toState f x.slot x.request) .policy
  let k := WindowKey.mk x.feed f.version x.slot x.request
  let window ← expect (w.fam.windows k) .notFound
  let os := windowRows window
  let out ← readResult (aggregateOutcome mode c f k os)
  setFam (removeWindow w.fam k)
  chargeAll c ⟨f.id,f.version,x.slot,x.request⟩ w.fam f os out
  modifyFam fun s => storeReport s x.feed (blockReport w.fam f x out)

theorem Aggregate.ok_iff (mode c a x w w') :
    (Aggregate.exec mode c a x).run w = .ok ((),w') ↔
    ∃ f, w.fam.feeds x.feed = some f ∧ f.providers.contains a ∧
      freshWindow w.fam.toState f x.slot x.request ∧ let k := WindowKey.mk x.feed f.version x.slot x.request
      ∃ win, w.fam.windows k = some win ∧ ∃ out, aggregateOutcome mode c f k (windowRows win) = .ok out ∧
      ∃ m, (chargeAll c ⟨f.id,f.version,x.slot,x.request⟩ w.fam f (windowRows win) out).run
        {w with fam := removeWindow w.fam k} = .ok ((),m) ∧
        w' = {m with fam := storeReport m.fam x.feed (blockReport w.fam f x out)} := by
  isi_ok [Aggregate.exec, readResult_ok, exUnit]

theorem Aggregate.authority {mode c a x w w'} (h : (Aggregate.exec mode c a x).run w = .ok ((),w')) :
    ∃ f, w.fam.feeds x.feed = some f ∧ a ∈ f.providers := by
  obtain ⟨f,hf,ha,_⟩ := (ok_iff ..).1 h
  exact ⟨f,hf,by simpa using ha⟩

theorem Aggregate.no_double_vote {mode c a x w w'} (h : (Aggregate.exec mode c a x).run w = .ok ((),w')) :
    ∃ f win, w.fam.feeds x.feed = some f ∧
      w.fam.windows ⟨x.feed,f.version,x.slot,x.request⟩ = some win ∧
      ((windowRows win).map Observation.provider).Nodup := by
  obtain ⟨f,hf,_,_,win,hw,_,ho,_⟩ := (ok_iff ..).1 h
  exact ⟨f,win,hf,hw,aggregate_distinct ho⟩

theorem Aggregate.within (mode c a x) : (Aggregate.exec mode c a x).Within Effects.transfers := by
  unfold Aggregate.exec; effects [readResult_within, chargeAll_within]

theorem Aggregate.conservation {mode c a x w w'} (h : (Aggregate.exec mode c a x).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply := (within ..).supply_eq rfl rfl rfl h

isi "iroha.instruction.v1::oracle::AggregateOracleFeed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for AggregateOracleFeed",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_provider_allowed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn ensure_window_fresh_and_unprocessed(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn latest_retained_slot(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn retained_history_event",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn apply_economics_for_slot(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn classify_providers(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn reward_provider(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn slash_provider(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn with_provider_stats_mut",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_verified_oracle_numeric_movement(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn execute_numeric_asset_movement(",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
           "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl NumericAssetMovementAuthorization {",
           "crates/iroha_core/src/oracle/mod.rs::pub fn into_sorted(",
           "crates/iroha_core/src/oracle/mod.rs::pub fn aggregate(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn aggregate_observations(",
           "crates/iroha_data_model/src/oracle/mod.rs::fn median(sorted:",
           "crates/iroha_data_model/src/oracle/mod.rs::fn percentile(sorted:",
           "crates/iroha_data_model/src/oracle/mod.rs::fn abs_i128(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn validate_report_caps(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn validate_observation_meta(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn validate_connector_pin(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn ensure_active_slot(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn is_active_slot(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn into_feed_event(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn record_reward(",
           "crates/iroha_data_model/src/oracle/mod.rs::pub fn record_slash("]
  model := Aggregate.exec
  characterization := [Aggregate.ok_iff]
  effects := [Aggregate.within]
  authority := [Aggregate.authority]
  conservation := [Aggregate.conservation]
  invariant := [Aggregate.no_double_vote]

end Iroha.Isi.Finance.Oracle.Money
