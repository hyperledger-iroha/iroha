import FastpqGroupBuild
import FastpqGroupInverse
import FastpqReturnPoint

/-! The final comparison uses Y/Z and the low bit of X/Z. A common
nonzero scale cancels in both quotients. For a zero denominator the
inversion chain returns zero before and after scaling. -/
namespace Fastpq.Security.GroupAffine
open GroupPointBase (Extended Bounded view)
open GroupDouble (Relations stretch signing)
open GroupLookup (Stack sign negative index Valid)
open SignatureInput (Point prime mul invert opposite compress)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

private theorem assoc (a b c : Nat) : mul (mul a b) c = mul a (mul b c) := by
  unfold mul
  rw [Nat.mod_mul_mod,Nat.mul_mod_mod,Nat.mul_assoc]

private theorem comm (a b : Nat) : mul a b = mul b a := by
  unfold mul
  rw [Nat.mul_comm]

theorem nonzero {a b : Nat} (h : mul a b = 1) : a%prime ≠ 0 := by
  intro zero
  rw [mul,Nat.mul_mod,zero,Nat.zero_mul,Nat.zero_mod] at h
  contradiction

theorem product {a b : Nat} (ha : a%prime ≠ 0) (hb : b%prime ≠ 0) :
    mul a b%prime ≠ 0 := by
  rw [mul,Nat.mod_mod]
  intro zero
  exact hb (Nat.mod_eq_zero_of_dvd
    ((GroupFermat.coprime GroupCertificate.modulus ha).dvd_of_dvd_mul_left
      (Nat.dvd_of_mod_eq_zero zero)))

/-- The verifier computes the inverse of the scaled denominator once. -/
theorem denominator (k z : Nat) (hk : k%prime ≠ 0) :
    mul k (invert (mul k z)) = invert z := by
  by_cases hz : z%prime = 0
  · have zero : mul k z%prime = 0 := by
      rw [mul,Nat.mod_mod,Nat.mul_mod,hz,Nat.mul_zero,Nat.zero_mod]
    rw [GroupInverse.zero _ zero,GroupInverse.zero _ hz,mul,Nat.mul_zero,Nat.zero_mod]
  · have inv : mul z (mul k (invert (mul k z))) = 1 := by
      rw [← assoc,comm z k,GroupInverse.inverse _ (product hk hz)]
    have eq := GroupInverse.unique _ _ hz inv
    simpa only [mul,Nat.mod_mod] using eq

theorem quotient (k u z : Nat) (hk : k%prime ≠ 0) :
    mul (mul k u) (invert (mul k z)) = mul u (invert z) := by
  rw [comm k u,assoc,denominator _ _ hk]

def coords (p : Point) : Nat × Nat :=
  let inv := invert p.z
  (mul p.x inv,mul p.y inv)

/-- Equality of the coordinates supplied to the return routine implies
agreement even on input bytes that the routine declines to decode. -/
structure Same (p q : Point) : Prop where
  positions : coords p = coords q
  compression : compress p = compress q
  execute : ∀ code sig, ReturnPoint.execute code sig p = ReturnPoint.execute code sig q
  answer : ∀ sig : Bytes, sig.length = 64 →
    ReturnPoint.execute ReturnPoint.text sig p =
      some (if compress q = sig.take 32 then 0xffffffff else 5)

theorem same {p q : Point} (eq : coords p = coords q) : Same p q := by
  have ex : mul p.x (invert p.z) = mul q.x (invert q.z) := congrArg Prod.fst eq
  have ey : mul p.y (invert p.z) = mul q.y (invert q.z) := congrArg Prod.snd eq
  have run (code : List Nat) (sig : Bytes) :
      ReturnPoint.execute code sig p = ReturnPoint.execute code sig q := by
    simp only [ReturnPoint.execute,ex,ey]
  exact ⟨eq,by simp only [compress,ex,ey],run,fun sig n =>
    (run _ sig).trans (ReturnPoint.result sig n q)⟩

theorem scaled (k : Nat) (p : Point) (hk : k%prime ≠ 0) : Same (stretch k p) p := by
  apply same
  simp only [coords,stretch,quotient _ _ _ hk]

theorem compressed (k : Nat) (p : Point) (hk : k%prime ≠ 0) :
    compress (stretch k p) = compress p := (scaled k p hk).compression

theorem returned (k : Nat) (p : Point) (hk : k%prime ≠ 0) (sig : Bytes)
    (len : sig.length = 64) :
    ReturnPoint.execute ReturnPoint.text sig (stretch k p) =
      some (if compress p = sig.take 32 then 0xffffffff else 5) :=
  (scaled k p hk).answer sig len

/-- The three partial doubles and the extended double in one radix-16 window. -/
theorem window (p : Extended) (hp : Bounded p) (h : Relations (view p)) :
    Same (view (GroupDouble.window p)) (signing (signing (signing (signing (view p))))) := by
  rw [GroupDouble.window_recovered _ hp h]
  exact scaled _ _ (nonzero GroupDouble.window_inverse)

