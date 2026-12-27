import Fastpq.Security.AuthenticatedExecution
import Fastpq.Security.RuntimeStorage
import Fastpq.Security.NativeLoading

/-! Run the serial reservation list with an individual visitor result
for each field. A refusal terminates the walk at its first failed action.
The result describes the resource projection, with external allocations
and field results indexed by the corresponding event in the plan. -/

-- Rust: crates/norito/src/core.rs::fn try_decode_vec_with_capacity<
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core.rs::fn visit_sequence_plan<
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/compact_public_api.rs::fn verify_frame_committed(

namespace Fastpq.Security.NativeAdmission
open Fastpq.Security.Runtime Fastpq.Security.Runtime.Vec FieldRealization FixedAirInputs Implementation
open Native
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

abbrev Visits (α : Type) := Nat → Nat → Option α

def fields (read : Visits α) (i n : Nat) := List.ofFn fun j : Fin n => read i j.val

def completes (read : Visits α) (i : Nat) : Action → Bool
  | .check _ => true
  | .storage n _ => (fields read i n).all Option.isSome

def advance (read : Visits α) (alloc : Allocator) (i : Nat) (ids : List Address)
    (s : Store) : Action → Bool × Store
  | .check u => Runtime.event ids s u
  | .storage n w =>
    if n < 2^64 ∧ w < 2^64 then
      let r := Storage.run (alloc i) ids s w (fields read i n)
      (decide (r.status = .returned),r.after)
    else (false,s)

theorem advance_eq (read : Visits α) (alloc : Allocator) (i : Nat) (ids : List Address)
    (s : Store) (a : Action) :
    advance read alloc i ids s a =
      ((step (alloc i) ids s a).1 && completes read i a,(step (alloc i) ids s a).2) := by
  cases a with
  | check u =>
    cases eq : Runtime.event ids s u <;> simp [advance,step,representable,cost,eq,completes,allocated]
    split <;> simp_all
  | storage n w =>
    rw [advance]
    split
    · rename_i width
      have len : (fields read i n).length = n := List.length_ofFn
      have spec := Storage.refinement (alloc i) ids s w (fields read i n) (by omega) width.2
      dsimp only at spec ⊢
      rw [len] at spec
      exact Prod.ext (Bool.eq_iff_iff.mpr (by
        simp only [decide_eq_true_eq,Bool.and_eq_true,completes,spec.2.1])) spec.1
    · rename_i invalid
      simp [step,representable,show ¬(n < 2^64 ∧ w < 2^64 ∧ n*w < 2^64) from
        fun h => invalid ⟨h.1,h.2.1⟩]

def walk (read : Visits α) (alloc : Allocator) (i : Nat) (ids : List Address) (s : Store) :
    List Action → Bool × Store
  | [] => (true,s)
  | a :: tail =>
    let r := advance read alloc i ids s a
    if r.1 then walk read alloc (i+1) ids r.2 tail else r

def finished (read : Visits α) (i : Nat) : List Action → Bool
  | [] => true
  | a :: tail => completes read i a && finished read (i+1) tail

theorem walk_iff (read : Visits α) (alloc : Allocator) (i : Nat) (ids : List Address)
    (s : Store) (ops : List Action) (out : Store) :
    walk read alloc i ids s ops = (true,out) ↔
    execute alloc i ids s ops = (true,out) ∧ finished read i ops = true := by
  induction ops generalizing i s with
  | nil => simp [walk,execute,finished]
  | cons a tail ih =>
    rw [walk,advance_eq,execute,finished]
    cases h : step (alloc i) ids s a with
    | mk b next =>
      cases b <;> cases e : completes read i a <;> simp [ih]

theorem stop (read : Visits α) (alloc : Allocator) (i : Nat) (ids : List Address)
    (s : Store) (a : Action) (tail : List Action) (h : completes read i a = false) :
    walk read alloc i ids s (a::tail) = (false,(step (alloc i) ids s a).2) := by
  simp [walk,advance_eq,h]

def reserve (read : Visits α) (alloc : Allocator) (t : Thread) (n allocation start : Nat)
    (ops : List Action) :=
  let d := enterDecode t n allocation
  let r := walk read alloc 0 (layers d.scope.head start) d.store ops
  (r.1,restore t.scope { d with store := r.2 })

theorem reserve_iff (read : Visits α) (alloc : Allocator) (t : Thread) (n allocation start : Nat)
    (ops : List Action) :
    (reserve read alloc t n allocation start ops).1 = true ↔
      (storage alloc t n allocation start ops).1 = true ∧ finished read 0 ops = true := by
  have yes (r : Bool × Store) : r.1 = true ↔ ∃ out, r = (true,out) := by cases r; simp
  dsimp only [reserve,storage]
  rw [yes,yes]
  simp only [walk_iff,exists_and_right]

noncomputable section
variable (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
  (h : StatementVerifier.Program) (a : Submission) (log : Oracle.Table)
  (l : Codegen.Segment) (raw : RustLib.Failure → Fin 13 → Nat)
  {σ : Type} (f : VerifierReport.Event → σ) (r : Abi.Relation) (offset : UInt64)

/-- The same proof bytes must pass the resource walk and the loaded
verifier. There is just one decoded value on a successful path. -/
theorem decision_iff (read : Visits α) (alloc : Allocator) (t : Thread)
    (layout : NoritoScope.Layout) (archive start : Nat) (metered : Bool)
    (env : a.env = environment t layout archive metered) :
    let b := Codegen.submitted a l
    let s := wire p b
    (Link.LoadedImage.accepts v p h a log l raw f r offset = true ∧
      ∃ d, NoritoScope.decode a.env s = some d ∧ available alloc 0 (requests layout d) = true ∧
        finished read 0 (requests layout d) = true) ↔
    Implementation.admission s = true ∧ VerifierPolicy.envelope s.relation = true ∧
    ∃ d, ((s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
      NoritoProof.limits s.policy.proof d = true) ∧ s.bytes.length - 40 ≤ archive ∧
      (reserve read alloc t s.bytes.length s.policy.allocation start (requests layout d)).1 = true) ∧
      gate v p h b log d = true := by
  dsimp only
  have main := Link.decision_iff v p h a log l raw f r
  dsimp only at main
  rw [Link.LoadedImage.accepts_eq,main]
  simp only [reserve_iff]
  have dec (d : ProofArrays.DeepProof) := Runtime.Vec.admission alloc t layout archive start
    metered (wire p (Codegen.submitted a l)) d
  simp only [← env] at dec
  constructor
  · rintro ⟨⟨x,y,d,hd,hg⟩,e,he,ha,hv⟩
    obtain rfl := Option.some.inj (he.symm.trans hd)
    obtain ⟨bytes,size,store⟩ := (dec _).mpr ⟨hd,ha⟩
    exact ⟨x,y,_,⟨bytes,size,store,hv⟩,hg⟩
  · rintro ⟨x,y,d,⟨bytes,size,store,hv⟩,hg⟩
    obtain ⟨hd,ha⟩ := (dec d).mp ⟨bytes,size,store⟩
    exact ⟨⟨x,y,d,hd,hg⟩,d,hd,ha,hv⟩

/-- External outcomes and the initial decoder state. -/
structure Resources (α : Type) where
  read : Visits α
  alloc : Allocator
  thread : Thread
  layout : NoritoScope.Layout
  archive : Nat
  start : Nat
  metered : Bool

def accepted (m : Resources α) :=
  let b := Codegen.submitted a l
  let s := wire p b
  a.env = environment m.thread m.layout m.archive m.metered ∧
  Implementation.admission s = true ∧ VerifierPolicy.envelope s.relation = true ∧
  ∃ d, ((s.bytes = NoritoProof.encode d ∧ ProofArrays.preflight d = true ∧
    NoritoProof.limits s.policy.proof d = true) ∧ s.bytes.length - 40 ≤ m.archive ∧
    (reserve m.read m.alloc m.thread s.bytes.length s.policy.allocation m.start
      (requests m.layout d)).1 = true) ∧ gate v p h b log d = true

theorem loaded (m : Resources α) (ok : accepted v p h a log l m) :
    Link.LoadedImage.accepts v p h a log l raw f r offset = true ∧
    ∃ d, NoritoScope.decode a.env (wire p (Codegen.submitted a l)) = some d ∧
      available m.alloc 0 (requests m.layout d) = true ∧ finished m.read 0 (requests m.layout d) = true :=
  (decision_iff v p h a log l raw f r offset m.read m.alloc m.thread m.layout m.archive
    m.start m.metered ok.1).mpr ok.2

end
end Fastpq.Security.NativeAdmission
