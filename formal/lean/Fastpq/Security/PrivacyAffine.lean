import Fastpq.Security.PrivacyFiber

/-! Private next-row grading of the compiled q77 evaluator. A different grading
from the trace-polynomial degree check is needed: current and public cells are
constants, while all 301 private next cells vary along the same affine line.
An explicit degree-pass certificate concerns only the emitted hash program.
The SMT expressions, mixing and derivation of a single quartic check are local. -/

-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn compiled_hash_is_affine_in_every_private_next_column(
-- Rust: crates/fastpq_prover/src/backend/compact_hash_quotient.rs::fn numerator_degree_bounds(
-- Rust: crates/fastpq_prover/src/backend/air_degree.rs::fn evaluate_node_degrees(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn input_limb<
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn combined_slots<

namespace Fastpq.Security
open Lean.Grind Fastpq.AirEvaluator Fastpq.GraphDegree Fastpq.OpeningPrivacy
open Fastpq.QuerySampler (modulus)
open Sumeragi.Availability.Interpolation (evaluate)
attribute [local instance] Semiring.natCast

/-- Exclusive coefficient count in the private next-row direction. -/
def nextWidth : Expr → Nat
  | .literal _ | .cur _ | .phase _ | .known _ => 1
  | .next _ => 2
  | .plus a b | .minus a b => max (nextWidth a) (nextWidth b)
  | .times a b => productWidth (nextWidth a) (nextWidth b)

private theorem limbAffine (offset : Fin 24) : nextWidth (inputLimb offset) ≤ 2 := by
  have bitWidth (b : Fin 32) : nextWidth (limbBit offset b) ≤ 2 := by
    simp only [limbBit, inputBit]
    split <;> simp only [nextWidth] <;> decide
  have loop (bits : List (Fin 32)) (e : Expr) (a : Nat) (lim : nextWidth e ≤ 2) :
      nextWidth ((bits.foldl (pack offset) (e,a)).1) ≤ 2 := by
    induction bits generalizing e a with
    | nil => exact lim
    | cons b bits ih =>
      exact ih _ _ (Nat.max_le.mpr ⟨lim, Nat.le_trans
        (productWidth_mono (bitWidth b) (Nat.le_refl 1)) (by decide)⟩)
  exact loop _ _ _ (by decide : nextWidth (.literal 0) ≤ 2)

private theorem phaseConstant :
    nextWidth ((List.finRange 408).foldl
      (fun e p => e + Expr.phase ⟨p.val, by omega⟩) (.literal 0)) ≤ 1 := by
  have loop (phases : List (Fin 408)) (e : Expr) (lim : nextWidth e ≤ 1) :
      nextWidth (phases.foldl (fun e p => e + Expr.phase ⟨p.val, by omega⟩) e) ≤ 1 := by
    induction phases generalizing e with
    | nil => exact lim
    | cons p phases ih => exact ih _ (Nat.max_le.mpr ⟨lim,Nat.le_refl 1⟩)
  exact loop _ _ (Nat.le_refl 1)

/-- All 243 SMT slots admit affine restriction in the next cells, including
the packed port windows that straddle a physical row boundary. -/
theorem smtNextWidth (s : Statement) (i : Fin 243) : nextWidth (smtExpr s i) ≤ 2 := by
  by_cases zero : i.val = 0
  · rw [smtExpr, if_pos zero]
    exact Nat.le_trans (productWidth_mono phaseConstant (Nat.le_refl 1)) (by decide)
  rw [smtExpr, if_neg zero]
  by_cases tag : i.val < 153
  · rw [dif_pos tag]
    exact (by decide : productWidth 1 (max 1 1) ≤ 2)
  rw [dif_neg tag]
  by_cases marker : i.val < 155
  · rw [if_pos marker]
    exact (by decide : productWidth 1 (max 1 1) ≤ 2)
  rw [if_neg marker]
  by_cases port : i.val < 171
  · rw [dif_pos port]
    have bound (a : Fin 2) (b : Fin 8) : nextWidth (portConstraint a b) ≤ 2 := by
      unfold portConstraint
      simp only [nextWidth, Nat.max_le]
      have limb := limbAffine (⟨(19+32*a.val+4*b.val)%24, by omega⟩ : Fin 24)
      exact ⟨⟨⟨Nat.le_trans (productWidth_mono (Nat.le_refl 1) limb) (by decide),
        by decide⟩, by decide⟩, by decide⟩
    exact bound _ _
  rw [dif_neg port]
  dsimp only
  repeat' split
  all_goals simp only [nextWidth]; decide

/-- Exactly the 310 current cells and 41 omitted next cells are constants
in the 620-input hash graph. -/
def privateNextWidths (i : Fin 620) : Nat :=
  if h : i.val < 310 then 1 else
    (PublicColumns.slot ⟨i.val - 310, by omega⟩).elim (fun _ => 1) (fun _ => 2)

/-- A finite certificate checked by the actual register and slot degree passes.
Widths count coefficients. Mask width one fixes all phase selectors. -/
def HashNextCertificate (l : Ledger) : Prop :=
  ∃ limit reg, evaluateDegrees limit privateNextWidths l.program = some reg ∧
    ∀ s, ∃ out, HashSlotDegree.bound limit l reg 1 s = some out ∧ out ≤ 2

private def slotPass (limit : Nat) (l : Ledger) (reg : Fin l.count → Nat)
    (s : HashLedger.Slot) : Bool :=
  match HashSlotDegree.bound limit l reg 1 s with
  | none => false
  | some out => decide (out ≤ s.elim (fun _ => 1) (fun _ => 2))

/-- An executable certificate check using the two Rust thresholds. All 597
local slots have width at most one, all 83 edge slots at most two. -/
def checkNextHash (limit : Nat) (l : Ledger) : Bool :=
  match evaluateDegrees limit privateNextWidths l.program with
  | none => false
  | some reg =>
    (List.finRange 597).all (fun i => slotPass limit l reg (.inl i)) &&
    (List.finRange 83).all (fun i => slotPass limit l reg (.inr i))

theorem checkNextHash_sound (limit : Nat) (l : Ledger) (ok : checkNextHash limit l) :
    HashNextCertificate l := by
  unfold checkNextHash at ok
  cases graph : evaluateDegrees limit privateNextWidths l.program with
  | none => simp [graph] at ok
  | some reg =>
    simp only [graph, Bool.and_eq_true, List.all_eq_true] at ok
    refine ⟨limit,reg,graph,fun s => ?_⟩
    have checked : slotPass limit l reg s := by
      cases s with
      | inl i => exact ok.1 i (List.mem_finRange i)
      | inr i => exact ok.2 i (List.mem_finRange i)
    unfold slotPass at checked
    cases slot : HashSlotDegree.bound limit l reg 1 s with
    | none => simp [slot] at checked
    | some out =>
      simp only [slot, decide_eq_true_eq] at checked
      refine ⟨out, rfl, Nat.le_trans checked ?_⟩
      cases s <;> simp

variable {K B : Type} [Field K] [Field B]

private theorem interpretNext (fixed : Inputs K) (cur : Fin 342 → K) (next : K → Fin 342 → K)
    (hn : ∀ i, Represented 2 (fun t => next t i)) (e : Expr) :
    Represented (nextWidth e) (fun t => interpret fixed cur (next t) e) := by
  induction e with
  | literal n => exact PolynomialBounds.constant (n : K)
  | cur i => exact PolynomialBounds.constant _
  | next i => exact hn i
  | phase i => exact PolynomialBounds.constant _
  | known i => exact PolynomialBounds.constant _
  | plus _ _ a b => exact PolynomialBounds.add a b
  | minus _ _ a b => exact PolynomialBounds.sub a b
  | times _ _ a b => exact PolynomialBounds.mul a b

def along (v w : PrivateRow K) (t : K) (j : Fin 301) : K := v j + t * w j

private theorem affineCell (v w : PrivateRow K) (j : Fin 301) :
    Represented 2 (fun t => along v w t j) :=
  ⟨[v j,w j], Nat.le_refl 2, fun t => by
    simp only [evaluate, along, Semiring.mul_zero, Semiring.add_zero]⟩

private theorem reconstructed (v w : PrivateRow K) (p : Fin 41 → K) (i : Fin 342) :
    Represented ((PublicColumns.slot i).elim (fun _ => 1) (fun _ => 2))
      (fun t => reconstruct (along v w t) p i) := by
  unfold reconstruct PublicColumns.reconstruct
  cases PublicColumns.slot i with
  | inl j => exact PolynomialBounds.constant _
  | inr j => exact affineCell v w j

private theorem mixedNext (fs : List (K → K)) (alphas : List K)
    (width : ∀ f ∈ fs, Represented 2 f) :
    Represented 2 (fun t => mix alphas (fs.map (fun f => f t))) := by
  have fold (fs : List (K → K)) (alphas : List K) (z : K → K) (hz : Represented 2 z)
      (bound : ∀ f ∈ fs, Represented 2 f) :
      Represented 2 (fun t => ((fs.map (fun f => f t)).zip alphas).foldl
        (fun acc p => acc + p.1*p.2) (z t)) := by
    induction fs generalizing z alphas with
    | nil => exact hz
    | cons f fs ih =>
      cases alphas with
      | nil => exact hz
      | cons a alphas =>
        exact ih alphas _ (PolynomialBounds.add hz (PolynomialBounds.scale (bound f (.head _)) a))
          (fun g hg => bound g (.tail _ hg))
  exact fold fs alphas _ (PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le _)) width

/-- The full 923-slot restriction, with the actual public columns reconstructed
and the compiled mask runs applied before mixing by the transcript alphas. -/
theorem compiledNextWidth (l : Ledger) (cert : HashNextCertificate l)
    (s : Statement) (alpha : Fin 923 → K) (publicAt : K → Inputs K)
    (x : K) (current v w : PrivateRow K) :
    Represented 2 (fun t => AirNumerator.compiledAir l s alpha publicAt x current (along v w t)) := by
  let fixed := publicAt x
  let cur := reconstruct current fixed.publicCurrent
  let nxt := fun t => reconstruct (along v w t) fixed.publicNext
  let input := fun i t => hashInput cur (nxt t) i
  have bound (i) : Represented (privateNextWidths i) (input i) := by
    simp only [input, hashInput, privateNextWidths]
    split
    · exact PolynomialBounds.constant _
    · exact reconstructed _ _ _ _
  let hash (q : HashLedger.Slot) (t : K) :=
    HashLedger.evaluateSlot l (fun j => input j t) fixed.phases q
  have hb (q) : Represented 2 (hash q) := by
    obtain ⟨limit,reg,graph,passes⟩ := cert
    obtain ⟨out,ok,small⟩ := passes q
    exact PolynomialBounds.mono (HashSlotDegree.slot_sound limit l input privateNextWidths
      (fun j _ => fixed.phases j) 1 bound (fun _ => PolynomialBounds.constant _) graph q ok) small
  have nb (i) : Represented 2 (fun t => nxt t i) := by
    exact PolynomialBounds.mono (reconstructed _ _ _ i) (by cases PublicColumns.slot i <;> simp)
  let smt := fun i t => interpret fixed cur (nxt t) (smtExpr s i)
  have sb (i) : Represented 2 (smt i) :=
    PolynomialBounds.mono (interpretNext fixed cur nxt nb _) (smtNextWidth s i)
  let fs := ordered (fun i => hash (.inl i)) (fun i => hash (.inr i)) smt
  have member (f : K → K) (h : f ∈ fs) : Represented 2 f := by
    simp only [fs, ordered, List.mem_append, List.mem_ofFn] at h
    rcases h with ((⟨i, rfl⟩ | ⟨i, rfl⟩) | ⟨i, rfl⟩)
    · exact hb (.inl i)
    · exact hb (.inr i)
    · exact sb i
  obtain ⟨p, hp, eval⟩ := mixedNext fs (List.ofFn alpha) member
  refine ⟨p,hp,fun t => (eval t).trans ?_⟩
  let atT (f : K → K) := f t
  have mapped := (ordered_map atT (fun i => hash (.inl i)) (fun i => hash (.inr i)) smt).symm
  apply congrArg (mix (List.ofFn alpha)) mapped |>.trans
  rfl

private theorem lineLaw {f : K → K} (width : Represented 2 f) (t : K) :
    f t = f 0 + t * (f 1 - f 0) := by
  obtain ⟨p,hp,eq⟩ := width
  rw [← eq, ← eq, ← eq]
  cases p with
  | nil => simp only [evaluate]; grind only
  | cons a p =>
    cases p with
    | nil => simp only [evaluate]; grind only
    | cons b p =>
      have nil : p = [] := List.length_eq_zero_iff.mp (by simp only [List.length_cons] at hp; omega)
      rw [nil]
      simp only [evaluate]
      grind only

def LineRestrictions (f : PrivateRow K → K) : Prop :=
  ∀ v w, Represented 2 (fun t => f (along v w t))

private theorem lineChord {f : PrivateRow K → K} (bounded : LineRestrictions f)
    (v w : PrivateRow K) (t : K) :
    f (along v (fun i => w i - v i) t) = f v + t * (f w - f v) := by
  have h0 : along v (fun i => w i - v i) 0 = v := by
    funext i
    simp only [along, Semiring.zero_mul, Semiring.add_zero]
  have h1 : along v (fun i => w i - v i) 1 = w := by
    funext i
    simp only [along]
    grind only
  have law := lineLaw (bounded v (fun i => w i - v i)) t
  simpa only [h0,h1] using law

private theorem midpoint [IsCharP K modulus] {f : PrivateRow K → K}
    (bounded : LineRestrictions f) (v w : PrivateRow K) :
    f (fun i => v i + w i) = f v + f w - f (fun _ => 0) := by
  have nz : (2:K) ≠ 0 := by
    rw [← Semiring.natCast_eq_ofNat 2]
    exact fun eq => (by decide : (2:Nat) ≠ 0)
      ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide : 2 < modulus)).mp eq)
  have inv := Field.mul_inv_cancel nz
  let half := (2:K)⁻¹
  have midpoint : along v (fun i => w i - v i) half =
      along (fun _ => 0) (fun i => (v i + w i) - 0) half := by
    funext i
    simp only [along, half]
    grind only
  have lhs := lineChord bounded v w half
  have rhs := lineChord bounded (fun _ => 0) (fun i => v i + w i) half
  rw [midpoint] at lhs
  have eq := lhs.symm.trans rhs
  unfold half at eq
  grind only

