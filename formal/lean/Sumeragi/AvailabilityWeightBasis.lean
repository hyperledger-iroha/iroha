import Sumeragi.AvailabilityCodec
import Sumeragi.AvailabilitySelectedWeights
import Sumeragi.AvailabilitySystematicWeights

/-! Coordinates used to replace missing systematic nodes in a ready RS16 stripe. -/
namespace Sumeragi.Availability.WeightBasis

def retained (k : Nat) (present : Nat → Bool) := (List.range k).filter present

def missing (k : Nat) (present : Nat → Bool) := (List.range k).filter fun i => !(present i)

/-- The suffix of the first k observations, after all present systematic rows. -/
def parity (k width : Nat) (present : Nat → Bool) : List Nat :=
  ((List.range' k (width - k)).filter present).take (missing k present).length

/-- Removing missing systematic coordinates partitions the original basis, even
when erasures alternate with retained coordinates. -/
theorem partition (k : Nat) (present : Nat → Bool) :
    ((retained k present) ++ missing k present).Perm (List.range k) :=
  List.filter_append_perm present _

/-- The compact decoder's first-k selection contains every retained systematic
row, followed by exactly as many held parity rows as there were erasures. -/
theorem selected_partition {g : Shape} {slots : Slots} {s : Nat}
    (layout : g.k ≤ g.width) (ready : Ready g.stripes g.width g.k slots) (hs : s < g.stripes) :
    let present := fun i => (slots s i).isSome
    Codec.selected g slots s = retained g.k present ++ parity g.k g.width present ∧
      (parity g.k g.width present).length = (missing g.k present).length := by
  let present := fun i => (slots s i).isSome
  have splitRange : List.range g.width = List.range g.k ++ List.range' g.k (g.width - g.k) := by
    simpa only [Nat.add_sub_of_le layout, List.range'_eq_map_range] using
      (List.range_add (n := g.k) (m := g.width-g.k))
  have counts := (partition g.k present).length_eq
  simp only [List.length_append, List.length_range] at counts
  have enough := (Codec.basisFacts ready hs).1
  have chosen : Codec.selected g slots s = retained g.k present ++ parity g.k g.width present := by
    change ((List.range g.width).filter present).take g.k = _
    rw [splitRange, List.filter_append, List.take_append]
    change (retained g.k present).take g.k ++ _ = _
    rw [List.take_of_length_le (by omega : (retained g.k present).length ≤ g.k)]
    have omitted : g.k - ((List.range g.k).filter present).length = (missing g.k present).length := by
      change g.k - (retained g.k present).length = _; omega
    rw [omitted]; rfl
  rw [chosen, List.length_append] at enough
  exact ⟨chosen, show (parity g.k g.width present).length = (missing g.k present).length by omega⟩

/-- For the actual first-k scan of a ready stripe, using the compact weight
update gives exactly the symbol combination used in the decoder proof. The
seed table supplies the original systematic weights. -/
theorem corrected_combine {F : Type u} [Lean.Grind.Field F] [DecidableEq F]
    {g : Shape} (r : Codec.Representation F g) {slots : Slots} {s : Nat}
    (layout : g.k ≤ g.width) (ready : Ready g.stripes g.width g.k slots) (hs : s < g.stripes)
    (charTwo : (1 : F) + 1 = 0) (seed : F → F) (row : Nat → Bytes) (col target : Nat) :
    let present := fun i => (slots s i).isSome
    let system := (List.range g.k).map r.point
    let kept := (retained g.k present).map r.point
    let gaps := (missing g.k present).map r.point
    let added := (parity g.k g.width present).map r.point
    let basis := Codec.selected g slots s
    let nodes := basis.map r.point
    (∀ x ∈ kept, seed x = (Interpolation.factors (system.erase x) x)⁻¹) →
      ∃ weights : F → F,
        (∀ x ∈ nodes, SelectedWeights.checkedCorrection kept gaps added nodes seed x = some (weights x)) ∧
        Interpolation.nativeRow nodes weights (Codec.sample r row col) (r.point target) =
          Codec.combine r basis row col target := by
  dsimp only
  intro seeds
  let present := fun i => (slots s i).isSome
  have old := ((partition g.k present).symm.map r.point)
  rw [List.map_append] at old
  have selected := (selected_partition layout ready hs).1
  have order := congrArg (List.map r.point) selected
  rw [List.map_append] at order
  obtain ⟨_, unique, valid⟩ := Codec.basisFacts ready hs
  have oldUnique := Codec.distinctPoints r (List.nodup_range (n := g.k))
    (fun _ mem => Nat.lt_of_lt_of_le (List.mem_range.mp mem) layout)
  have newUnique := Codec.distinctPoints r unique (fun i mem => (valid i mem).1)
  have weights := fun x => (SelectedWeights.corrected_spec old (List.Perm.of_eq order)
    oldUnique newUnique seed seeds x).2
  refine ⟨_, fun x _ => SelectedWeights.checkedCorrection_eq charTwo (List.Perm.of_eq order)
    newUnique seed x, ?_⟩
  unfold Codec.combine
  rw [funext weights]

/-- The native seed recurrence followed by erasure replacement realizes the
decoder's symbol combination for any ready stripe on distinct geometric points
in characteristic two. No precomputed weight table is assumed. -/
theorem geometric_combine {F : Type u} [Lean.Grind.Field F] [DecidableEq F]
    {g : Shape} (r : Codec.Representation F g) (generator : F)
    (nonzero : generator ≠ 0) (charTwo : (1 : F) + 1 = 0)
    (points : ∀ i < g.width, r.point i = generator ^ i)
    {slots : Slots} {s : Nat} (layout : g.k ≤ g.width)
    (ready : Ready g.stripes g.width g.k slots) (hs : s < g.stripes)
    (row : Nat → Bytes) (col target : Nat) :
    let present := fun i => (slots s i).isSome
    let kept := (retained g.k present).map r.point
    let gaps := (missing g.k present).map r.point
    let added := (parity g.k g.width present).map r.point
    let basis := Codec.selected g slots s
    let nodes := basis.map r.point
    ∃ weights : F → F,
      (∀ x ∈ nodes, SelectedWeights.checkedCorrection kept gaps added nodes
        (SystematicWeights.weightAt generator g.k) x = some (weights x)) ∧
      Interpolation.nativeRow nodes weights (Codec.sample r row col) (r.point target) =
        Codec.combine r basis row col target := by
  apply corrected_combine r layout ready hs charTwo
  intro x kept
  have system : (List.range g.k).map r.point = SystematicWeights.nodes generator g.k :=
    List.map_congr_left (fun _ mem => points _ (Nat.lt_of_lt_of_le (List.mem_range.mp mem) layout))
  have unique := Codec.distinctPoints r (List.nodup_range (n := g.k))
    (fun _ mem => Nat.lt_of_lt_of_le (List.mem_range.mp mem) layout)
  obtain ⟨i, h, rfl⟩ := List.mem_map.mp kept
  have node := List.mem_map_of_mem (f := r.point) (List.mem_filter.mp h).1
  rw [system] at unique node ⊢
  exact SystematicWeights.weightAt_correct nonzero charTwo unique node

end Sumeragi.Availability.WeightBasis
