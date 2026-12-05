import Sumeragi.AvailabilityCompactPair
import Sumeragi.AvailabilityKernelDecoder
import Sumeragi.AvailabilityScalarRules

/-! Portable RS16 destination bytes. The short path traverses pairs once and
folds every source at each pair. The long path traverses the destination again
for each source, reading back the previous pair after the first overwrite. -/
namespace Sumeragi.Availability.ScalarWrites

open KernelRow (Tables readWord)

/-- A pair traversal at absolute symbol offset `start`. Native callers pass whole symbols. -/
def pairs (f : Nat → UInt16 → UInt16) (start : Nat) : Bytes → Bytes
  | [] => []
  | [lo] => [lo]
  | lo :: hi :: rest =>
    let w := f start (Codec.packLE lo hi)
    w.toUInt8 :: (w >>> 8).toUInt8 :: pairs f (start + 1) rest

private theorem byPairs {P : Bytes → Prop} (nil : P []) (single : ∀ b, P [b])
    (more : ∀ lo hi rest, P rest → P (lo :: hi :: rest)) : ∀ bs, P bs
  | [] => nil
  | [b] => single b
  | lo :: hi :: rest => more lo hi rest (byPairs nil single more rest)

@[simp] theorem pairs_length (f : Nat → UInt16 → UInt16) (start : Nat) (row : Bytes) :
    (pairs f start row).length = row.length := by
  induction row using byPairs generalizing start with
  | nil => rfl
  | single => rfl
  | more lo hi rest ih => simp [pairs, ih]

private theorem read_succ (lo hi : UInt8) (rest : Bytes) (c : Nat) :
    readWord (lo :: hi :: rest) (c + 1) = readWord rest c := by
  unfold readWord
  rw [show 2 * (c + 1) = 2 * c + 2 by omega]
  rfl

private theorem read_some {row : Bytes} {col : Nat} (h : col < row.length / 2) :
    ∃ w, readWord row col = some w := by
  have l : 2 * col < row.length := by omega
  have r : 2 * col + 1 < row.length := by omega
  simp [readWord, List.getElem?_eq_getElem l, List.getElem?_eq_getElem r]

/-- Reading back any written pair yields the calculation for that same column. -/
theorem pairs_read (f : Nat → UInt16 → UInt16) (start : Nat) (row : Bytes) (col : Nat)
    (inside : col < row.length / 2) :
    readWord (pairs f start row) col = (readWord row col).map (f (start + col)) := by
  induction row using byPairs generalizing start col with
  | nil => simp at inside
  | single => simp at inside
  | more lo hi rest ih =>
    cases col with
    | zero => simp [pairs, readWord, CompactPair.packBytes]
    | succ col =>
      simp only [pairs, read_succ]
      rw [ih (start + 1) col (by simp only [List.length_cons] at inside; omega)]
      congr 2 <;> omega

/-- The actual native table product, after building the table for this coefficient. -/
def product (kind : Tables) (c w : UInt16) : UInt16 :=
  match kind with
  | .nibbles => ((KernelLookup.buildNibbles c).bind fun t => KernelLookup.nibbleMul t w).getD 0
  | .bytes => ((KernelLookup.buildBytes c).bind fun t => KernelLookup.byteMul t w).getD 0

private theorem product_eq (kind : Tables) (c w : UInt16) : product kind c w = WordProduct.mul c w := by
  cases kind
  · simp [product, KernelLookup.byteMul_correct]
  · simp [product, KernelLookup.nibbleMul_correct]

private def input (source : I → Bytes) (i : I) (col : Nat) :=
  (readWord (source i) col).getD 0

private def nibbleFold (ix : List I) (c : I → UInt16) (source : I → Bytes) (col : Nat) (acc : UInt16) :=
  ix.foldl (fun a i => a ^^^ product .nibbles (c i) (input source i col)) acc