theorem affineResponse [IsCharP K modulus] {f : PrivateRow K → K} (bounded : LineRestrictions f)
    (v w : PrivateRow K) (t : K) :
    f (along v w t) = f v + t * (f w - f (fun _ => 0)) := by
  have h := lineChord bounded v (fun i => v i + w i) t
  have same : (fun i => v i + w i - v i) = w := by funext i; grind only
  rw [same,midpoint bounded v w] at h
  grind only

/-- The slope of the mixed equation is F-linear in the direction. This
constructs the actual check whose kernel preserves that one quotient total. -/
def nextRowCheck [IsCharP K modulus] (m : Map B K) (f : PrivateRow K → K)
    (bounded : LineRestrictions f) : RowCheck m where
  read w := f (fun j => m.apply (w j)) - f (fun _ => 0)
  linear := by
    intro a r t
    have chord := lineChord bounded (fun j => m.apply (t j)) (fun j => m.apply (r j)) (m.apply a)
    have move := midpoint bounded (fun j => m.apply (t j))
      (fun j => m.apply a * (m.apply (r j) - m.apply (t j)))
    have agreement := move.symm.trans chord
    simp only [m.mul, OpeningPrivacy.mapSub]
    have combine (u v d z s : K) (h : u+d-z = u+s*(v-u)) :
        d-z = s*((v-z)-(u-z)) := by grind only
    exact combine _ _ _ _ _ agreement


