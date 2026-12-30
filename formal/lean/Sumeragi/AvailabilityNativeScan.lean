import Sumeragi.AvailabilityFrontierWork

/-! Slot addresses examined by the readiness suffix scan on the native flat
buffer. Addresses count the slots whose occupancy is inspected, including empty
slots and the entire stripe that causes the early break. -/
namespace Sumeragi.Availability.NativeScan

open NativeFrontier (Buffer State Offer Collecting)
open Frontier (Cursor)

/-- Contiguous slot addresses of the given stripes, in iterator order. -/
def addresses (width : Nat) (stripes : List Nat) : List Nat :=
  stripes.flatMap (fun s => List.range' (s * width) width)

/-- Instrument the flat iterator. The addresses come from the offset and the
length of the very slice whose occupied entries the scan counts. -/
def scan (width k : Nat) : Nat → Nat → Buffer → Cursor → Cursor × List Nat
  | 0, _, _, c => (c, [])
  | left+1, offset, suffix, c =>
    let stripe := suffix.take width
    let n := stripe.countP Option.isSome
    let here := List.range' offset stripe.length
    if NativeRules.short n k then (⟨c.stripe, n⟩, here)
    else
      let next := scan width k left (offset + width) (suffix.drop width)
        ⟨NativeRules.scanNextStripe c.stripe, n⟩
      (next.1, here ++ next.2)

private theorem scan_cursor (width k left offset suffix c) :
    (scan width k left offset suffix c).1 = NativeFrontier.scan width k left suffix c := by
  induction left generalizing offset suffix c with
  | zero => rfl
  | succ left ih =>
    simp only [scan, NativeFrontier.scan]
    split
    · rfl
    · exact ih ..

private theorem scan_addresses {rows : Buffer} {width k stripes : Nat}
    (size : rows.length = stripes * width) (c : Cursor) (left : Nat)
    (within : c.stripe + left ≤ stripes) :
    (scan width k left (c.stripe * width) (rows.drop (c.stripe * width)) c).2 =
      addresses width (FrontierWork.scanVisits k
        (Frontier.countRows width (NativeFrontier.slots width rows)) c.stripe left) := by
  induction left generalizing c with
  | zero => rfl
  | succ left ih =>
    have slice := NativeFrontier.slice_eq size (show c.stripe < stripes by omega)
    simp only [scan, FrontierWork.scanVisits, slice, List.countP_map,
      List.length_map, List.length_range, List.drop_drop]
    change (if NativeRules.short (Frontier.countRows width (NativeFrontier.slots width rows) c.stripe) k
      then _ else _ : Cursor × List Nat).2 = _
    split
    · simp [addresses]
    · simp only [addresses, List.flatMap_cons]
      congr 1
      simpa [addresses, NativeRules.scanNextStripe, Nat.add_mul] using
        ih (⟨c.stripe+1, Frontier.countRows width (NativeFrontier.slots width rows) c.stripe⟩ : Cursor)
          (by change c.stripe+1+left ≤ stripes; omega)

/-- A fresh row can trigger the counted suffix pass. Reaching the final stripe
uses a zero-length suffix, with no remaining addresses. -/
def advance (width k index : Nat) (rows : Buffer) (c : Cursor) : Cursor × List Nat :=
  if NativeRules.atFront (NativeRules.stripeOf index width) c.stripe then
    let n := NativeRules.incrementRows c.rows
    if NativeRules.hitsThreshold n k then
      let start := NativeRules.nextStripe c.stripe
      let offset := NativeRules.scanStart start width
      let rest := rows.drop offset
      scan width k (rest.length / width) offset rest ⟨start, n⟩
    else (⟨c.stripe, n⟩, [])
  else (c, [])

private theorem advance_cursor (width k index rows c) :
    (advance width k index rows c).1 = NativeFrontier.advance width k index rows c := by
  unfold advance NativeFrontier.advance
  split
  · dsimp only
    split
    · exact scan_cursor ..
    · rfl
  · rfl

private theorem advance_addresses {width stripes k s i : Nat} {rows : Buffer} (c : Cursor)
    (size : rows.length = stripes*width) (hs : s < stripes) (hi : i < width) :
    (advance width k (s*width+i) rows c).2 =
      addresses width (FrontierWork.pushedVisits stripes k
        (Frontier.countRows width (NativeFrontier.slots width rows)) s c) := by
  simp only [advance, FrontierWork.pushedVisits, NativeRules.stripeOf, NativeFrontier.address_stripe hi]
  by_cases front : s = c.stripe <;> by_cases hit : c.rows + 1 = k <;>
    simp [NativeRules.atFront, NativeRules.hitsThreshold, NativeRules.incrementRows, front, hit, addresses]
  simp only [NativeRules.scanStart, size, ← Nat.mul_sub_right_distrib,
    Nat.mul_div_cancel _ (show 0 < width by omega)]
  exact scan_addresses size ⟨NativeRules.nextStripe c.stripe, k⟩ (stripes - NativeRules.nextStripe c.stripe)
    (by change c.stripe+1+(stripes-(c.stripe+1)) ≤ stripes; omega)

/-- Instrument native pushes, retaining exactly the same bytes and cursor when
work accounting is erased. A rejected or duplicate row triggers no suffix scan. -/
def push (data parity index : Nat) (bytes : Bytes) (admitted material : Bool) (st : State) :
    State × List Nat :=
  if !admitted || material then (st,[]) else
  match st.rows[index]? with
  | some none =>
    let next := st.rows.set index (some bytes)
    let result := advance (NativeRules.width data parity) data index next st.cursor
    (⟨next, result.1⟩, result.2)
  | _ => (st,[])

theorem push_erases (data parity index bytes admitted material st) :
    (push data parity index bytes admitted material st).1 =
      NativeFrontier.push data parity index bytes admitted material st := by
  unfold push NativeFrontier.push
  split
  · rfl
  · cases slot : st.rows[index]? with
    | none => rfl
    | some opt => cases opt <;> simp only [advance_cursor]

/-- Addresses from suffix scans throughout the interleaved native call history. -/
def run (stripes data parity : Nat) : List Offer → State × List Nat
  | [] => (NativeFrontier.initial stripes data parity, [])
  | offer :: prev =>
    let past := run stripes data parity prev
    let current := match offer with
      | .refused index bytes => push data parity index bytes false false past.1
      | .passed c => push data parity (c.stripe * NativeRules.width data parity + c.index)
          c.bytes true false past.1
    (current.1, past.2 ++ current.2)

theorem run_erases (stripes data parity calls) :
    (run stripes data parity calls).1 = NativeFrontier.runCalls stripes data parity calls := by
  induction calls with
  | nil => rfl
  | cons offer prev ih =>
    cases offer <;> simp only [run, NativeFrontier.runCalls, ih, push_erases]

/-- The flat indices actually inspected across collecting calls are precisely the
addresses of the model's visited stripes. Refusals and duplicates add no indices. -/
theorem exact_footprint {p src f h g calls hist model} (trace : Collecting p src f h g calls hist model)
    (parity : Nat) (layout : g.width = g.k + parity) :
    (run g.stripes g.k parity calls).2 =
      addresses g.width (FrontierWork.visits g.width g.stripes g.k hist) := by
  have widthEq : NativeRules.width g.k parity = g.width := layout.symm
  induction trace with
  | start => rfl
  | refused prev index bytes ih => simpa only [run, push, Bool.not_false, Bool.true_or, ↓reduceIte, List.append_nil] using ih
  | @duplicate prev hist model c old prior passed present ih =>
    obtain ⟨acquired, state⟩ := NativeFrontier.calls_refine prior parity layout
    have projected := (NativeFrontier.replay_refines acquired parity layout).2.1
    have read := congrFun (congrFun projected c.stripe) c.index
    simp only [NativeFrontier.slots, if_pos passed.indexBound, present] at read
    have held := Option.join_eq_some_iff.mp read
    simp only [run, push, Bool.not_true, Bool.false_or, Bool.false_eq_true,
      ↓reduceIte, widthEq, run_erases, state, held, List.append_nil, ih]
  | @fresh prev hist model c prior passed vacant ih =>
    obtain ⟨acquired, state⟩ := NativeFrontier.calls_refine prior parity layout
    let st := NativeFrontier.replay g.stripes g.k parity hist
    obtain ⟨size, projected, abstract, cursor⟩ := NativeFrontier.replay_refines acquired parity layout
    change NativeFrontier.slots g.width st.rows = model at projected
    change st.cursor = _ at cursor
    have inside : c.stripe*g.width+c.index < st.rows.length :=
      size ▸ NativeFrontier.address_lt passed.stripeBound passed.indexBound
    have read := congrFun (congrFun projected c.stripe) c.index
    simp only [NativeFrontier.slots, if_pos passed.indexBound, vacant, List.getElem?_eq_getElem inside, Option.join] at read
    have openSlot : st.rows[c.stripe*g.width+c.index]? = some none := by
      rw [List.getElem?_eq_getElem inside]
      exact congrArg some read
    let next := st.rows.set (c.stripe*g.width+c.index) (some c.bytes)
    have size' : next.length = g.stripes*g.width := by simpa [next, st] using size
    have projected' : NativeFrontier.slots g.width next = putRow model c.stripe c.index c.bytes := by
      simp only [next, NativeFrontier.slots_set passed.indexBound inside, projected]
    change NativeFrontier.runCalls g.stripes g.k parity prev = st at state
    simp only [run, run_erases, state, push, Bool.not_true, Bool.false_or, Bool.false_eq_true,
      ↓reduceIte, widthEq, openSlot, ih, FrontierWork.visits, abstract, addresses, List.flatMap_append]
    exact congrArg (fun tail => addresses g.width (FrontierWork.visits g.width g.stripes g.k hist) ++ tail)
      (by simpa only [projected', cursor] using
        advance_addresses st.cursor size' passed.stripeBound passed.indexBound)

private theorem addresses_ordered {width : Nat} {seen : List Nat} (ordered : seen.Pairwise (· < ·)) :
    (addresses width seen).Pairwise (· < ·) := by
  apply List.pairwise_flatMap.mpr
  refine ⟨fun _ _ => List.pairwise_lt_range', ordered.imp ?_⟩
  intro a b earlier x hx y hy
  have limit := Nat.mul_le_mul_right width (show a+1 ≤ b from earlier)
  rw [Nat.add_mul, Nat.one_mul] at limit
  exact Nat.lt_of_lt_of_le (List.mem_range'_1.mp hx).2 (Nat.le_trans limit (List.mem_range'_1.mp hy).1)

private theorem addresses_length (width : Nat) (seen : List Nat) :
    (addresses width seen).length = seen.length * width := by
  induction seen with
  | nil => simp [addresses]
  | cons s ss ih => simpa [addresses, Nat.add_mul, Nat.add_comm] using congrArg (width + ·) ih

/-- No readiness count inspects any flat slot twice during a collecting
acquisition. The total count is at most the number of actual allocated slots. -/
theorem scan_bound {p src f h g calls hist model} (trace : Collecting p src f h g calls hist model)
    (parity : Nat) (layout : g.width = g.k + parity) :
    let final := run g.stripes g.k parity calls
    final.2.Pairwise (· < ·) ∧ (∀ i ∈ final.2, i < final.1.rows.length) ∧
      final.2.length ≤ final.1.rows.length := by
  obtain ⟨acquired, state⟩ := NativeFrontier.calls_refine trace parity layout
  obtain ⟨size, _, _, _⟩ := NativeFrontier.replay_refines acquired parity layout
  obtain ⟨ordered, bounds⟩ := FrontierWork.ordered_visits g.width g.stripes g.k hist
  have cap := (FrontierWork.native_scan_bound acquired parity layout).2
  dsimp only
  rw [exact_footprint trace parity layout, run_erases, state]
  refine ⟨addresses_ordered ordered, ?_, by simpa only [addresses_length] using cap⟩
  intro i hi
  obtain ⟨s, visited, contained⟩ := List.mem_flatMap.mp hi
  have bound := Nat.mul_le_mul_right g.width (show s+1 ≤ g.stripes from (bounds s visited).2)
  rw [Nat.add_mul, Nat.one_mul] at bound
  exact size ▸ Nat.lt_of_lt_of_le (List.mem_range'_1.mp contained).2 bound

/-- A later stripe is ready before the first gap closes. The receiver scans it,
stops at the next partial stripe, and resumes beyond that stripe when it fills.
The duplicate and refused pushes contribute no inspected slots. -/
example :
    let row := fun s i => Offer.passed ⟨0, 0, 0, s, i, []⟩
    let offers := [row 3 0, row 3 2, row 1 0, row 1 1, row 2 0, row 0 2, row 0 0,
      row 2 0, .refused 7 [], row 2 1]
    let result := run 4 2 1 offers.reverse
    result.1.cursor.stripe = 4 ∧ result.2 = List.range' 3 9 := by decide

end Sumeragi.Availability.NativeScan
