import Fastpq.Security.CoherentLinear

/-! Appendix C.5. A single coherent run is viewed in local coordinates
at each oracle instruction. Preparation, basis changes and interleaved
operations are finite matrices. Checks compare their columns only.
The accepting set can be selected after all gates have been fixed. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Coherent
open Std Lean.Grind Hybrid RawOperations RawExecution
noncomputable section
variable {R X Y Z W C H Ω : Type} [CommRing R] {xs : List X} {ys : List Y} {zs : List Z}

abbrev Gates (R Ω : Type) [CommRing R] (xs : List X) := Nat → Bool → Ω → Matrix R xs xs

def program (g : Gates R Ω xs) : Program Ω (X → R) :=
  ⟨fun j b u v => (g j b u).gate.run v⟩

structure Circuit (R Ω H : Type) [CommRing R] (xs : List X) where
  start : Ω → Matrix R [()] xs
  swaps : Gates R Ω xs
  reads : Gates R Ω xs
  label : Ω → X → H

def Circuit.init (g : Circuit R Ω H xs) (u : Ω) := (g.start u).gate.run (fun _ => 1)

def Circuit.segment (g : Circuit R Ω H xs) (body : Gates R Ω xs) :
    RawOperations.Stream Ω (X → R) :=
  ⟨g.init,program g.swaps,program body,program g.reads⟩

def Circuit.measure (g : Circuit R Ω H xs) (test : H → Bool) (u : Ω) (v : X → R) :=
  prob xs (fun x => test (g.label u x)) v

def Circuit.final (g : Circuit R Ω H xs) (q : Nat) (u : Ω) :=
  suffix (program g.reads) 0 q u
    (suffix (program g.swaps) 0 batchCount u (g.init u))

theorem suffix_norm (g : Gates R Ω xs) (u : Ω) (lo len : Nat) (v : X → R) :
    mass xs (suffix (program g) lo len u v) = mass xs v := by
  unfold suffix
  induction len generalizing lo v with
  | zero => rfl
  | succ n ih =>
    rw [List.range'_succ,List.foldl_cons,ih]
    exact (g lo false u).gate.norm v

theorem Circuit.normalized (g : Circuit R Ω H xs) (q : Nat) (u : Ω) :
    mass xs (g.final q u) = 1 := by
  rw [final,suffix_norm,suffix_norm,init,Evolution.norm]
  simp only [mass,total]
  grind only

/-- A matrix can place a logical coordinate in a superposition of
physical coordinates. No selection of a single basis label is needed. -/
structure Chart (xs : List X) (f : Frame R C ys) (H : Type) where
  pre : Nat → Matrix R xs f.input
  post : Nat → Matrix R xs f.output
  record : f.After → H

def Chart.basis {f : Frame R C ys} (a : Chart xs f H) : Basis (X → R) f :=
  ⟨fun j => (a.pre j).gate.run,fun j => (a.post j).gate.run⟩

def Square {T : Type} {ts : List T} (g : Matrix R xs ys) (a : Matrix R xs zs)
    (b : Matrix R ys ts) (f : (Z → R) → T → R) : Prop :=
  ∀ x ∈ xs, b.gate.run (fun y => g.entries y x) = f (fun z => a.entries z x)

variable {f : Frame R C ys} {n head tail : Nat} {i : Fin n}
  {g : Circuit R Ω H xs} {body : Gates R Ω xs} {a : Chart xs f H}
  {label : Y → H} {u : Ω} {c : C}

/-- All checks are independent of the Boolean outcome predicate. Even
the projector test is only a condition on individual nonzero entries. -/
structure Fits (g : Circuit R Ω H xs) (body : Gates R Ω xs) (a : Chart xs f H)
    (label : Y → H) (head : Nat) (i : Fin n) (tail : Nat) (u : Ω) (c : C) : Prop where
  init : (a.pre 0).gate.run (fun x => (g.start u).entries x ()) =
    fun y => f.front.prepare.entries y ()
  earlier : ∀ j, j < head → Square (g.swaps j true u) (a.pre j) (a.pre (j+1))
    (f.front.earlier j).gate.run
  before : ∀ j, j < i.val → Square (body j true u) (a.pre (head+j)) (a.pre (head+(j+1)))
    (f.front.localGate j).gate.run
  edit : ∀ b, Square (body i b u) (a.pre (head+i.val)) (a.post (i.val+1)) (f.action b c)
  after : ∀ j, i.val < j → j < n → Square (body j false u) (a.post j) (a.post (j+1))
    (f.back.localGate c j).gate.run
  later : ∀ j, j < tail → Square (g.reads j false u) (a.post (n+j)) (a.post (n+(j+1)))
    (f.back.later c j).gate.run
  record : ∀ y ∈ f.output, ∀ x ∈ xs, (a.post (n+tail)).entries y x ≠ 0 →
    a.record y = g.label u x
  output : ∀ y ∈ ys, ∀ x ∈ f.output, (f.back.finish c).entries y x ≠ 0 →
    label y = a.record x

theorem Fits.measure (ok : Fits g body a label head i tail u c)
    (event : H → Bool) (v : X → R) :
    g.measure event u v = prob ys (fun y => event (label y)) (a.basis.read n tail c v) :=
  (restrict _ _ _ ok.record event v).trans (restrict _ _ _ ok.output event _)

theorem Fits.steps (ok : Fits g body a label head i tail u c)
    (lin : ∀ b, Linear (f.action b c)) (event : H → Bool) :
    Steps a.basis (g.segment body) (g.measure event) (fun y => event (label y))
      head i tail u c where
  initial := by
    change (a.pre 0).gate.run ((g.start u).gate.run (fun _ => 1)) =
      f.front.prepare.gate.run (fun _ => 1)
    have start {T : Type} {ts : List T} (m : Matrix R [()] ts) :
        m.gate.run (fun _ => 1) = fun y => m.entries y () := by
      funext y
      change total [()] (fun x => m.entries y x * 1) = _
      rw [total,total,Semiring.mul_one,Semiring.add_zero]
    rw [start,start,ok.init]
  earlier j hj := commute _ _ _ (linear_matrix _) (ok.earlier j hj)
  before j hj := commute _ _ _ (linear_matrix _) (ok.before j hj)
  edit b := commute _ _ _ (lin b) (ok.edit b)
  after j lo hi := commute _ _ _ (linear_matrix _) (ok.after j lo hi)
  later j hj := commute _ _ _ (linear_matrix _) (ok.later j hj)
  measure := ok.measure event

end
end Fastpq.Security.Coherent
