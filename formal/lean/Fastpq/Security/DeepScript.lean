import Fastpq.Security.DeepProtocol

/-! A protocol after a fixed transcript prefix. At every nonterminal
node one commitment is fixed before sampling a whole tape. The induced
relation on histories quantifies only over branches in the tape support,
including exhaustion. This is the relation needed by the oracle parser. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.DeepScript
open Lean.Grind QueryPathsAlgebra DeepPaths DeepGeometry
open QuerySampler (modulus)
noncomputable section
open scoped Classical
variable {M K A : Type}

inductive Script (M : Type) where
  | done (ok : Prop)
  | draw (width : Nat) (enabled : M → Prop) (child : M → List Nat → Script M)

theorem raw_tapes (n : Nat) (f : List Nat → Option A) :
    (Tapes.rawDraw n f).tapes = Sampling.rawTapes (n+6) := by
  simp only [Tapes.rawDraw]

theorem scalar_tapes (f : List Nat → A) :
    (Tapes.scalar f).tapes = Sampling.rawTapes 10 := by
  unfold Tapes.scalar
  rw [raw_tapes,show 4+6 = 10 by decide]

theorem read_eq {xs ys : List (List Nat)} {hx : 0 < xs.length} {hy : 0 < ys.length}
    (eq : xs = ys) (k : List Nat → History) :
    Game.Tree.read xs hx k = .read ys hy k := by cases eq; rfl

theorem positive (n : Nat) : 0 < (Sampling.rawTapes n).length := by
  rw [Sampling.size]
  exact Nat.pow_pos (by decide)

inductive Legal : Script M → History → Prop where
  | reject {s} : Legal s (.stop false)
  | accept {p} (holds : p) : Legal (.done p) (.stop true)
  | ask {n e next k} (msg : M) (valid : e msg)
      (branches : ∀ r ∈ Sampling.rawTapes n, Legal (next msg r) (k r)) :
      Legal (.draw n e next) (.read (Sampling.rawTapes n) (positive n) k)

theorem done_false {p : Prop} {h : History} (ok : Legal (.done p : Script M) h)
    (no : ¬ p) : h = .stop false := by
  cases ok with
  | reject => rfl
  | accept yes => exact False.elim (no yes)

def decode {coins : List A} (d : Draw coins) (child : A → Script M) (raw : List Nat) :=
  match d.decode raw with
  | none => Script.done False
  | some a => child a

theorem unsuccessful {coins : List A} {d : Draw coins} {child : A → Script M}
    {raw : List Nat} {h : History} (ok : Legal (decode d child raw) h)
    (bad : d.decode raw = none) : h = .stop false := by
  rw [decode,bad] at ok
  cases ok with
  | reject => rfl
  | accept h => contradiction

theorem successful {coins : List A} {d : Draw coins} {child : A → Script M}
    {raw : List Nat} {h : History} (ok : Legal (decode d child raw) h)
    {a : A} (eq : d.decode raw = some a) : Legal (child a) h := by
  rw [decode,eq] at ok
  exact ok

/-- Pick the next committed word separately on each raw branch. A
failure or an off-support argument can use any dummy value. -/
theorem choose_words [Field K] {coins : List A} (draw : Draw coins)
    (P : List Nat → A → (K → K) → Prop)
    (each : ∀ raw ∈ draw.tapes, ∀ a, draw.decode raw = some a → ∃ f, P raw a f) :
    ∃ word : List Nat → K → K, ∀ raw ∈ draw.tapes, ∀ a, draw.decode raw = some a → P raw a (word raw) := by
  have all (raw : List Nat) : ∃ f, raw ∈ draw.tapes → ∀ a, draw.decode raw = some a →
      P raw a f := by
    by_cases hr : raw ∈ draw.tapes
    · cases e : draw.decode raw with
      | none => exact ⟨fun _ => 0,fun _ _ h => by contradiction⟩
      | some a =>
        obtain ⟨f,h⟩ := each raw hr a e
        exact ⟨f,fun _ _ eq => Option.some.inj eq ▸ h⟩
    · exact ⟨fun _ => 0,fun h => False.elim (hr h)⟩
  exact ⟨fun raw => Classical.choose (all raw),fun raw => Classical.choose_spec (all raw)⟩

/-- An interpretation of messages as committed field values. All
decoders are total, so missing leaves can be assigned fixed defaults. -/
structure Layers (M K : Type) where
  word : Stage → M → K → K
  terminal : M → Nat → K

variable [Field K] [IsCharP K modulus]

def fri (g : K) (read : Layers M K) (source : Nat → K) :
    List Stage → Frames K → Script M
  | [], pre => .draw 93
    (fun m => Algebra.Terminal.accepts (Geometry.terminalDomain K) (read.terminal m))
    (fun m raw => .done (∃ op, QueryPaths.verifyQ77 raw source (pre op)
      (vector (read.terminal m)) = true))
  | s :: rest, pre => .draw 10 (fun _ => True) (fun m =>
    decode (Tapes.scalar (Tapes.fp4 g)) fun β =>
      fri g read source rest (append pre s (read.word s m) β))

set_option maxRecDepth 4096 in
theorem folds (g : K) (read : Layers M K) (source : Nat → K)
    {ss : List Stage} {stride n d : Nat} {arities : List Nat}
    (sched : DeepFolds.Schedule ss stride n d arities)
    {pre : Frames K} {t : Travel K} {pred : K → K}
    (reach : Reaches source pre stride n t pred)
    {h : History} (ok : Legal (fri g read source ss pre) h) :
    ∃ f, Folds (Tapes.canonical 4 (Tapes.fp4 g)) (domain stride n)
      (t.check pred f) f d arities h := by
  induction sched generalizing pre t pred h with
  | done =>
    rw [fri] at ok
    cases ok with
    | reject => exact ⟨fun _ => 0,.reject⟩
    | ask m valid branches =>
      have degree := affine _ valid
      refine ⟨last (read.terminal m),.terminal degree.1 (positive 93) ?_⟩
      intro raw mem no
      apply done_false (branches raw mem)
      rintro ⟨op,h⟩
      have yes := accepted reach degree h
      rw [no] at yes
      exact Bool.false_ne_true yes
  | @more s ss b arities profile tail ih =>
    rw [fri] at ok
    cases ok with
    | reject => exact ⟨fun _ => 0,.reject⟩
    | @ask _ _ _ k m valid branches =>
      let draw := Tapes.scalar (Tapes.fp4 g)
      let f := read.word s m
      have tapes : draw.tapes = Sampling.rawTapes 10 := scalar_tapes _
      rw [← tapes] at branches
      obtain ⟨word,later⟩ := choose_words draw (fun raw β w =>
          Folds (Tapes.canonical 4 (Tapes.fp4 g)) (domain (s.stride*s.arity) s.width)
            (((t.check pred f).push s.arity).check (batch (words s f) β) w)
            w (b+1) arities (k raw))
        (fun raw hr β eq => ih (DeepPaths.advance s f β reach)
          (successful (branches raw hr) eq))
      rw [read_eq (hy := draw.positive) tapes.symm k]
      refine ⟨f,.fold (b := b) (fiber s) (output_distinct s) ?_
        (words_length s f) (restricts s f) draw word
        (fun raw hr e => unsuccessful (branches raw hr) e) later⟩
      rw [DeepGeometry.length]
      exact profile

end
end Fastpq.Security.DeepScript





