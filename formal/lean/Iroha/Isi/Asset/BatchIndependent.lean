import Iroha.Isi.Asset.BatchAuthorization

/-! Independent batch execution. The participant lookup and plan preparation are
leg-local. Transcript capacity, application and receipt indexing errors reject the batch. -/

namespace Iroha.Isi.Asset.Batch.Independent
open Numeric (Plan)

def plan (a : AccountId) (e : Entry) : Prog Numeric.State Plan := do
  let w ← view
  require (w.ledger.account e.fromAccount) .notFound
  require (w.ledger.account e.toAccount) .notFound
  let _ ← expect (w.ledger.spec e.definition) .notFound
  -- Both accounts were present before preparation; the admission helper immediately returns.
  Numeric.prepare a e.source e.destination e.amount true (pure ()) .payment none

theorem plan_within (a e) : (plan a e).Within Effects.transfers := by
  unfold plan
  effects [Numeric.prepare_within Effects.transfers rfl rfl, Prog.Within.pure]

/-- A successfully prepared independent leg was authorized in its own input world.
The submitting authority can still receive a rejection outcome for an unauthorized leg. -/
theorem accepted_leg_authority {a e w m p} (h : observed (plan a e) w = (.ok p,m)) :
    ∃ k, Routing.resolve w.fam.routing w.ledger e.source = .ok k ∧ Numeric.sourceAuthority w a k := by
  have hp := (observed_success ..).mp h
  simp only [plan,bind_ok_iff,view_ok_iff,require_ok_iff,expect_ok_iff] at hp
  obtain ⟨_,_,⟨rfl,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨_,rfl⟩,hprep⟩ := hp
  obtain ⟨_,_,_,_,hm,_⟩ := (Numeric.prepare_ok ..).1 hprep
  exact preAdmission_owner hm

