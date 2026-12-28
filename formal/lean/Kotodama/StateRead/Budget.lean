import Kotodama.NativeGas

/-!
# Ordinary Core contract state read accounting

This module assumes an authorized reserved dispatch for an admitted
contract or view. Carrier dispatch, no-reserve direct calls, panics, local
deferrals, register logger failures, and external settlement are outside it.
The path length comes from the checked Norito frame and agrees with the
decoded payload. Host validation and a stable active snapshot supply the
state, lengths, merge events, visibility and slash-boundary matches.

The source owners are Core's prepare_syscall, count_durable_state_keys and
STATE_GET / STATE_COUNT dispatch in smartcontracts/ivm/host.rs, the preflight
helpers in ivm/src/host.rs and the reserved settlement in ivm/src/ivm.rs.
The bounds are gas units. Hidden rows can still take time to traverse.
The returned GET bound does not cover host traps or justify pricing COUNT.
-/
namespace Kotodama.StateRead
open Kotodama.NativeGas

def opcode : Nat := 5
def base : Nat := 16
/-- The 16 KiB path, Norito header, worst u64 alignment slack and length field. -/
def pathCap : Nat := 16384 + 40 + 7 + 8
def valueCap : Nat := 512 * 1024
def getCap : Nat := base + pathCap + valueCap
def sat (n : Nat) : Nat := min ceiling n

inductive Failure where
  | opcode | header | floor | denied | path | value | lookup | short | schema
  | space | order | budget
  deriving DecidableEq, Repr

inductive Publication where
  | absent
  | input (pointer envelope : Nat)
  | heap (pointer envelope : Nat)
  | keys (count : Nat)
  deriving DecidableEq, Repr

def register : Publication → Nat
  | .absent => 0
  | .input a _ | .heap a _ | .keys a => a

/-- r10 carries zero, an address or the actual count. Envelope lengths stay in memory. -/
theorem register_exact (addr bytes count : Nat) :
    register .absent = 0 ∧ register (.input addr bytes) = addr ∧
    register (.heap addr bytes) = addr ∧ register (.keys count) = count := by
  simp [register]

inductive Reply where
  | ok (actual : Nat) (write : Publication)
  | reject (why : Failure)
  deriving DecidableEq, Repr

/-- A merged physical visit. Invalid visitor order or relative path validation
is a stop before classification. Opaque system rows skip both charge and count. -/
inductive Visit where
  | invalid
  | hidden
  | row (keyBytes : Nat) (present slashMatch : Bool)
  deriving DecidableEq, Repr

def hit (present matchesPrefix : Bool) : Nat :=
  if present && matchesPrefix then 1 else 0

/-- Number returned to the caller. Tombstones and lexical siblings still incur work. -/
def visits : List Visit → Nat
  | [] => 0
  | .row _ p m :: rest => hit p m + visits rest
  | _ :: rest => visits rest

/-- Include every billed physical byte, including any deployed contract scope. -/
def work : List Visit → Nat
  | [] => 0
  | .row k _ _ :: rest => (1 + k) + work rest
  | _ :: rest => work rest

def clean : List Visit → Prop
  | [] => True
  | .invalid :: _ => False
  | .hidden :: rest | .row .. :: rest => clean rest

/-- This follows the preflight helper, its zero tail, both saturating
accumulators and the independent final preflight in Core's dispatch arm. -/
def count (q w n : Nat) : List Visit → Reply
  | [] =>
    let actual := sat (base + w)
    if q < actual then .reject .short else .ok actual (.keys n)
  | .invalid :: _ => .reject .order
  | .hidden :: rest => count q w n rest
  | .row k p m :: rest =>
    let next := sat (1 + k)
    let actual := sat (sat (base + w) + next)
    if q < actual then .reject .short
    else count q (sat (sat (w + 1) + k)) (sat (n + hit p m)) rest

/-- The opcode debit forces q strictly below saturation, even at maximum gas. -/
theorem after_opcode (g : Nat) (bounded : g ≤ ceiling) :
    g - opcode < ceiling := by
  unfold opcode
  unfold ceiling at *
  omega

