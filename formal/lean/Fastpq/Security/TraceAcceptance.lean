import Fastpq.Security.FrameBinding
import Fastpq.Security.TraceSchedules
import Fastpq.Security.VerifierTrace

/-! Remove the recorded-log comparison from the statement of acceptance.
A typed log is accepted under some worker schedule exactly when the
unguarded verifier succeeds and the callbacks form a legal execution. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn verify_parallel_with<
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(

namespace Fastpq.Security.VerifierTrace
open FieldRealization FixedAirInputs VerifierSchedule
open FrameBinding (labels)
open DeepEndToEnd (verifyAttempt)
noncomputable section

variable (v : Verifier.Profile Base Extension) (pub : Nat → PublicData Extension)
  (x : Input) {log : Oracle.Table} {q : Receipt}

/-- Neither the attempt nor its arithmetic depends on a scheduler.
Only the actual order of the hash callbacks may vary. -/
def direct (q : Receipt) := build v labels pub x (read v.g q) q.queries true

def runWith (log : Oracle.Table) (sched : TraceCalls.Scheduler) :=
  let r := receipt x log
  build v labels pub x (read v.g r) r.queries
    (decide (log = TraceCalls.record sched (direct v pub x r) r))

theorem installed (d : Oracle.Table) :
    runWith v pub x d x.scheduler = attempt v labels pub x d := rfl

private theorem accepted_eq (sched : TraceCalls.Scheduler) (typed : Typed log)
    (ok : verifyAttempt (runWith v pub x log sched) log = some q) :
    runWith v pub x log sched = direct v pub x q ∧
      log = TraceCalls.record sched (direct v pub x q) q := by
  have same : receipt x log = q := by
    rw [receipt,prefix_eq x log ok]
    rfl
  simp only [runWith,same] at ok ⊢
  have gate := (VerifierSchedule.accepted typed ok).checked
  change VerifierSchedule.gate (WalkRefinement.owners
    (owners v pub x (decide (log = TraceCalls.record sched (direct v pub x q) q)))
    (direct v pub x q).chain) q.prior.responses q.queries = true at gate
  unfold VerifierSchedule.gate at gate
  split at gate
  · simp only [WalkRefinement.owners,owners,Bool.and_eq_true] at gate
    rw [gate.2.1]
    exact ⟨rfl,of_decide_eq_true gate.2.1⟩
  · contradiction

/-- This is an equivalence for each receipt, including order, duplicate
reads, shared ancestors and fold collisions. -/
theorem coverage (typed : Typed log) :
    (verifyAttempt (direct v pub x q) log = some q ∧
      MerkleExecution.Execution (direct v pub x q) q log) ↔
    ∃ sched, verifyAttempt (runWith v pub x log sched) log = some q := by
  constructor
  · rintro ⟨accepted,exec⟩
    obtain ⟨sched,eq⟩ := (TraceCalls.exact _ _ _).mp exec
    have same : receipt x log = q := by
      rw [receipt,prefix_eq x log accepted]
      rfl
    exact ⟨sched,by simpa only [runWith,same,decide_eq_true eq.symm] using accepted⟩
  · rintro ⟨sched,accepted⟩
    obtain ⟨ok,eq⟩ := accepted_eq v pub x sched typed accepted
    rw [ok] at accepted
    exact ⟨accepted,(TraceCalls.exact _ _ _).mpr ⟨sched,eq.symm⟩⟩

/-- The length bound applies directly to every successful callback run.
No uniqueness of the digests or reduction to distinct addresses is needed. -/
theorem cost (typed : Typed log) (ok : verifyAttempt (direct v pub x q) log = some q)
    (exec : MerkleExecution.Execution (direct v pub x q) q log) : log.length ≤ 5993 :=
  MerkleExecution.budget typed ok exec

end
end Fastpq.Security.VerifierTrace

-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn for_challenge(&self, lambda:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn base_value_at(&self, point:
-- Rust: crates/fastpq_prover/src/field.rs::fn dot_base(

namespace Fastpq.Security.VerifierTrace
open Lean.Grind FieldRealization CompositionEvaluation FixedAirInputs FixedColumnGeometry
open Fastpq.FieldExtension (Coefficients evaluate)
attribute [local instance] Semiring.natCast
noncomputable section

def word (x : Base) := BitVec.ofNat 64 (FieldRealization.repr x)
def registers (x : Extension) : Coefficients (BitVec 64) :=
  (FieldRealization.limbs x).map (BitVec.ofNat 64)

private theorem fit (x : Base) : (word x).toNat = FieldRealization.repr x :=
  Nat.mod_eq_of_lt (Nat.lt_trans (repr_lt x) (by decide : QuerySampler.modulus < 2^64))

private theorem unpack (x : Extension) :
    evaluate ((registers x).map BitVec.toNat) g = x := by
  have eq : (registers x).map BitVec.toNat = FieldRealization.limbs x := by
    change Coefficients.mk (word x.x.x).toNat (word x.y.x).toNat (word x.x.y).toNat
      (word x.y.y).toNat = _
    rw [fit,fit,fit,fit]
    rfl
  rw [eq,encode_limbs]

variable (v : Verifier.Profile Base Extension)

private theorem embed_word (x : Base) : ((word x).toNat : Extension) = v.m.apply x := by
  have nat (n : Nat) : (n : Extension) = v.m.apply (n : Base) := by
    induction n with
    | zero => rw [Semiring.natCast_zero,Semiring.natCast_zero,v.m.zero]
    | succ n ih =>
      rw [Semiring.natCast_succ,Semiring.natCast_succ,v.m.add,v.m.one,ih]
  rw [fit,nat,of_repr]

/-- Reconstruct all four weighted limbs from the 301 canonical CPU words.
The register order here is also the order used to encode the leaf. -/
theorem native_row (lam : Extension) (r : Fin 301 → Base) :
    evaluate (nativeBatchRow (registers lam) (fun j => word (r j))) g =
      weighted lam (fun j => v.m.apply (r j)) := by
  rw [native_row_eq_weighted _ _ _ root,unpack]
  exact congrArg (weighted lam) (funext (fun j => embed_word v (r j)))

/-- The first value consumed by the walk is the native batched query
followed by one multiplication by lambda and the addition of the mask. -/
theorem initial_value (pub : Nat → PublicData Extension) (x : Input)
    (q : VerifierSchedule.Receipt) (i : Nat) :
    let a := read v.g q
    let l := a.lam
    let y := (DeepVerifier.start v.m).position i
    let next := v.m.apply (rotation : Base) * a.z
    let row := evaluate (nativeBatchRow (registers l) (fun j => word (x.row i j))) g
    let interp := line a.z next y (weighted l x.ood.current) (weighted l x.ood.next)
    let quotient := ((x.pair i).low + (l*l)*(x.pair i).high) -
      (x.ood.quotient.1 + (l*l)*x.ood.quotient.2)
    (direct v pub x q).chain.valueAt i =
      (((row - interp)*(1+l*(y*y)) + quotient*(l^602*(1+l*y))*(y-next)) *
      ((y-a.z)*(y-next))⁻¹) * l + (x.pair i).mask := by
  dsimp only
  change value v x (read v.g q) i = _
  rw [value,optimized_formula,native_row v]

end
end Fastpq.Security.VerifierTrace
