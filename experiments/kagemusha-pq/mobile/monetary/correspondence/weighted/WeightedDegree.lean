import WeightedCube
import GateDegree

/-!
Bridge between the selected gate expressions and honest rounds. Constants
varying by row must themselves be included among the affine factors.
-/
namespace Weighted
open Setup Lean.Grind RankTwo.Rows
variable {K : Type} [Field K]

theorem fit (d : Nat) (p : List K) (h : p.length ≤ d) :
    ∃ v : Vec K d, ∀ x, horner x (entries d v) = horner x p := by
  induction d generalizing p with
  | zero =>
    have e : p = [] := List.length_eq_zero_iff.mp (by omega)
    rw [e]
    exact ⟨PUnit.unit,fun _ => rfl⟩
  | succ d ih =>
    cases p with
    | nil =>
      obtain ⟨v,hv⟩ := ih [] (by simp)
      refine ⟨(0,v),fun x => ?_⟩
      simp only [entries,horner,hv]
      grind
    | cons c p =>
      obtain ⟨v,hv⟩ := ih p (by simpa using h)
      refine ⟨(c,v),fun x => ?_⟩
      rw [entries,horner,hv,horner]

theorem linePacket (d : Nat) (f : K → K) (h : GateDegree.Degree d f) :
    ∃ p : Vec K d, ∀ x, f x = f 0 + x * horner x (entries d p) := by
  obtain ⟨l,cap,hl⟩ := h
  obtain ⟨p,hp⟩ := fit (d+1) l cap
  obtain ⟨c,p⟩ := p
  refine ⟨p,fun x => ?_⟩
  rw [hl,hl,← hp,← hp,entries,horner,horner]
  grind

/-- Check each axis after every prior challenge, before averaging any
    Boolean suffixes. Each selected term has at most seven wire factors. -/
def Selected : (n : Nat) → (Vec K n → K) → Prop
  | 0, _ => True
  | n+1, f =>
      (∀ i : Bits n, ∃ v : List (GateDegree.Kind K),
        (∀ a ∈ v, GateDegree.short a) ∧
        ∀ x : K, f (x,vertex n i) = GateDegree.total GateDegree.selected v x) ∧
      (∀ r : K, Selected n (fun u => f (r,u)))

theorem bounded (n : Nat) (f : Vec K n → K) (h : Selected n f) : Individual 8 n f := by
  induction n with
  | zero => exact True.intro
  | succ n ih =>
    rw [Selected] at h
    rw [Individual]
    refine ⟨fun i => ?_,fun r => ih _ (h.2 r)⟩
    obtain ⟨v,short,e⟩ := h.1 i
    apply linePacket 8 (fun x => f (x,vertex n i))
    rw [show (fun x => f (x,vertex n i)) = GateDegree.total GateDegree.selected v
      from funext e]
    exact GateDegree.terms _ _ _ (fun a ha => GateDegree.selector a (short a ha))

/-- A single selected Boolean row has its own exact t-polynomial.
    Inactive selectors contribute zero regardless of their residuals. -/
def evaluate (t : K) : List (K × List K) → K
  | [] => 0
  | (u,c)::s => u * horner t c + evaluate t s

theorem inactive (t : K) (s : List (K × List K)) (h : ∀ v ∈ s, v.1 = 0) :
    evaluate t s = 0 := by
  induction s with
  | nil => rfl
  | cons a s ih =>
    obtain ⟨u,c⟩ := a
    rw [List.forall_mem_cons] at h
    rw [evaluate,ih h.2,show u = 0 from h.1]
    grind

theorem uniqueRow (t : K) (c : List K) (s u : List (K × List K))
    (hs : ∀ v ∈ s, v.1 = 0) (hu : ∀ v ∈ u, v.1 = 0) :
    evaluate t (s ++ (1,c)::u) = horner t c := by
  induction s with
  | nil =>
    rw [List.nil_append,evaluate,inactive _ _ hu]
    grind
  | cons a s ih =>
    obtain ⟨v,p⟩ := a
    rw [List.forall_mem_cons] at hs
    rw [List.cons_append,evaluate,ih hs.2,show v = 0 from hs.1]
    grind

#print axioms fit
#print axioms linePacket
#print axioms bounded
#print axioms inactive
#print axioms uniqueRow
end Weighted
