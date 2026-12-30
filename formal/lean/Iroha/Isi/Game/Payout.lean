import Iroha.Isi.Game.Basic

/-! The payout division of game.rs (`winner_amounts`, `refund_amounts`,
`validate_payout_capacity`): floor at the frozen quantum, then one extra quantum for each leading
winner until the residue is exhausted. The total paid is always exactly the pool. -/

namespace Iroha.Isi.Game

def maxPlayers : Nat := 32

/-- The smallest amount of a numeric scale, in `10^-28` units. -/
def quantum (scale : Nat) : Nat := 10 ^ (maxScale - scale)

/-- Repeated checked subtraction. -/
def subMany : Nat → List Nat → Option Nat
  | rem, [] => some rem
  | rem, a :: as => (checkedSub rem a).bind fun r => subMany r as

/-- One extra quantum per ordered winner while a residue remains. -/
def spread (q : Nat) : Nat → List Nat → Option (List Nat × Nat)
  | rem, [] => some ([], rem)
  | rem, a :: as =>
    if rem = 0 then some (a :: as, 0)
    else (checkedSub rem q).bind fun r => (checkedAdd a q).bind fun b =>
      (spread q r as).map fun x => (b :: x.1, x.2)

/-- `winner_amounts`. -/
def winnerAmounts (pool n scale : Nat) : Option (List Nat) :=
  if n = 0 ∨ maxPlayers < n ∨ maxScale < scale ∨ pool % quantum scale ≠ 0 then none
  else if n = 1 then some [pool]
  else
    let share := pool / quantum scale / n * quantum scale
    if representable share ∧ representable (quantum scale) then
      (subMany pool (List.replicate n share)).bind fun rem =>
        (spread (quantum scale) rem (List.replicate n share)).bind fun x =>
          if x.2 = 0 then some x.1 else none
    else none

/-- `refund_amounts`: each original stake, refused unless they consume the pool exactly. -/
def refundAmounts (stake pool n : Nat) : Option (List Nat) :=
  (subMany pool (List.replicate n stake)).bind fun rem =>
    if rem = 0 then some (List.replicate n stake) else none

/-- Every winner count the session can end with, checked before any entry fee is accepted. -/
def payoutCapacity (stake players scale : Nat) : Bool :=
  (List.range players).all fun p =>
    representable ((p + 1) * stake) &&
      (List.range (p + 1)).all fun n => (winnerAmounts ((p + 1) * stake) (n + 1) scale).isSome

theorem subMany_sum {as : List Nat} {rem r : Nat} (h : subMany rem as = some r) :
    r + as.sum = rem := by
  induction as generalizing rem with
  | nil => simp [subMany] at h; simp [h]
  | cons a as ih =>
    simp only [subMany, Option.bind_eq_some_iff] at h
    obtain ⟨x, hx, hr⟩ := h
    obtain ⟨hle, _, rfl⟩ := checkedSub_eq_some.1 hx
    have := ih hr
    simp only [List.sum_cons]; omega

