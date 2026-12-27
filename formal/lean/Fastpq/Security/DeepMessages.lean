import Fastpq.Security.DeepScript

/-! Legal continuations from arbitrary parsed commitments. The parser
need not know any unqueried value. Its completion of a missing leaf is
fixed once for all prefixes. All challenges use the complete raw tape. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepScript
open Lean.Grind OpeningPrivacy FixedView FixedAirInputs FixedColumnGeometry
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
variable {B K M : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]

structure Reader (M B K : Type) extends Layers M K where
  base : M → K → Fin 301 → B
  quotient : M → K → K × K
  mask : M → K → K
  opened : M → OodAnswers K

variable (m : Map B K) (g : K) (read : Reader M B K)

def row (msg : M) : Row K := fun x i => m.apply (read.base msg x i)

def join (r : Row K) (msg : M) : Joined K :=
  DeepVerifier.join r ⟨read.quotient msg,read.mask msg,fun _ _ => none⟩

def startFri (w : Joined K) (z : K) (o : OodAnswers K) (r : K) : Script M :=
  let pred := DeepColumns.value w z (m.apply (rotation : B)*z) o r
  fri g read.toLayers (fun i => pred ((DeepVerifier.start m).position i))
    DeepFolds.stages (fun _ => [])

variable [DecidableEq K] (d : PublicData K)

def reveal (w : Joined K) (alpha : Fin 923 → K) (z : K) : Script M :=
  .draw 10 (fun msg => HonestVerifier.oodAccepts
    (AirNumerator.compiledAir d.ledger d.statement alpha (d.checker m)) z (read.opened msg) = true)
    (fun msg => decode (Tapes.scalar (Tapes.fp4 g)) (startFri m g read w z (read.opened msg)))

def pair (r : Row K) (alpha : Fin 923 → K) : Script M :=
  .draw 10 (fun _ => True) (fun msg =>
    decode (Tapes.ood (Tapes.fp4 g)) (reveal m g read d (join read r msg) alpha))

def protocol : Script M :=
  .draw 3698 (fun _ => True) (fun msg =>
    decode (Tapes.coefficientDraw (Tapes.fp4 g)) (pair m g read d (row m read msg)))

omit [Field K] [IsCharP K modulus] [DecidableEq K] in
theorem ood_tapes (f : List Nat → K) :
    (Tapes.ood f).tapes = Sampling.rawTapes 10 := by
  unfold Tapes.ood
  rw [raw_tapes,show 4+6 = 10 by decide]

omit [Field K] [IsCharP K modulus] [DecidableEq K] in
theorem coefficient_tapes (f : List Nat → K) :
    (Tapes.coefficientDraw f).tapes = Sampling.rawTapes 3698 := by
  simp only [Tapes.coefficientDraw,Tapes.vectorDraw,raw_tapes,show 4*923+6 = 3698 by decide]

theorem reveal_legal (w : Joined K) (alpha : Fin 923 → K) (z : K)
    (outside : ¬ ∃ b, m.apply b = z) {h : History} (ok : Legal (reveal m g read d w alpha z) h) :
    AfterPoint (Tapes.canonical 4 (Tapes.fp4 g)) (Compiled.points m) w
      (CandidateWidth.numerator m d alpha) z h := by
  unfold reveal at ok
  cases ok with
  | reject => exact .reject
  | @ask _ _ _ k msg valid branches =>
    have base : ∀ x ∈ Compiled.points m, ∃ b, m.apply b = x := by
      intro x hx
      obtain ⟨i,_,rfl⟩ := List.mem_map.mp hx
      exact ⟨_,rfl⟩
    apply AfterPoint.proceed (DeepColumns.claims m d alpha w base outside (read.opened msg) valid)
    let draw := Tapes.scalar (Tapes.fp4 g)
    let pred : K → K → K := DeepColumns.value w z (m.apply (rotation : B)*z) (read.opened msg)
    rw [← scalar_tapes (Tapes.fp4 g)] at branches
    rw [read_eq (hy := draw.positive) (scalar_tapes (Tapes.fp4 g)).symm k]
    obtain ⟨word,later⟩ := choose_words draw (fun raw r f =>
        Folds (Tapes.canonical 4 (Tapes.fp4 g)) (Compiled.points m)
          ((DeepVerifier.start m).check (pred r) f) f 131072 [16,16,8,8,4] (k raw)) (by
      intro raw hr r eq
      rw [DeepGeometry.initial]
      exact folds g read.toLayers _ DeepFolds.schedule (DeepPaths.initial m (pred r))
        (successful (branches raw hr) eq))
    apply BatchTree.batchRound (DeepVerifier.start m) (DeepVerifier.full m) draw word
      (fun raw hr e => unsuccessful (branches raw hr) e)
    intro raw hr r eq
    rw [DeepColumns.batch_value]
    exact later raw hr r eq

variable (sizes : FieldSizes B K) (root : g^4 = 7)

include sizes root in
theorem pair_legal (r : Row K) (alpha : Fin 923 → K) {h : History}
    (ok : Legal (pair m g read d r alpha) h) :
    PointTree (Tapes.canonical 4 (Tapes.fp4 g)) (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g)))
      (Compiled.points m) r (CandidateWidth.numerator m d alpha) h := by
  unfold pair at ok
  cases ok with
  | reject => exact .reject
  | @ask _ _ _ k msg _ branches =>
    let draw := Tapes.ood (Tapes.fp4 g)
    rw [← ood_tapes (Tapes.fp4 g)] at branches
    rw [read_eq (hy := draw.positive) (ood_tapes (Tapes.fp4 g)).symm k]
    apply PointTree.draw (w := join read r msg) (DeepVerifier.project_join r _)
      (Tapes.ood (Tapes.fp4 g)) (fun raw hr e => unsuccessful (branches raw hr) e)
    intro raw hr z eq
    exact reveal_legal m g read d _ alpha z (Goldilocks.decoded_ood m sizes root eq)
      (successful (branches raw hr) eq)

include sizes root in
theorem continuation {h : History} (ok : Legal (protocol m g read d) h) :
    Compiled.Continuation m d g h := by
  unfold protocol at ok
  cases ok with
  | reject => exact .reject
  | @ask _ _ _ k msg _ branches =>
    let draw := Tapes.coefficientDraw (Tapes.fp4 g)
    rw [← coefficient_tapes (Tapes.fp4 g)] at branches
    rw [read_eq (hy := draw.positive) (coefficient_tapes (Tapes.fp4 g)).symm k]
    apply Compiled.Continuation.row (word := row m read msg) (fun _ _ _ => ⟨_,rfl⟩)
      (fun raw hr e => unsuccessful (branches raw hr) e)
    intro raw hr alpha eq
    exact pair_legal m g read d sizes root (row m read msg) alpha (successful (branches raw hr) eq)

end
end Fastpq.Security.DeepScript


