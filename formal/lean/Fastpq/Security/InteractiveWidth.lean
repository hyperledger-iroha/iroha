import Fastpq.Security.InteractiveSoundness
import Fastpq.ProfileDegree
import Fastpq.HonestVerifier

/-! Width of the compiled q77 AIR on an arbitrary list candidate. The
enumeration before alpha only promises 131072 coefficients per retained
column. The honest masking bound of 65698 coefficients is not used here.
The public hash program already contains its structural quadratic guard.
We derive the mixed polynomial and the OOD check from that same program. -/

-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn compile()
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn numerator_degree_bounds(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn input_limb<
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::fn reconstruct_at<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(

namespace Fastpq.Security
namespace CandidateWidth
open Lean.Grind Fastpq.GraphDegree Fastpq.AirEvaluator Fastpq.QuadraticLedger
open Fastpq.FixedAirInputs Fastpq.FixedColumnGeometry Fastpq.OpeningPrivacy
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast

variable {K : Type} [Field K]

/-- Each degree-one input now contributes 131071 to the inclusive degree.
Substitution propagates this weight through every node, including constant
and linear subexpressions of a quadratic output. -/
private theorem register (input : Fin 620 → K → K)
    (inputs : ∀ i, Represented 131072 (input i)) (p : Program n) (i : Fin n) :
    Represented (131071*degree p i+1) (fun x => Program.denote (fun j => input j x) p i) := by
  induction p with
  | empty => exact i.elim0
  | emit p op ih =>
    induction i using Fin.lastCases with
    | cast j => simpa only [degree,Program.denote,Fin.lastCases_castSucc] using ih j
    | last =>
      simp only [degree,Program.denote,Fin.lastCases_last]
      have side (a b : Fin _) :
          max (131071*degree p a+1) (131071*degree p b+1) ≤
            131071*max (degree p a) (degree p b)+1 := by omega
      cases op with
      | constant v => exact PolynomialBounds.constant (v.toNat : K)
      | input j => exact inputs j
      | add a b => exact PolynomialBounds.mono (PolynomialBounds.add (ih a) (ih b)) (side a b)
      | sub a b => exact PolynomialBounds.mono (PolynomialBounds.sub (ih a) (ih b)) (side a b)
      | mul a b =>
        apply PolynomialBounds.mono (PolynomialBounds.mul (ih a) (ih b))
        simp only [step, productWidth, Nat.mul_add]
        split <;> omega

theorem hash_candidate (l : Ledger) (quadratic : maxDegree l.program = 2)
    (input : Fin 620 → K → K) (inputs : ∀ i, Represented 131072 (input i))
    (s : HashLedger.Slot) :
    Represented 327551 (fun x => HashLedger.evaluateSlot l (fun i => input i x)
      (fun i => phase x i.val) s) := by
  apply HashSlotDegree.slot_from_registers l input _ 262143 65409 _ HashSlotDegree.q77_phase s
  intro j
  simp only [graph_correct]
  apply PolynomialBounds.mono (register input inputs l.program j)
  have h := checked_quadratic l.program quadratic j
  omega

/-- Exclusive expression width at the proposed row bound, with the actual
periodic and sparse selector widths. This grading covers both rotated rows. -/
def smtWidth : Expr → Nat
  | .literal _ => 1
  | .cur _ | .next _ => 131072
  | .phase _ => 65409
  | .known _ => 65536
  | .plus a b | .minus a b => max (smtWidth a) (smtWidth b)
  | .times a b => productWidth (smtWidth a) (smtWidth b)

private theorem limb (o : Fin 24) : smtWidth (inputLimb o) ≤ 131072 := by
  have bit (i : Fin 32) : smtWidth (limbBit o i) = 131072 := by
    simp only [limbBit,inputBit]
    split <;> rfl
  have loop (bs : List (Fin 32)) (e : Expr) (w : Nat) (bound : smtWidth e ≤ 131072) :
      smtWidth ((bs.foldl (pack o) (e,w)).1) ≤ 131072 := by
    induction bs generalizing e w with
    | nil => exact bound
    | cons i bs ih =>
      apply ih
      change max (smtWidth e) (productWidth (smtWidth (limbBit o i)) 1) ≤ 131072
      rw [bit]
      exact Nat.max_le.mpr ⟨bound,by decide⟩
  exact loop _ _ _ (by decide : smtWidth (.literal 0) ≤ 131072)

private theorem active :
    smtWidth ((List.finRange 408).foldl
      (fun e p => e + Expr.phase ⟨p.val, by omega⟩) (.literal 0)) ≤ 65409 := by
  have loop (ps : List (Fin 408)) (e : Expr) (bound : smtWidth e ≤ 65409) :
      smtWidth (ps.foldl (fun e p => e + Expr.phase ⟨p.val, by omega⟩) e) ≤ 65409 := by
    induction ps generalizing e with
    | nil => exact bound
    | cons p ps ih => exact ih _ (Nat.max_le.mpr ⟨bound,Nat.le_refl 65409⟩)
  exact loop _ _ (by decide : smtWidth (.literal 0) ≤ 65409)

/-- At most one fixed coefficient times one linear row expression in every
SMT slot. In particular the cross-row window at either port is still linear. -/
theorem smt_candidate (s : Statement) (i : Fin 243) : smtWidth (smtExpr s i) ≤ 196607 := by
  by_cases z : i.val = 0
  · rw [smtExpr,if_pos z]
    exact Nat.le_trans (productWidth_mono active (Nat.le_refl 131072)) (by decide)
  rw [smtExpr,if_neg z]
  by_cases tag : i.val < 153
  · rw [dif_pos tag]
    exact (by decide : productWidth 65409 (max 131072 1) ≤ 196607)
  rw [dif_neg tag]
  by_cases marker : i.val < 155
  · rw [if_pos marker]
    exact (by decide : productWidth 65409 (max 131072 1) ≤ 196607)
  rw [if_neg marker]
  by_cases port : i.val < 171
  · rw [dif_pos port]
    have ports (p : Fin 2) (b : Fin 8) : smtWidth (portConstraint p b) ≤ 196607 := by
      unfold portConstraint
      simp only [smtWidth, Nat.max_le]
      have cell := limb (⟨(19+32*p.val+4*b.val)%24, by omega⟩ : Fin 24)
      have packed := productWidth_mono (Nat.le_refl 65409) cell
      exact ⟨⟨⟨Nat.le_trans packed (by decide),by decide⟩,by decide⟩,by decide⟩
    exact ports _ _
  rw [dif_neg port]
  dsimp only
  repeat' split
  all_goals simp only [smtWidth]; decide

private theorem smt_evaluation (s : K → Inputs K) (cur next : K → Fin 342 → K)
    (hc : ∀ i, Represented 131072 (fun x => cur x i))
    (hn : ∀ i, Represented 131072 (fun x => next x i))
    (hp : ∀ i, Represented 65409 (fun x => (s x).phases i))
    (hk : ∀ i, Represented 65536 (fun x => (s x).sparse i)) (e : Expr) :
    Represented (smtWidth e) (fun x => interpret (s x) (cur x) (next x) e) := by
  induction e with
  | literal n => exact PolynomialBounds.constant (n : K)
  | cur i => exact hc i
  | next i => exact hn i
  | phase i => exact hp i
  | known i => exact hk i
  | plus _ _ a b => exact PolynomialBounds.add a b
  | minus _ _ a b => exact PolynomialBounds.sub a b
  | times _ _ a b => exact PolynomialBounds.mul a b

private theorem reconstructed (r : Row K) (pub : K → Fin 41 → K)
    (hr : ∀ i, Represented 131072 (fun x => r x i))
    (hp : ∀ i, Represented 65409 (fun x => pub x i)) (i : Fin 342) :
    Represented 131072 (fun x => reconstruct (r x) (pub x) i) := by
  unfold reconstruct PublicColumns.reconstruct
  cases PublicColumns.slot i with
  | inl j => exact PolynomialBounds.mono (hp j) (by decide)
  | inr j => exact hr j

private theorem accumulate (fs : List (K → K)) (alpha : List K)
    (size : ∀ f ∈ fs, Represented 327551 f) (z : K → K) (hz : Represented 327551 z) :
    Represented 327551 (fun x => ((fs.map (fun f => f x)).zip alpha).foldl
      (fun acc p => acc + p.1*p.2) (z x)) := by
  induction fs generalizing alpha z with
  | nil => exact hz
  | cons f fs ih =>
    cases alpha with
    | nil => exact hz
    | cons a alpha =>
      exact ih alpha (fun g hg => size g (.tail _ hg)) _
        (PolynomialBounds.add hz (PolynomialBounds.scale (size f (.head _)) a))

variable {B : Type} [Field B] [IsCharP B modulus] [DecidableEq K]

/-- This is the same 923-slot AIR as `d.air m`, with a free transcript vector
and the actual rotation. No honest producer or trace extent occurs in it. -/
def numerator (m : Map B K) (d : PublicData K) (alpha : Fin 923 → K) (r : Row K) (x : K) :=
  AirNumerator.compiledAir d.ledger d.statement alpha (d.checker m)
    x (r x) (r (m.apply (rotation : B)*x))

theorem compiled (m : Map B K) (d : PublicData K) (alpha : Fin 923 → K)
    (r : Row K) (hr : ∀ i, Represented 131072 (fun x => r x i)) :
    Represented 327551 (numerator m d alpha r) := by
  let rotated := fun x => r (m.apply (rotation : B)*x)
  let cur := fun x => reconstruct (r x) (d.checker m x).publicCurrent
  let nxt := fun x => reconstruct (rotated x) (d.checker m x).publicNext
  have hc (i : Fin 342) : Represented 131072 (fun x => cur x i) :=
    reconstructed r _ hr (PublicColumns.public_degree (root (F := K))) i
  have hn (i : Fin 342) : Represented 131072 (fun x => nxt x i) :=
    reconstructed rotated _ (fun j => ColumnBounds.rotate (hr j) (m.apply (rotation : B)))
      (fun j => ColumnBounds.rotate (PublicColumns.public_degree (root (F := K)) j) (rotation : K)) i
  let input := fun (i : Fin 620) (x : K) => hashInput (cur x) (nxt x) i
  have hi (i : Fin 620) : Represented 131072 (input i) := by
    unfold input hashInput
    split
    · exact hc _
    · exact hn _
  let hash (q : HashLedger.Slot) (x : K) :=
    HashLedger.evaluateSlot d.ledger (fun i => input i x) (fun j => phase x j.val) q
  let smt (i : Fin 243) (x : K) := interpret (d.checker m x) (cur x) (nxt x) (smtExpr d.statement i)
  let fs := ordered (fun i => hash (.inl i)) (fun i => hash (.inr i)) smt
  have member (f : K → K) (h : f ∈ fs) : Represented 327551 f := by
    simp only [fs, ordered, List.mem_append, List.mem_ofFn] at h
    rcases h with ((⟨i,rfl⟩ | ⟨i,rfl⟩) | ⟨i,rfl⟩)
    · exact hash_candidate d.ledger d.quadratic input hi (.inl i)
    · exact hash_candidate d.ledger d.quadratic input hi (.inr i)
    · exact PolynomialBounds.mono
        (smt_evaluation (d.checker m) cur nxt hc hn HashSlotDegree.q77_phase
          (ColumnBounds.sparse_width m d) _) (Nat.le_trans (smt_candidate d.statement i) (by decide))
  obtain ⟨p,hp,ev⟩ := accumulate fs (List.ofFn alpha) member _
    (PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le _))
  refine ⟨p,hp,fun x => (ev x).trans ?_⟩
  let atX (f : K → K) := f x
  have order := (ordered_map atX (fun i => hash (.inl i)) (fun i => hash (.inr i)) smt).symm
  apply congrArg (mix (List.ofFn alpha)) order |>.trans
  rfl

/-- The exact width premise of `FalseAir`, proved for the compiled evaluator. -/
theorem width (m : Map B K) (d : PublicData K) (alpha : Fin 923 → K)
    {D : List K} {word r : Row K} (candidate : Candidate D word r) :
    Represented 327680 (numerator m d alpha r) :=
  PolynomialBounds.mono (compiled m d alpha r candidate.1) (by decide)

/-- Construct the q77 AIR premise from the remaining false-statement data.
The challenge decoding and the choice of a nonzero coordinate on one
violating subgroup row per candidate do not have to establish any degrees. -/
def falseAir (m : Map B K) (d : PublicData K) {A : Type} (alpha : A → Fin 923 → K)
    {D coins : List K} {word : Row K} {vectors : List A} {copies : Nat}
    (size : vectors.length = Game.k * copies) (positive : 0 < copies)
    (h : Row K → K) (roots : ∀ r, Candidate D word r → h r ^ 65536 = 1)
    (lines : ∀ r, Candidate D word r → CoordinateLines coins vectors copies
      (fun a => numerator m d (alpha a) r (h r))) :
    FalseAir coins D word vectors copies (fun a => numerator m d (alpha a)) :=
  ⟨size,positive,h,roots,lines,fun a _ candidate => width m d (alpha a) candidate⟩

/-- The scalar OOD check suffices for the semantic check in `Claims`, for
all supplied answers, including answers unrelated to an honest transcript. -/
theorem checked_claims (m : Map B K) (d : PublicData K) (alpha : Fin 923 → K)
    {D : List K} {w : Joined K} {z : K} {cols : Fin 303 → DeepColumn K}
    (valid : ∀ i, ColumnData D (cols i)) (source : ∀ i x, (cols i).source x = w x (some i))
    (first : ∀ i, (cols i).z = z)
    (second : ∀ i, (cols (Security.slot i)).zNext = m.apply (rotation : B)*z)
    (double : ∀ i, (cols (Security.slot i)).two = true)
    (accepted : HonestVerifier.oodAccepts
      (AirNumerator.compiledAir d.ledger d.statement alpha (d.checker m)) z
      ⟨fun i => (cols (Security.slot i)).line z,
       fun i => (cols (Security.slot i)).line (m.apply (rotation : B)*z),
       ((cols 301).line z,(cols 302).line z)⟩ = true) :
    Claims D w (numerator m d alpha) z cols := by
  refine ⟨valid,source,first,double,?_⟩
  intro r claims
  have cur : r z = fun i => (cols (Security.slot i)).line z := funext (fun i => (claims i).1)
  have nxt : r (m.apply (rotation : B)*z) =
      fun i => (cols (Security.slot i)).line (m.apply (rotation : B)*z) := by
    funext i
    simpa only [second] using (claims i).2
  rw [numerator,cur,nxt]
  unfold HonestVerifier.oodAccepts at accepted
  have test := _root_.of_decide_eq_true accepted
  exact test

end CandidateWidth
end Fastpq.Security
