import Iroha.Isi.Asset.BatchAuthorization
import Iroha.Isi.Asset.NumericTransfer

/-! Atomic transfer batches. Individual admission and settlement run during per-leg preparation.
The aggregate then rechecks every original balance, control row and DAY bucket, reserves
one transcript, applies the virtual deltas in order, and persists the aggregate usage rows. -/

namespace Iroha.Isi.Asset.Batch.Atomic
open Numeric (Plan)

def prepareEntry (a : AccountId) (e : Entry) : Prog Numeric.State Plan :=
  Numeric.prepareUser a e.source e.destination e.amount

def prepareAll (a : AccountId) (es : List Entry) := mapProg (prepareEntry a) es

def persist (c : ControlUpdate) : Prog Numeric.State Unit :=
  match c.after with
  | none => pure ()
  | some r => Numeric.updateControl c.source r

def body (ag : Aggregate) : Prog Numeric.State Unit := do
  let _ ← mapProg (fun p => Numeric.applyPlan p true) ag.plans
  let _ ← mapProg persist ag.controls
  let _ ← mapProg Numeric.putRetail ag.retail

def applyAggregate (a : AccountId) (ag : Aggregate) : Prog Numeric.State Unit := do
  let w ← view
  let call ← expect w.fam.callHash .policy
  let _ ← readResult (current w ag)
  Transcript.wrap Numeric.transcriptLens Numeric.maintenanceLens a call
    (ag.plans.map Numeric.Plan.toTranscript) (body ag)

def moveAll (a : AccountId) (es : List Entry) : Prog Numeric.State Unit := do
  let ps ← prepareAll a es
  let batch ← Numeric.read (fun w => aggregate w ps)
  applyAggregate a batch

def recordAll (es : List Entry) : Prog State Unit := do
  let _ ← mapProg (fun (x : Entry × Nat) => record x.2 x.1 none) es.zipIdx

def exec (a : AccountId) (es : List Entry) : Prog State Unit := do
  let w ← view
  let _ ← readResult (header false es w.fam.numeric)
  nl (moveAll a es)
  recordAll es

def Applied (a : AccountId) (ag : Aggregate) (w v : Numeric.W) : Prop :=
  ∃ call, w.fam.callHash = some call ∧ current w ag = .ok () ∧
    Transcript.Wrapped Numeric.transcriptLens Numeric.maintenanceLens a call
      (ag.plans.map Numeric.Plan.toTranscript) (body ag) w () v

