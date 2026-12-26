import Sumeragi.CompiledEnterProgram
import Sumeragi.ProfileSitesEnterReleaseProgram
import Sumeragi.CompiledValidateHeightProgram

/-! Release-profile verdicts for the profile-dependent MIR sites pinned in
`formal/lean/sumeragi_profile_sites.json` (listed by
`scripts/formal/sumeragi_profile_sites.py`).

The compiled programs come from MIR built with overflow checks and debug
assertions on. A release build wraps the checked arithmetic and omits
`debug_assert!`. Each theorem below either shows that a listed check cannot
fail on the inputs the stated Rust type ranges allow (so both builds take the
same edge), or re-proves the conclusion for the release edge using a program the
existing translator generated from the release-edge MIR.

Rust facts used as explicit hypotheses, never as axioms:
* `VecFits len size`: a `Vec<T>` or slice of `len` elements of `size` bytes
  spans at most `isize::MAX` bytes (Rust's allocation limit).
* `size_of::<PublicKey>() = 24` on the 64-bit target (`PublicKey(Vec<u8>)`), so
  any bound below that needs only `8 ≤ size` holds for committee vectors. -/
namespace Sumeragi.ProfileSites

open AppliedNotice

/-- `isize::MAX` on the 64-bit target. -/
def isizeMax : Nat := 2^63 - 1

/-- Rust's allocation limit for `len` elements of `size` bytes each. -/
def VecFits (len size : Nat) : Prop := len * size ≤ isizeMax

theorem length_lt_of_vecFits {len size : Nat} (vec : VecFits len size) (pos : 0 < size) :
    len < 2^63 := by
  unfold VecFits isizeMax at vec
  have : len ≤ len * size := Nat.le_mul_of_pos_right len pos
  omega

/-! ## `enter_height`: `4 * cfg.committee.n()` (round.rs:245)

`CompiledEnter.Capacity c` is exactly `4 * c.committee.length < 2^64`. -/

/-- The certificate-cache capacity product fits whenever the committee is a Rust
vector of elements of at least 4 bytes. -/
theorem enter_capacity_of_vec (c : Config) {size : Nat}
    (vec : VecFits c.committee.length size) (wide : 4 ≤ size) :
    4 * c.committee.length < 2^64 := by
  unfold VecFits isizeMax at vec
  have : c.committee.length * 4 ≤ c.committee.length * size := Nat.mul_le_mul_left _ wide
  omega

/-- The same bound from `Committee::new`'s `MAX_COMMITTEE_SIZE = 1024`. -/
theorem enter_capacity_of_max (c : Config) (max : c.committee.length ≤ 1024) :
    4 * c.committee.length < 2^64 := by
  omega

/-! ## `enter_height`: `debug_assert!(new_h <= applied.saturating_add(2))` (round.rs:216)

`EnterRelease` is the enter translator's output on the retained MIR with this
assertion's edge taken as in a release build (its decision jumps to the success
edge and the blocks only the panic edge reached are removed). -/

/-- The release gate in terms of the dev gate: the panic edge becomes admission. -/
def relabel : CompiledEnter.Gate → EnterRelease.Gate
  | .wait => .wait
  | .panic => .admitted
  | .admitted => .admitted

/-- Both programs were generated from the same `contains` MIR. -/
theorem release_contains (e : Epoch) (t : UInt64) :
    EnterRelease.contains e t = CompiledEnter.contains e t := rfl

theorem release_gate (a g t : UInt64) (slot : Option Slot) :
    EnterRelease.gate a g t slot = relabel (CompiledEnter.gate a g t slot) := by
  rcases slot with _ | (c | _)
  · rfl
  · by_cases cv : CompiledEnter.contains c.epoch t = true <;> by_cases afterG : g < c.epoch.first <;>
      by_cases behind : a.toNat < c.epoch.first.toNat - 1 <;> by_cases bound : t ≤ TipWindow.sat a 2 <;>
      simp [EnterRelease.gate, CompiledEnter.gate, release_contains, cv, afterG, behind, bound, relabel]
  · rfl

theorem release_gate_ne_panic (a g t : UInt64) (slot : Option Slot) :
    EnterRelease.gate a g t slot ≠ .panic := by
  rw [release_gate]
  cases CompiledEnter.gate a g t slot <;> simp [relabel]

