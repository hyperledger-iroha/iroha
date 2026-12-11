import Sumeragi.AvailabilityFieldDecoder
import Sumeragi.AvailabilityWorkRules

/-! Word addressing for the four mutable slices returned by the native compact
RS16 constructor, including the cached parity matrix on an oversized backing buffer. -/
namespace Sumeragi.Availability.WorkPartition

inductive Part where
  | nodes | weights | coefficients | parity
  deriving DecidableEq

/-- Half-open word interval in the caller's backing slice. -/
structure Span where
  start : Nat
  size : Nat
  deriving DecidableEq

/-- The successive `split_at_mut` calls advance by the extracted native lengths. -/
def region (k m : Nat) : Part → Span
  | .nodes => ⟨0, WorkRules.nodes k m⟩
  | .weights => ⟨WorkRules.nodes k m, WorkRules.weights k m⟩
  | .coefficients =>
    ⟨WorkRules.nodes k m + WorkRules.weights k m, WorkRules.coefficients k m⟩
  | .parity => ⟨WorkRules.nodes k m + WorkRules.weights k m + WorkRules.coefficients k m,
      WorkRules.parity k m⟩

/-- View the words of a slice without constraining their initial values. -/
def Span.words (r : Span) (arena : List α) : List α :=
  (arena.drop r.start).take r.size

/-- Exact lengths of all three scratch vectors and the cached coefficient matrix. -/
theorem sizes (k m : Nat) :
    (region k m .nodes).size = k ∧ (region k m .weights).size = k ∧
    (region k m .coefficients).size = k ∧ (region k m .parity).size = k * m :=
  ⟨rfl, rfl, rfl, rfl⟩

private theorem capacity (k m : Nat) : WorkRules.required k m = k * m + 3 * k := by
  simp [WorkRules.required, Nat.mul_add, Nat.mul_comm]

/-- Exactly the computed capacity is used, even when the caller supplies more. -/
theorem exact_extent (k m : Nat) :
    (region k m .parity).start + (region k m .parity).size = WorkRules.required k m := by
  rw [capacity]
  change k + k + k + k * m = k * m + 3 * k
  omega

theorem in_bounds (k m : Nat) (part : Part) :
    (region k m part).start + (region k m part).size ≤ WorkRules.required k m := by
  rw [capacity]
  cases part <;> simp [region, WorkRules.nodes, WorkRules.weights,
    WorkRules.coefficients, WorkRules.parity] <;> omega

/-- Every word before the exact end belongs to one of the four views. -/
theorem covers {k m address : Nat} (h : address < WorkRules.required k m) :
    ∃ part, (region k m part).start ≤ address ∧
      address < (region k m part).start + (region k m part).size := by
  rw [capacity] at h
  by_cases node : address < k
  · exact ⟨.nodes, Nat.zero_le _, by simpa [region, WorkRules.nodes] using node⟩
  by_cases weight : address < k + k
  · exact ⟨.weights, by change k ≤ address; omega, weight⟩
  by_cases coeff : address < k + k + k
  · exact ⟨.coefficients, by change k + k ≤ address; omega, coeff⟩
  exact ⟨.parity, by change k + k + k ≤ address; omega, by
    change address < k + k + k + k * m; omega⟩

/-- Distinct slices never address the same word. -/
theorem disjoint {k m i j : Nat} {a b : Part} (different : a ≠ b)
    (hi : i < (region k m a).size) (hj : j < (region k m b).size) :
    (region k m a).start + i ≠ (region k m b).start + j := by
  cases a <;> cases b <;>
    simp_all [region, WorkRules.nodes, WorkRules.weights, WorkRules.coefficients,
      WorkRules.parity] <;> omega

theorem words_length {arena : List α} {r : Span} (fits : r.start + r.size ≤ arena.length) :
    (r.words arena).length = r.size := by
  apply List.length_take_of_le
  simp only [List.length_drop]
  omega

theorem region_length {arena : List α} {k m : Nat} (enough : WorkRules.required k m ≤ arena.length)
    (part : Part) : ((region k m part).words arena).length = (region k m part).size :=
  words_length (Nat.le_trans (in_bounds k m part) enough)

theorem read_word {arena : List α} {r : Span} {i : Nat} (inside : i < r.size) :
    (r.words arena)[i]? = arena[r.start + i]? := by
  simp [Span.words, List.getElem?_take_of_lt inside, List.getElem?_drop]

/-- Updating a local slot writes that exact backing word. -/
theorem write_read {k m i : Nat} {part : Part} (inside : i < (region k m part).size)
    (arena : List α) (enough : WorkRules.required k m ≤ arena.length) (value : α) :
    ((region k m part).words (arena.set ((region k m part).start + i) value))[i]? = some value := by
  have := in_bounds k m part
  rw [read_word inside, List.getElem?_set_self (by omega)]

/-- A write through one native slice leaves every other slice unchanged. -/
theorem write_isolated {k m i : Nat} {a b : Part} (different : a ≠ b)
    (inside : i < (region k m a).size) (arena : List α) (value : α) :
    (region k m b).words (arena.set ((region k m a).start + i) value) =
      (region k m b).words arena := by
  apply List.ext_getElem?
  intro j
  by_cases hj : j < (region k m b).size
  · rw [read_word hj, read_word hj, List.getElem?_set_ne (disjoint different inside hj)]
  · simp [Span.words, List.getElem?_take, hj]

