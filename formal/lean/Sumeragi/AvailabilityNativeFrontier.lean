import Sumeragi.AvailabilityRustRules

/-! The row-slot buffer and readiness counters of a prepared `PayloadAcquisition`.
The slot list keeps the native flat index space. The scan visits successive complete
slices of the buffer remaining after the generated start offset. -/
namespace Sumeragi.Availability.NativeFrontier

open Frontier (Cursor)

abbrev Buffer := List (Option Bytes)

structure State where
  rows : Buffer
  cursor : Cursor

/-- Decode the flat owner into the in-stripe coordinates of the acquisition proof. -/
def slots (width : Nat) (rows : Buffer) : Slots := fun s i =>
  if i < width then rows[s * width + i]?.join else none

/-- Flattening a valid coordinate stays inside the allocated slot owner. -/
theorem address_lt {s i width stripes : Nat} (hs : s < stripes) (hi : i < width) :
    s * width + i < stripes * width := by
  have h := Nat.mul_le_mul_right width (show s + 1 ≤ stripes by omega)
  rw [Nat.add_mul, Nat.one_mul] at h
  omega

/-- Native integer division recovers the stripe number of a valid coordinate. -/
theorem address_stripe {i width : Nat} (hi : i < width) (s : Nat) :
    (s * width + i) / width = s := by
  rw [Nat.mul_comm s width, Nat.mul_add_div (by omega), Nat.div_eq_of_lt hi, Nat.add_zero]

private theorem address_unique {s i t j width : Nat} (hi : i < width) (hj : j < width)
    (same : s * width + i = t * width + j) : s = t ∧ i = j := by
  have h := congrArg (· / width) same
  simp only [address_stripe hi, address_stripe hj] at h
  exact ⟨h, Nat.add_left_cancel (h ▸ same)⟩

/-- A write to a valid flat position updates exactly its stripe/column projection. -/
theorem slots_set {s i width : Nat} {rows : Buffer} (hi : i < width)
    (inside : s * width + i < rows.length) (bytes : Bytes) :
    slots width (rows.set (s*width+i) (some bytes)) = putRow (slots width rows) s i bytes := by
  funext t j
  by_cases hj : j < width
  · by_cases same : s*width+i = t*width+j
    · obtain ⟨rfl, rfl⟩ := address_unique hi hj same
      simp [slots, putRow, hi, List.getElem?_set_self inside]
    · have diff : ¬ (s = t ∧ i = j) := by rintro ⟨rfl,rfl⟩; exact same rfl
      simp [slots, putRow, hj, diff, List.getElem?_set_ne same]
  · have diff : ¬ (s = t ∧ i = j) := by rintro ⟨rfl,rfl⟩; contradiction
    simp [slots, putRow, hj, diff]

/-- One actual `chunks_exact(width)` element contains exactly the projected
slots for that stripe, in ascending coordinate order. -/
theorem slice_eq {width stripes s : Nat} {rows : Buffer}
    (size : rows.length = stripes * width) (inside : s < stripes) :
    (rows.drop (s*width)).take width = (List.range width).map (slots width rows s) := by
  have cap := Nat.mul_le_mul_right width (show s + 1 ≤ stripes by omega)
  rw [Nat.add_mul, Nat.one_mul] at cap
  have full : width ≤ rows.length - s*width := by omega
  apply List.ext_getElem (by simp [List.length_take, Nat.min_eq_left full])
  intro i _ bound
  have hi : i < width := by simpa using bound
  have addr : s*width+i < rows.length := size ▸ address_lt inside hi
  simp [List.getElem_take, List.getElem_drop, slots, hi, List.getElem?_eq_getElem addr]

/-- Iterate over complete chunks of the remaining native slice. `left` is the
slice length divided by its row count per stripe. -/
def scan (width k : Nat) : Nat → Buffer → Cursor → Cursor
  | 0, _, c => c
  | left + 1, suffix, c =>
    let n := (suffix.take width).countP Option.isSome
    if NativeRules.short n k then ⟨c.stripe,n⟩
    else scan width k left (suffix.drop width) ⟨NativeRules.scanNextStripe c.stripe,n⟩

private theorem scan_refines {rows : Buffer} {width k stripes : Nat}
    (size : rows.length = stripes * width) (c : Cursor) (left : Nat)
    (within : c.stripe + left ≤ stripes) :
    scan width k left (rows.drop (c.stripe*width)) c =
      Frontier.scan k (Frontier.countRows width (slots width rows)) c left := by
  induction left generalizing c with
  | zero => rfl
  | succ l ih =>
    have slice := slice_eq size (show c.stripe < stripes by omega)
    simp only [scan, Frontier.scan, slice, List.countP_map, NativeRules.short, decide_eq_true_eq,
      NativeRules.scanNextStripe, List.drop_drop]
    change (if Frontier.countRows width (slots width rows) c.stripe < k then _ else _) = _
    split
    · rfl
    · simpa [Nat.add_mul] using
        ih (⟨c.stripe+1, Frontier.countRows width (slots width rows) c.stripe⟩ : Cursor) (by change c.stripe + 1 + l ≤ stripes; omega)