theorem applied_ok (a ag w v) :
    (applyAggregate a ag).run w = .ok ((),v) ↔ Applied a ag w v := by
  have hu (x : Except Err Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by cases x <;> simp
  isi_ok [applyAggregate,Applied,readResult_ok,Transcript.wrap_ok,hu]

theorem body_ok (ag w v) :
    (body ag).run w = .ok ((),v) ↔ ∃ r m s n t,
      ListSteps (fun p => Numeric.applyPlan p true) ag.plans w r m ∧
      ListSteps persist ag.controls m s n ∧ ListSteps Numeric.putRetail ag.retail n t v := by
  isi_ok [body,mapProg_ok]
  grind

def Moved (a : AccountId) (es : List Entry) (w v : Numeric.W) : Prop :=
  ∃ ps m ag, ListSteps (prepareEntry a) es w ps m ∧
    aggregate m ps = .ok ag ∧ Applied a ag m v

theorem moveAll_ok (a es w v) {u : Unit} :
    (moveAll a es).run w = .ok (u,v) ↔ Moved a es w v := by
  cases u
  isi_ok [moveAll,prepareAll,mapProg_ok,Numeric.read_ok,applied_ok,Moved]

theorem exec_ok_iff (a es w v) :
    (exec a es).run w = .ok ((),v) ↔ header false es w.fam.numeric = .ok () ∧
    ∃ m, Moved a es (nw w) m ∧
      ∃ us, ListSteps (fun (e : Entry × Nat) => record e.2 e.1 none) es.zipIdx (sync w m) us v := by
  have hu (x : Except Err Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by cases x <;> simp
  isi_ok [exec,readResult_ok,hu,nl_ok,moveAll_ok,recordAll,mapProg_ok,sync]
  grind

theorem exec_within (a es) : (exec a es).Within Admission.effectClass := by
  let c := Admission.effectClass
  have pre (x : Entry) : (prepareEntry a x).Within c :=
    Numeric.prepareUser_within a x.source x.destination x.amount
  have pw (x : ControlUpdate) : (persist x).Within c := by
    unfold persist
    split
    · exact Prog.Within.pure _
    · exact Numeric.updateControl_within c rfl rfl x.source _
  have aw (ag : Aggregate) : (applyAggregate a ag).Within c := by
    have bw : (body ag).Within c := by
      unfold body
      effects [mapProg_within (fun p => Numeric.effects_apply c rfl rfl p true),
        mapProg_within pw, mapProg_within (fun u => Numeric.mutate_within c rfl _)]
    unfold applyAggregate
    effects [readResult_within,Transcript.wrap_within _ _ _ _ _ _ c rfl bw]
  have mw : (moveAll a es).Within c := by
    unfold moveAll prepareAll
    effects [mapProg_within pre, Numeric.read_within, aw]
  unfold exec recordAll
  effects [readResult_within,Prog.Within.lift numeric mw,
    mapProg_within (fun (x : Entry × Nat) => record_within c rfl x.2 x.1 none)]

/-- The world and resolved source for each authorization are taken immediately before
that leg's preparation, allowing prior legs' admission fees to be visible. -/
inductive Authorized (a : AccountId) : List Entry → Numeric.W → Prop
  | nil (w) : Authorized a [] w
  | cons {e es w m p k} :
      Routing.resolve w.fam.routing w.ledger e.source = .ok k →
      Numeric.sourceAuthority w a k = true →
      (prepareEntry a e).run w = .ok (p,m) →
      Authorized a es m → Authorized a (e::es) w

theorem prepare_owner {a e w m p} (h : (prepareEntry a e).run w = .ok (p,m)) :
    ∃ k, Routing.resolve w.fam.routing w.ledger e.source = .ok k ∧ Numeric.sourceAuthority w a k := by
  change (Numeric.prepare a e.source e.destination e.amount true _ .payment none).run w = .ok (p,m) at h
  obtain ⟨cs, _, _, _, hm, _⟩ := (Numeric.prepare_ok ..).1 h
  exact preAdmission_owner hm

theorem authority {a es w v} (h : (exec a es).run w = .ok ((),v)) : Authorized a es (nw w) := by
  have auth (xs : List Entry) (initial : Numeric.W) (ps : List Plan) (m : Numeric.W)
      (steps : ListSteps (prepareEntry a) xs initial ps m) : Authorized a xs initial := by
    induction xs generalizing initial ps with
    | nil => exact .nil _
    | cons e es ih =>
      obtain ⟨p,n,zs,hp,hrest,rfl⟩ := steps
      obtain ⟨key,hk,ha⟩ := prepare_owner hp
      exact .cons hk ha hp (ih _ _ hrest)
  obtain ⟨_, _, ⟨ps,m,_,steps,_,_⟩, _⟩ := (exec_ok_iff ..).1 h
  exact auth _ _ ps m steps

/-- A failed atomic batch discards all earlier receipt, admission, fee and principal writes. -/
theorem rollback {a es w e} (h : (exec a es).run w = .error e) :
    Tx.apply [exec a es] w = w := by
  apply Tx.atomic (e := e)
  change ((exec a es).bind (fun _ => Prog.ret ())).run w = _
  rw [run_bind',h]

/-- Only admission burns can reduce supply in an atomic batch. The trace counts any such burn
explicitly, including one caused while preparing a leg for a previously absent receiver. -/
theorem conservation {a es w v} (h : (exec a es).run w = .ok ((),v)) (d : AssetDefId) :
    v.ledger.supply d + burnedBy d ((exec a es).trace w) = w.ledger.supply d := by
  let t := (exec a es).trace w
  have allowed := (exec_within a es).trace_allows w
  have hr : ∀ e ∈ t, e.retires d = false := by
    intro e he
    have hc := allowed e he
    cases e <;> simp_all [Effects.allows,Admission.effectClass,LedgerEvent.retires]
  have none : ∀ e ∈ t, e.minted d = 0 := by
    intro e he
    have hc := allowed e he
    cases e <;> simp_all [Effects.allows,Admission.effectClass,LedgerEvent.minted]
  have sums (xs : List LedgerEvent) (h : ∀ e ∈ xs, e.minted d = 0) : mintedBy d xs = 0 := by
    induction xs with
    | nil => rfl
    | cons e rest ih =>
      change e.minted d + mintedBy d rest = 0
      rw [h e List.mem_cons_self,ih (fun x hx => h x (List.mem_cons_of_mem _ hx))]
  have hs := run_supply h d hr
  change v.ledger.supply d + burnedBy d t = w.ledger.supply d + mintedBy d t at hs
  simpa only [sums t none,Nat.add_zero] using hs

isi "iroha.transfer_batch" / "Atomic" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for TransferAssetBatch",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovementBatch",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub(crate) fn usage_for_exact_in_transaction(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub(crate) fn put_usage(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn read_with<",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode_record<",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode_usage(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::impl norito::core::DecodeRecordFields<Usage",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn quantity(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::impl AdmittedUsage {",
    "crates/iroha_primitives/src/numeric/prepared_quantity.rs::impl<E> DecodeField<0, BigInt> for NumericPlanFields",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn aggregate(",
    "crates/iroha_core/src/state/prepared_transfer_transcript.rs::pub(crate) fn apply_with_prepared_transfer_transcripts",
    "crates/iroha_core/src/state.rs::pub fn record_batch_transfer_outcome("]
  model := exec
  characterization := [exec_ok_iff]
  effects := [exec_within]
  authority := [authority]
  invariant := [rollback]
  conservation := [conservation]

end Iroha.Isi.Asset.Batch.Atomic