/-- Count exactly the present rows at the prefix or a slash-delimited descendant. -/
theorem hit_iff (present matchesPrefix : Bool) :
    hit present matchesPrefix = 1 ↔ present = true ∧ matchesPrefix = true := by
  cases present <;> cases matchesPrefix <;> simp [hit]

theorem hit_le (p m : Bool) : hit p m ≤ 1 := by
  unfold hit
  split <;> omega

theorem work_dominates (xs : List Visit) : visits xs ≤ work xs := by
  induction xs with
  | nil => exact Nat.le_refl 0
  | cons x xs ih =>
    cases x with
    | row k p m => simp only [visits, work]; have := hit_le p m; omega
    | invalid | hidden => simpa only [visits, work] using ih

theorem visible_step {q w n : Nat} (budget : q < ceiling) (counts : n ≤ w)
    (k : Nat) (p m : Bool) (rest : List Visit) :
    count q w n (.row k p m :: rest) =
      if q < base + w + (1 + k) then .reject .short
      else count q (w + (1 + k)) (n + hit p m) rest := by
  have := hit_le p m
  simp only [count, sat, base]
  split <;> split
  · rfl
  · omega
  · omega
  · congr 1 <;> omega

/-- Success is possible exactly for a clean, funded prospective trace.
A successful result has the exact natural charge and visible present count. -/
theorem count_exact {q w n g : Nat} {out : Publication}
    (budget : q < ceiling) (counts : n ≤ w) (xs : List Visit) :
    count q w n xs = .ok g out ↔
    clean xs ∧ base + w + work xs ≤ q ∧
    g = base + w + work xs ∧ out = .keys (n + visits xs) := by
  induction xs generalizing w n with
  | nil =>
    simp only [count, clean, work, visits, Nat.add_zero, true_and, sat]
    split
    · simp only [reduceCtorEq, false_iff, not_and]; omega
    · simp only [Reply.ok.injEq]
      constructor
      · rintro ⟨rfl, rfl⟩
        exact ⟨by omega, by omega, rfl⟩
      · rintro ⟨h, rfl, rfl⟩
        exact ⟨by omega, rfl⟩
  | cons v xs ih =>
    cases v with
    | invalid => simp [count, clean]
    | hidden => simpa only [count, clean, work, visits] using ih counts
    | row k p m =>
      rw [visible_step budget counts]
      simp only [clean, work, visits]
      have := hit_le p m
      split
      · simp only [reduceCtorEq, false_iff]
        intro h
        omega
      · rw [ih (by omega)]
        simp only [Nat.add_assoc]

/-- No skipped suffix is inspected after a known failing visit. -/
theorem prefix_exact {q w n : Nat} (budget : q < ceiling) (counts : n ≤ w)
    (xs ys : List Visit) (valid : clean xs) (funded : base + w + work xs ≤ q) :
    count q w n (xs ++ ys) = count q (w + work xs) (n + visits xs) ys := by
  induction xs generalizing w n with
  | nil => simp [work, visits]
  | cons x xs ih =>
    cases x with
    | invalid => simp [clean] at valid
    | hidden =>
      simp only [clean, work] at valid funded
      simpa only [List.cons_append, count, work, visits] using ih counts valid funded
    | row k p m =>
      simp only [clean, work] at valid funded
      rw [List.cons_append, visible_step budget counts, if_neg (by omega)]
      have := hit_le p m
      rw [ih (by omega) valid (by omega)]
      simp only [work, visits, Nat.add_assoc]

theorem first_unaffordable {q w n k : Nat} (budget : q < ceiling) (counts : n ≤ w)
    (xs ys : List Visit) (valid : clean xs) (funded : base + w + work xs ≤ q)
    (short : q < base + w + work xs + (1 + k)) (present eligible : Bool) :
    count q w n (xs ++ .row k present eligible :: ys) = .reject .short := by
  have := work_dominates xs
  rw [prefix_exact budget counts _ _ valid funded, visible_step budget (by omega), if_pos (by omega)]

theorem first_invalid {q w n : Nat} (budget : q < ceiling) (counts : n ≤ w)
    (xs ys : List Visit) (valid : clean xs) (funded : base + w + work xs ≤ q) :
    count q w n (xs ++ .invalid :: ys) = .reject .order := by
  rw [prefix_exact budget counts _ _ valid funded, count]

