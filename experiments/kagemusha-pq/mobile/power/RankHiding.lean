import RankFold

/-!
Adaptive information-theoretic statement at a fixed prefix with eight
fresh uniform extension masks. Each next challenge may depend on the
whole observed transcript. The completed tape below is a mathematical
variable only. A zero or one challenge stops the actual observation.
-/
namespace RankHiding
open Setup Lean.Grind RankFold
open scoped Classical

/-- A decision tree includes all earlier messages in the choice of
continuation. Each node sees the pair before choosing the challenge. -/
def Guide (K : Type) : Nat → Type
  | 0 => Unit
  | n+1 => (K × K) → K × Guide K n

variable {K : Type} [Field K]

/-- Complete the private enumeration past an abort by routing the
inactive branches to an arbitrary nonzero point. -/
noncomputable def extend (r : K) := if r=0 then 1 else r

theorem extendNZ (r : K) : extend r ≠ 0 := by
  unfold extend
  split <;> grind

noncomputable def capture : (n : Nat) → Guide K n → Mat K n → Tape K n
  | 0, _, _ => ()
  | n+1, g, m =>
    let w := cross n m
    let (r,rest) := g w
    (w,capture n rest (step n m (extend r)))

def recover (scale : K) (raw msg : K × K) :=
  ((msg.1-raw.1)/scale,(msg.2-raw.2)/scale)

theorem undo (scale : K) (nz : scale ≠ 0) (raw p : K × K) :
    recover scale raw (shift scale raw p) = p := by
  apply Prod.ext <;> simp only [recover,shift] <;> grind

theorem redo (scale : K) (nz : scale ≠ 0) (raw msg : K × K) :
    shift scale raw (recover scale raw msg) = msg := by
  apply Prod.ext <;> simp only [recover,shift] <;> grind

noncomputable def pads : (n : Nat) → Guide K n → Mat K n → K → Tape K n → Tape K n
  | 0, _, _, _, _ => ()
  | n+1, g, m, s, (w,ws) =>
    let (r,rest) := g w
    (recover s (cross n m) w,
      pads n rest (step n m (extend r)) (s*extend r) ws)

theorem inverse (n : Nat) (g : Guide K n) (m : Mat K n) (a s : K) (nz : s ≠ 0)
    (p : Tape K n) :
    pads n g m s (capture n g (masked n m a s p)) = p := by
  induction n generalizing a s with
  | zero => cases p; rfl
  | succ n ih =>
    obtain ⟨p,ps⟩ := p
    simp only [capture,reveal,propagate,pads,undo s nz]
    have pos (r : K) : s * extend r ≠ 0 := by have := extendNZ r; grind
    rw [ih _ _ _ _ (pos _)]

theorem forward (n : Nat) (g : Guide K n) (m : Mat K n) (a s : K) (nz : s ≠ 0)
    (t : Tape K n) :
    capture n g (masked n m a s (pads n g m s t)) = t := by
  induction n generalizing a s with
  | zero => cases t; rfl
  | succ n ih =>
    obtain ⟨w,ws⟩ := t
    simp only [pads,capture,reveal,redo s nz,propagate]
    have pos (r : K) : s * extend r ≠ 0 := by have := extendNZ r; grind
    rw [ih _ _ _ _ (pos _)]

theorem one (n : Nat) (g : Guide K n) (m : Mat K n) (p w : Tape K n) :
    capture n g (masked n m 0 1 p) = w ↔ p = pads n g m 1 w := by
  constructor
  · rintro rfl
    rw [inverse _ _ _ _ _ (by grind)]
  · rintro rfl
    rw [forward _ _ _ _ _ (by grind)]

theorem perm (n : Nat) (g : Guide K n) (m : Mat K n)
    (all : List (Tape K n)) (once : all.Nodup) (full : ∀ t, t ∈ all) :
    (all.map (fun p => capture n g (masked n m 0 1 p))).Perm all := by
  apply List.perm_iff_count.mpr
  intro t
  have h (p : Tape K n) : (capture n g (masked n m 0 1 p) == t) = (p == pads n g m 1 t) := by
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq]
    exact one n g m p t
  rw [List.count_eq_countP,List.countP_map]
  change all.countP (fun p => capture n g (masked n m 0 1 p) == t) = _
  simp only [h,← List.count_eq_countP]
  rw [once.count,once.count,if_pos (full _),if_pos (full _)]

/-- Even the aborting message is retained in the prefix. The subsequent
unused, privately completed part of the tape is discarded. -/
noncomputable def view : (n : Nat) → Guide K n → Tape K n → List (K × K) × Bool
  | 0, _, _ => ([],true)
  | n+1, g, (w,ws) =>
    let (r,rest) := g w
    if r=0 ∨ r=1 then ([w],false)
    else
      let z := view n rest ws
      (w::z.1,z.2)

noncomputable def observe : (n : Nat) → Guide K n → Mat K n → List (K × K) × Bool
  | 0, _, _ => ([],true)
  | n+1, g, m =>
    let w := cross n m
    let (r,rest) := g w
    if r=0 ∨ r=1 then ([w],false)
    else
      let z := observe n rest (step n m r)
      (w::z.1,z.2)

theorem exactPrefix (n : Nat) (g : Guide K n) (m : Mat K n) :
    view n g (capture n g m) = observe n g m := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [view,capture,observe]
    split
    · rfl
    · rename_i h
      have nz : (g (cross n m)).1 ≠ 0 := fun eq => h (.inl eq)
      rw [extend,if_neg nz,ih]

/-- For each fixed shared prefix the public packets, including retained
prefixes at abort, have equal counts for any two underlying matrices. -/
theorem hiding16 (g : Guide K 4) (m m' : Mat K 4)
    (all : List (Tape K 4)) (once : all.Nodup) (full : ∀ t, t ∈ all)
    {V : Type} (obs : List (K × K) × Bool → V) :
    (all.map (fun p => obs (observe 4 g (masked 4 m 0 1 p)))).Perm
      (all.map (fun p => obs (observe 4 g (masked 4 m' 0 1 p)))) := by
  have a := (perm 4 g m all once full).map (fun t => obs (view 4 g t))
  have b := (perm 4 g m' all once full).map (fun t => obs (view 4 g t))
  simpa only [List.map_map,Function.comp_def,exactPrefix] using a.trans b.symm

#print axioms inverse
#print axioms forward
#print axioms perm
#print axioms exactPrefix
#print axioms hiding16
end RankHiding
