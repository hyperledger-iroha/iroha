import Fastpq.Security.DeepInputs

/-! The q77 out-of-domain check after canonical field decoding.
The statement and compiled ledger fix the public reconstruction and AIR.
Two retained rows of 301 entries and two quotient chunks are fixed by
the type of the opening. The coefficient and residue counts are checked
before the left-to-right accumulation. A separate lemma discharges the
point and trace-generator checks for the decoded profile. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const CONSTRAINTS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const TRACE_ROWS:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn new(z: F, trace_root:
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn reconstruct_at<
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(

namespace Fastpq.Security.DeepOOD
open Lean.Grind OpeningPrivacy FixedView FixedAirInputs FixedColumnGeometry
open VerifierSchedule (Owners Receipt Fp4)
open QuerySampler (modulus)
open NumeratorDomain (powPow)
noncomputable section
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus]
  [DecidableEq K] {ctx : Nat} {g : K} {q : Receipt}

variable (m : Map B K)

/-- Arithmetic loop in check_ood. The fixed public columns are reconstructed
at the evaluation point and its rotation by the AIR input checker. -/
def ood (d : PublicData K) (generator : K) (o : OodAnswers K)
    (alpha : VerifierSchedule.Vector) (point : Fp4) : Bool :=
  let alphas := alpha.map (Tapes.fp4 generator)
  let z := Tapes.fp4 generator point
  if alphas.length = 923 then
    let residues := AirEvaluator.residues d.ledger d.statement (d.checker m z) o.current o.next
    if residues.length = 923 then
      let numerator := (residues.zip alphas).foldl (fun sum pair => sum + pair.1 * pair.2) 0
      let zToN := z^65536
      let quotientAtZ := o.quotient.1 + zToN * o.quotient.2
      decide (numerator = (zToN - 1) * quotientAtZ)
    else false
  else false

def owners (d : PublicData K) (generator : K) (o : OodAnswers K) (base : Owners) : Owners :=
  { base with ood := ood m d generator o }

/-- Exactly 923 terms enter the zip, including the last SMT constraint. -/
theorem terms (d : PublicData K) (o : OodAnswers K) (z : K)
    (alpha : VerifierSchedule.Vector) {a : Fin 923 → K}
    (matchAlpha : alpha.map (Tapes.fp4 g) = List.ofFn a) :
    alpha.length = 923 ∧
    ((AirEvaluator.residues d.ledger d.statement (d.checker m z) o.current o.next).zip
      (alpha.map (Tapes.fp4 g))).length = 923 := by
  have size := congrArg List.length matchAlpha
  rw [List.length_map,List.length_ofFn] at size
  exact ⟨size,by rw [List.length_zip,AirEvaluator.residues_length,List.length_map,size,Nat.min_self]⟩

theorem agrees (d : PublicData K) (o : OodAnswers K) {a : Fin 923 → K} {z : K}
    {alpha : VerifierSchedule.Vector} {point : Fp4}
    (matchAlpha : alpha.map (Tapes.fp4 g) = List.ofFn a) (matchZ : Tapes.fp4 g point = z) :
    ood m d g o alpha point = HonestVerifier.oodAccepts
      (AirNumerator.compiledAir d.ledger d.statement a (d.checker m)) z o := by
  simp only [ood,matchAlpha,matchZ,List.length_ofFn,AirEvaluator.residues_length,if_true]
  rfl

variable (pub : Nat → PublicData K)

theorem callback (base : Owners)
    (a : DeepDraws.Decoded g ctx q.prior.links q.prior.responses) (o : OodAnswers K)
    (impl : base.ood = ood m (pub ctx) g o) : DeepInputs.Callback m pub (q := q) base a o := by
  intro alpha point matchAlpha matchZ
  rw [impl]
  exact agrees m (pub ctx) o matchAlpha matchZ

theorem installed (base : Owners)
    (a : DeepDraws.Decoded g ctx q.prior.links q.prior.responses) (o : OodAnswers K) :
    DeepInputs.Callback m pub (q := q) (owners m (pub ctx) g o base) a o :=
  callback m pub (q := q) _ a o rfl

omit [Field K] [DecidableEq K] in
theorem trace_order : (rotation : B)^65536 = 1 ∧ (rotation : B)^32768 ≠ 1 := by
  constructor
  · rw [rotation,powPow]
    exact (Geometry.initial_domain (F := B)).1
  · intro half
    have same : (root 256 : B) = root 0 := by
      rw [root,root,Semiring.pow_zero,phaseGenerator,powPow]
      exact half
    exact (by decide : (256:Nat) ≠ 0) (root_distinct (by decide) (by decide) same)

variable [IsCharP K modulus]

omit [DecidableEq K] in
/-- The OOD tape and the fixed rotation imply the geometric preconditions
of OodPair.new, independently of the quotient identity being tested. -/
theorem points (sizes : FieldSizes B K) (quartic : g^4 = 7)
    (a : DeepDraws.Decoded g ctx q.prior.links q.prior.responses) :
    (¬ ∃ b, m.apply b = a.z) ∧ (rotation : B)^65536 = 1 ∧ (rotation : B)^32768 ≠ 1 ∧
    m.apply (rotation : B) * a.z ≠ a.z := by
  have outside := Goldilocks.decoded_ood m sizes quartic a.zEq
  exact ⟨outside,trace_order.1,trace_order.2,(CompositionView.nonsingular m a.z outside).1⟩

end
end Fastpq.Security.DeepOOD