/-- Off the panic edge both builds take the same gate. -/
theorem release_gate_agrees (a g t : UInt64) (slot : Option Slot)
    (bound : t ≤ TipWindow.sat a 2) :
    EnterRelease.gate a g t slot = relabel (CompiledEnter.gate a g t slot) ∧
      CompiledEnter.gate a g t slot ≠ .panic := by
  refine ⟨release_gate a g t slot, ?_⟩
  rcases slot with _ | (c | _)
  · simp [CompiledEnter.gate]
  · by_cases cv : CompiledEnter.contains c.epoch t = true <;> by_cases afterG : g < c.epoch.first <;>
      by_cases behind : a.toNat < c.epoch.first.toNat - 1 <;>
      simp [CompiledEnter.gate, cv, afterG, behind, bound]
  · simp [CompiledEnter.gate]

def opMap : EnterRelease.Op → CompiledEnter.Op
  | .write f v => .write f v
  | .call n => .call n
  | .panic => .panic

/-- After the gate the release program performs exactly the dev program's operations. -/
theorem release_entryOps (same topo halted record : Bool) :
    (EnterRelease.entryOps same topo halted record).map opMap =
      CompiledEnter.entryOps same topo halted record := by
  cases same <;> cases topo <;> cases halted <;> cases record <;> rfl

/-- Values read at the initial observation cut (as in `CompiledEnter.Initial`). -/
structure Initial where
  awaiting : Bool := true
  height : Option UInt64 := none
  view : Option UInt64 := none
  config : Option Config := none

private def initialWrite (t : UInt64) (c : Config) (s : Initial) : EnterRelease.Op → Initial
  | .write "awaiting" "false" => {s with awaiting := false}
  | .write "awaiting" "true" => {s with awaiting := true}
  | .write "height" "target" => {s with height := some t}
  | .write "view" "0" => {s with view := some 0}
  | .write "cfg" "config" => {s with config := some c}
  | _ => s

/-- `CompiledEnter.initial` over the release program. -/
def initial (target : UInt64) (cfg : Config) (same topo halted record : Bool) : Initial :=
  ((EnterRelease.entryOps same topo halted record).takeWhile (· != EnterRelease.Op.call "take_restore")).foldl
    (initialWrite target cfg) {}

theorem initial_eq (t : UInt64) (c : Config) (same topo halted record : Bool) :
    initial t c same topo halted record = ⟨false, some t, some 0, some c⟩ := by
  cases same <;> cases topo <;> cases halted <;> cases record <;> rfl

/-- `CompiledEnter.outcome` over the release program: the same definition with
the release gate. The capacity premise is the checked multiplication, which
`enter_capacity_of_vec` discharges. -/
def outcome (a g t : UInt64) (slot : Option Slot) : Option HeightResume.Action :=
  match EnterRelease.gate a g t slot, slot with
  | .wait, _ => some .wait
  | .admitted, some (.ready c) =>
    if 4 * c.committee.length < 2^64 then
      let s := initial t c false false false false
      match s.awaiting, s.height, s.view, s.config with
      | false, some h, some v, some cfg => some (.enter h v cfg)
      | _, _, _, _ => none
    else none
  | _, _ => none

/-- The release path agrees with `HeightResume.enter` on every input whose
committee satisfies the capacity bound: unlike `CompiledEnter.outcome_eq`, no
`t ≤ sat a 2` premise. -/
theorem outcome_eq (a g t : UInt64) (slot : Option Slot)
    (fits : ∀ c, slot = some (.ready c) → 4 * c.committee.length < 2^64) :
    outcome a g t slot = some (HeightResume.enter a g t slot) := by
  rcases slot with _ | (c | _)
  · rfl
  · have hc := fits c rfl
    have cover : CompiledEnter.contains c.epoch t = c.epoch.contains t := by
      by_cases h : c.epoch.first ≤ t <;> by_cases k : t ≤ c.epoch.last <;>
        simp [CompiledEnter.contains, Epoch.contains, h, k]
    have rcover : EnterRelease.contains c.epoch t = c.epoch.contains t := by
      rw [← cover]; rfl
    by_cases cv : c.epoch.contains t = true <;> by_cases afterG : g < c.epoch.first <;>
      by_cases behind : a.toNat < c.epoch.first.toNat - 1 <;>
      simp [outcome, EnterRelease.gate, rcover, cv, afterG, behind, hc, initial_eq, HeightResume.enter]
  · rfl

