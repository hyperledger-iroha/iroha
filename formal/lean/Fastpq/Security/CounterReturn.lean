import Fastpq.Security.CounterExecution

/-! Put the two work records in the caller's result slots and run both
Result branches. The intervening calls are projected to their live writes.
The pointer to the opening plans comes from the earlier successful branch. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_chains(

namespace Fastpq.Security.CounterReturn
open Native.Abi (Relation)
open ReportMachine ReportInputs
open CounterExecution (Tuple tuple)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

def write (m : Memory) (src : Nat) (t : Tuple) : State :=
  {mem := fun a i =>
    if a = .stack ∧ i = src then t.tag
    else if a = .stack ∧ src+8 ≤ i ∧ i%8 = 0 then
      match t.payload.bind (·[(i-src)/8-1]?) with
      | some n => .num n
      | none => m a i
    else m a i}

theorem source (m : Memory) (src : Nat) (pad : UInt64) (xs : List UInt64) (align : src%8 = 0) :
    ReportTry.Source (write m src (tuple pad (xs.map UInt64.toNat))) src xs := by
  constructor
  · simp [write,tuple]
    exact ReportTry.tag_ok .absent pad
  · intro j v hv
    have idx : (src+8+8*j-src)/8-1 = j := by omega
    have ne : src+8+8*j ≠ src := by omega
    have aligned : (src+8+8*j)%8 = 0 := by omega
    simp [write,tuple,ne,aligned,idx,List.getElem?_map,hv]

def plans (m : Memory) (p : Nat) :=
  store (store m .stack 0x18e0 (.ptr .stack p)) .stack 0x188 (.ptr .stack p)

theorem plan_spill (r : Relation) (m : Memory) (p : Nat) :
    (straight r 713 2 {mem := store m .stack 0x18e0 (.ptr .stack p)}).map (·.mem) =
      some (plans m p) := by cases r <;> rfl

theorem preserved (m : Memory) (p : Nat) (u : Tuple) :
    Preserved m (write (plans m p) 0x1f78 u).mem := by
  constructor
  · intro i lo hi al
    simp [write,plans,store,show i ≠ 0x188 by omega,show i ≠ 0x18e0 by omega,
      show i ≠ 0x1f78 by omega,show ¬ 0x1f78+8 ≤ i by omega]
  · intro i hi; rfl

theorem carried (m : Memory) (v : Tuple) : Carried m (write m 0x20b0 v).mem := by
  refine ⟨⟨?_,?_⟩,rfl,rfl⟩
  · intro i lo hi al
    simp [write,show i ≠ 0x20b0 by omega,show ¬ 0x20b0+8 ≤ i by omega]
  · intro i hi; rfl

def staged (r : Relation) (x : BodyArguments.Inputs UInt64) (p : Nat)
    (pad : UInt64) (u v : Tuple) : Option State := do
  let raw ← BodyArguments.prelude r x
  let a := write (plans (memory raw) p) 0x1f78 u
  let m ← ReportTry.execute 3773984 (setup a 0x1f78 0x1f10) pad
  let b ← straight r 925 5 {mem := m}
  let d := write b.mem 0x20b0 v
  let last ← ReportTry.execute 3774320 (setup d 0x20b0 0x2048) pad
  return {mem := last}

def pairOf (pad : UInt64) (c : Counts) := tuple pad ((pair c).map UInt64.toNat)
def tripleOf (pad : UInt64) (c : Counts) := tuple pad ((triple c).map UInt64.toNat)

theorem path (r : Relation) (x : BodyArguments.Inputs UInt64) (p : Nat)
    (pad : UInt64) (c : Counts) :
    ∃ s, staged r x p pad (pairOf pad c) (tripleOf pad c) = some s ∧ Path r x c s := by
  obtain ⟨raw,ent,_⟩ := prelude_memory r x
  let a := write (plans (memory raw) p) 0x1f78 (pairOf pad c)
  have h₁ : ReportTry.Source a 0x1f78 (pair c) := source _ _ pad _ (by decide)
  have present : a.mem .stack 0x188 ≠ .absent := by intro e; contradiction
  obtain ⟨m,done₁,try₁,ptr⟩ := ReportTry.pair_success a c pad h₁
  have ready : m .stack 0x188 ≠ .absent := ptr ▸ present
  obtain ⟨b,step₁,_⟩ :=
    Option.map_eq_some_iff.mp (first_counts r c a {mem := m} try₁ ready).2
  let d := write b.mem 0x20b0 (tripleOf pad c)
  have h₂ : ReportTry.Source d 0x20b0 (triple c) := source _ _ pad _ (by decide)
  have leaves : ReportTry.Leaves r x c a d pad := by
    refine ⟨?_,h₁,present,?_,h₂⟩
    · intro raw' eq
      obtain rfl := Option.some.inj (eq.symm.trans ent)
      exact preserved _ _ _
    · intro m' b' eq₁ eq₂
      obtain rfl := Option.some.inj (eq₁.symm.trans done₁)
      obtain rfl := Option.some.inj (eq₂.symm.trans step₁)
      exact carried _ _
  obtain ⟨last,done₂,h⟩ := ReportTry.path_from_leaves r x c a d pad pad leaves
  refine ⟨_,?_,h⟩
  exact Option.bind_eq_some_iff.mpr ⟨raw,ent,
    Option.bind_eq_some_iff.mpr ⟨m,done₁,
      Option.bind_eq_some_iff.mpr ⟨b,step₁,
        Option.bind_eq_some_iff.mpr ⟨last,done₂,rfl⟩⟩⟩⟩

end Fastpq.Security.CounterReturn