/-- Cursor update immediately after funding, authenticating and storing a fresh row. -/
def advance (width k index : Nat) (rows : Buffer) (c : Cursor) : Cursor :=
  if NativeRules.atFront (NativeRules.stripeOf index width) c.stripe then
    let n := NativeRules.incrementRows c.rows
    if NativeRules.hitsThreshold n k then
      let start := NativeRules.nextStripe c.stripe
      let rest := rows.drop (NativeRules.scanStart start width)
      scan width k (rest.length / width) rest ⟨start,n⟩
    else ⟨c.stripe,n⟩
  else c

private theorem advance_refines {width stripes k s i : Nat} {rows : Buffer} (c : Cursor)
    (size : rows.length = stripes*width) (hs : s < stripes) (hi : i < width) :
    advance width k (s*width+i) rows c =
      Frontier.advance stripes k (Frontier.countRows width (slots width rows)) s c := by
  simp only [advance, Frontier.advance, NativeRules.atFront, NativeRules.stripeOf, address_stripe hi, beq_iff_eq,
    NativeRules.incrementRows, NativeRules.hitsThreshold, NativeRules.nextStripe, NativeRules.scanStart]
  by_cases atFront : s = c.stripe
  · simp only [if_pos atFront]
    by_cases hit : c.rows+1 = k
    · simp only [if_pos hit, List.length_drop, size, ← Nat.mul_sub_right_distrib,
        Nat.mul_div_cancel _ (show 0 < width by omega)]
      exact scan_refines size ⟨c.stripe + 1, c.rows + 1⟩ (stripes - (c.stripe + 1))
        (by change c.stripe + 1 + (stripes - (c.stripe + 1)) ≤ stripes; omega)
    · simp [hit]
  · simp [atFront]

def initial (stripes data parity : Nat) : State :=
  ⟨List.replicate (stripes * NativeRules.width data parity) none, NativeRules.initial⟩

/-- The admission flag reports source/digest verification and admission to the original
pool. The material flag projects the completed-material branch. Only a vacant slot in
the native buffer can mutate the collecting state. -/
def push (data parity index : Nat) (bytes : Bytes) (admitted material : Bool) (st : State) : State :=
  if !admitted || material then st else
  match st.rows[index]? with
  | some none =>
    let next := st.rows.set index (some bytes)
    ⟨next, advance (NativeRules.width data parity) data index next st.cursor⟩
  | _ => st

theorem refused_stutters (data parity index bytes material st) :
    push data parity index bytes false material st = st := by simp [push]

theorem material_stutters (data parity index bytes admitted st) :
    push data parity index bytes admitted true st = st := by simp [push]

theorem duplicate_stutters {data parity index bytes old st} (present : st.rows[index]? = some (some old)) :
    push data parity index bytes true false st = st := by simp [push, present]

/-- The coordinate of each admitted chunk is flattened by the signed table's
stripe-major mapping. Histories are stored newest first, just as in `Acquired`. -/
def replay (stripes data parity : Nat) : List Chunk → State
  | [] => initial stripes data parity
  | c :: prev => push data parity (c.stripe * NativeRules.width data parity + c.index) c.bytes
      true false (replay stripes data parity prev)

