import Fastpq.Security.RawProjector

/-! Appendix C.5. A finite, reversible observer in the computational
basis. This is a constructive instance of the observer model. Rust
supplies the producer's reports. The observer's work register and the
two oracle operations belong to the ideal experiment. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Observer
open Std Lean.Grind Hybrid RawOperations RawExecution AdaptiveReplies QuerySampler
noncomputable section
open scoped Classical
variable {R X Y W C H : Type} [CommRing R] {xs : List X} {ys : List Y}

def ket (R : Type) [CommRing R] (x y : X) : R := if y = x then 1 else 0

theorem ket_mass (x : X) (distinct : xs.Nodup) (mem : x ∈ xs) :
    mass xs (ket R x) = 1 := by
  rw [mass,Workspace.single distinct x mem]
  · rw [ket,if_pos rfl]; grind only
  · intro y _ ne
    rw [ket,if_neg ne]; grind only

/-- A wire routing table. Injectivity is only needed on the actual
coordinates. Rectangular tables may add blank ancillas. -/
structure Route (xs : List X) (ys : List Y) where
  send : X → Y
  input : xs.Nodup
  output : ys.Nodup
  inside : ∀ x ∈ xs, send x ∈ ys
  injective : ∀ x ∈ xs, ∀ y ∈ xs, send x = send y → x = y

def Route.id (distinct : xs.Nodup) : Route xs xs :=
  ⟨fun x => x,distinct,distinct,fun _ h => h,fun _ _ _ _ eq => eq⟩

def Route.prepare (distinct : xs.Nodup) (x : X) (mem : x ∈ xs) : Route [()] xs :=
  ⟨fun _ => x,by simp,distinct,fun _ _ => mem,fun _ _ _ _ _ => rfl⟩

def Route.matrix (r : Route xs ys) : Matrix R xs ys where
  entries y x := ket R (r.send x) y
  columns := by
    refine ⟨r.input,?_,?_⟩
    · intro x hx
      rw [Workspace.single r.output (r.send x) (r.inside x hx)]
      · rw [ket,if_pos rfl,Semiring.one_mul]
      · intro y _ ne
        rw [ket,if_neg ne,Semiring.zero_mul]
    · intro x hx z hz ne
      have zero (l : List Y) : total l (fun _ => (0:R)) = 0 := by
        induction l <;> simp only [total, *,AddCommMonoid.zero_add]
      apply Eq.trans _ (zero ys)
      apply Workspace.sum_equal
      intro y _
      by_cases hit : y = r.send x
      · have off : y ≠ r.send z := fun h => ne (r.injective z hz x hx (h.symm.trans hit))
        rw [show ket R (r.send z) y = 0 from if_neg off,Semiring.mul_zero]
      · rw [ket,if_neg hit,Semiring.zero_mul]

theorem Route.run (r : Route xs ys) (x : X) (hx : x ∈ xs) :
    r.matrix.gate.run (ket R x) = ket R (r.send x) := by
  funext y
  change total xs (fun i => ket R (r.send i) y * ket R x i) = _
  rw [Workspace.single r.input x hx]
  · rw [show ket R x x = 1 from if_pos rfl,Semiring.mul_one]
  · intro z _ ne
    rw [show ket R x z = 0 from if_neg ne,Semiring.mul_zero]

theorem Route.start (r : Route [()] ys) :
    r.matrix.gate.run (fun _ => (1:R)) = ket R (r.send ()) := by
  rw [show (fun _ : Unit => (1:R)) = ket R () from funext fun _ => if_pos rfl |>.symm]
  exact r.run () (.head _)

/-- A fixed schedule on either side of one oracle instruction. The
preparation and the prefix cannot depend on this instruction's operand. -/
structure Script (C : Type) (xs : List X) (ys : List Y) where
  start : Route [()] xs
  earlier : Nat → Route xs xs
  before : Nat → Route xs xs
  after : C → Nat → Route ys ys
  later : C → Nat → Route ys ys

def Script.front (s : Script C xs ys) : Front R xs :=
  ⟨s.start.matrix,fun j => (s.earlier j).matrix,fun j => (s.before j).matrix⟩

def Script.back (s : Script C xs ys) : Back R C ys ys :=
  ⟨fun c j => (s.after c j).matrix,fun c j => (s.later c j).matrix,
    fun c => (Route.id (s.later c 0).output).matrix⟩

def Script.frame (s : Script C xs ys) (act : Bool → C → (X → R) → Y → R) :
    Frame R C ys := ⟨X,Y,xs,ys,s.front,act,s.back⟩

variable {B K J : Type} [Field B] [Field K] [LE R]

abbrev State (W K : Type) [Field K] := W × MaskLawSchedule.Observation K
abbrev Key (W H : Type) := W × Option H

/-- The original operation can replace the report. The switched operation
preserves it. The finite control may use the report's public record. -/
structure Command (W H K : Type) [Field K] where
  original : Key W H → W × Option (MaskLawSchedule.Observation K)
  switched : Key W H → W

variable (p : Public B K R H)
  (u : Sample p.Index J)

def visible (o : MaskLawSchedule.Observation K) : Option H :=
  o.2.map (p.respond u.1.1 o.1)

def key (s : State W K) : Key W H := (s.1,visible p u s.2)

def Command.eval (g : Command W H K) (b : Bool) (x : Key W H) : Key W H :=
  if b then (g.switched x,x.2) else
    let y := g.original x
    (y.1,(y.2.map (visible p u)).getD x.2)

def Command.run (g : Command W H K) (b : Bool) (s : State W K) : State W K :=
  if b then (g.switched (key p u s),s.2) else
    let y := g.original (key p u s)
    (y.1,y.2.getD s.2)

theorem Command.compact (g : Command W H K) (b : Bool) (s : State W K) :
    key p u (g.run p u b s) = g.eval p u b (key p u s) := by
  cases b
  · simp only [run,eval,Bool.false_eq_true,if_false]
    generalize g.original (key p u s) = v
    rcases v with ⟨w,_|o⟩ <;> rfl
  · rfl

structure Machine (p : Public B K R H) (J W : Type) where
  keys : List (Key W H)
  full : ∀ k, k ∈ keys
  initial : Sample p.Index J → W
  swap : Nat → Sample p.Index J → Command W H K
  read : Nat → Sample p.Index J → Command W H K

variable [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  (w : ∀ i, FixedAirInputs.Witness p.m (p.statement i))

def honest := EntropyProgram.run p.generator
  (MaskLawSchedule.honest p.m p.sizes p.root (p.statement u.1.1) (w u.1.1)) u.1.2

def machineRun (m : Machine p J W) : Run p.Index J (State W K) K where
  initial v := (m.initial v,honest p v w)
  swaps := ⟨fun j b v => (m.swap j v).run p v b⟩
  reads := ⟨fun j b v => (m.read j v).run p v b⟩
  report _ s := s.2

variable [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

def storage (m : Machine p J W) (q : Nat) :
    Storage (successEvent p (fun _ => false)) w (machineRun p w m) q where
  load v x := (m.initial v,x)
  project _ _ s := s.2
  initialized _ := rfl
  restore _ _ := rfl
  swap _ _ _ _ := rfl
  read _ _ _ _ := rfl
  finish _ _ := rfl

theorem stored (m : Machine p J W) (q : Nat) :
    let z := machineRun p w m
    z.report u (advance z.reads (readStart z) q u) = honest p u w := by
  have result := (storage p w m q).terminal u
  rw [← EntropyProgram.source] at result
  exact result

end
end Fastpq.Security.Observer