def keyBounded : List Visit → Prop
  | [] => True
  | .row k _ _ :: rest => k ≤ 16384 ∧ keyBounded rest
  | .hidden :: rest | .invalid :: rest => keyBounded rest

theorem bounded_work (xs : List Visit) (keys : keyBounded xs) :
    work xs ≤ 16385 * xs.length := by
  induction xs with
  | nil => simp [work]
  | cons x xs ih =>
    cases x <;> simp only [keyBounded] at keys <;>
      simp only [work, List.length_cons, Nat.mul_succ]
    · exact Nat.le_trans (ih keys) (by omega)
    · exact Nat.le_trans (ih keys) (by omega)
    · have h := ih keys.2; omega

/-- Work cannot be bounded by the *output* count. At the abstract event
level, even an all-tombstone trace of individually capped lengths suffices.
Reachability of an arbitrary trace on a particular ledger is not asserted. -/
theorem no_cardinality_bound (bound : Nat) :
    ∃ xs, keyBounded xs ∧ clean xs ∧ visits xs = 0 ∧ bound < work xs := by
  induction bound with
  | zero => exact ⟨[.row 3 false true], by simp [keyBounded, clean, work, visits, hit]⟩
  | succ bound ih =>
    obtain ⟨xs, k, c, v, h⟩ := ih
    exact ⟨.row 3 false true :: xs, by simp [keyBounded, clean, work, visits, hit, k, c, v]; omega⟩

structure Room where
  cursor : Nat
  allocated : Nat
  limit : Nat
  deriving Repr, DecidableEq

def aligned (n : Nat) : Nat := ((n + 7) / 8) * 8

def frame (payload : Nat) : Nat := 7 + payload + 32

/-- A two-byte type, version byte, four-byte length and 32-byte digest enclose the value. -/
theorem frame_exact (payload : Nat) : frame payload = payload + 39 := by
  unfold frame
  omega

/-- INPUT is aligned at the start, HEAP is aligned at the end. This assumes
valid VM cursor/heap bounds, and successful stores when there is room. -/
def publish (m : Room) (bytes : Nat) : Option Publication :=
  let envelope := frame bytes
  let off := aligned m.cursor
  if off + envelope ≤ 65536 then some (.input (2097152 + off) envelope)
  else if m.allocated + aligned envelope ≤ m.limit then
    some (.heap (1048576 + m.allocated) envelope)
  else none

theorem align_range (n : Nat) : n ≤ aligned n ∧ aligned n ≤ n + 7 := by
  unfold aligned
  omega

theorem output_width {bytes : Nat} (ok : bytes ≤ valueCap) :
    frame bytes ≤ 524327 ∧ aligned (frame bytes) ≤ 524328 := by
  unfold valueCap at ok
  simp only [aligned, frame]
  omega

theorem input_first {m : Room} {bytes : Nat}
    (room : aligned m.cursor + frame bytes ≤ 65536) :
    publish m bytes = some (.input (2097152 + aligned m.cursor) (frame bytes)) := by
  simp [publish, room]

theorem spill_exact {m : Room} {bytes : Nat}
    (full : 65536 < aligned m.cursor + frame bytes)
    (fits : m.allocated + aligned (frame bytes) ≤ m.limit) :
    publish m bytes = some (.heap (1048576 + m.allocated) (frame bytes)) := by
  simp [publish, Nat.not_le.mpr full, fits]

theorem publication_space (m : Room) (bytes : Nat) :
    publish m bytes = none ↔ 65536 < aligned m.cursor + frame bytes ∧
      m.limit < m.allocated + aligned (frame bytes) := by
  simp only [publish]
  split <;> simp_all <;> omega

/-- An outer some denotes an overlay entry. An inner none is a tombstone. -/
def resolve (overlay : Option (Option Nat)) (snapshot live : Option Nat) : Option Nat :=
  match overlay with
  | some cell => cell
  | none => snapshot.orElse fun _ => live

theorem overlay_wins (cell snapshot live : Option Nat) :
    resolve (some cell) snapshot live = cell := by rfl

theorem snapshot_wins (v : Nat) (live : Option Nat) :
    resolve none (some v) live = some v := rfl

theorem live_fallback (live : Option Nat) : resolve none none live = live := rfl