theorem spread_sum {q : Nat} {as bs : List Nat} {rem r : Nat}
    (h : spread q rem as = some (bs, r)) :
    bs.sum + r = as.sum + rem ∧ bs.length = as.length := by
  induction as generalizing rem bs r with
  | nil => simp [spread] at h; obtain ⟨rfl, rfl⟩ := h; simp
  | cons a as ih =>
    unfold spread at h
    split at h
    · simp only [Option.some.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h; simp [*]
    · simp only [Option.bind_eq_some_iff, Option.map_eq_some_iff, Prod.mk.injEq] at h
      obtain ⟨x, hx, b, hb, ⟨cs, r'⟩, hs, rfl, rfl⟩ := h
      obtain ⟨hle, _, rfl⟩ := checkedSub_eq_some.1 hx
      obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hb
      have := ih hs
      simp only [List.sum_cons, List.length_cons] at *
      omega

theorem sum_replicate (n a : Nat) : (List.replicate n a).sum = n * a := by
  induction n with
  | zero => simp
  | succ n ih => simp [List.replicate_succ, ih, Nat.add_mul, Nat.add_comm]

/-- The whole pool is paid, exactly once, under the rounding rule. -/
theorem winnerAmounts_sum {pool n scale : Nat} {as : List Nat}
    (h : winnerAmounts pool n scale = some as) : as.sum = pool ∧ as.length = n := by
  unfold winnerAmounts at h
  split at h
  · cases h
  split at h
  · simp only [Option.some.injEq] at h; subst h; simp [*]
  dsimp only at h
  split at h
  · simp only [Option.bind_eq_some_iff] at h
    obtain ⟨rem, hr, ⟨bs, r⟩, hs, h⟩ := h
    split at h
    · simp only [Option.some.injEq] at h; subst h
      have h1 := subMany_sum hr
      have h2 := spread_sum hs
      simp only [sum_replicate, List.length_replicate] at *
      omega
    · cases h
  · cases h

theorem refundAmounts_eq {stake pool n : Nat} {as : List Nat}
    (h : refundAmounts stake pool n = some as) :
    as = List.replicate n stake ∧ pool = n * stake := by
  unfold refundAmounts at h
  simp only [Option.bind_eq_some_iff] at h
  obtain ⟨rem, hr, h⟩ := h
  split at h
  · simp only [Option.some.injEq] at h
    have := subMany_sum hr
    rw [sum_replicate] at this
    exact ⟨h.symm, by omega⟩
  · cases h

/-- Refunds consume exactly the pool. -/
theorem refundAmounts_sum {stake pool n : Nat} {as : List Nat}
    (h : refundAmounts stake pool n = some as) : as.sum = pool ∧ as.length = n := by
  obtain ⟨rfl, rfl⟩ := refundAmounts_eq h
  simp

/-- Each winner receives the floor share or the floor share plus one quantum. -/
theorem spread_bound {q : Nat} {as bs : List Nat} {rem r s : Nat}
    (h : spread q rem as = some (bs, r)) (ha : ∀ a ∈ as, a = s) : ∀ b ∈ bs, b = s ∨ b = s + q := by
  induction as generalizing rem bs r with
  | nil => simp [spread] at h; obtain ⟨rfl, rfl⟩ := h; simp
  | cons a as ih =>
    unfold spread at h
    split at h
    · simp only [Option.some.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h
      exact fun b hb => .inl (ha b hb)
    · simp only [Option.bind_eq_some_iff, Option.map_eq_some_iff, Prod.mk.injEq] at h
      obtain ⟨x, hx, b, hb, ⟨cs, r'⟩, hs, rfl, rfl⟩ := h
      obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hb
      intro c hc
      rcases List.mem_cons.1 hc with rfl | hc
      · exact .inr (by rw [ha a (by simp)])
      · exact ih hs (fun y hy => ha y (by simp [hy])) c hc

theorem winnerAmounts_fair {pool n scale : Nat} {as : List Nat} (hn : n ≠ 1)
    (h : winnerAmounts pool n scale = some as) :
    ∀ a ∈ as, a = pool / quantum scale / n * quantum scale ∨
      a = pool / quantum scale / n * quantum scale + quantum scale := by
  unfold winnerAmounts at h
  split at h
  · cases h
  dsimp only at h
  split at h
  · simp only [Option.bind_eq_some_iff] at h
    obtain ⟨rem, hr, ⟨bs, r⟩, hs, h⟩ := h
    split at h
    · simp only [Option.some.injEq] at h; subst h
      exact spread_bound hs (fun a ha => (List.mem_replicate.1 ha).2)
    · cases h
  · cases h

/-- Admission guarantees that every later winner split of the complete pot exists. -/
theorem payoutCapacity_winners {stake players scale p n : Nat}
    (h : payoutCapacity stake players scale = true) (hp : 0 < p) (hp' : p ≤ players)
    (hn : 0 < n) (hn' : n ≤ p) : (winnerAmounts (p * stake) n scale).isSome := by
  unfold payoutCapacity at h
  have h1 := List.all_eq_true.1 h (p - 1) (List.mem_range.2 (by omega))
  rw [Bool.and_eq_true] at h1
  have h2 := List.all_eq_true.1 h1.2 (n - 1) (List.mem_range.2 (by omega))
  have e1 : p - 1 + 1 = p := by omega
  have e2 : n - 1 + 1 = n := by omega
  rwa [e1, e2] at h2

end Iroha.Isi.Game