/-- The release path with a vector-sized committee. -/
theorem outcome_eq_of_vec (a g t : UInt64) (c : Config) {size : Nat}
    (vec : VecFits c.committee.length size) (wide : 4 ≤ size) :
    outcome a g t (some (.ready c)) = some (HeightResume.enter a g t (some (.ready c))) :=
  outcome_eq a g t _ fun c' h => by cases h; exact enter_capacity_of_vec c vec wide

/-! ## `minimum_transport_frame_bytes` (pacemaker.rs:48)

`max_block_bytes as u64 + 2 * FRAME_OVERHEAD as u64`. The translator folded
`2 * FRAME_OVERHEAD` to `11940244`; `FRAME_OVERHEAD = 5970122` appears in
`CompiledValidateHeight.chain`. -/

theorem minimum_frame_fits (m : UInt32) :
    2 * 5970122 < 2^64 ∧ CompiledValidateHeight.minimumFrame m.toNat = m.toNat + 2 * 5970122 ∧
      CompiledValidateHeight.minimumFrame m.toNat < 2^64 := by
  have := m.toNat_lt
  refine ⟨by decide, rfl, ?_⟩
  simp only [CompiledValidateHeight.minimumFrame]
  omega

/-! ## `Core::report`: `3 * (3 * self.n() + 1)` (machine/mod.rs:867)

The pool translator checks `report`'s exact MIR and projects its effects away;
no generated definition carries the cap. `n` is the committee vector's length. -/

theorem report_cap_fits {n size : Nat} (vec : VecFits n size) (wide : 8 ≤ size) :
    3 * n < 2^64 ∧ 3 * n + 1 < 2^64 ∧ 3 * (3 * n + 1) < 2^64 := by
  unfold VecFits isizeMax at vec
  have : n * 8 ≤ n * size := Nat.mul_le_mul_left _ wide
  omega

/-- `Core::footprint` adds the live vote count to the frozen Prepare count.
Three live views each have two vote kinds and one slot per member. The
two replay collectors together occupy at most 2n slots. Both bounds are
premises. The arithmetic also covers committees outside the global chain. -/
theorem replay_footprint_fits {n size live replay : Nat}
    (vec : VecFits n size) (wide : 8 ≤ size)
    (slots : live ≤ 3 * 2 * n) (frozen : replay ≤ 2 * n) :
    live + replay ≤ 3 * 2 * n + 2 * n ∧ 3 * 2 * n + 2 * n < 2^64 ∧ live + replay < 2^64 := by
  unfold VecFits isizeMax at vec
  have : n * 8 ≤ n * size := Nat.mul_le_mul_left _ wide
  omega

/-! ## `Round::proxy_tail`: `self.order[self.q - 1]` (topology.rs:333)

With `q = 0` the dev build panics at the subtraction. The release build wraps
the index to `usize::MAX`, which no vector reaches, so it panics at the bounds
check: neither build returns normally. -/

theorem proxy_tail_release_index {α : Type} (xs : List α) {size : Nat}
    (vec : VecFits xs.length size) (pos : 0 < size) :
    ((0 : UInt64) - 1).toNat = 2^64 - 1 ∧ xs[((0 : UInt64) - 1).toNat]? = none := by
  have h := length_lt_of_vecFits vec pos
  have k : ((0 : UInt64) - 1).toNat = 2^64 - 1 := by decide
  refine ⟨k, ?_⟩
  rw [k]
  exact List.getElem?_eq_none (by omega)

/-! ## Library calls that inherit the caller's overflow checks

`Iterator::count` sums `0/1` over the items and `Enumerate` counts yielded
items; both stay below the length of a finite collection. Shifts of a `u8` by
an amount below 8 agree with the release semantics, which masks the amount. -/

theorem count_fits {α : Type} (xs : List α) (p : α → Bool) (len : xs.length < 2^64) :
    (xs.filter p).length < 2^64 :=
  Nat.lt_of_le_of_lt (List.length_filter_le p xs) len

/-- `Enumerate` yields index `i` for the `i`-th item and then stores `i + 1`;
both stay below `2^64` when the collection's length does. -/
theorem enumerate_fits {α : Type} (xs : List α) (len : xs.length < 2^64) :
    ∀ p ∈ xs.zipIdx, p.2 < 2^64 ∧ p.2 + 1 < 2^64 := by
  intro p mem
  have := (List.mem_zipIdx mem).2.1
  omega

