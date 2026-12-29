import FastpqGroupDigits
import FastpqGroupAffine
import FastpqGroupDecoded

/-! Project finite Edwards representatives into a commutative group.
The binary scalar loop, table recurrence and signed lookups need only
preservation of the point operations. The final comparison of schedules
also uses the group laws. -/
namespace Fastpq.Security.GroupScalar
open SignatureInput (Point affine opposite scale scaleBits order basePoint decodePoint challenge)
open GroupDecoded (FinitePoint add_finite bits_finite scale_finite)
open GroupLookup (Stack sign index negative)
open GroupRecode (Stream loop digit)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
set_option maxRecDepth 16384
set_option maxHeartbeats 1000000

theorem neutral : FinitePoint (affine 0 1) := ⟨GroupCurve.neutral,by decide⟩

theorem base : FinitePoint basePoint := ⟨GroupCurve.base,by decide⟩

theorem opposite_finite (p : Point) (hp : FinitePoint p) : FinitePoint (opposite p) :=
  ⟨GroupCurve.opposite_coordinates p hp.1,hp.2⟩

theorem sign_finite (flip : Bool) (p : Point) (hp : FinitePoint p) :
    FinitePoint (sign flip p) := by
  cases flip
  · exact hp
  · exact opposite_finite p hp

theorem reference_finite (p : Point) (hp : FinitePoint p) (i : Nat) :
    FinitePoint (GroupBuild.reference p i) := by
  unfold GroupBuild.reference
  induction i using Nat.strongRecOn with
  | ind i ih =>
    cases i with
    | zero => rw [GroupBuild.sequence]; exact hp
    | succ j =>
      rw [GroupBuild.sequence.eq_2]
      split
      · have prev := ih (j/2) (by omega)
        exact add_finite _ _ prev prev
      · exact add_finite _ _ hp (ih j (by omega))

theorem table_finite (p : Point) (hp : FinitePoint p) (k : Nat) :
    FinitePoint (GroupAffine.reference p k) := by
  unfold GroupAffine.reference
  split
  · exact neutral
  · exact reference_finite _ hp _

def «variable» (s : Stack) (p : Point) (i : Nat) :=
  let d := digit s false i
  sign (negative (loop i) d) (GroupAffine.reference p (index (loop i) d))

def fixed (s : Stack) (b : Point) (i : Nat) :=
  let d := digit s true i
  sign (negative (loop i) d) (scale (index (loop i) d) b)

theorem variable_finite (s : Stack) (p : Point) (hp : FinitePoint p) (i : Nat) :
    FinitePoint («variable» s p i) := sign_finite _ _ (table_finite _ hp _)

theorem fixed_finite (s : Stack) (b : Point) (hb : FinitePoint b) (i : Nat) :
    FinitePoint (fixed s b i) := sign_finite _ _ (scale_finite _ _ hb)

abbrev Projection (A : Type) := (p : Point) → FinitePoint p → A

variable {A : Type}

structure Preserves (f : Projection A) (zero : A) (add : A → A → A) (neg : A → A) : Prop where
  neutral : f (affine 0 1) GroupScalar.neutral = zero
  plus : ∀ p q hp hq, f (SignatureInput.add p q) (add_finite p q hp hq) = add (f p hp) (f q hq)
  minus : ∀ p hp, f (opposite p) (opposite_finite p hp) = neg (f p hp)

variable {f : Projection A} {zero : A} {add : A → A → A} {neg : A → A}

private def represents (f : Projection A) (p : Point) (a : A) : Prop :=
  ∃ hp, f p hp = a

private theorem plus_map (h : Preserves f zero add neg) (p q : Point) (a b : A)
    (x : represents f p a) (y : represents f q b) :
    represents f (SignatureInput.add p q) (add a b) := by
  obtain ⟨hp,rfl⟩ := x
  obtain ⟨hq,rfl⟩ := y
  exact ⟨_,h.plus p q hp hq⟩

theorem bits (h : Preserves f zero add neg) (n s : Nat) (p a : Point)
    (hp : FinitePoint p) (ha : FinitePoint a) :
    f (scaleBits n s p a) (bits_finite n s p a hp ha) =
      GroupDigits.scaleBits add n s (f p hp) (f a ha) :=
  (GroupDigits.binary_map add (represents f) (plus_map h) n s ⟨hp,rfl⟩ ⟨ha,rfl⟩).elim (fun _ e => e)

theorem scaled (h : Preserves f zero add neg) (s : Nat) (p : Point) (hp : FinitePoint p) :
    f (scale s p) (scale_finite s p hp) = GroupDigits.scale zero add s (f p hp) :=
  (GroupDigits.scale_map zero add (represents f) ⟨_,h.neutral⟩
    (plus_map h) s ⟨hp,rfl⟩).elim (fun _ e => e)

theorem reference (h : Preserves f zero add neg) (p : Point) (hp : FinitePoint p) (i : Nat) :
    f (GroupBuild.reference p i) (reference_finite p hp i) =
      GroupBuild.sequence (GroupDigits.double add) add (f p hp) i :=
  (GroupDigits.sequence_map add (represents f) (plus_map h) i ⟨hp,rfl⟩).elim (fun _ e => e)

