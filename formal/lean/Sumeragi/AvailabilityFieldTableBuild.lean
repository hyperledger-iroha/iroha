import Sumeragi.AvailabilityFieldRules
import Sumeragi.AvailabilityWordProduct

/-! The RS16 constructor writes one checked exponent and logarithm per generator
step. The final slice copy duplicates the first period. -/
namespace Sumeragi.Availability.FieldTableBuild

/-- Native exponent and logarithm arrays after initialization. -/
structure Tables where
  exp : Array UInt16
  log : Array UInt16

private def wide (w : UInt16) := w.toBitVec.setWidth 32

/-- The 32-bit mask preserves the kernel's reduced 16-bit successor. -/
theorem next_eq_mulX (w : UInt16) : FieldRules.next (wide w) = wide (Codec.mulX w) := by
  have reduced := WordProduct.wideX_eq_xtime w.toBitVec
  change (let x := wide w <<< 1
          if x &&& 0x10000 != 0 then x ^^^ 0x1100B else x) =
    wide (WordProduct.xtime w) at reduced
  simp only [FieldRules.next]
  dsimp only at reduced ⊢
  rw [reduced, WordProduct.xtime_eq_mulX]
  change (Codec.mulX w).toBitVec.setWidth 32 &&& ((BitVec.allOnes 16).setWidth 32) = _
  rw [← BitVec.setWidth_and, BitVec.and_allOnes]
  rfl

private structure Cursor where
  t : Tables
  value : BitVec 32

private def initialState : Cursor :=
  ⟨⟨Array.replicate FieldRules.expSize 0, Array.replicate FieldRules.order 0⟩, FieldRules.initial⟩

/-- Both native casts and both independent array writes are checked. -/
private def step (i : Nat) (s : Cursor) : Option Cursor := do
  guard (s.value.toNat < UInt16.size ∧ i < UInt16.size)
  let w := UInt16.ofNat s.value.toNat
  guard (i < s.t.exp.size ∧ w.toNat < s.t.log.size)
  return ⟨⟨s.t.exp.setIfInBounds i w, s.t.log.setIfInBounds w.toNat (UInt16.ofNat i)⟩,
    FieldRules.next s.value⟩

private def visit (i : Nat) : Nat → Cursor → Option Cursor
  | 0, s => some s
  | n+1, s =>
    match step i s with
    | some nextState => visit (i+1) n nextState
    | none => none

private def loop (count : Nat) := visit 0 count initialState

/-- The source and destination of the final copy are disjoint, equally sized slices. -/
private def duplicate (t : Tables) : Option Tables := do
  guard (t.exp.size = FieldRules.period * 2)
  let lower := t.exp.extract 0 FieldRules.period
  return ⟨lower ++ lower, t.log⟩

/-- Execute both constructor phases on zero-initialized arrays of the native sizes. -/
def build : Option Tables := do
  let done ← loop FieldRules.period
  duplicate done.t

private structure Prefix (s : Cursor) (n : Nat) : Prop where
  expSize : s.t.exp.size = 131070
  logSize : s.t.log.size = 65536
  value : s.value = wide (Codec.nativePoint n)
  expAt : ∀ i < n, s.t.exp[i]? = some (Codec.nativePoint i)
  logAt : ∀ i < n, s.t.log[(Codec.nativePoint i).toNat]? = some (UInt16.ofNat i)
  logZero : s.t.log[0]? = some 0

private theorem wide_toNat (w : UInt16) : (wide w).toNat = w.toNat :=
  BitVec.toNat_setWidth_of_le (by decide)

