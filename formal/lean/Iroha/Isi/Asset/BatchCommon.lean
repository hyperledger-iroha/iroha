import Iroha.Isi.Asset.BatchAggregate
import Iroha.Isi.Asset.BatchPreparation
import Iroha.Isi.Asset.NumericApply
import Iroha.Isi.Asset.NumericTranscript

/-! Batch envelopes, committed receipt rows, and ordered execution on one overlay.
Rejected receipts keep the error class distinguished by Core.Err. Rust also emits the
diagnostic message and its finer admission code as a consensus event. -/

namespace Iroha.Isi.Asset.Batch

structure Entry where
  id : String
  definition : AssetDefId
  fromAccount : AccountId
  toAccount : AccountId
  amount : Nat
  deriving DecidableEq

def Entry.source (e : Entry) : AssetKey := ⟨e.fromAccount,e.definition,.global⟩
def Entry.destination (e : Entry) : AssetKey := ⟨e.toAccount,e.definition,.global⟩

structure Outcome where
  index : Nat
  leg : Entry
  status : Option Err
  deriving DecidableEq

structure State where
  numeric : Numeric.State
  outcomes : Nat → List Outcome

def nw (w : World State) : Numeric.W := ⟨w.ledger,w.authz,w.fam.numeric⟩

def numeric : Lens State Numeric.State where
  get := State.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def nl (p : Prog Numeric.State α) : Prog State α := p.lift numeric

theorem nl_ok {p : Prog Numeric.State α} {w v : World State} {a : α} :
    (nl p).run w = .ok (a,v) ↔
    ∃ s, p.run (nw w) = .ok (a,s) ∧ v = ⟨s.ledger,s.authz,⟨s.fam,w.fam.outcomes⟩⟩ := by
  unfold nl
  rw [Prog.run_lift]
  simp only [numeric,nw]
  cases h : p.run ⟨w.ledger,w.authz,w.fam.numeric⟩ with
  | error e => simp
  | ok r => rcases r with ⟨b,s⟩; simp [eq_comm]; grind

def sync (w : World State) (s : Numeric.W) : World State := ⟨s.ledger,s.authz,⟨s.fam,w.fam.outcomes⟩⟩

theorem nl_bind_unit (p : Prog Numeric.State Unit) (q : Prog State α) (w v : World State) (x : α) :
    (nl p >>= fun _ => q).run w = .ok (x,v) ↔
    ∃ s, p.run (nw w) = .ok ((),s) ∧ q.run (sync w s) = .ok (x,v) := by
  rw [bind_ok_iff]
  constructor
  · rintro ⟨⟨⟩, _, hp, hq⟩
    rcases nl_ok.mp hp with ⟨s,hs,rfl⟩
    exact ⟨s,hs,hq⟩
  · rintro ⟨s,hs,hq⟩
    exact ⟨(),_,nl_ok.mpr ⟨s,hs,rfl⟩,hq⟩

theorem attempt_bind (p : Prog Numeric.State α) (f : Except Err α → Prog State β)
    (w v : World State) (y : β) :
    (nl (attempt p) >>= f).run w = .ok (y,v) ↔
    (f (observed p (nw w)).1).run (sync w (observed p (nw w)).2) = .ok (y,v) := by
  rcases h : observed p (nw w) with ⟨r,s⟩
  have run : (nl (attempt p)).run w = .ok (r,sync w s) := nl_ok.mpr ⟨s,attempt_ok.mpr h,rfl⟩
  rw [run_bind,run]

def validateLeg (seen : List String) (leg : Entry) : Except Err (List String) := do
  let id := leg.id.toList
  check (!id.isEmpty && !id.head?.any Controls.whitespace && !id.getLast?.any Controls.whitespace)
  check (!seen.contains leg.id)
  check (leg.amount != 0)
  return leg.id :: seen

def header (independent : Bool) (es : List Entry) (s : Numeric.State) : Except Err Unit := do
  check (!es.isEmpty)
  if independent then check ((← s.payment.policyAt).all (fun d => !es.any (·.definition == d)))
  let _ ← es.foldlM validateLeg []

def recordAt (s : State) (i : Nat) (e : Entry) (err : Option Err) : State :=
  match s.numeric.callHash with
  | none => s
  | some hash => {s with outcomes := replace s.outcomes hash (s.outcomes hash ++ [⟨i,e,err⟩])}

def record (i : Nat) (e : Entry) (err : Option Err) : Prog State Unit := do
  require (i < 2^32) .policy
  modifyFam (fun s => recordAt s i e err)

theorem record_ok (i e err w v) {u : Unit} :
    (record i e err).run w = .ok (u,v) ↔ i < 2^32 ∧ v = {w with fam := recordAt w.fam i e err} := by
  isi_ok [record]

theorem record_within (c : Effects) (hc : c.fam = true) (i e err) :
    (record i e err).Within c := by unfold record; effects [Prog.Within.modifyFam hc]

def mapProg (f : α → Prog σ β) : List α → Prog σ (List β)
  | [] => pure []
  | x :: xs => do let y ← f x; return y :: (← mapProg f xs)

def ListSteps (f : α → Prog σ β) : List α → World σ → List β → World σ → Prop
  | [], w, ys, v => ys = [] ∧ v = w
  | x :: xs, w, ys, v => ∃ y m zs, (f x).run w = .ok (y,m) ∧ ListSteps f xs m zs v ∧ ys = y :: zs

theorem mapProg_ok (f : α → Prog σ β) (xs : List α) (w v : World σ) (ys : List β) :
    (mapProg f xs).run w = .ok (ys,v) ↔ ListSteps f xs w ys v := by
  induction xs generalizing ys w with
  | nil => isi_ok [mapProg,ListSteps]
  | cons x xs ih =>
    simp only [mapProg,bind_ok_iff,pure_ok_iff,ListSteps]
    constructor
    · rintro ⟨y,m,hy,zs,_,hz,rfl,rfl⟩
      exact ⟨y,m,zs,hy,(ih ..).1 hz,rfl⟩
    · rintro ⟨y,m,zs,hy,hz,rfl⟩
      exact ⟨y,m,hy,zs,v,(ih ..).2 hz,rfl,rfl⟩

theorem mapProg_within {c : Effects} {f : α → Prog σ β} (hf : ∀ x, (f x).Within c) (xs : List α) :
    (mapProg f xs).Within c := by
  induction xs with
  | nil => exact Prog.Within.pure _
  | cons x xs ih => unfold mapProg; effects [hf,ih]

end Iroha.Isi.Asset.Batch