theorem table (h : Preserves f zero add neg) (p : Point) (hp : FinitePoint p) (k : Nat) :
    f (GroupAffine.reference p k) (table_finite p hp k) =
      GroupDigits.table zero add (f p hp) k := by
  cases k
  · exact h.neutral
  · exact reference h p hp _

theorem sign_eq (h : Preserves f zero add neg) (flip : Bool) (p : Point) (hp : FinitePoint p) :
    f (sign flip p) (sign_finite flip p hp) = GroupDigits.sign neg flip (f p hp) := by
  cases flip
  · rfl
  · exact h.minus p hp

theorem variable_eq (h : Preserves f zero add neg) (s : Stack) (p : Point)
    (hp : FinitePoint p) (i : Nat) :
    f («variable» s p i) (variable_finite s p hp i) =
      GroupDigits.variablePoint zero add neg s (f p hp) i := by
  let k := index (loop i) (digit s false i)
  let flip := negative (loop i) (digit s false i)
  exact (sign_eq h flip _ (table_finite p hp k)).trans
    (congrArg (GroupDigits.sign neg flip) (table h p hp k))

theorem fixed_eq (h : Preserves f zero add neg) (s : Stack) (b : Point)
    (hb : FinitePoint b) (i : Nat) :
    f (fixed s b i) (fixed_finite s b hb i) =
      GroupDigits.fixedPoint zero add neg s (f b hb) i := by
  let k := index (loop i) (digit s true i)
  let flip := negative (loop i) (digit s true i)
  exact (sign_eq h flip _ (scale_finite k b hb)).trans
    (congrArg (GroupDigits.sign neg flip) (scaled h k b hb))

theorem equivalent (h : Preserves f zero add neg) (laws : GroupDigits.Laws zero add neg)
    (s : Stack) (p b : Point) (hp : FinitePoint p) (hb : FinitePoint b) (k t : Nat)
    (hk : k < order) (ht : t < order) (sk : Stream s false k) (st : Stream s true t) :
    GroupDigits.acc zero add neg s (f p hp) (f b hb) 63 =
      f (SignatureInput.add (scale k p) (scale t b))
        (add_finite _ _ (scale_finite k p hp) (scale_finite t b hb)) := by
  rw [GroupDigits.equivalent laws _ _ _ _ _ hk ht sk st,
    h.plus _ _ (scale_finite k p hp) (scale_finite t b hb),scaled h k p hp,scaled h t b hb]

/-- Instantiate the two operands with the negated decoded key and the
generator used by SignatureInput.expected. -/
theorem decoded (h : Preserves f zero add neg) (laws : GroupDigits.Laws zero add neg)
    (s : Stack) (key : Bytes) (msg : Hash) (r : Bytes) (p : Point)
    (ok : decodePoint key = some p) (t : Nat) (ht : t < order)
    (sk : Stream s false (challenge key msg r)) (st : Stream s true t) :
    GroupDigits.acc zero add neg s (f (opposite p) (GroupDecoded.decoded_finite ok).2)
      (f basePoint base) 63 =
      f (SignatureInput.add (scale (challenge key msg r) (opposite p)) (scale t basePoint))
        (GroupDecoded.equation_finite ok (challenge key msg r) t) :=
  equivalent h laws s _ _ (GroupDecoded.decoded_finite ok).2 base _ t
    (Nat.mod_lt _ (by decide)) ht sk st

def Checked : Prop :=
  ∀ {A : Type} {f : Projection A} {zero : A} {add : A → A → A} {neg : A → A},
  Preserves f zero add neg →
  (∀ n s p a hp ha, f (scaleBits n s p a) (bits_finite n s p a hp ha) =
    GroupDigits.scaleBits add n s (f p hp) (f a ha)) ∧
  (∀ s p hp, f (scale s p) (scale_finite s p hp) = GroupDigits.scale zero add s (f p hp)) ∧
  (∀ p hp i, f (GroupBuild.reference p i) (reference_finite p hp i) =
    GroupBuild.sequence (GroupDigits.double add) add (f p hp) i) ∧
  (∀ s p hp i, f («variable» s p i) (variable_finite s p hp i) =
    GroupDigits.variablePoint zero add neg s (f p hp) i) ∧
  (∀ s b hb i, f (fixed s b i) (fixed_finite s b hb i) =
    GroupDigits.fixedPoint zero add neg s (f b hb) i) ∧
  (GroupDigits.Laws zero add neg → ∀ s p b hp hb k t,
    k < order → t < order → Stream s false k → Stream s true t →
    GroupDigits.acc zero add neg s (f p hp) (f b hb) 63 =
      f (SignatureInput.add (scale k p) (scale t b))
        (add_finite _ _ (scale_finite k p hp) (scale_finite t b hb)))

theorem checked : Checked := by
  intro A f zero add neg h
  exact ⟨bits h,scaled h,reference h,variable_eq h,fixed_eq h,equivalent h⟩

end Fastpq.Security.GroupScalar