def reserve (a : AccountId) (call : Nat) (capture : Except Err Transcript.Capture)
    (accepted : List Plan) : Prog Numeric.State Unit := Numeric.mutate fun w => do
  let c ← capture
  let t := w.fam.transcript
  let o := Transcript.mkOcc t.codec a call (accepted.map Numeric.Plan.toTranscript)
  let t' ← Transcript.reserveOccurrence t c o
  return {w.fam with transcript := t'}

def finish (a : AccountId) (call : Nat) (capture : Except Err Transcript.Capture)
    (accepted : List Plan) : Prog Numeric.State Unit := do
  if !accepted.isEmpty then
    let c ← readResult capture
    modifyFam fun n =>
      let t := n.transcript
      let o := Transcript.mkOcc t.codec a call (accepted.map Numeric.Plan.toTranscript)
      { n with transcript := Transcript.stage t (some (o,c)) }

def legs (a : AccountId) (call : Nat) (capture : Except Err Transcript.Capture) :
    List Entry → Nat → List Plan → Prog State Unit
  | [], _, accepted => nl (finish a call capture accepted)
  | e :: rest, i, accepted => do
    let result ← nl (attempt (plan a e))
    match result with
    | .error f =>
      record i e (some f)
      legs a call capture rest (i+1) accepted
    | .ok p =>
      let next := accepted ++ [p]
      nl (reserve a call capture next)
      nl (Numeric.applyPlan p false)
      record i e none
      legs a call capture rest (i+1) next

/-- Each prefix reaches the next original input index on its actual post-preparation world. -/
def LegsOK (a : AccountId) (call : Nat) (cap : Except Err Transcript.Capture) :
    List Entry → Nat → List Plan → World State → World State → Prop
  | [], _, ps, w, v => ∃ n, (finish a call cap ps).run (nw w) = .ok ((),n) ∧
      v = ⟨n.ledger,n.authz,⟨n.fam,w.fam.outcomes⟩⟩
  | e :: es, i, ps, w, v =>
    let (result, prep) := observed (plan a e) (nw w)
    let mid : World State := ⟨prep.ledger,prep.authz,⟨prep.fam,w.fam.outcomes⟩⟩
    match result with
    | .error f => i < 2^32 ∧ LegsOK a call cap es (i+1) ps
        {mid with fam := recordAt mid.fam i e (some f)} v
    | .ok p => (∃ k, Routing.resolve (nw w).fam.routing w.ledger e.source = .ok k ∧
      Numeric.sourceAuthority (nw w) a k) ∧ ∃ reserved applied,
      (reserve a call cap (ps++[p])).run prep = .ok ((),reserved) ∧
      (Numeric.applyPlan p false).run reserved = .ok ((),applied) ∧ i < 2^32 ∧
      LegsOK a call cap es (i+1) (ps++[p])
        ⟨applied.ledger,applied.authz,recordAt ⟨applied.fam,w.fam.outcomes⟩ i e none⟩ v

theorem legs_ok (a call cap es i ps w v) {u : Unit} :
    (legs a call cap es i ps).run w = .ok (u,v) ↔ LegsOK a call cap es i ps w v := by
  cases u
  induction es generalizing i ps w with
  | nil => exact nl_ok
  | cons e es ih =>
    simp only [legs,attempt_bind,LegsOK]
    rcases h : observed (plan a e) (nw w) with ⟨r,prep⟩
    cases r with
    | error f => isi_ok [record_ok,ih,sync]
    | ok p =>
      have ha := accepted_leg_authority h
      simp only [nl_bind_unit, sync, nw]
      isi_ok [record_ok,ih]
      exact ⟨fun hs => ⟨ha,hs⟩,And.right⟩

theorem legs_within (a call cap es i ps) : (legs a call cap es i ps).Within Effects.transfers := by
  induction es generalizing i ps with
  | nil =>
    apply Prog.Within.lift
    unfold finish
    effects [readResult_within]
  | cons e es ih =>
    unfold legs
    apply Prog.Within.bind (Prog.Within.lift _ (attempt_within (plan_within a e)))
    intro result
    cases result with
    | error f => exact Prog.Within.bind (record_within Effects.transfers rfl i e (some f)) (fun _ => ih (i+1) ps)
    | ok p =>
      apply Prog.Within.bind (Prog.Within.lift _ (Numeric.mutate_within _ rfl _))
      intro _
      apply Prog.Within.bind (Prog.Within.lift _ (Numeric.effects_apply _ rfl rfl _ false))
      exact fun _ => Prog.Within.bind (record_within Effects.transfers rfl i e none) (fun _ => ih (i+1) (ps++[p]))

def exec (a : AccountId) (es : List Entry) : Prog State Unit := do
  let w ← view
  let _ ← readResult (header true es w.fam.numeric)
  let call ← expect w.fam.numeric.callHash .policy
  nl (Transcript.flush Numeric.transcriptLens Numeric.maintenanceLens)
  let mid ← view
  legs a call (Transcript.capture mid.fam.numeric.transcript call) es 0 []

def Flushed (w v : World State) : Prop :=
  ∃ t, Transcript.flushState w.fam.numeric.transcript w.fam.numeric.maintenance.transcripts = .ok t ∧
    v = {w with fam := {w.fam with numeric := {w.fam.numeric with
      transcript := t
      maintenance := {w.fam.numeric.maintenance with transcripts := []}}}}

theorem flush_at (w v : World State) {u : Unit} :
    (nl (Transcript.flush Numeric.transcriptLens Numeric.maintenanceLens)).run w = .ok (u,v) ↔
    Flushed w v := by
  rw [nl_ok]
  constructor
  · rintro ⟨s,h,rfl⟩
    obtain ⟨t,ht,rfl⟩ := (Transcript.flush_ok ..).1 h
    exact ⟨t,ht,rfl⟩
  · rintro ⟨t,ht,rfl⟩
    exact ⟨_,(Transcript.flush_ok ..).2 ⟨t,ht,rfl⟩,rfl⟩

theorem exec_ok_iff (a es w v) :
    (exec a es).run w = .ok ((),v) ↔ header true es w.fam.numeric = .ok () ∧
    ∃ call, w.fam.numeric.callHash = some call ∧ ∃ mid, Flushed w mid ∧
      LegsOK a call (Transcript.capture mid.fam.numeric.transcript call) es 0 [] mid v := by
  have hu (x : Except Err Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by cases x <;> simp
  isi_ok [exec, readResult_ok, flush_at, legs_ok, hu]

/-- Every accepted result carries its resolved source and authority in the world leading
into that leg. Refused legs advance the same transaction overlay without carrying a grant. -/
theorem authorized_execution {a es w v} (h : (exec a es).run w = .ok ((),v)) :
    ∃ call, w.fam.numeric.callHash = some call ∧ ∃ mid, Flushed w mid ∧
      LegsOK a call (Transcript.capture mid.fam.numeric.transcript call) es 0 [] mid v :=
  ((exec_ok_iff ..).mp h).2

theorem exec_within (a es) : (exec a es).Within Effects.transfers := by
  unfold exec
  effects [readResult_within, Prog.Within.lift numeric
    (Transcript.flush_within Numeric.transcriptLens Numeric.maintenanceLens Effects.transfers rfl),
    legs_within]

theorem conservation {a es w v} (h : (exec a es).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (exec_within a es).supply_eq rfl rfl rfl h

/-- Any submitting authority can commit an independently rejected missing-source leg. -/
theorem exec_permissionless (a : AccountId) (e : Entry) (w m : World State) (call : Nat)
    (hh : header true [e] w.fam.numeric = .ok ()) (hc : w.fam.numeric.callHash = some call)
    (hf : Flushed w m) (missing : m.ledger.account e.fromAccount = false) :
    (exec a [e]).run w = .ok ((),{m with fam := recordAt m.fam 0 e (some .notFound)}) := by
  apply (exec_ok_iff ..).2
  refine ⟨hh,call,hc,m,hf,?_⟩
  have he : observed (plan a e) (nw m) = (.error .notFound,nw m) := by
    simp [plan, observed, view, Bind.bind, Prog.bind, require, nw, missing]
  simp only [LegsOK, he]
  exact ⟨by decide,_,by rfl,rfl⟩

isi "iroha.transfer_batch" / "Independent" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for TransferAssetBatch",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn batch_transfer_rejection_code(",
    "crates/iroha_core/src/state/prepared_transfer_transcript.rs::pub(crate) fn apply_with_incremental_transfer_transcripts",
    "crates/iroha_core/src/state.rs::pub fn record_batch_transfer_outcome(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn active_policy("]
  model := exec
  characterization := [exec_ok_iff]
  effects := [exec_within]
  authority := [authorized_execution,exec_permissionless]
  conservation := [conservation]

end Iroha.Isi.Asset.Batch.Independent