/-- At each authenticated admission the buffer has the verified size, every projected
slot has its original bytes, and the native and abstract cursors coincide. -/
theorem replay_refines {p src f h g hist model} (run : Acquired p src f h g hist model)
    (parity : Nat) (layout : g.width = g.k + parity) :
    let st := replay g.stripes g.k parity hist
    st.rows.length = g.stripes*g.width ∧ slots g.width st.rows = model ∧
      (Frontier.replay g.width g.stripes g.k hist).1 = model ∧
      st.cursor = (Frontier.replay g.width g.stripes g.k hist).2 := by
  have widthEq : g.width = NativeRules.width g.k parity := by simpa [NativeRules.width] using layout
  induction run with
  | start verified =>
    refine ⟨by simp [replay, initial, ← widthEq], ?_, rfl, rfl⟩
    funext s i
    simp only [replay, initial, slots, List.getElem?_replicate, emptySlots]
    split <;> simp_all only [Option.join]
    split <;> rfl
  | @push prev model c prior valid fresh ih =>
    let st := replay g.stripes g.k parity prev
    obtain ⟨size, allSlots, abstractSlots, cursor⟩ := ih
    change slots g.width st.rows = model at allSlots
    change st.cursor = _ at cursor
    have hi := valid.indexBound
    have hs := valid.stripeBound
    have addr : c.stripe*g.width+c.index < st.rows.length := by
      rw [show st.rows.length = _ from size]; exact address_lt hs hi
    have read := congrFun (congrFun allSlots c.stripe) c.index
    simp only [slots, if_pos hi, fresh] at read
    have vacant : st.rows[c.stripe*g.width+c.index]? = some none := by
      rw [List.getElem?_eq_getElem addr]
      simpa only [List.getElem?_eq_getElem addr, Option.join] using congrArg some read
    let next := st.rows.set (c.stripe*g.width+c.index) (some c.bytes)
    have size' : next.length = g.stripes*g.width := by simpa [next, st] using size
    have projected : slots g.width next = putRow model c.stripe c.index c.bytes := by
      simp only [next, slots_set hi addr, allSlots]
    have observed : replay g.stripes g.k parity (c::prev) =
        ⟨next, advance g.width g.k (c.stripe*g.width+c.index) next st.cursor⟩ := by
      change push _ _ _ _ true false st = _
      simp only [push, ← widthEq, Bool.not_true, Bool.false_or, Bool.false_eq_true,
        ↓reduceIte, vacant, next]
    refine ⟨by simpa only [observed] using size', by simpa only [observed] using projected, ?_, ?_⟩
    · simp only [Frontier.replay, abstractSlots]
    · simp only [observed, Frontier.replay, abstractSlots]
      rw [advance_refines _ size' hs hi, projected, cursor]

/-- In a collecting acquisition the extracted native reconstruction guard passes exactly
when each stripe has enough distinct authenticated rows. -/
theorem reconstruct_iff_ready {p src f h g hist model} (run : Acquired p src f h g hist model)
    (parity : Nat) (layout : g.width = g.k + parity) :
    NativeRules.incomplete (replay g.stripes g.k parity hist).cursor.stripe g.stripes = false ↔
      Ready g.stripes g.width g.k model := by
  rw [(replay_refines run parity layout).2.2.2]
  simpa [NativeRules.incomplete] using Frontier.cached_guard_iff_ready run

/-- Outcomes before indexing the collecting buffer. A refused call can carry any
flat index. A passed call has already been authenticated and funded. -/
inductive Offer where
  | refused (index : Nat) (bytes : Bytes)
  | passed (chunk : Chunk)

/-- Native cursor and byte owners at the end of a finite sequence of collecting
calls. As with the successful admission history, the latest call is the head. -/
def runCalls (stripes data parity : Nat) : List Offer → State
  | [] => initial stripes data parity
  | .refused index bytes :: previous =>
    push data parity index bytes false false (runCalls stripes data parity previous)
  | .passed c :: previous =>
    push data parity (c.stripe * NativeRules.width data parity + c.index) c.bytes true false
      (runCalls stripes data parity previous)

/-- Relate collecting calls to the rows the signed admission rules actually
added. Refused input and authenticated duplicates may appear at any time. -/
inductive Collecting (p : Primitives) (src : Source) (f : Frame) (h : Header) (g : Shape) :
    List Offer → List Chunk → Slots → Prop where
  | start (manifest : Verified p src f h g) : Collecting p src f h g [] [] emptySlots
  | refused {calls hist model} (prev : Collecting p src f h g calls hist model) (index bytes) :
      Collecting p src f h g (.refused index bytes :: calls) hist model
  | duplicate {calls hist model c old} (prev : Collecting p src f h g calls hist model)
      (passed : Admits p src f g c) (present : model c.stripe c.index = some old) :
      Collecting p src f h g (.passed c :: calls) hist model
  | fresh {calls hist model c} (prev : Collecting p src f h g calls hist model)
      (passed : Admits p src f g c) (vacant : model c.stripe c.index = none) :
      Collecting p src f h g (.passed c :: calls) (c :: hist)
        (putRow model c.stripe c.index c.bytes)

/-- Interleaving refusals and duplicates leaves exactly the buffer and both
counter values obtained from the successful distinct admissions alone. -/
theorem calls_refine {p src f h g calls hist model} (run : Collecting p src f h g calls hist model)
    (parity : Nat) (layout : g.width = g.k + parity) :
    Acquired p src f h g hist model ∧ runCalls g.stripes g.k parity calls = replay g.stripes g.k parity hist := by
  induction run with
  | start manifest => exact ⟨.start manifest, rfl⟩
  | refused prev index bytes ih => exact ⟨ih.1, (refused_stutters ..).trans ih.2⟩
  | fresh prev passed vacant ih => exact ⟨.push ih.1 passed vacant, by simp only [runCalls, replay, ih.2]⟩
  | @duplicate _ hist model c old prev passed present ih =>
    refine ⟨ih.1, ?_⟩
    have modelSlots := (replay_refines ih.1 parity layout).2.1
    have occupied := congrFun (congrFun modelSlots c.stripe) c.index
    simp only [slots, if_pos passed.indexBound, present] at occupied
    simp only [runCalls, ih.2, ← show g.width = NativeRules.width g.k parity from layout]
    exact duplicate_stutters (Option.join_eq_some_iff.mp occupied)

/-- The guard for an actual collecting call history passes exactly at per-stripe
readiness, regardless of the order and number of duplicate and rejected calls. -/
theorem calls_guard_iff_ready {p src f h g calls hist model} (run : Collecting p src f h g calls hist model)
    (parity : Nat) (layout : g.width = g.k + parity) :
    NativeRules.incomplete (runCalls g.stripes g.k parity calls).cursor.stripe g.stripes = false ↔
      Ready g.stripes g.width g.k model := by
  obtain ⟨acquired, same⟩ := calls_refine run parity layout
  rw [same]
  exact reconstruct_iff_ready acquired parity layout

end Sumeragi.Availability.NativeFrontier