/-- For live state, an unexpectedly missing second lookup happens only
after funding. A successful second read must have the measured length. -/
def get (q p : Nat) (cell : Option Nat) (found schema : Bool) (m : Room) : Reply :=
  let floor := sat (base + p)
  match cell with
  | none => if q < floor then .reject .short else .ok floor .absent
  | some v =>
    if valueCap < v then .reject .value
    else
      let price := sat (floor + v)
      if q < price then .reject .short
      else if !found then .reject .lookup
      else if !schema then .reject .schema
      else match publish m v with
        | none => .reject .space
        | some write => .ok price write

theorem bounded_value {p v : Nat} (path : p ≤ pathCap) (value : v ≤ valueCap) :
    base + p + v ≤ getCap ∧ getCap = 540743 ∧
    sat (sat (base + p) + v) = base + p + v := by
  simp only [pathCap, valueCap, getCap, base, sat, ceiling, true_and] at *
  omega

theorem bounded_path {p : Nat} (path : p ≤ pathCap) :
    sat (base + p) = base + p ∧ base + p ≤ getCap := by
  simp only [pathCap, valueCap, getCap, base, sat, ceiling] at *
  omega

theorem absent_exact {q p : Nat} (path : p ≤ pathCap)
    (paid : base + p ≤ q) (f s : Bool) (m : Room) :
    get q p none f s m = .ok (base + p) .absent := by
  simp [get, (bounded_path path).1, Nat.not_lt.mpr paid]

theorem oversized_first {p v : Nat} (tooBig : valueCap < v)
    (q : Nat) (f s : Bool) (m : Room) :
    get q p (some v) f s m = .reject .value := by
  simp [get, tooBig]

theorem preflight_first {q p v : Nat} (path : p ≤ pathCap) (value : v ≤ valueCap)
    (short : q < base + p + v) (f s : Bool) (m : Room) :
    get q p (some v) f s m = .reject .short := by
  simp [get, Nat.not_lt.mpr value, (bounded_value path value).2.2, short]

theorem funded_order {q p v : Nat} (path : p ≤ pathCap) (value : v ≤ valueCap)
    (paid : base + p + v ≤ q) (f s : Bool) (m : Room) :
    get q p (some v) f s m =
      if f = false then .reject .lookup
      else if s = false then .reject .schema
      else match publish m v with
        | none => .reject .space
        | some write => .ok (base + p + v) write := by
  simp [get, Nat.not_lt.mpr value, (bounded_value path value).2.2, Nat.not_lt.mpr paid]

theorem get_exact {q p v a : Nat} {f s : Bool} {m : Room} {o : Publication}
    (path : p ≤ pathCap) :
    get q p (some v) f s m = .ok a o ↔
    v ≤ valueCap ∧ base + p + v ≤ q ∧ f = true ∧ s = true ∧
    publish m v = some o ∧ a = base + p + v := by
  by_cases h : v ≤ valueCap
  · by_cases paid : base + p + v ≤ q
    · rw [funded_order path h paid]
      cases f <;> cases s <;> cases publish m v <;>
        simp [h, paid, eq_comm, and_comm]
    · rw [preflight_first path h (Nat.lt_of_not_ge paid)]
      simp [paid]
  · rw [oversized_first (Nat.lt_of_not_ge h)]
    simp [h]

theorem returned_upper {q p a : Nat} {f s : Bool} {m : Room} {o : Publication}
    {cell : Option Nat} (path : p ≤ pathCap) (paid : base + p ≤ q)
    (ok : get q p cell f s m = .ok a o) :
    a = base + p + cell.getD 0 ∧ a ≤ q ∧ a ≤ 540743 := by
  cases cell with
  | none =>
    rw [absent_exact path paid] at ok
    have := (bounded_path path).2
    simp only [Reply.ok.injEq, Option.getD_none, getCap, valueCap, pathCap, base] at *
    omega
  | some v =>
    obtain ⟨hv, hq, _, _, _, rfl⟩ := (get_exact path).mp ok
    exact ⟨rfl, hq, Nat.le_trans (bounded_value path hv).1 (by decide)⟩

/-- A successful preparation reserves all available gas. A budget rejection
after a tentative write can still invalidate the invocation. The register
here records attempted publication, without claiming root commitment. -/
structure Observation where
  reserved : Nat
  vm : Result
  failure : Option Failure
  wrote : Option Publication
  deriving DecidableEq, Repr

