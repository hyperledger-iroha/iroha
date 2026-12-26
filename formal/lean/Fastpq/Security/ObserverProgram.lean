import Fastpq.Security.ObserverGates

/-! Appendix C.5. Correctness of compilation for the finite control
program. A wiring diagram lists a physical coordinate for each logical
key at each time. Local validation compares control symbols and register
addresses. The proof derives the amplitude evolution and final projector. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Observer
open Std Lean.Grind Hybrid RawOperations RawExecution AdaptiveReplies QuerySampler
noncomputable section
variable {R X Y W C H B K J : Type} [CommRing R] [LE R] [Field B] [Field K]
  [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {xs : List X} {ys : List Y} {head n tail : Nat} {i : Fin n}

/-- Both coordinate maps are total on the finite control alphabet.
Working coordinates may be reused at different times. -/
structure Wiring (W H : Type) (xs : List X) (ys : List Y) where
  pre : Nat → Key W H → {x // x ∈ xs}
  post : Nat → Key W H → {y // y ∈ ys}

variable (p : Public B K R H) (w : ∀ j, FixedAirInputs.Witness p.m (p.statement j))
  (m : Machine p J W) (body : Nat → Sample p.Index J → Command W H K)
  (u : Sample p.Index J) (s : Script C xs ys) (d : Device R C X Y)

def segment : RawOperations.Stream (Sample p.Index J) (State W K) :=
  ⟨(machineRun p w m).initial,(machineRun p w m).swaps,
    ⟨fun j b v => (body j v).run p v b⟩,(machineRun p w m).reads⟩

def Wiring.basis (a : Wiring W H xs ys) : Basis (State W K) (s.frame d.action) where
  pre j v := ket R (a.pre j (key p u v)).val
  post j v := ket R (a.post j (key p u v)).val

/-- Every check is on initial data, one register instruction, or one
output label. The internal work and report are represented by a finite
key. No quantification over the full report space is needed. -/
structure Check (a : Wiring W H xs ys) (label : Y → Option H)
    (head : Nat) (i : Fin n) (tail : Nat) (c : C) : Prop where
  start : (a.pre 0 (m.initial u,visible p u (honest p u w))).val = s.start.send ()
  earlier : ∀ j, j < head → ∀ k ∈ m.keys,
    (a.pre (j+1) ((m.swap j u).eval p u true k)).val =
      (s.earlier j).send (a.pre j k).val
  before : ∀ j, j < i.val → ∀ k ∈ m.keys,
    (a.pre (head+(j+1)) ((body j u).eval p u true k)).val =
      (s.before j).send (a.pre (head+j) k).val
  edit : ∀ b, ∀ k ∈ m.keys, d.effect b c (a.pre (head+i.val) k).val
    (a.post (i.val+1) ((body i u).eval p u b k)).val
  after : ∀ j, i.val < j → j < n → ∀ k ∈ m.keys,
    (a.post (j+1) ((body j u).eval p u false k)).val =
      (s.after c j).send (a.post j k).val
  later : ∀ j, j < tail → ∀ k ∈ m.keys,
    (a.post (n+(j+1)) ((m.read j u).eval p u false k)).val =
      (s.later c j).send (a.post (n+j) k).val
  output : ∀ k ∈ m.keys, label (a.post (n+tail) k).val = k.2

variable {p w m body u s d} {a : Wiring W H xs ys} {label : Y → Option H} {c : C}

theorem Check.path (ok : Check p w m body u s d a label head i tail c) :
    Path (a.basis p u s d) (segment p w m body) head i tail u c := by
  constructor
  · change ket R (a.pre 0 (m.initial u,visible p u (honest p u w))).val =
      s.start.matrix.gate.run (fun _ => 1)
    rw [ok.start,Route.start]
  · intro j hj v
    change ket R (a.pre (j+1) (key p u ((m.swap j u).run p u true v))).val =
      (s.earlier j).matrix.gate.run (ket R (a.pre j (key p u v)).val)
    rw [Command.compact,ok.earlier j hj _ (m.full _),
      Route.run _ _ (a.pre j (key p u v)).property]
  · intro j hj v
    change ket R (a.pre (head+(j+1)) (key p u ((body j u).run p u true v))).val =
      (s.before j).matrix.gate.run (ket R (a.pre (head+j) (key p u v)).val)
    rw [Command.compact,ok.before j hj _ (m.full _),
      Route.run _ _ (a.pre (head+j) (key p u v)).property]
  · intro b v
    change ket R (a.post (i.val+1) (key p u ((body i u).run p u b v))).val =
      d.action b c (ket R (a.pre (head+i.val) (key p u v)).val)
    rw [Command.compact]
    exact (d.correct _ _ _ _ (ok.edit b _ (m.full _))).symm
  · intro j lo hi v
    change ket R (a.post (j+1) (key p u ((body j u).run p u false v))).val =
      (s.after c j).matrix.gate.run (ket R (a.post j (key p u v)).val)
    rw [Command.compact,ok.after j lo hi _ (m.full _),
      Route.run _ _ (a.post j (key p u v)).property]
  · intro j hj v
    change ket R (a.post (n+(j+1)) (key p u ((m.read j u).run p u false v))).val =
      (s.later c j).matrix.gate.run (ket R (a.post (n+j) (key p u v)).val)
    rw [Command.compact,ok.later j hj _ (m.full _),
      Route.run _ _ (a.post (n+j) (key p u v)).property]

theorem Check.projector (ok : Check p w m body u s d a label head i tail c) :
    Projector (a.basis p u s d) n tail c label (outcome p (machineRun p w m) u) where
  unit v := ket_mass _ (s.later c 0).output (a.post (n+tail) (key p u v)).property
  support v y _ live := by
    let k := key p u v
    let r := Route.id (s.later c 0).output
    change r.matrix.gate.run (ket R (a.post (n+tail) k).val) y ≠ 0 at live
    rw [Route.run r _ (a.post (n+tail) k).property] at live
    have eq : y = (a.post (n+tail) k).val :=
      Classical.byContradiction fun ne => live (if_neg ne)
    rw [eq]
    exact ok.output k (m.full k)

variable [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem Check.steps (ok : Check p w m body u s d a label head i tail c) (test : H → Bool) :
    Steps (a.basis p u s d) (segment p w m body)
      (RawExecution.observe (successEvent p test) (machineRun p w m))
      (fun y => (label y).elim false test) head i tail u c :=
  ok.projector.steps _ _ _ ok.path test

end
end Fastpq.Security.Observer
