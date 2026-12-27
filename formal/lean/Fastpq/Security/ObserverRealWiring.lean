import Fastpq.Security.ObserverRealGates

/-! Appendix C.5. Compile a conditional prefix, an oracle instruction
and the remaining gates. The prefix is executed before allocating the
fresh register. Its active coordinates determine the required wiring.
The final matrix applies the output decoding followed by the entire
logical suffix, preserving interference between the two stages. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.ObserverReal
open Std Lean.Grind Hybrid RawOperations RawExecution Coherent Observer
noncomputable section
open scoped Classical

variable {R X A Y C H Ω : Type} [CommRing R] {xs : List X} {as : List A} {ys : List Y}
  {head n tail : Nat} {i : Fin n}

def ready (f : Front R xs) (head j : Nat) := (f.run head j).run (fun _ => 1)

structure Site (R C H : Type) [CommRing R] (xs : List X) (as : List A) (ys : List Y)
    (head : Nat) (i : Fin n) (tail : Nat) where
  prior : Front R xs
  input : Route (active xs (ready prior head i.val)) as
  decode : C → Route ys xs
  mix : C → Matrix R xs xs
  distinct : ys.Nodup
  after : C → Nat → Matrix R xs xs
  later : C → Nat → Matrix R xs xs
  label : X → H

variable (s : Site R C H xs as ys head i tail) (d : Device R C A Y)

def Site.front : Front R as :=
  ⟨chain (prepare xs (ready s.prior head i.val) (s.prior.unit _ _)) s.input.matrix,
   fun _ => (Route.id s.input.output).matrix,fun _ => (Route.id s.input.output).matrix⟩

def Site.back : Back R C ys xs :=
  ⟨fun _ _ => (Route.id s.distinct).matrix,fun _ _ => (Route.id s.distinct).matrix,
   fun c => series (s.later c) (List.range' 0 tail)
      (series (s.after c) (List.range' (i.val+1) (n-(i.val+1))) (chain (s.decode c).matrix (s.mix c)))⟩

def Site.frame : Frame R C xs := ⟨A,Y,as,ys,s.front,d.action,s.back⟩

def Site.state := ready s.prior head i.val

def Site.encoded := Coherent.sum (active xs s.state) (fun x => ket R (s.input.send x)) s.state

theorem Site.prepare_run : (s.front.run head i.val).run (fun _ => 1) = s.encoded := by
  have support := ket_support s.input.send s.input.inside s.state
  change (execute (fun _ => (Route.id s.input.output).matrix) (List.range' 0 i.val)).run
    ((execute (fun _ => (Route.id s.input.output).matrix) (List.range' 0 head)).run
      ((chain (prepare xs s.state (s.prior.unit _ _)) s.input.matrix).gate.run
        (fun _ => (1:R)))) = _
  erw [ObserverReal.prepare_run (v := s.state) s.input (s.prior.unit head i.val)]
  exact (congrArg (execute (fun _ => (Route.id s.input.output).matrix) (List.range' 0 i.val)).run
    (idle_range s.input.output (List.range' 0 head) _ support)).trans
    (idle_range s.input.output _ _ support)

/-- A classical address check on occupied inputs. The logical gate
may move amplitudes to previously unoccupied addresses. -/
structure Wired (b : Bool) (c : C) (gate : Matrix R xs xs) where
  move : Route xs xs
  instruction : gate = chain move.matrix (s.mix c)
  target : X → Y
  inside : ∀ x ∈ active xs s.state, target x ∈ ys
  register : ∀ x ∈ active xs s.state, d.effect b c (s.input.send x) (target x)
  recover : ∀ x ∈ active xs s.state, (s.decode c).send (target x) = move.send x

variable {s d} {b : Bool} {c : C} {gate : Matrix R xs xs}

theorem Wired.transfer (w : Wired s d b c gate) (lin : Linear (d.action b c)) :
    d.action b c s.encoded =
      Coherent.sum (active xs s.state) (fun x => ket R (w.target x)) s.state := by
  rw [Site.encoded,lin]
  funext y
  apply Workspace.sum_equal
  intro x hx
  exact congrArg (fun v : Y → R => v y * s.state x)
    (d.correct _ _ _ _ (w.register x hx))

theorem Wired.decode (w : Wired s d b c gate) (lin : Linear (d.action b c)) :
    (s.decode c).matrix.gate.run (d.action b c s.encoded) = w.move.matrix.gate.run s.state := by
  rw [w.transfer lin,linear_matrix,restrict_run]
  funext z
  apply Workspace.sum_equal
  intro x hx
  change (s.decode c).matrix.gate.run (ket R (w.target x)) z * _ =
    ket R (w.move.send x) z * _
  rw [Route.run _ _ (w.inside x hx),w.recover x hx]

theorem Wired.value (w : Wired s d b c gate) (lin : Linear (d.action b c)) :
    (s.frame d).value head i n tail c b =
      (execute (s.later c) (List.range' 0 tail)).run
        ((execute (s.after c) (List.range' (i.val+1) (n-(i.val+1)))).run
          (gate.gate.run s.state)) := by
  have support : ∀ y, y ∉ ys → d.action b c s.encoded y = 0 := by
    rw [w.transfer lin]
    exact ket_support _ w.inside _
  unfold Frame.value
  simp only [Site.frame,s.prepare_run,Back.run,compose,Site.back]
  rw [idle_range _ _ _ support,idle_range _ _ _ support,series_run,series_run,chain_run,w.decode lin]
  exact congrArg (fun v => (execute (s.later c) (List.range' 0 tail)).run
    ((execute (s.after c) (List.range' (i.val+1) (n-(i.val+1)))).run v))
      ((chain_run _ _ _).symm.trans (congrArg (fun m : Matrix R xs xs => m.gate.run s.state)
        w.instruction.symm))

end
end Fastpq.Security.ObserverReal