def pre (remaining : Nat) (failure : Failure) : Observation :=
  ⟨0, ⟨remaining, .trap⟩, some failure, none⟩

def finish (limit q : Nat) (late : Bool) : Reply → Observation
  | .ok a output =>
    if late then ⟨q, settle limit q q q false, some .budget, some output⟩
    else ⟨q, settle limit q q a true, none, some output⟩
  | .reject reason => ⟨q, settle limit q q q false,
      some (if late then .budget else reason), none⟩

/-- A public header/extent rejection is unmetered. The reserved entry gate
includes metadata, decoding, declared path and ordinary host checks. -/
def run (limit gas p : Nat) (header : Bool) (entry : Option Failure) (late : Bool)
    (body : Nat → Reply) : Observation :=
  if gas < opcode then pre gas .opcode
  else
    let q := gas - opcode
    if !header || pathCap < p then pre q .header
    else if q < sat (base + p) then pre q .floor
    else finish limit q late (match entry with
      | none => body q
      | some why => .reject why)

variable {limit gas q p a : Nat} {body : Nat → Reply} {write : Publication} {why : Failure}

theorem opcode_first (h : gas < opcode) (header late : Bool) (entry : Option Failure) :
    run limit gas p header entry late body = pre gas .opcode := by
  simp [run, h]

theorem rejected_header (h : opcode ≤ gas) (header late : Bool) (entry : Option Failure)
    (bad : header = false ∨ pathCap < p) :
    run limit gas p header entry late body = pre (gas - opcode) .header := by
  rcases bad with b|b <;> simp [run, Nat.not_lt.mpr h, b]

theorem short_minimum (h : opcode ≤ gas) (path : p ≤ pathCap)
    (low : gas - opcode < base + p) (entry : Option Failure) (late : Bool) :
    run limit gas p true entry late body = pre (gas - opcode) .floor := by
  simp [run, Nat.not_lt.mpr h, Nat.not_lt.mpr path, (bounded_path path).1, low]

theorem reserve_full (path : p ≤ pathCap) (fund : opcode + base + p ≤ gas)
    (entry : Option Failure) (late : Bool) :
    run limit gas p true entry late body =
    finish limit (gas - opcode) late (match entry with
      | none => body (gas - opcode)
      | some why => .reject why) := by
  have op : opcode ≤ gas := by omega
  have minPaid : base + p ≤ gas - opcode := by omega
  simp [run, Nat.not_lt.mpr op, Nat.not_lt.mpr path, (bounded_path path).1, Nat.not_lt.mpr minPaid]

theorem ready_success (inside : gas ≤ limit) (machine : limit ≤ ceiling)
    (path : p ≤ pathCap) (fund : opcode + base + p ≤ gas) (enough : a ≤ gas - opcode)
    (done : body (gas - opcode) = .ok a write) :
    run limit gas p true none false body =
    ⟨gas - opcode, ⟨gas - opcode - a, .success⟩, none, some write⟩ := by
  have ok : gas - opcode ≤ limit := by omega
  rw [reserve_full path fund]
  simp only [done, finish, Bool.false_eq_true, ↓reduceIte]
  rw [refund ok machine (Nat.le_refl _) enough true]
  rfl

theorem after_reserve_error (inside : q ≤ limit) (machine : limit ≤ ceiling) :
    finish limit q false (.reject why) = ⟨q, ⟨0, .trap⟩, some why, none⟩ := by
  simp [finish, unmetered_trap inside machine (Nat.le_refl _)]

theorem late_rejection (inside : q ≤ limit) (machine : limit ≤ ceiling) :
    finish limit q true (.ok a write) =
      ⟨q, ⟨0, .trap⟩, some .budget, some write⟩ := by
  simp [finish, unmetered_trap inside machine (Nat.le_refl _)]

theorem body_rejection (inside : gas ≤ limit) (machine : limit ≤ ceiling)
    (path : p ≤ pathCap) (fund : opcode + base + p ≤ gas)
    (err : body (gas - opcode) = .reject why) :
    run limit gas p true none false body =
      ⟨gas - opcode, ⟨0, .trap⟩, some why, none⟩ := by
  rw [reserve_full path fund]
  simpa only [err] using after_reserve_error (why := why)
    (q := gas - opcode) (by omega) machine

