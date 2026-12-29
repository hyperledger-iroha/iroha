import Fastpq.Security.ReportMachine

/-! Close the report path on arbitrary successful operands. This checks
all 14 caller words, both argument triples to memcpy, and the stack data
before those copies. The proof retains the hardware wrap at every ADD. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerificationWork {
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::struct VerifiedDeepProof {

namespace Fastpq.Security.ReportExecution
open Native.Abi (Relation)
open ReportMachine ReportCode VerifierReport
set_option maxRecDepth 32768
set_option maxHeartbeats 16000000

structure Snapshot where
  root : Option (List Nat)
  work : Option (List Nat)
  returned : Option (List Nat)
  calls : List Copy
  deriving Repr

def words (s : State) (a : Area) (k n : Nat) :=
  (List.range n).mapM fun i => match s.mem a (k+8*i) with
    | .num x => some x
    | _ => none

def inspect (s : State) : Snapshot :=
  ⟨words s .stack 0x21e0 4,words s .stack 0x2198 9,words s .result 0 14,s.copies.reverse⟩

def calls : List Copy :=
  [⟨.stack,0x2198,.stack,0x2200,72⟩,⟨.stack,0x21e0,.result,8,104⟩]

def snapshot (root : Nat) (w : Work) : Snapshot :=
  ⟨some (Codegen.limbs root),some (Codegen.counters w),
   some (0 :: (Codegen.limbs root ++ Codegen.counters w)),calls⟩

def wrap (x y : Nat) := (x+y)%Codegen.radix

def counts (x : Args) (l p h : Nat) : Work :=
  ⟨x.bytes,1,l,p,h,10,30920,x.folds,x.terminal⟩

def expected (x : Args) :=
  let l := x.firstLeaves+x.friLeaves
  let p := x.firstParents+x.friParents
  counts x l p (l+p+9+1)

def machineTrace (x : Args) :=
  let l := wrap x.firstLeaves x.friLeaves
  let p := wrap x.firstParents x.friParents
  let n := wrap l p
  let m := wrap n 9
  let t := wrap m 1
  ([decide (l < x.firstLeaves),decide (p < x.firstParents),decide (n < l),
    decide (m < n),decide (t < m)],snapshot x.root (counts x l p t))

def traceResult (r : Relation) (x : Args) :=
  (ReportMachine.trace (code r) 114 991 {mem := initial x}).map fun (bs,s) => (bs,inspect s)

theorem executed (r : Relation) (x : Args) :
    traceResult r x = some (machineTrace x) := by
  cases r <;> rfl

def execute (r : Relation) (x : Args) :=
  (run (code r) 114 991 {mem := initial x}).map inspect

theorem guarded (r : Relation) (x : Args) :
    execute r x = if (machineTrace x).1.any id then none else some (machineTrace x).2 := by
  rw [execute,trace_eq]
  have h := executed r x
  unfold traceResult at h
  obtain ⟨⟨bs,s⟩,tr,e⟩ := Option.map_eq_some_iff.mp h
  rw [tr,← e]
  cases h : bs.any id <;> simp [halt,h]

def Valid (x : Args) : Prop :=
  x.firstLeaves < 2^64 ∧ x.firstParents < 2^64 ∧ x.friLeaves < 2^64 ∧ x.friParents < 2^64

private theorem no_wrap {a b : Nat} (ha : a < 2^64) (hb : b < 2^64)
    (ok : ¬wrap a b < a) : wrap a b = a+b ∧ a+b < 2^64 := by
  have h := mt (BodyDecision.carry ha hb).mpr ok
  exact ⟨Nat.mod_eq_of_lt (Nat.lt_of_not_ge h),Nat.lt_of_not_ge h⟩

theorem checked (x : Args) (valid : Valid x) :
    (machineTrace x).1.any id = false ↔ (expected x).hashCalls < 2^64 := by
  simp only [machineTrace,List.any_cons,List.any_nil,id_eq,Bool.or_eq_false_iff,
    decide_eq_false_iff_not,expected,counts,and_true]
  obtain ⟨a,b,c,d⟩ := valid
  constructor
  · rintro ⟨l,p,n,m,t⟩
    obtain ⟨ls,hl⟩ := no_wrap a c l
    obtain ⟨ps,hp⟩ := no_wrap b d p
    rw [ls,ps] at n m t
    obtain ⟨ns,hn⟩ := no_wrap hl hp n
    rw [ns] at m t
    obtain ⟨ms,hm⟩ := no_wrap hn (by decide : 9 < 2^64) m
    rw [ms] at t
    exact (no_wrap hm (by decide : 1 < 2^64) t).2
  · intro h
    unfold wrap Codegen.radix
    rw [Nat.mod_eq_of_lt (show x.firstLeaves+x.friLeaves < 2^64 by omega),
      Nat.mod_eq_of_lt (show x.firstParents+x.friParents < 2^64 by omega),
      Nat.mod_eq_of_lt (show x.firstLeaves+x.friLeaves+(x.firstParents+x.friParents) < 2^64 by omega),
      Nat.mod_eq_of_lt (show x.firstLeaves+x.friLeaves+(x.firstParents+x.friParents)+9 < 2^64 by omega),
      Nat.mod_eq_of_lt h]
    omega

theorem unwrapped (x : Args) (fits : (expected x).hashCalls < 2^64) :
    (machineTrace x).2 = snapshot x.root (expected x) := by
  simp only [expected,counts] at fits
  simp only [machineTrace,wrap,Codegen.radix]
  rw [Nat.mod_eq_of_lt (show x.firstLeaves+x.friLeaves < 2^64 by omega),
    Nat.mod_eq_of_lt (show x.firstParents+x.friParents < 2^64 by omega),
    Nat.mod_eq_of_lt (show x.firstLeaves+x.friLeaves+(x.firstParents+x.friParents) < 2^64 by omega),
      Nat.mod_eq_of_lt (show x.firstLeaves+x.friLeaves+(x.firstParents+x.friParents)+9 < 2^64 by omega),
      Nat.mod_eq_of_lt fits]
  rfl

theorem outcome (r : Relation) (x : Args) (valid : Valid x) :
    execute r x = if (expected x).hashCalls < 2^64 then
      some (snapshot x.root (expected x)) else none := by
  rw [guarded]
  by_cases h : (expected x).hashCalls < 2^64
  · rw [(checked x valid).mpr h,unwrapped x h]
    simp [h]
  · have trap := mt (checked x valid).mp h
    cases e : (machineTrace x).1.any id with
    | true => simp [h]
    | false => exact False.elim (trap e)

theorem returned (r : Relation) (x : Args) (fits : (expected x).hashCalls < 2^64) :
    execute r x = some (snapshot x.root (expected x)) := by
  have ok : Valid x := by
    simp only [expected,counts] at fits
    unfold Valid
    omega
  rw [outcome r x ok]
  simp [fits]

end Fastpq.Security.ReportExecution
