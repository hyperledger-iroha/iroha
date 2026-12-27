import Fastpq.Security.ObserverCircuit

/-! Appendix C.5. Compile the two physical oracle instructions. The
checks compare ordinary register values. No quantum-state equality,
norm, or probability is a parameter of the source instructions. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Observer
open Std Lean.Grind Hybrid RawOperations QuerySampler OpeningView RawExperiment RawTargets
noncomputable section
open scoped Classical
variable {R X Y W A V C : Type} [CommRing R] {xs : List X} {ys : List Y}
  {width bits q : Nat} {zero : V}

/-- The observable instruction relation and its action on vectors. -/
structure Device (R C X Y : Type) [CommRing R] where
  effect : Bool → C → X → Y → Prop
  action : Bool → C → (X → R) → Y → R
  correct : ∀ b c x y, effect b c x y → action b c (ket R x) = ket R y

theorem xor_basis (answer : Fin width → BitVec bits) (x : Wire width bits) :
    ket R x ∘ xorRead answer = ket R (xorRead answer x) := by
  funext y
  have same : xorRead answer y = x ↔ y = xorRead answer x := by
    constructor
    · intro h
      exact (xor_twice answer y).symm.trans (congrArg (xorRead answer) h)
    · intro h
      exact (congrArg (xorRead answer) h).trans (xor_twice answer x)
  simp only [Function.comp_apply,ket]
  split <;> split <;> grind only

abbrev Reg (W A V : Type) (zero : V) (q : Nat) := RawSwap.Register W A V zero q

def fresh (zero : V) (q : Nat) (v : W × (A → V) → R) (i : Reg W A V zero q) :=
  withFresh zero (fun w f => v (w,f)) i.work i.live i.spare

theorem blank_basis (i : Reg W A V zero q) (blank : i.spare = fun _ => zero) :
    fresh zero q (ket R (i.work,i.live)) = ket R i := by
  funext j
  by_cases eq : j = i
  · subst j
    simp only [fresh,withFresh,blank,if_true,ket]
  have diff : j.spare = (fun _ => zero) → (j.work,j.live) ≠ (i.work,i.live) := by
    intro empty same
    obtain ⟨w,l⟩ := Prod.mk.inj same
    apply eq
    cases j
    cases i
    simp only at w l empty blank
    simp only [w,l,empty,blank]
  unfold fresh withFresh
  split
  next empty => simp only [ket,if_neg (diff empty),if_neg eq]
  next => rw [ket,if_neg eq]

theorem exchange_basis (targets : A → Bool) (x : Reg W A V zero q) :
    ket R x ∘ RawSwap.exchange targets = ket R (RawSwap.exchange targets x) := by
  funext y
  have same : RawSwap.exchange targets y = x ↔ y = RawSwap.exchange targets x := by
    constructor
    · intro h
      exact (RawSwap.twice targets y).symm.trans (congrArg (RawSwap.exchange targets) h)
    · intro h
      exact (congrArg (RawSwap.exchange targets) h).trans (RawSwap.twice targets x)
  simp only [Function.comp_apply,ket]
  split <;> split <;> grind only

def Device.swap (zero : V) (q : Nat) (targets : C → A → Bool) :
    Device R C (W × (A → V)) (Reg W A V zero q) where
  effect b c x y := ∃ i : Reg W A V zero q,
    i.spare = (fun _ => zero) ∧ x = (i.work,i.live) ∧
      y = if b then RawSwap.exchange (targets c) i else i
  action b c v := if b then fresh zero q v ∘ RawSwap.exchange (targets c) else fresh zero q v
  correct := by
    rintro b c _ _ ⟨i,blank,rfl,rfl⟩
    rw [blank_basis i blank]
    cases b
    · rfl
    · exact exchange_basis _ _

variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K] {h : Hidden B K}

def Device.read (l : Lookup h width bits) (t : K) :
    Device R (Nat × Pads B) (Wire width bits) (Wire width bits) where
  effect b c x y := y = xorRead (l.answer t b c) x
  action b c v := v ∘ xorRead (l.answer t b c)
  correct := by
    rintro b c x _ rfl
    exact xor_basis _ _

/-- One read site. The original and hidden tables and the common overlay
are the ones used to form the actual physical comparison. -/
structure Query (h : Hidden B K) where
  width : Nat
  bits : Nat
  lookup : Lookup h width bits
  code : Script (Nat × Pads B) (wires width bits) (wires width bits)

def Query.compile (r : Query h) : Read R h where
  width := r.width
  bits := r.bits
  Out := Wire r.width r.bits
  ys := wires r.width r.bits
  lookup := r.lookup
  front := r.code.front
  back := r.code.back
  accept := fun _ => false

theorem Query.frame (r : Query h) (t : K) :
    (r.compile (R := R)).frame t = r.code.frame (Device.read r.lookup t).action := rfl

/-- One batch site. The registers are enumerated before and after
allocating the zero-frequency spare table. -/
structure BatchSite (B K : Type) [Field B] [Field K] (q : Nat) where
  Coin : Type
  Addr : Type
  samples : List Coin
  pos : 0 < samples.length
  unique : samples.Nodup
  target : Addr → Target B K Coin samples
  extra : Addr → Coin → Bool
  Work : Type
  Value : Type
  blank : Value
  coords : List (Reg Work Addr Value blank q)
  full : ∀ x, x ∈ coords
  code : Script Coin (RawSwap.before coords) coords

variable (m : OpeningPrivacy.Map B K)

def BatchSite.device (s : BatchSite B K q) :
    Device R s.Coin (s.Work × (s.Addr → s.Value)) (Reg s.Work s.Addr s.Value s.blank q) :=
  .swap s.blank q (fun c x => hit m (s.target x) (s.extra x) c)

def BatchSite.compile (s : BatchSite B K q) : Swap R m q where
  Coin := s.Coin
  Addr := s.Addr
  samples := s.samples
  pos := s.pos
  unique := s.unique
  target := s.target
  extra := s.extra
  Work := s.Work
  Value := s.Value
  zero := s.blank
  xs := s.coords
  distinct := (s.code.after (s.samples[0]'s.pos) 0).input
  full := s.full
  Out := Reg s.Work s.Addr s.Value s.blank q
  ys := s.coords
  front := s.code.front
  back := s.code.back
  accept := fun _ => false

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
theorem BatchSite.frame (s : BatchSite B K q) :
    (s.compile (R := R) m).frame = s.code.frame (s.device m).action := rfl

end
end Fastpq.Security.Observer