/-- `tail(..., 0, accumulate)` on the short scalar path. -/
def short (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (dst : Bytes) : Bytes :=
  pairs (fun col old => nibbleFold ix c src col (if add then old else 0)) 0 dst

/-- `scalar`'s long-row pass. Each source gets a separate complete pair traversal. -/
def long (c : I → UInt16) (src : I → Bytes) : List I → Bool → Bytes → Bytes
  | [], _, dst => dst
  | i :: rest, add, dst =>
    long c src rest true (pairs (fun col old =>
      let p := product .bytes (c i) (input src i col)
      if add then p ^^^ old else p) 0 dst)

/-- Native backend choice for a group on the portable implementation. -/
def kind (size : Nat) : Tables := if size < ScalarRules.smallRowBytes then .nibbles else .bytes

def scalar (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (dst : Bytes) : Bytes :=
  if dst.length < ScalarRules.smallRowBytes then short ix c src add dst else long c src ix add dst

@[simp] theorem long_length (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (dst : Bytes) :
    (long c src ix add dst).length = dst.length := by
  induction ix generalizing add dst with
  | nil => rfl
  | cons i rest ih => simp [long, ih]

@[simp] theorem scalar_length (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool) (dst : Bytes) :
    (scalar ix c src add dst).length = dst.length := by
  unfold scalar
  split <;> simp [short]

private theorem nibbleFold_eq (ix : List I) (c : I → UInt16) (src : I → Bytes) (col : Nat)
    (nz : ∀ i ∈ ix, c i ≠ 0) (fits : ∀ i ∈ ix, col < (src i).length / 2) (acc : UInt16) :
    KernelRow.accumulate .nibbles ix c (fun i => readWord (src i) col) acc =
      some (nibbleFold ix c src col acc) := by
  induction ix generalizing acc with
  | nil => rfl
  | cons i rest ih =>
    obtain ⟨w, seen⟩ := read_some (fits i (.head _))
    rw [KernelRow.accumulate_cons_nonzero _ _ _ _ _ _ w (nz i (.head _)) seen]
    rw [ih (fun j mem => nz j (.tail _ mem)) (fun j mem => fits j (.tail _ mem))]
    simp [nibbleFold, input, seen, product_eq]

private theorem long_read (ix : List I) (c : I → UInt16) (src : I → Bytes)
    (add : Bool) (dst : Bytes) (col : Nat) (nonempty : ix = [] → add = true)
    (nz : ∀ i ∈ ix, c i ≠ 0) (fits : ∀ i ∈ ix, col < (src i).length / 2)
    (inside : col < dst.length / 2) (old : UInt16) (read : readWord dst col = some old) :
    KernelRow.accumulate .bytes ix c (fun i => readWord (src i) col) (if add then old else 0) =
      readWord (long c src ix add dst) col := by
  induction ix generalizing add dst old with
  | nil => simpa [long, KernelRow.accumulate, nonempty rfl] using read.symm
  | cons i rest ih =>
    obtain ⟨w, found⟩ := read_some (fits i (.head _))
    rw [KernelRow.accumulate_cons_nonzero _ _ _ _ _ _ w (nz i (.head _)) found]
    unfold long
    let next := (if add then old else 0) ^^^ WordProduct.mul (c i) w
    apply ih true _ (fun _ => rfl) (fun j mem => nz j (.tail _ mem))
      (fun j mem => fits j (.tail _ mem)) (by simpa using inside) next
    rw [pairs_read _ _ _ _ inside, read]
    cases add <;> simp [input, found, product_eq, next, UInt16.xor_comm]

/-- Every little-endian destination pair contains the accumulator for its own
column, for either row length branch and either initial group mode. `combine`
passes nonempty groups of nonzero coefficients and equal-width inputs. -/
theorem group_read (ix : List I) (c : I → UInt16) (src : I → Bytes)
    (add : Bool) (dst : Bytes) (nonempty : ix ≠ []) (nz : ∀ i ∈ ix, c i ≠ 0)
    (width : ∀ i ∈ ix, (src i).length = dst.length) (col : Nat) (inside : col < dst.length / 2) :
    KernelRow.accumulate (kind dst.length) ix c (fun i => readWord (src i) col)
      (if add then (readWord dst col).getD 0 else 0) = readWord (scalar ix c src add dst) col := by
  obtain ⟨w, found⟩ := read_some inside
  have fits (i) (hi : i ∈ ix) : col < (src i).length / 2 := by rwa [width i hi]
  by_cases small : dst.length < ScalarRules.smallRowBytes
  · simp only [scalar, kind, if_pos small, found, Option.getD_some]
    unfold short
    rw [pairs_read _ _ _ _ inside, found]
    simp only [Nat.zero_add, Option.map_some]
    exact nibbleFold_eq ix c src col nz fits _
  · simpa only [scalar, kind, if_neg small, found, Option.getD_some] using
      long_read ix c src add dst col (fun h => (nonempty h).elim) nz fits inside w found

/-- The SIMD backends invoke the nibble-table tail at an absolute byte offset.
The destination prefix contains the vector stores from the same group. -/
def tail (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool)
    (start : Nat) (dst : Bytes) : Bytes :=
  dst.take (2*start) ++ pairs (fun col old => nibbleFold ix c src col (if add then old else 0))
    start (dst.drop (2*start))

private theorem read_after (pre rest : Bytes) (start col : Nat) (size : pre.length = 2*start)
    (later : start ≤ col) : readWord (pre ++ rest) col = readWord rest (col - start) := by
  have lo : pre.length ≤ 2*col := by omega
  have hi : pre.length ≤ 2*col+1 := by omega
  simp only [readWord, List.getElem?_append_right lo, List.getElem?_append_right hi,
    show 2*col - pre.length = 2*(col-start) by omega,
    show 2*col+1 - pre.length = 2*(col-start)+1 by omega]

/-- Vector prefix bytes survive the scalar tail, and the tail reads its sources
and optional old destination at the same absolute column as the vector pass. -/
theorem tail_writes (ix : List I) (c : I → UInt16) (src : I → Bytes) (add : Bool)
    (start : Nat) (dst : Bytes) (cut : 2*start ≤ dst.length)
    (nz : ∀ i ∈ ix, c i ≠ 0) (width : ∀ i ∈ ix, (src i).length = dst.length) :
    (tail ix c src add start dst).take (2*start) = dst.take (2*start) ∧
    ∀ col < dst.length / 2, start ≤ col →
      KernelRow.accumulate .nibbles ix c (fun i => readWord (src i) col)
        (if add then (readWord dst col).getD 0 else 0) = readWord (tail ix c src add start dst) col := by
  have pre : (dst.take (2*start)).length = 2*start := by simp [Nat.min_eq_left cut]
  constructor
  · unfold tail
    have keep (suffix : Bytes) : (dst.take (2*start) ++ suffix).take (2*start) = dst.take (2*start) := by
      simpa only [pre] using List.take_append_length (l₁ := dst.take (2*start)) (l₂ := suffix)
    exact keep _
  · intro col inside later
    have fitsSuffix : col-start < (dst.drop (2*start)).length / 2 := by simp only [List.length_drop]; omega
    have fitsInput (i) (m : i ∈ ix) : col < (src i).length / 2 := by rwa [width i m]
    have aligned : readWord (dst.drop (2*start)) (col-start) = readWord dst col := by
      simp only [readWord, List.getElem?_drop,
        show 2*start + 2*(col-start) = 2*col by omega,
        show 2*start + (2*(col-start)+1) = 2*col+1 by omega]
    obtain ⟨w, found⟩ := read_some inside
    rw [tail, read_after _ _ start col pre later, pairs_read _ _ _ _ fitsSuffix, aligned, found]
    simpa only [show start + (col-start) = col by omega, Option.map_some, Option.getD_some] using
      nibbleFold_eq ix c src col nz fitsInput (if add then w else 0)

/-- Each admissible DA row has at most one group of nonzero coefficients. -/
theorem protocol_group_bound : 0 < ScalarRules.group ∧
    ScalarRules.maxDataShards ≤ ScalarRules.group := by decide

/-- The native single-group path. A full group is submitted inside the loop and
a partial group after it. Both overwrite the destination exactly once. No
nonzero terms means that every destination byte is set to zero. -/
def dispatch (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes)
    (write : List I → Bytes) : Option Bytes := do
  let group := ix.filter (fun i => c i != 0)
  guard (dst.length % 2 = 0 && group.length ≤ ScalarRules.group &&
    group.all (fun i => (src i).length == dst.length))
  if group.isEmpty then return List.replicate dst.length 0
  return write group

/-- The portable backend selected at group dispatch. -/
def combine (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes) : Option Bytes :=
  dispatch ix c src dst (fun group => scalar group c src false dst)

/-- From arbitrary old destination bytes, the complete scalar path returns an
equal-sized row whose every word is the column accumulator. A zero coefficient
does not require its source to be readable or of the destination length. -/
theorem combine_writes (ix : List I) (c : I → UInt16) (src : I → Bytes) (dst : Bytes)
    (cap : ix.length ≤ ScalarRules.maxDataShards) (even : dst.length % 2 = 0)
    (width : ∀ i ∈ ix, c i ≠ 0 → (src i).length = dst.length) :
    ∃ out, combine ix c src dst = some out ∧ out.length = dst.length ∧
      ∀ col < out.length / 2, KernelRow.accumulate (kind dst.length) ix c
        (fun j => readWord (src j) col) 0 = readWord out col := by
  let active := ix.filter (fun i => c i != 0)
  have nz (i) (member : i ∈ active) := bne_iff_ne.mp (List.mem_filter.mp member).2
  have widths (i) (member : i ∈ active) := width i (List.mem_filter.mp member).1 (nz i member)
  have bound : active.length ≤ ScalarRules.group :=
    Nat.le_trans (List.length_filter_le _ _) (Nat.le_trans cap protocol_group_bound.2)
  have valid : active.all (fun i => (src i).length == dst.length) = true :=
    List.all_eq_true.mpr (fun i m => beq_iff_eq.mpr (widths i m))
  have accepted : combine ix c src dst = some (if active.isEmpty then
      List.replicate dst.length 0 else scalar active c src false dst) := by
    unfold combine dispatch
    change (do
      guard (dst.length % 2 = 0 && active.length ≤ ScalarRules.group &&
        active.all (fun i => (src i).length == dst.length))
      if active.isEmpty then return List.replicate dst.length 0
      return scalar active c src false dst) = _
    simp [even, bound, valid, guard]
    split <;> rfl
  by_cases empty : active = []
  · refine ⟨List.replicate dst.length 0, by simpa [empty] using accepted, List.length_replicate, ?_⟩
    intro col hcol
    simp only [List.length_replicate] at hcol
    have lo : 2 * col < dst.length := by omega
    have hi : 2 * col + 1 < dst.length := by omega
    rw [← KernelRow.accumulate_filter]
    change KernelRow.accumulate _ active _ _ _ = _
    simp [empty, KernelRow.accumulate, readWord, List.getElem?_replicate_of_lt lo,
      List.getElem?_replicate_of_lt hi, Codec.packLE]
  · have notEmpty : active.isEmpty = false := List.isEmpty_eq_false_iff.mpr empty
    refine ⟨scalar active c src false dst, by simpa [notEmpty] using accepted, scalar_length .., ?_⟩
    intro col hcol
    rw [← KernelRow.accumulate_filter]
    exact group_read active c src false dst empty nz widths col (by simpa using hcol)

/-- A concrete scalar return supplies the byte-write premise used by the decoder
once its coefficient calculation has been identified. -/
theorem kernelWrites {F : Type u} [Lean.Grind.Field F] [DecidableEq F] {g : Shape}
    (interp : KernelRow.Interpretation F) (r : Codec.Representation F g)
    (ix : List Nat) (c : Nat → UInt16) (src : Nat → Bytes) (target : Nat) (dst out : Bytes)
    (cap : ix.length ≤ ScalarRules.maxDataShards) (even : dst.length % 2 = 0)
    (widths : ∀ i ∈ ix, c i ≠ 0 → (src i).length = dst.length)
    (coefficients : ∀ j ∈ ix, interp.embed (c j) =
      (Interpolation.factors (ix.map r.point) (r.point target) * (r.point target - r.point j)⁻¹) *
      (Interpolation.factors ((ix.map r.point).erase (r.point j)) (r.point j))⁻¹)
    (ret : combine ix c src dst = some out) : KernelDecoder.RowWrites interp r ix src target out := by
  obtain ⟨_, other, _, words⟩ := combine_writes ix c src dst cap even widths
  cases Option.some.inj (ret.symm.trans other)
  exact ⟨⟨kind dst.length, c, coefficients, words⟩⟩

end Sumeragi.Availability.ScalarWrites