/-- Every unused suffix word survives any in-bounds write to the active workspace. -/
theorem unused_unchanged {k m i j : Nat} {part : Part} (inside : i < (region k m part).size)
    (suffix : WorkRules.required k m ≤ j) (arena : List α) (value : α) :
    (arena.set ((region k m part).start + i) value)[j]? = arena[j]? := by
  have := in_bounds k m part
  apply List.getElem?_set_ne
  omega

/-- The row prepared by `parity.chunks_exact_mut(k).enumerate()`. -/
def parityRow (k m row : Nat) : Span :=
  ⟨(region k m .parity).start + row * k, (region k m .weights).size⟩

theorem parityRow_fits {k m row : Nat} (hr : row < m) :
    (parityRow k m row).start + (parityRow k m row).size ≤ WorkRules.required k m := by
  have last := Nat.mul_le_mul_right k (Nat.succ_le_of_lt hr)
  rw [Nat.succ_mul, Nat.mul_comm m k] at last
  rw [← exact_extent]
  change _ + row * k + k ≤ _ + k * m
  omega

/-- Filling a later matrix row cannot overwrite an earlier cached coefficient. -/
theorem parity_rows_disjoint {k m earlier later i j : Nat} (ordered : earlier < later)
    (inside : i < k) :
    (parityRow k m earlier).start + i < (parityRow k m later).start + j := by
  have h := Nat.mul_le_mul_right k (Nat.succ_le_of_lt ordered)
  rw [Nat.succ_mul] at h
  change _ + earlier * k + i < _ + later * k + j
  omega

/-- The native chunk iterator visits every matrix word, with no partial final chunk. -/
theorem parity_coordinates {k m : Nat} (positive : 0 < k) :
    (region k m .parity).size / k = m ∧ (region k m .parity).size % k = 0 := by
  change k * m / k = m ∧ k * m % k = 0
  simp [positive]

theorem parity_read {arena : List α} {k m row col : Nat} (colIn : col < k) :
    ((parityRow k m row).words arena)[col]? =
      arena[(region k m .parity).start + row * k + col]? := read_word colIn

/-- The first-k node writes and the missing-index prefix fit their native destinations. -/
theorem basis_fits {g : Shape} {slots : Slots} {s m : Nat} (ready : Ready g.stripes g.width g.k slots)
    (stripe : s < g.stripes) :
    (Codec.selected g slots s).length = (region g.k m .nodes).size ∧
    (WeightBasis.missing g.k (fun i => (slots s i).isSome)).length ≤
      (region g.k m .coefficients).size := by
  refine ⟨(Codec.basisFacts ready stripe).1, ?_⟩
  simpa [WeightBasis.missing] using
    (List.length_filter_le (fun i => !(slots s i).isSome) (List.range g.k))

/-- Derive the selected-weight writer's scratch dimensions from one supplied backing slice. -/
theorem selected_coefficients {t : FieldTableBuild.Tables} (ok : FieldTableBuild.Correct t)
    {g : Shape} {slots : Slots} {s target m : Nat} (cap : g.width ≤ 32)
    (layout : g.k ≤ g.width) (ready : Ready g.stripes g.width g.k slots) (stripe : s < g.stripes)
    (system : target < g.k) (absent : target ∉ Codec.selected g slots s) (arena : List UInt16)
    (enough : WorkRules.required g.k m ≤ arena.length) :
    let nodes := (Codec.selected g slots s).map Codec.nativePoint
    ∃ words, (FieldWeights.selected g slots s ((region g.k m .weights).words arena)).bind (fun weights =>
      FieldCoefficients.compute t (Codec.nativePoint target) nodes weights ((region g.k m .coefficients).words arena)) =
      some words ∧ words.map NativeField.Word.mk = nodes.map (FieldWeights.coefficient nodes (Codec.nativePoint target)) :=
  FieldWeights.compute_selected ok cap layout ready stripe system absent _ _
    (region_length enough .weights) (region_length enough .coefficients)

/-- The cached matrix row at the extracted preparation target receives exactly the
systematic field coefficients. Both input slices derive from the same native arena. -/
theorem parity_coefficients {t : FieldTableBuild.Tables} (ok : FieldTableBuild.Correct t)
    {k m row : Nat} (positive : 0 < k) (hr : row < m) (field : k + m ≤ 65535)
    (arena : List UInt16) (enough : WorkRules.required k m ≤ arena.length) :
    let nodes := (List.range k).map Codec.nativePoint
    let target := Codec.nativePoint (WorkRules.target k row)
    ∃ words, (FieldWeights.systematic ((region k m .weights).words arena)).bind (fun weights =>
      FieldCoefficients.compute t target nodes weights ((parityRow k m row).words arena)) = some words ∧
      words.map NativeField.Word.mk = nodes.map (FieldWeights.coefficient nodes target) := by
  apply FieldWeights.compute_parity ok k (WorkRules.target k row) positive
    (by simp [WorkRules.target]) (by unfold WorkRules.target; omega) _ _
    (region_length enough .weights) (words_length (Nat.le_trans (parityRow_fits hr) enough))

end Sumeragi.Availability.WorkPartition
