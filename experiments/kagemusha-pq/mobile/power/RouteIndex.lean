import PageLayout

/-!
Routing identities for all 125,829,117 active pages. A link names a
read of an earlier permutation output. The fresh tag and raw words at
the beginning of a leaf do not read a preceding page.
-/
namespace RouteIndex
def leaves : Nat := 8388608
def phase (c : Nat) := if c < 5 then 0 else if c < 7 then 1 else 2
def first (p : Nat) := if p = 0 then 0 else if p = 1 then 5 else 7
def last (p : Nat) := if p = 0 then 4 else if p = 1 then 6 else 11
def length (p : Nat) := if p = 0 then 40 else if p = 1 then 11 else 33
def used (c : Nat) := (c+1-first (phase c))*8
def copied (c : Nat) := min 8 (length (phase c)-used c)

abbrev Page := Nat × Nat
def active (p : Page) := p.1 < 15 ∧ p.2 < leaves ∧ (12 ≤ p.1 → 0 < p.2)

inductive Link where
  | overwrite (c i : Nat)
  | child (tree i side : Nat)
  | root (p : Nat)
  deriving DecidableEq

def reads : Link → Prop
  | .overwrite c i => c < 12 ∧ first (phase c) < c ∧ i < leaves
  | .child tree i side => 12 ≤ tree ∧ tree < 15 ∧ 0 < i ∧ i < leaves ∧ side < 2
  | .root p => p < 3

def source : Link → Page
  | .overwrite c i => (c-1,i)
  | .child tree i side =>
    if 2*i+side < leaves then (tree,2*i+side) else (last (tree-12),2*i+side-leaves)
  | .root p => (12+p,1)

def route (c i : Nat) : Link :=
  if c < 12 then
    if used c < length (phase c) then .overwrite (c+1) i
    else .child (12+phase c) ((leaves+i)/2) (i%2)
  else if i = 1 then .root (c-12) else .child c (i/2) (i%2)

theorem modes : ∀ c : Fin 12,
    let i := c.val
    (used i < length (phase i) ↔ i < last (phase i)) ∧
    i ≤ last (phase i) ∧ phase i < 3 ∧
    (i < last (phase i) →
      (copied i = 1 ∨ copied i = 3 ∨ copied i = 8) ∧
      first (phase (i+1)) < i+1 ∧ i+1 < 12) := by decide

theorem back : ∀ c : Fin 12,
    let i := c.val
    first (phase i) < i →
       0 < i ∧ used (i-1) < length (phase (i-1)) ∧
       phase (i-1) = phase i ∧ copied (i-1) = min 8 (length (phase i) - 8*(i-first (phase i))) := by
  decide

theorem ends : ∀ p : Fin 3, let c := last p.val
    c < 12 ∧ phase c = p.val ∧ ¬ used c < length (phase c) := by decide

/-- Each active page supplies exactly one later read. -/
theorem next (c i : Nat) (h : active (c,i)) :
    reads (route c i) ∧ source (route c i) = (c,i) := by
  simp only [active,leaves] at h
  unfold route
  split
  next low =>
    obtain ⟨step,le,range,over⟩ := modes ⟨c,low⟩
    change used c < length (phase c) ↔ c < last (phase c) at step
    change c ≤ last (phase c) at le
    change phase c < 3 at range
    split
    next pass =>
      obtain ⟨_,a,b⟩ := over (step.mp pass)
      simp only [reads,source,leaves,Prod.mk.injEq,and_true]
      exact ⟨⟨b,a,h.2.1⟩,by omega⟩
    next stop =>
      have same : last (phase c) = c := by omega
      have equal : 12+phase c-12 = phase c := by omega
      simp only [reads,source,leaves,equal,same]
      rw [if_neg (by omega)]
      simp only [Prod.mk.injEq,true_and]
      omega
  next high =>
    split
    · simp only [reads,source,Prod.mk.injEq]; omega
    · simp only [reads,source,leaves]
      rw [if_pos (by omega)]
      simp only [Prod.mk.injEq,true_and]
      omega

/-- Each read, including the three roots, corresponds to the stated
source page. In particular neither child can be silently dropped. -/
theorem previous (e : Link) (h : reads e) :
    active (source e) ∧ route (source e).1 (source e).2 = e := by
  cases e with
  | overwrite c i =>
    obtain ⟨lt,valid,bound⟩ := h
    obtain ⟨pos,step,_⟩ := back ⟨c,lt⟩ valid
    change 0 < c at pos
    change used (c-1) < length (phase (c-1)) at step
    simp only [source,active,route,if_pos step,if_pos (show c-1 < 12 by omega),Link.overwrite.injEq,and_true]
    omega
  | root p =>
    change p < 3 at h
    simp only [source,active,route,leaves,if_neg (show ¬12+p < 12 by omega),if_true,Link.root.injEq]
    omega
  | child tree i side =>
    simp only [reads,leaves] at h
    rw [source]
    unfold leaves
    split
    next low =>
      simp only [active,leaves,route,if_neg (show ¬ tree < 12 by omega),
        if_neg (show 2*i+side ≠ 1 by omega),Link.child.injEq,true_and]
      omega
    next high =>
      obtain ⟨lt,ph,stop⟩ := ends ⟨tree-12,by omega⟩
      change last (tree-12) < 12 at lt
      change phase (last (tree-12)) = tree-12 at ph
      change ¬used (last (tree-12)) < length (phase (last (tree-12))) at stop
      simp only [active,route,if_pos lt,if_neg stop,leaves,Link.child.injEq]
      rw [ph]
      omega

theorem unique (a b : Link) (ha : reads a) (hb : reads b) (eq : source a = source b) :
    a = b := by
  have h := (previous a ha).2
  rw [eq,(previous b hb).2] at h
  exact h.symm

theorem rows (c i h : Nat) (valid : active (c,i)) (half : h < 2) :
    2*(c*leaves+i)+h < PageLayout.start := by
  simp only [active,leaves] at valid
  unfold leaves PageLayout.start
  omega

theorem count :
    leaves = 2^23 ∧ 15*leaves-3 = 125829117 ∧
    2*(15*leaves-3)+14+32 = 251658280 := by decide

#print axioms modes
#print axioms back
#print axioms next
#print axioms previous
#print axioms unique
#print axioms rows
#print axioms count
end RouteIndex
