import FastpqPermitBatch
import FastpqEffectWire

/-! The final typed tape supplies the numeric domain for every successful
batch, including repeated writes and teardown. An observed quantity read
from the world must match its prepared row before it can be committed.
This gives a bound on the normalized mantissa even if the unscaled count
in 10⁻²⁸ units would exceed the host integer limit. -/
namespace Fastpq.Security.PermitDomain
open FundedTape (Op Tape Quantity)
open PermitQuantity (Limb unpack unpacked normal value numeric store slice)
open PermitExecution (encode readBack)
open CaptureStamp (Saved)
open CaptureLedger (visit plan observe)
open CaptureBatch (Batch added Committed)
set_option maxHeartbeats 1300000
set_option maxRecDepth 8192
set_option exponentiation.threshold 608

theorem normalized (m : Nat) : normal (unpack m) := by
  induction m using Nat.strongRecOn with
  | ind m ih =>
    rw [unpack]
    split
    · trivial
    next nz =>
      have ok := ih (m/18446744073709551616) (by omega)
      have eq := unpacked (m/18446744073709551616)
      cases ds : unpack (m/18446744073709551616) with
      | nil =>
        rw [ds,value] at eq
        change m % 18446744073709551616 ≠ 0
        omega
      | cons d ds' =>
        rw [ds] at ok
        exact ok

theorem length {k m : Nat} (bound : m < 18446744073709551616^k) :
    (unpack m).length ≤ k := by
  induction k generalizing m with
  | zero =>
    rw [Nat.pow_zero] at bound
    have eq : m = 0 := by omega
    rw [eq,unpack]
    exact Nat.le_refl _
  | succ k ih =>
    rw [unpack]
    split
    · exact Nat.zero_le _
    · rw [Nat.pow_succ] at bound
      exact Nat.succ_le_succ (ih ((Nat.div_lt_iff_lt_mul (by decide)).mpr bound))

def Fits (x : Nat) :=
  PermitQuantity.Valid (PermitQuantity.repr x) ∧
    (slice (PermitQuantity.repr x).data).length ≤ 8 ∧
    (numeric (PermitQuantity.repr x)).raw = x

theorem quantity {q : Quantity} (ok : EffectQuantity.Valid q) :
    Fits q.raw ∧ numeric (PermitQuantity.repr q.raw) = q := by
  have exactQ : numeric (store q) = q := by
    simp only [numeric,store,PermitQuantity.deref,unpacked]
  have lim : q.magnitude < 18446744073709551616^8 :=
    Nat.lt_trans ok.1 (by decide)
  unfold Fits PermitQuantity.repr
  rw [PermitQuantity.canonical ok.2,exactQ]
  refine ⟨⟨⟨?_,?_,?_⟩,?_,rfl⟩,rfl⟩
  · simpa only [store,PermitQuantity.deref] using normalized q.magnitude
  · rw [exactQ]; rfl
  · rw [exactQ]; exact ok
  · simpa only [store,PermitQuantity.deref] using length lim

def Typed (r : CaptureLedger.Row) :=
  PermitQuantity.Valid (encode r).before ∧ PermitQuantity.Valid (encode r).after ∧
    (slice (encode r).before.data).length ≤ 8 ∧ (slice (encode r).after.data).length ≤ 8 ∧
    readBack (encode r) = r

theorem row {k x y} (a : Fits x) (b : Fits y) : Typed ⟨k,x,y⟩ := by
  refine ⟨a.1,b.1,a.2.1,b.2.1,?_⟩
  simp only [readBack,encode,a.2.2,b.2.2]

