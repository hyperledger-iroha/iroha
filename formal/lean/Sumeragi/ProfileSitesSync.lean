import Sumeragi.ProfileSites

/-! Release-profile verdicts for the checked arithmetic in the sync and
certificate-retry code (`crates/iroha_sumeragi/src/machine/sync.rs`, `votes.rs`)
that the signing-trace translator reads. The hypotheses are Rust type ranges and
write disciplines of single fields, stated explicitly; no compiled program
establishes them. -/
namespace Sumeragi.ProfileSites

/-- `on_sync_response`'s `2 * usize::from(sync_batch)` and
`2 * usize::try_from(sync_max_bytes)` (sync.rs:332-333) with
`sync_batch : u16` and `sync_max_bytes : u32` (api.rs:68,72). On the 64-bit
target the `u32` conversion always succeeds, so `unwrap_or(usize::MAX)` is not
taken. -/
theorem sync_limits_fit (batch : UInt16) (bytes : UInt32) :
    2 * batch.toNat < 2^64 ∧ 2 * bytes.toNat < 2^64 := by
  have := batch.toNat_lt; have := bytes.toNat_lt; omega

/-- `fetch`'s `cursor + i` (sync.rs:591) and `cursor + count` (sync.rs:603):
both stay below `2^64` when the cursor and the source count are below `2^63`
and `count ≤ len`. -/
theorem fetch_cursor_fits {cursor count len : Nat} (cur : cursor < 2^63) (le : count ≤ len)
    (small : len < 2^63) : cursor + count < 2^64 ∧ ∀ i < count, cursor + i < 2^64 :=
  ⟨by omega, fun _ _ => by omega⟩

/-- The cursor stays below `2^63`: it is written only as `0` (sync.rs:566) or as
`(cursor + count) % len` with `len > 0` (sync.rs:603). -/
theorem fetch_cursor_step (cursor count len : Nat) (pos : 0 < len) (small : len < 2^63) :
    (cursor + count) % len < 2^63 :=
  Nat.lt_trans (Nat.mod_lt _ pos) small

/-- The same with the source list as a Rust vector (`Vec<PublicKey>`, 24-byte
elements). -/
theorem fetch_cursor_fits_of_vec {α : Type} (sources : List α) {size cursor count : Nat}
    (vec : VecFits sources.length size) (pos : 0 < size) (cur : cursor < 2^63)
    (le : count ≤ sources.length) :
    cursor + count < 2^64 ∧ ∀ i < count, cursor + i < 2^64 :=
  fetch_cursor_fits cur le (length_lt_of_vecFits vec pos)

theorem sum_le_length_mul (xs : List Nat) (m : Nat) (h : ∀ x ∈ xs, x ≤ m) :
    xs.sum ≤ xs.length * m := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    have hx := h x (by simp)
    have := ih (fun y hy => h y (by simp [hy]))
    simp only [List.sum_cons, List.length_cons, Nat.succ_mul]
    omega

/-- The `usize` sums of buffered sync charges (sync.rs:263 and 417, std `Sum`
inheriting the caller's overflow checks). An entry enters the buffer only when
`buffer.len() < max_entries = 2 * sync_batch` and its charge fits
`max_bytes = 2 * sync_max_bytes` (sync.rs:386-387); the reinsertion at sync.rs:470
puts back an entry taken from the buffer. So at most `2 * (2^16 - 1)` charges,
each at most `2 * (2^32 - 1)`, and every partial sum is below the total. -/
theorem buffer_charges_fit (charges : List Nat) (count : charges.length ≤ 2 * (2^16 - 1))
    (each : ∀ c ∈ charges, c ≤ 2 * (2^32 - 1)) : charges.sum < 2^64 := by
  have h1 := sum_le_length_mul charges _ each
  have h2 : charges.length * (2 * (2^32 - 1)) ≤ 2 * (2^16 - 1) * (2 * (2^32 - 1)) :=
    Nat.mul_le_mul_right _ count
  have h3 : 2 * (2^16 - 1) * (2 * (2^32 - 1)) < 2^64 := by decide
  omega

end Sumeragi.ProfileSites
