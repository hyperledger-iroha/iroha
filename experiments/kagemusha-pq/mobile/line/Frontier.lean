import Std

/-!
Count the sibling nodes in a binary Merkle multiproof given opened leaves.
Only counts are tracked. The model keeps each proof root independent.
-/
namespace Frontier

/-- A valid walk through d binary levels, starting from a occupied nodes.
    A parent has one or two occupied children. Charge one external sibling
    for a single occupied child. Branch points contain two occupied children.
    The final occupancy may be larger than one at a public cap. -/
inductive Walk : Nat → Nat → Nat → Nat → Nat → Prop
  | cap (a : Nat) : Walk 0 a 0 0 a
  | step {d a p cost branches last : Nat}
      (upper : p ≤ a) (lower : a ≤ 2*p)
      (tail : Walk d p cost branches last) :
      Walk (d+1) a ((2*p-a)+cost) ((a-p)+branches) last

def half (a : Nat) := (a+1)/2

/-- Minimum external siblings plus initial occupancy. -/
def potential : Nat → Nat → Nat
  | 0, a => a
  | d+1, a => half a + potential d (half a)

theorem monotone (d : Nat) {a b : Nat} (h : a ≤ b) :
    potential d a ≤ potential d b := by
  induction d generalizing a b with
  | zero => exact h
  | succ d ih =>
    have e : half a ≤ half b := by unfold half; omega
    rw [potential,potential]
    exact Nat.add_le_add e (ih e)

/-- A shared frontier counts each boundary node once. Each branch point
    accounts for at most two additional labels in the independent paths. -/
theorem lower {d a cost branches last : Nat} (h : Walk d a cost branches last) :
    potential d a ≤ cost + a ∧ branches + last = a := by
  induction h with
  | cap a => simp [potential]
  | @step d a p cost branches last hi lo _ ih =>
    have hp : half a ≤ p := by unfold half; omega
    have hmon := monotone d hp
    rw [potential]
    omega

theorem attainable (d a : Nat) :
    ∃ cost branches last, Walk d a cost branches last ∧ potential d a = cost + a := by
  induction d generalizing a with
  | zero => exact ⟨0,0,a,.cap a,by simp [potential]⟩
  | succ d ih =>
    obtain ⟨c,k,l,walk,eq⟩ := ih (half a)
    have hi : half a ≤ a := by unfold half; omega
    have lo : a ≤ 2 * half a := by unfold half; omega
    refine ⟨_,_,_,.step hi lo walk,?_⟩
    rw [potential,eq]
    omega

/-- Each of the 22 queries uses a different quartet. The first two
    binary levels consequently need 22 sibling nodes apiece. -/
def Quartet (height cost branches last : Nat) :=
  height ≤ 21 ∧ ∃ c, Walk (21-height) 22 c branches last ∧ cost = 44+c

theorem quartet {h cost branches last : Nat} (w : Quartet h cost branches last) :
    potential (21-h) 22 + 22 ≤ cost ∧ branches + last = 22 := by
  obtain ⟨_,c,walk,hc⟩ := w
  have := lower walk
  omega

theorem tight (height : Nat) (hh : height ≤ 21) :
    ∃ cost branches last, Quartet height cost branches last ∧
    cost = potential (21-height) 22 + 22 := by
  obtain ⟨c,k,l,walk,eq⟩ := attainable (21-height) 22
  exact ⟨44+c,k,l,⟨hh,c,walk,rfl⟩,by omega⟩

theorem widths :
    potential 21 22 + 22 = 62 ∧
    potential 18 22 + 22 = 59 ∧
    potential 23 22 - 22 = 20 ∧
    potential 23 1 - 1 = 23 := by decide +kernel

theorem wallet {cost branches : Nat} (w : Quartet 0 cost branches 1) :
    62 ≤ cost ∧ 1880 < 32*cost ∧ 5952 ≤ 3*32*cost ∧
    20736 ≤ 3*32*cost + 22*8*(36+7+29+3*4) ∧ branches = 21 := by
  have h := quartet w
  have k : potential (21-0) 22 + 22 = 62 := widths.1
  omega

theorem shared_top {cost branches last : Nat} (w : Quartet 3 cost branches last) :
    59 ≤ cost ∧ 1880 < 32*cost ∧ 5664 ≤ 3*32*cost := by
  have h := quartet w
  have k : potential (21-3) 22 + 22 = 59 := widths.2.1
  omega

/-- If distinct full path labels can come only from external siblings
    and the two child labels of each binary branch, at most 126 distinct
    labels may be removed over three trees. Counts can include repeated
    labels at different heights and roots, with no assumption of uniqueness. -/
theorem archive {cost branches distinct outside : Nat}
    (w : Quartet 0 cost branches 1)
    (union : distinct ≤ outside + 3*2*branches) :
    distinct - 126 ≤ outside := by
  have := wallet w
  omega

/-- If the cap only contains the root, every intermediate level has
    a positive occupancy, even when there is no distinct-quartet guard. -/
theorem nonempty {d a cost branches : Nat} (w : Walk d a cost branches 1) :
    1 ≤ a := by
  have := (lower w).2
  omega

theorem at_least_one {d a cost branches : Nat} (w : Walk d a cost branches 1) :
    d+1 ≤ cost+a := by
  have e (n : Nat) : potential n 1 = n+1 := by
    induction n with
    | zero => rfl
    | succ n ih =>
      rw [potential,show half 1 = 1 by rfl,ih]
      omega
  have h := monotone d (nonempty w)
  rw [e] at h
  exact Nat.le_trans h (lower w).1

/-- One 8-byte word per distinct queried position across all three
    phases put together, plus one ordinary shared frontier per tree.
    No assumptions on the size of the nonempty query set. -/
theorem common_queries {a cost branches : Nat} (w : Walk 23 a cost branches 1) :
    1952 ≤ a*8 + 3*32*cost := by
  cases w with
  | step _ _ h₁ =>
    cases h₁ with
    | step _ _ h₂ =>
      cases h₂ with
      | step _ _ h₃ =>
        cases h₃ with
        | step _ _ h₄ =>
          have := at_least_one h₄
          have := nonempty h₄
          omega

/-- One 8-byte word per queried leaf in this tree and one ordinary
    frontier. Each tree may open a different nonempty index set. -/
theorem independent_queries {a cost branches : Nat} (w : Walk 23 a cost branches 1) :
    704 ≤ a*8 + 32*cost := by
  cases w with
  | step _ _ h₁ =>
    cases h₁ with
    | step _ _ h₂ =>
      have := at_least_one h₂
      omega

theorem three_trees {a b c na nb nc ra rb rc : Nat}
    (ha : Walk 23 a na ra 1) (hb : Walk 23 b nb rb 1) (hc : Walk 23 c nc rc 1) :
    2112 ≤ (a+b+c)*8 + 32*(na+nb+nc) ∧
    2880 ≤ (40*a+11*b+33*c)*8 + 32*(na+nb+nc) := by
  have := independent_queries ha
  have := independent_queries hb
  have := independent_queries hc
  have := at_least_one ha
  have := at_least_one hb
  have := at_least_one hc
  have := nonempty ha
  have := nonempty hb
  have := nonempty hc
  omega

#print axioms nonempty
#print axioms at_least_one
#print axioms common_queries
#print axioms independent_queries
#print axioms three_trees

#print axioms lower
#print axioms attainable
#print axioms tight
#print axioms widths
#print axioms wallet
#print axioms shared_top
#print axioms archive
end Frontier