theorem u8_shift_right (b : UInt8) (i : Nat) (small : i < 8) :
    (b >>> i.toUInt8).toNat = b.toNat >>> i := by
  rw [UInt8.toNat_shiftRight]
  congr 1
  simp [Nat.mod_eq_of_lt small, Nat.mod_eq_of_lt (by omega : i < 256)]

theorem u8_shift_left_one (i : Nat) (small : i < 8) :
    ((1 : UInt8) <<< i.toUInt8).toNat = 1 <<< i := by
  rw [UInt8.toNat_shiftLeft]
  have : i.toUInt8.toNat % 8 = i := by
    simp [Nat.mod_eq_of_lt (by omega : i < 256), Nat.mod_eq_of_lt small]
  rw [this]
  have : 1 <<< i < 2^8 := by
    rw [Nat.shiftLeft_eq, Nat.one_mul]
    exact Nat.pow_lt_pow_right (by decide) small
  simp [Nat.mod_eq_of_lt this]

theorem u8_shift_right_eq_zero (b : UInt8) (k : Nat) (small : k < 8) :
    ((b.toNat >>> k) == 0) = ((b >>> k.toUInt8) == 0) := by
  have h := u8_shift_right b k small
  by_cases e : b >>> k.toUInt8 = 0
  · have z : b.toNat >>> k = 0 := by rw [← h, e]; rfl
    rw [z, e]; rfl
  · have z : b.toNat >>> k ≠ 0 := fun z => e (UInt8.toNat_inj.mp (by rw [h, z]; rfl))
    have : (b >>> k.toUInt8 == 0) = false := by simpa using e
    rw [this]; simpa using z

theorem mod_eight_small (i : Nat) : i % 8 < 8 := Nat.mod_lt i (by decide)

/-- Rust's `usize::saturating_sub` on the 64-bit target, as `core` documents it:
`self - rhs`, or `0` where that would go below zero. -/
def usizeSaturatingSub (a b : UInt64) : UInt64 := if b ≤ a then a - b else 0

/-- `restart::blank`'s `headers.len() - skip` (restart.rs:176), compiled as
bb12 `_31 = Vec::len(&_14)`, bb13 `_30 = usize::saturating_sub(_31, window)`,
bb14 `_35 = Vec::len(&_14)` and bb15 `SubWithOverflow(_35, _30)`: both lengths
read the same vector through shared borrows with nothing in between, so both
are `len`. For every `len` and every `window`, the overflow flag
(`len < skip` as numbers) is false and the capacity is `min len window`. The
profile gate checks that MIR shape before it accepts this verdict. -/
theorem recent_headers_capacity (len window : UInt64) :
    ¬ len.toNat < (usizeSaturatingSub len window).toNat ∧
    (len - usizeSaturatingSub len window).toNat = min len.toNat window.toNat := by
  unfold usizeSaturatingSub
  by_cases h : window ≤ len
  · have hn : window.toNat ≤ len.toNat := UInt64.le_iff_toNat_le.mp h
    have e1 : (len - window).toNat = len.toNat - window.toNat := UInt64.toNat_sub_of_le len window h
    have hle : len - window ≤ len := UInt64.le_iff_toNat_le.mpr (by omega)
    have e2 : (len - (len - window)).toNat = len.toNat - (len - window).toNat :=
      UInt64.toNat_sub_of_le len (len - window) hle
    simp only [h, if_true]
    refine ⟨by omega, ?_⟩
    rw [e2, e1]; omega
  · have hn : ¬ window.toNat ≤ len.toNat := fun k => h (UInt64.le_iff_toNat_le.mpr k)
    simp only [h, if_false]
    refine ⟨by simp, ?_⟩
    simp; omega

/-! ## `LocalParams::default` and `ChainParams::default` (api.rs:110, types.rs:398)

`16 * 1024 * 1024` on `u32` (`max_block_bytes`), and in `LocalParams` that plus
`FRAME_OVERHEAD` (`sync_max_bytes`). Every operand is a constant, so the dev build's
checks see exactly these steps; `--check` re-reads them from the MIR (premise
`default-sizes`). Each result is below `2^32`, so no check fails. -/

theorem default_sizes_fit :
    16 * 1024 < 2^32 ∧ 16 * 1024 * 1024 < 2^32 ∧ 16 * 1024 * 1024 + 5970122 < 2^32 := by
  decide

end Sumeragi.ProfileSites