/-- For the q77 root and any compiled ledger passing the private-next degree
pass, supply the affine premise of q77HiddenBounds at every reserved y. -/
theorem compiledNextAffine [IsCharP B modulus] [IsCharP K modulus] [DecidableEq K]
    (m : Map B K) (d : FixedAirInputs.PublicData K) (cert : HashNextCertificate d.ledger)
    (known : K → PrivateRow K) (nodes : List K) (z y : K) :
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    ∃ c : RowCheck m, nextAffine m (d.air m) nodes rot z y known c := by
  intro rot
  let f := fun r => d.air m (rot⁻¹*y) (known (rot⁻¹*y)) r
  have bounded : LineRestrictions f := fun v w =>
    compiledNextWidth d.ledger cert d.statement d.alphas (d.checker m) _ _ v w
  refine ⟨nextRowCheck m f bounded, ?_⟩
  have nz : rot ≠ 0 := by
    intro eq
    have eq0 := m.injective (eq.trans m.zero.symm)
    rw [(Geometry.initial_domain (F := B)).2.2] at eq0
    exact (by decide : (0xbe5b4f4b47ee4647 : Nat) ≠ 0)
      ((IsCharP.natCast_eq_zero_iff_of_lt modulus (by decide)).mp eq0)
  intro u _ eq v t w
  have pred : u = rot⁻¹*y := by
    rw [← eq, ← Semiring.mul_assoc, Field.inv_mul_cancel nz, Semiring.one_mul]
  rw [pred]
  exact affineResponse bounded v (fun j => m.apply (w j)) t