theorem rows (p : Extended) (hp : Bounded p) (h : Relations (view p))
    (i : Nat) (hi : i < 8) :
    Same (view (GroupBuild.actual p i)) (GroupBuild.reference (view p) i) := by
  have unit := (GroupBuild.factors i hi).2
  rw [comm] at unit
  rw [(GroupBuild.scaled p hp h i).2]
  exact same (scaled _ _ (nonzero unit)).positions.symm

private theorem scale_neg (k a : Nat) (ha : a < prime) :
    SignatureInput.neg (mul k a) = mul k (SignatureInput.neg a) := by
  rw [← SignatureInput.mul_minus_one (mul k a) (Nat.mod_lt _ (by decide)),
    assoc,SignatureInput.mul_minus_one _ ha]

theorem stretch_sign (k : Nat) (p : Point) (neg : Bool) (hp : GroupCurve.Canonical p) :
    sign neg (stretch k p) = stretch k (sign neg p) := by
  cases neg
  · rfl
  · simp only [sign,↓reduceIte,opposite,stretch,scale_neg _ _ hp.1,scale_neg _ _ hp.2.2.2]

/-- Magnitude zero selects the identity before any row load contributes
to the registers. Magnitudes one through eight address rows zero through seven. -/
def reference (p : Point) (k : Nat) :=
  if k = 0 then SignatureInput.affine 0 1 else GroupBuild.reference p (k-1)

def factor (k : Nat) := if k = 0 then 1 else GroupBuild.factor (k-1)

theorem selection {s t : Stack} {p : Extended} (built : GroupBuild.Constructed s t p)
    (h : Relations (view p)) (k : Nat) (hk : k < 9) (neg : Bool) :
    factor k%prime ≠ 0 ∧ sign neg (reference (view p) k) =
      stretch (factor k) (sign neg (view (GroupVariable.selected t k))) := by
  have canon := GroupCurve.view_canonical (GroupVariable.selected t k)
  rw [← stretch_sign _ _ _ canon]
  by_cases z : k = 0
  · subst k
    simp only [reference,factor,GroupVariable.selected,↓reduceIte,GroupVariable.neutral.2]
    exact ⟨by decide,rfl⟩
  · obtain ⟨_,_,_,unit,scaledRow⟩ := built.2.2.2 (k-1) (by omega)
    rw [comm] at unit
    simp only [reference,factor,GroupVariable.selected,z,↓reduceIte,(scaledRow h).2]
    exact ⟨nonzero unit,trivial⟩

theorem lookup {s t : Stack} {p : Extended} (built : GroupBuild.Constructed s t p)
    (h : Relations (view p)) (loop : Bool) (d : Nat) (ok : Valid loop d) :
    Same (view (GroupVariable.raw loop t d))
      (sign (negative loop d) (reference (view p) (index loop d))) := by
  obtain ⟨nz,eq⟩ := selection built h _ (GroupLookup.magnitude loop d ok) (negative loop d)
  rw [(GroupVariable.values loop t d ok built.1).2.2,eq]
  exact same (scaled _ _ nz).positions.symm

/-- The stack read back after the eight paired stores is the input to
the affine equivalence. Both digit streams remain intact. -/
theorem mapped {m : IteratorMapping.Process} {slide : Nat} (img : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (s : Stack) (p : Extended) (hp : Bounded p)
    (h : Relations (view p)) (loop : Bool) (d : Nat) (ok : Valid loop d) :
    ∃ t u, GroupBuild.execute m slide s p = some t ∧
      GroupVariable.execute m slide loop d t = some u ∧
      (∀ j, j < 64 → u j = s j) ∧
      Same (view (GroupVariable.loaded u))
        (sign (negative loop d) (reference (view p) (index loop d))) := by
  have built := GroupBuild.constructed s p hp
  obtain ⟨get,frame⟩ := GroupVariable.stored (GroupBuild.build s p)
    (GroupVariable.raw loop (GroupBuild.build s p) d)
  refine ⟨_,_,GroupBuild.fetch img v s p,GroupVariable.fetch img v loop d _,?_,?_⟩
  · intro j hj
    exact (frame j (.inl (by omega))).trans (built.2.1 j (.inl (by omega)))
  · rw [get]
    exact lookup built h loop d ok

def Checked : Prop :=
  (∀ k p, k%prime ≠ 0 → Same (stretch k p) p) ∧
  (∀ p, Bounded p → Relations (view p) →
    Same (view (GroupDouble.window p)) (signing (signing (signing (signing (view p)))))) ∧
  (∀ p, Bounded p → Relations (view p) → ∀ i, i < 8 →
    Same (view (GroupBuild.actual p i)) (GroupBuild.reference (view p) i)) ∧
  ∀ m slide, GroupLink.Mapped m slide → ScalarLink.Valid slide →
  ∀ s p, Bounded p → Relations (view p) → ∀ loop d, Valid loop d →
    ∃ t u, GroupBuild.execute m slide s p = some t ∧
      GroupVariable.execute m slide loop d t = some u ∧
      (∀ j, j < 64 → u j = s j) ∧
      Same (view (GroupVariable.loaded u))
        (sign (negative loop d) (reference (view p) (index loop d)))

theorem checked : Checked := ⟨scaled,window,rows,fun _ _ => mapped⟩

end Fastpq.Security.GroupAffine