private theorem step_prefix
    (distinct : ∀ i < 65535, ∀ j < 65535, Codec.nativePoint i = Codec.nativePoint j → i = j)
    (nonzero : ∀ i < 65535, Codec.nativePoint i ≠ 0)
    (n : Nat) (hn : n < 65535) (s : Cursor) (p : Prefix s n) :
    ∃ t, step n s = some t ∧ Prefix t (n+1) := by
  let w := Codec.nativePoint n
  have chw : s.value.toNat = w.toNat := by rw [p.value, wide_toNat]
  have cast : UInt16.ofNat s.value.toNat = w := by rw [chw]; simp
  have width : w.toNat < 65536 := w.toNat_lt
  have exponentBound : n < s.t.exp.size := by rw [p.expSize]; omega
  have logBound : w.toNat < s.t.log.size := by rw [p.logSize]; exact width
  let nextState : Cursor := ⟨⟨s.t.exp.setIfInBounds n w,
    s.t.log.setIfInBounds w.toNat (UInt16.ofNat n)⟩, FieldRules.next s.value⟩
  refine ⟨nextState, ?_, ⟨?_, ?_, ?_, ?_, ?_, ?_⟩⟩
  · have fits : s.value.toNat < UInt16.size ∧ n < UInt16.size := by
      change s.value.toNat < 65536 ∧ n < 65536; omega
    simp [step, guard, fits, cast, exponentBound, logBound, nextState]
  · simpa [nextState] using p.expSize
  · simpa [nextState] using p.logSize
  · change FieldRules.next s.value = wide (Codec.mulX w)
    rw [p.value, next_eq_mulX]
  · intro i hi
    change (s.t.exp.setIfInBounds n w)[i]? = _
    by_cases eq : n = i
    · subst i; exact Array.getElem?_setIfInBounds_self_of_lt exponentBound
    · rw [Array.getElem?_setIfInBounds_ne eq]
      exact p.expAt i (by omega)
  · intro i hi
    change (s.t.log.setIfInBounds w.toNat (UInt16.ofNat n))[(Codec.nativePoint i).toNat]? = _
    by_cases eq : n = i
    · subst i; exact Array.getElem?_setIfInBounds_self_of_lt logBound
    · have sep : w.toNat ≠ (Codec.nativePoint i).toNat :=
        fun he => eq (distinct n hn i (by omega) (UInt16.toNat_inj.mp he))
      rw [Array.getElem?_setIfInBounds_ne sep]
      exact p.logAt i (by omega)
  · change (s.t.log.setIfInBounds w.toNat (UInt16.ofNat n))[0]? = _
    have sep : w.toNat ≠ 0 := fun eq => nonzero n hn (UInt16.toNat_inj.mp eq)
    rw [Array.getElem?_setIfInBounds_ne sep, p.logZero]

private theorem visit_prefix
    (distinct : ∀ i < 65535, ∀ j < 65535, Codec.nativePoint i = Codec.nativePoint j → i = j)
    (nonzero : ∀ i < 65535, Codec.nativePoint i ≠ 0)
    (count i : Nat) (bound : i + count ≤ 65535) (s : Cursor) (p : Prefix s i) :
    ∃ t, visit i count s = some t ∧ Prefix t (i+count) := by
  induction count generalizing i s with
  | zero => exact ⟨s, rfl, p⟩
  | succ count ih =>
    obtain ⟨t, stepDone, nextPrefix⟩ := step_prefix distinct nonzero i (by omega) s p
    obtain ⟨out, finished, result⟩ := ih (i+1) (by omega) t nextPrefix
    refine ⟨out, by simpa [visit, stepDone] using finished, ?_⟩
    simpa [Nat.add_assoc, Nat.add_comm 1] using result

private theorem initialPrefix : Prefix initialState 0 := by
  refine ⟨by simp [initialState]; rfl, by simp [initialState]; rfl, rfl, by omega, by omega, ?_⟩
  simp [initialState, FieldRules.order]

/-- Array sizes, both exponent periods, the inverse log of each power, and the zero entry. -/
structure Correct (t : Tables) : Prop where
  expSize : t.exp.size = 131070
  logSize : t.log.size = 65536
  expAt : ∀ i < 131070, t.exp[i]? = some (Codec.nativePoint (i % 65535))
  logAt : ∀ i < 65535, t.log[(Codec.nativePoint i).toNat]? = some (UInt16.ofNat i)
  logZero : t.log[0]? = some 0

/-- Distinct nonzero orbit entries suffice for all checked constructor operations. -/
theorem build_correct
    (distinct : ∀ i < 65535, ∀ j < 65535, Codec.nativePoint i = Codec.nativePoint j → i = j)
    (nonzero : ∀ i < 65535, Codec.nativePoint i ≠ 0) :
    ∃ t, build = some t ∧ Correct t := by
  obtain ⟨s, done, p⟩ := visit_prefix distinct nonzero 65535 0 (by decide) initialState initialPrefix
  let lower := s.t.exp.extract 0 65535
  have size : lower.size = 65535 := by simp [lower, p.expSize]
  have entry (j : Nat) (hj : j < 65535) : lower[j]? = some (Codec.nativePoint j) := by
    have hb : j < min 65535 s.t.exp.size - 0 := by simpa [p.expSize] using hj
    rw [Array.getElem?_extract_of_lt hb]
    simpa [show j < s.t.exp.size by rw [p.expSize]; omega] using p.expAt j hj
  refine ⟨⟨lower ++ lower, s.t.log⟩, ?_, ⟨?_, p.logSize, ?_, p.logAt, p.logZero⟩⟩
  · change (loop 65535).bind (fun x => duplicate x.t) = _
    rw [show loop 65535 = some s from done]
    simp [duplicate, guard, p.expSize, lower, FieldRules.period, FieldRules.order]
  · simp [size]
  · intro i hi
    change (lower ++ lower)[i]? = _
    by_cases low : i < 65535
    · rw [Array.getElem?_append_left (by omega), Nat.mod_eq_of_lt low]
      exact entry i low
    · rw [Array.getElem?_append_right (by omega), size]
      have reduce : i % 65535 = i - 65535 := by omega
      rw [reduce]
      exact entry _ (by omega)

end Sumeragi.Availability.FieldTableBuild