set_option exponentiation.threshold 320 in
/-- Combined q77 conditional event bounds from an executable grading pass over
the compiled ledger. The caller identifies the conditional coin population and
the successful-guess subevents. No semantic affine premise remains. -/
theorem compiledHiddenBounds [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
    (m : Map B K) (σ : Map K K) (sizes : FieldSizes B K) (distinct : sizes.extension.Nodup)
    (frobenius : ∀ x, σ.apply x = x^modulus)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    (period : ∀ x, σ.apply (σ.apply (σ.apply (σ.apply x))) = x)
    {tape indices : List Nat} (decoded : QuerySampler.decode tape = some indices)
    (z : K) (ood : ¬ ∃ b, m.apply b = z) (i : Nat)
    (d : FixedAirInputs.PublicData K) (limit : Nat) (ok : checkNextHash limit d.ledger)
    (w : FixedAirInputs.Witness m d) (known : K → PrivateRow K) (total : K → K)
    (coins : List (OpeningView.Pads B)) (unique : coins.Nodup)
    (answers : FixedView.OodAnswers K) (composition : FixedView.CompositionPad K)
    (rowWin : OpeningView.Pads B → Bool) (rowGuessValue : PrivateRow K)
    (joinedWin : K → OpeningView.Pads B → Bool) (guess : K → (K × K) × K) :
    let nodes := indices.map fun j => m.apply (queryPoint j)
    let rot := m.apply ((Geometry.initialRoot : B)^128)
    let x := m.apply (queryPoint i)
    x ∉ nodes →
    (∀ r, r ∈ coins ↔ retained m w.trace (d.air m) nodes rot z known total r) →
    (∀ r ∈ coins, rowWin r → OpeningView.row m w.trace r x = rowGuessValue) →
    (∀ t r, r ∈ coins → joinedWin t r →
      (guess t).2 + CompositionView.batched z (rot*z) t x (OpeningView.row m w.trace r x)
        (guess t).1 answers = padEval identityMap composition x) →
    modulus^297 * coins.countP rowWin ≤ coins.length ∧
      (sizes.extension.map (fun t => coins.countP (joinedWin t))).sum ≤ 39 * coins.length := by
  intro nodes rot x hidden
  exact q77HiddenBounds m σ sizes distinct frobenius fixed period decoded z ood i
    w.trace (d.air m) known total coins unique answers composition rowWin rowGuessValue
    joinedWin guess hidden (compiledNextAffine m d (checkNextHash_sound limit _ ok) known nodes z)

end Fastpq.Security