theorem planned {op : Op} (valid : EffectWire.Valid op.values) :
    ∀ r ∈ visit op, Typed r := by
  obtain ⟨_,f,g,h,last⟩ := valid
  have a := (quantity f).1
  have b := (quantity g).1
  have c := (quantity h).1
  have d := (quantity last).1
  cases op with
  | transfer i l j r q =>
    simp only [Op.values] at a b c d
    by_cases same : i = j ∧ l = r
    · simp [visit,same]
      exact row a d
    · simp [visit,same]
      exact ⟨row a b,row c d⟩
  | mint i k q | burn i k q =>
    simp only [Op.values] at a b c d
    simp [visit]
    exact ⟨row a b,row c d⟩
  | retire asset =>
    have zero : Fits 0 := by simpa only [Op.values,Quantity.raw,Nat.zero_mul] using a
    simp [visit]
    exact row zero zero

def ValidTape (t : Tape) := ∀ e ∈ t, FundedBinding.valid e = true

theorem ordered {t : Tape} {mode rs} (typed : ValidTape t)
    (ok : RemovalOrder.ordering mode (plan t) = some rs) :
    ∀ r ∈ rs, Typed r := by
  have original : ∀ r ∈ plan t, Typed r := by
    intro r hr
    obtain ⟨e,he,h⟩ := List.mem_flatMap.mp hr
    exact planned (EffectWire.valid (typed e he)) r h
  rcases mode with _|⟨k,x⟩
  · cases ok
    exact original
  · obtain ⟨_,_,rows,rfl⟩ := RemovalOrder.ordering_iff.mp ok
    rw [rows] at original
    simp at original ⊢
    exact ⟨original.2,original.1⟩

def Safe (s : Saved) (b : Batch) (z : Saved) :=
  ∀ rs obs, RemovalOrder.ordering b.removal (plan (added s b)) = some rs →
    observe s.ledger b.actions = some (obs,z.ledger) →
    (∀ r ∈ rs, Typed r) ∧ (∀ a ∈ obs, Typed a.write)

theorem batch {c s b z} (done : Committed c s b z) (ok : ValidTape z.effects) :
    ValidTape s.effects ∧ Safe s b z := by
  rw [done.effects] at ok
  refine ⟨fun e mem => ok e (List.mem_append_left _ mem),?_⟩
  intro rs obs order seen
  have safe := ordered (fun e mem => ok e (List.mem_append_right _ mem)) order
  obtain ⟨ws,xs,ord,recorded,exactRows,_⟩ := done.writes
  have eq : xs = obs := (Prod.mk.inj (Option.some.inj (recorded.symm.trans seen))).1
  have er : ws = rs := Option.some.inj (ord.symm.trans order)
  subst xs ws
  refine ⟨safe,?_⟩
  intro a ha
  apply safe
  rw [← exactRows]
  exact List.mem_map.mpr ⟨a,ha,rfl⟩

inductive Batches (c : EffectContext.Context) : Saved → List Batch → Saved → Prop
  | nil (s) : Batches c s [] s
  | cons {s b v bs z} (done : Committed c s b v) (one : Safe s b v)
      (rest : Batches c v bs z) : Batches c s (b::bs) z

theorem every {c s bs z} (steps : CaptureArchive.Steps c s bs z) (typed : ValidTape z.effects) :
    ValidTape s.effects ∧ Batches c s bs z := by
  induction steps with
  | nil => exact ⟨typed,.nil _⟩
  | cons one _ ih =>
    obtain ⟨incoming,later⟩ := ih typed
    obtain ⟨valid,rows⟩ := batch one incoming
    exact ⟨valid,.cons one rows later⟩

variable {α : Type} {view : α → CaptureLedger.World}
def Verified (p : CaptureArchive.Snapshot α view) :=
  Batches p.context (CaptureStamp.start p.context (view p.initial) p.explicitEmpty) p.batches p.finalState

theorem snapshot (p : CaptureArchive.Snapshot α view) : Verified p := by
  have steps := (CaptureArchive.checked (CaptureStamp.empty _ _ _) (.nil _) p.sound p.passed).1
  exact (every steps p.typed.2).2

end Fastpq.Security.PermitDomain