theorem entry_rejection (inside : gas ≤ limit) (machine : limit ≤ ceiling)
    (path : p ≤ pathCap) (fund : opcode + base + p ≤ gas) :
    run limit gas p true (some why) false body =
      ⟨gas - opcode, ⟨0, .trap⟩, some why, none⟩ := by
  rw [reserve_full path fund]
  exact after_reserve_error (by omega) machine

theorem count_dispatch (inside : gas ≤ limit) (machine : limit ≤ ceiling) (path : p ≤ pathCap)
    (xs : List Visit) (valid : clean xs) (fund : opcode + base + p + work xs ≤ gas) :
    run limit gas p true none false (fun q => count q p 0 xs) =
      ⟨gas - opcode, ⟨gas - opcode - (base + p + work xs), .success⟩, none,
       some (.keys (visits xs))⟩ := by
  have full := after_opcode gas (Nat.le_trans inside machine)
  apply ready_success inside machine path (by omega) (by omega)
  exact (count_exact full (Nat.zero_le _) xs).mpr ⟨valid, by omega, rfl, by simp⟩

theorem get_dispatch (inside : gas ≤ limit) (machine : limit ≤ ceiling)
    (path : p ≤ pathCap) {v : Nat} (value : v ≤ valueCap)
    (fund : opcode + base + p + v ≤ gas) {m : Room}
    (placed : publish m v = some write) :
    run limit gas p true none false (fun q => get q p (some v) true true m) =
      ⟨gas - opcode, ⟨gas - opcode - (base + p + v), .success⟩, none, some write⟩ := by
  apply ready_success inside machine path (by omega) (by omega)
  exact (get_exact path).mpr ⟨value, by omega, rfl, rfl, placed, rfl⟩

theorem no_value_dispatch (inside : gas ≤ limit) (machine : limit ≤ ceiling)
    (path : p ≤ pathCap) (fund : opcode + base + p ≤ gas) (m : Room) :
    run limit gas p true none false (fun q => get q p none true true m) =
      ⟨gas - opcode, ⟨gas - opcode - (base + p), .success⟩, none, some .absent⟩ := by
  apply ready_success inside machine path fund (by omega)
  exact absent_exact path (by omega) _ _ _

/-- The caller must supply a bound on merged visits. The separate STATE_SCAN
page limit does not constrain this stream. -/
theorem count_bound {xs : List Visit} {n : Nat} (path : p ≤ pathCap)
    (keys : keyBounded xs) (bounded : xs.length ≤ n) :
    base + p + work xs ≤ 16455 + 16385 * n := by
  have := bounded_work xs keys
  simp only [pathCap, base] at *
  omega

/-- A post-reservation trap can keep more than the returned-only GET bound. -/
theorem trap_gt_returned :
    run 600000 600000 44 true (some .path) false
      (fun q => get q 44 none true true ⟨0, 0, 0⟩) =
      ⟨599995, ⟨0, .trap⟩, some .path, none⟩ ∧ getCap < 599995 := by decide

/-- An abstract counterexample to pricing by output count or borrowing the GET cap.
Each row represents a present lexical sibling outside the slash boundary. -/
def siblings := List.replicate 33 (Visit.row 16384 true false)

theorem sibling_cost :
    visits siblings = 0 ∧ base + 44 + work siblings = 540765 ∧ getCap < 540765 := by
  decide

theorem sibling_dispatch :
    run 600000 600000 44 true none false (fun q => count q 44 0 siblings) =
      ⟨599995, ⟨59230, .success⟩, none, some (.keys 0)⟩ := by
  have valid : clean siblings := by
    have every (n : Nat) : clean (List.replicate n (.row 16384 true false)) := by
      induction n with
      | zero => simp [clean]
      | succ n ih => simp [List.replicate_succ, clean, ih]
    exact every 33
  have fuel : opcode + base + 44 + work siblings ≤ 600000 := by decide
  rw [count_dispatch (Nat.le_refl _) (by decide) (by decide) _ valid fuel,
      sibling_cost.1, sibling_cost.2.1]
  rfl

end Kotodama.StateRead
