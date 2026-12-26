import Fastpq.Security.InteractiveAir
import Fastpq.Security.Game

/-! Appendix C.2: adaptive verifier histories. The committed word after a
challenge can depend on the entire raw tape. Finite field-tape balance,
the weighted agreement theorem, and the relation/decoder correspondence
remain explicit parameters. The final query tape uses the checked decoder. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(

namespace Fastpq.Security
open Game Lean.Grind Fastpq.GraphDegree
noncomputable section
open scoped Classical
variable {K A : Type}

abbrev History := Tree (List Nat)

/-- A subuniform decoding law. An exhausted tape is never a successful outcome.
The statement permits different lists of raw words for different rounds. -/
structure Draw (coins : List A) where
  tapes : List (List Nat)
  positive : 0 < tapes.length
  decode : List Nat → Option A
  balanced : ∀ event : A → Prop,
    (tapes.countP fun t => decide (∃ a, decode t = some a ∧ event a)) * coins.length ≤
      tapes.length * tally coins (fun a => flag (event a))

def Draw.ask {coins : List A} (d : Draw coins) (next : List Nat → History) :=
  Tree.read d.tapes d.positive next

theorem decoded_step {coins : List A} (d : Draw coins)
    {next : List Nat → History} (event : A → Prop) {count denominator copies : Nat}
    {rest : List Rat} (pos : 0 < denominator) (mul : 0 < copies)
    (size : coins.length = denominator * copies)
    (rare : tally coins (fun a => flag (event a)) ≤ count * copies)
    (abort : ∀ raw ∈ d.tapes, d.decode raw = none → next raw = .stop false)
    (good : ∀ raw ∈ d.tapes, ∀ a, d.decode raw = some a → ¬ event a → Safe (next raw) rest) :
    Safe (d.ask next) (((count : Rat) / (denominator : Rat)) :: rest) := by
  let p := fun t => decide (∃ a, d.decode t = some a ∧ event a)
  apply Safe.step (bad := p)
  · have h := Nat.le_trans (d.balanced event) (Nat.mul_le_mul_left _ rare)
    rw [size, ← Nat.mul_assoc, ← Nat.mul_assoc] at h
    have q : d.tapes.countP p * denominator ≤ d.tapes.length * count :=
      Nat.le_of_mul_le_mul_right h mul
    have q' := Rat.natCast_le_natCast.mpr q
    rw [Rat.natCast_mul, Rat.natCast_mul] at q'
    have gt := Rat.natCast_pos.mpr pos
    apply Rat.le_of_mul_le_mul_left _ gt
    rw [Rat.mul_comm _ (_ * (_ / _)), Rat.mul_assoc, Rat.div_mul_cancel (by grind),
      Rat.mul_comm (denominator : Rat)]
    exact q'
  · intro raw hr no
    cases hd : d.decode raw with
    | none => rw [abort raw hr hd]; exact .reject _
    | some a =>
      exact good raw hr a hd fun e => by
        have : p raw = true := decide_eq_true ⟨a,hd,e⟩
        exact Bool.noConfusion (this.symm.trans no)

variable [Field K]

/-- The same list of original start labels is retained across all merges.
The position map changes, and checked equalities can only remove labels. -/
structure Travel (K : Type) where
  position : Nat → K
  live : Nat → Bool

def Travel.paths (s : Travel K) :=
  ((List.range QuerySampler.domain).filter s.live).map s.position

def Travel.check (s : Travel K) (predicted actual : K → K) : Travel K :=
  ⟨s.position, fun i => s.live i && decide (predicted (s.position i) = actual (s.position i))⟩

def Travel.push (s : Travel K) (a : Nat) : Travel K :=
  ⟨fun i => (s.position i)^a, s.live⟩

omit [Field K] in
theorem check_paths (s : Travel K) (predicted actual : K → K) :
    (s.check predicted actual).paths = trim s.paths predicted actual := by
  simp only [Travel.check, Travel.paths, trim, agreeing, List.filter_map, List.filter_filter]
  simp [Bool.and_comm]

theorem push_paths (s : Travel K) (a : Nat) :
    (s.push a).paths = descend s.paths a := by
  simp [Travel.push,Travel.paths,descend,Function.comp_def]

omit [Field K] in
theorem travel_count (s : Travel K) :
    (List.range QuerySampler.domain).countP s.live = s.paths.length := by
  simp [Travel.paths,List.countP_eq_length_filter]

/-- One transfer per verified incoming equality, including shared fibers.
Each prover reply is chosen after the full raw challenge. -/
inductive Folds (coins : List K) :
    List K → Travel K → (K → K) → Nat → List Nat → History → Prop where
  | reject {D s f d arities} : Folds coins D s f d arities (.stop false)
  | terminal {D s f} (line : Represented 2 f)
      (pos : 0 < (Sampling.rawTapes 93).length) {next : List Nat → History}
      (required : ∀ raw ∈ Sampling.rawTapes 93,
        Sampling.accepts s.live raw = false → next raw = .stop false) :
      Folds coins D s f 2 [] (.read (Sampling.rawTapes 93) pos next)
  | fold {D E s f a b arities words} (map : FiberMap D E a)
      (nd : E.Nodup)
      (profile : (E.length,b+1) ∈
        [(8388608,131072),(524288,8192),(32768,512),(4096,64),(512,8),(128,2)])
      (len : List.length words = a) (fiber : Restricts D a words f)
      (draw : Draw coins) (word : List Nat → K → K) {next : List Nat → History}
      (abort : ∀ raw ∈ draw.tapes, draw.decode raw = none → next raw = .stop false)
      (tail : ∀ raw ∈ draw.tapes, ∀ t, draw.decode raw = some t →
        Folds coins E ((s.push a).check (batch words t) (word raw)) (word raw)
          (b+1) arities (next raw)) :
      Folds coins D s f (a*(b+1)) (a::arities) (draw.ask next)

def foldCosts (arities : List Nat) : List Rat :=
  (arities.map (fun a => fieldRate ((a-1)*2^43))) ++ [1/(6:Rat)^77]

theorem folds_safe {coins : List K} (wca : WeightedAgreement coins)
    (card : coins.length = Game.k) {D : List K} {s : Travel K} {f : K → K}
    {d : Nat} {arities : List Nat} {t : History} (tree : Folds coins D s f d arities t)
    (weights : Weights D s.paths) (far : Far s.paths d f) : Safe t (foldCosts arities) := by
  induction tree with
  | reject => exact .reject _
  | @terminal D s f line pos next req =>
    exact Game.queries far line s.live (Nat.le_of_eq (travel_count s)) next req pos
  | @fold D E s f a b arities words map nd profile len fiber draw word next abort tail ih =>
    have h := fold_step wca map nd profile weights far len fiber
    apply decoded_step draw (fun t => ¬ Far (descend s.paths a) (b+1) (batch words t))
      (copies := 1) (denominator := Game.k) (count := (a-1)*2^43) (rest := foldCosts arities)
      (by decide) (by decide) (by simpa using card) (by simpa using h.1) abort
    intro raw hr t td ok
    obtain ⟨w,g⟩ := h.2 t (Classical.byContradiction ok) (word raw)
    apply ih raw hr t td
    · rwa [check_paths, push_paths]
    · rwa [check_paths, push_paths]

/-- A q77 commitment to the unbatched columns followed by the scalar draw,
five adaptive fold rounds and the complete raw query tape. -/
inductive BatchTree (coins D : List K) (mask : K → K) (cs : List (DeepColumn K)) :
    History → Prop where
  | reject : BatchTree coins D mask cs (.stop false)
  | batchRound (start : Travel K) (full : start.paths = D)
      (draw : Draw coins) (word : List Nat → K → K) {next : List Nat → History}
      (abort : ∀ raw ∈ draw.tapes, draw.decode raw = none → next raw = .stop false)
      (tail : ∀ raw ∈ draw.tapes, ∀ t, draw.decode raw = some t →
        Folds coins D (start.check (batch (mask :: deepPairs cs) t) (word raw))
          (word raw) 131072 [16,16,8,8,4] (next raw)) :
      BatchTree coins D mask cs (draw.ask next)

theorem batch_safe {coins D : List K} (wca : WeightedAgreement coins)
    (card : coins.length = Game.k) (nd : D.Nodup) (size : D.length = 8388608)
    (nz : ∀ x ∈ D, x ≠ 0) {mask : K → K} {cs : List (DeepColumn K)}
    (len : cs.length = 303) (valid : ∀ c ∈ cs, ColumnData D c)
    (excluded : ¬ Listed D mask cs) {t : History} (tree : BatchTree coins D mask cs t) :
    Safe t (Game.costs.drop 3) := by
  cases tree with
  | reject => exact .reject _
  | @batchRound start full draw word next abort tail =>
    have h := batch_step wca nd size nz len valid excluded
    apply decoded_step draw (fun t => ¬Far D 131072 (batch (mask :: deepPairs cs) t))
      (count := 606*2^43) (denominator := Game.k) (copies := 1)
      (rest := foldCosts [16,16,8,8,4]) (by decide) (by decide)
      (by simpa using card) (by simpa using h.1) abort
    intro raw hr t td ok
    obtain ⟨w,g⟩ := h.2 t (Classical.byContradiction ok) (word raw)
    apply folds_safe wca card (tail raw hr t td)
    · rwa [check_paths, full]
    · rwa [check_paths, full]

end
end Fastpq.Security
