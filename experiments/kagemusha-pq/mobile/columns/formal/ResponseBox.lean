import Std

/-!
A finite translation bijection for a fixed displacement, independently
of how a verifier requested that displacement. It applies to uniform
source samples conditioned on the translated sample being in range.
-/
namespace ColumnFold.Box

abbrev BytePair := Fin 256 × Fin 256

def products : List BytePair → Nat
  | [] => 0
  | p :: ps => p.1.val * p.2.val + products ps

theorem productsLE (ps : List BytePair) :
    products ps ≤ 65025 * ps.length := by
  induction ps with
  | nil => simp [products]
  | cons p ps ih =>
    have h1 : p.1.val ≤ 255 := by omega
    have h2 : p.2.val ≤ 255 := by omega
    have m := Nat.mul_le_mul h1 h2
    rw [products,List.length_cons]
    omega

def J : Int := 1024*255*255
def B : Int := 2^47
def InBox (b x : Int) := -b ≤ x ∧ x < b

theorem displacement (ps : List BytePair) (n : ps.length = 1024) :
    -J ≤ (products ps : Int) ∧ (products ps : Int) ≤ J := by
  have h := productsLE ps
  rw [n] at h
  unfold J
  omega

theorem unshift (s z : Int) (h : -J ≤ s ∧ s ≤ J) (ok : InBox B z) :
    InBox (B+J) (z-s) := by
  unfold InBox at *
  omega

variable {I : Type}
/-- A retained mask vector for a fixed challenge and fixed input. -/
def Retained (s : I → Int) :=
  {r : I → Int // ∀ i, InBox (B+J) (r i) ∧ InBox B (r i + s i)}

def Target (I : Type) := {z : I → Int // ∀ i, InBox B (z i)}

def shift (s : I → Int) (r : Retained s) : Target I :=
  ⟨fun i => r.val i + s i,fun i => (r.property i).2⟩

def inverse (s : I → Int) (h : ∀ i, -J ≤ s i ∧ s i ≤ J) (z : Target I) : Retained s :=
  ⟨fun i => z.val i - s i,by
    intro i
    constructor
    · exact unshift (s i) (z.val i) (h i) (z.property i)
    · have hi := z.property i
      dsimp
      rw [Int.sub_add_cancel]
      exact hi⟩

theorem left (s : I → Int) (h : ∀ i, -J ≤ s i ∧ s i ≤ J) :
    Function.LeftInverse (inverse s h) (shift s) := by
  intro r
  apply Subtype.ext
  funext i
  change r.val i + s i - s i = r.val i
  omega

theorem right (s : I → Int) (h : ∀ i, -J ≤ s i ∧ s i ≤ J) :
    Function.RightInverse (inverse s h) (shift s) := by
  intro z
  apply Subtype.ext
  funext i
  change z.val i - s i + s i = z.val i
  omega

/-- Every target vector is achieved by exactly one retained source.
    There is no dependence on the displacement in this count. -/
theorem fiber (s : I → Int) (h : ∀ i, -J ≤ s i ∧ s i ≤ J) (z : Target I) :
    ∃ r : Retained s, shift s r = z ∧ ∀ u : Retained s, shift s u = z → u = r := by
  refine ⟨inverse s h z,right s h z,?_⟩
  intro u hu
  rw [←hu,left s h u]

abbrev Entries := Fin 16 × Fin 9344

theorem response (p : Entries → List BytePair) (n : ∀ i, (p i).length = 1024)
    (z : Target Entries) :
    let s := fun i => (products (p i) : Int)
    ∃ r : Retained s, shift s r = z ∧ ∀ u : Retained s, shift s u = z → u = r :=
  fiber (fun i => (products (p i) : Int)) (fun i => displacement (p i) (n i)) z

theorem width (z : Int) : InBox B z ↔ 0 ≤ z+B ∧ z+B < 2^48 := by
  unfold InBox B
  omega

theorem body : 16*9344*6 = 897024 ∧ 1024*128*8 + 16 + 16*9344*6 = 1945616 := by
  decide

#print axioms productsLE
#print axioms displacement
#print axioms unshift
#print axioms left
#print axioms right
#print axioms fiber
#print axioms response
#print axioms width
#print axioms body
end ColumnFold.Box
