import Iroha.Isi.Governance.PublicState

/-! Exact tally arithmetic of standalone public referenda (`plain_governance_tally_v1`,
`ensure_plain_tally_replacement_capacity_v1`) and the integer square root. -/

namespace Iroha.Isi.Governance.Public
variable {P : Type}

/-- `MAX_STANDALONE_PLAIN_BALLOTS_V1`. -/
def maxBallots : Nat := 1000

def rowsOf (s : State P) (r : RefId) : Table (RefId × AccountId) Lock :=
  s.locks.filter (fun e => e.1.1 == r)

/-- Every retained row is checked, also the excluded one. -/
def rowOk (p : Policy) (e : (RefId × AccountId) × Lock) : Bool :=
  decide (e.2.direction ≤ 2) && e.2.valid p && e.1.2 == e.2.owner &&
  (p.weight e.2.amount e.2.duration).isSome

/-- Weight of one direction over the rows other than `x`'s. -/
def category (p : Policy) (rows : Table (RefId × AccountId) Lock) (x : AccountId) (d : Nat) : Nat :=
  (rows.map (fun e => if e.1.2 ≠ x ∧ e.2.direction = d then
    (p.weight e.2.amount e.2.duration).getD 0 else 0)).sum

/-- `ensure_plain_tally_replacement_capacity_v1` for a replacement row of weight `v`. Partial sums
are bounded by the final ones, so the ordered `checked_add`s are these three-category bounds. -/
def capacity (p : Policy) (s : State P) (r : RefId) (x : AccountId) (d v : Nat) : Bool :=
  let rows := rowsOf s r
  let c := fun i => category p rows x i + (if d = i then v else 0)
  decide (rows.length + (if (s.locks.get (r, x)).isSome then 0 else 1) ≤ maxBallots) &&
  rows.all (rowOk p) && decide (d ≤ 2) && decide (c 0 + c 1 + c 2 ≤ u128Max)

/-- A position accepted by the capacity check cannot overflow the later exact tally. -/
theorem capacity_exact {p : Policy} {s : State P} {r x d v}
    (h : capacity p s r x d v = true) :
    category p (rowsOf s r) x 0 + category p (rowsOf s r) x 1 + category p (rowsOf s r) x 2 + v
      ≤ u128Max ∧
    (rowsOf s r).length ≤ maxBallots := by
  simp only [capacity, Bool.and_eq_true, decide_eq_true_eq] at h
  obtain ⟨⟨⟨hl, _⟩, hd⟩, hs⟩ := h
  refine ⟨?_, by omega⟩
  rcases (by omega : d = 0 ∨ d = 1 ∨ d = 2) with rfl | rfl | rfl <;> simp at hs <;> omega

/-! ## The integer square root is exact -/

theorem sqrtFrom_le (v : Nat) (hp : 0 < v) : ∀ (f r : Nat), v < (r + 1) * (r + 1) → r ≤ f → 0 < r →
    sqrtFrom v f r * sqrtFrom v f r ≤ v ∧
      v < (sqrtFrom v f r + 1) * (sqrtFrom v f r + 1)
  | 0, r, _, hf, hr => by omega
  | f + 1, r, hv, hf, hr => by
    simp only [sqrtFrom]
    split
    · rename_i hn
      refine ⟨?_, hv⟩
      have h₁ : r ≤ v / r := by omega
      exact (Nat.le_div_iff_mul_le hr).1 h₁
    · rename_i hn
      have hlt : (r + v / r) / 2 < r := Nat.lt_of_not_le hn
      have hpos : 0 < (r + v / r) / 2 := by
        rcases Nat.eq_zero_or_pos (v / r) with hz | hz
        · have hlt' : v < r := by
            rcases Nat.lt_or_ge v r with h | h
            · exact h
            · exact absurd (Nat.div_pos h hr) (by omega)
          rw [hz] at hlt ⊢
          rcases Nat.lt_or_ge r 2 with h2 | h2
          · have : r = 1 := by omega
            omega
          · exact Nat.div_pos (by omega) (by omega)
        · exact Nat.div_pos (by omega) (by omega)
      refine sqrtFrom_le v hp f _ ?_ (by omega) hpos
      -- the mean of `r` and `v / r` never falls below the true root
      generalize hq : v / r = q at *
      have hvq : v < r * (q + 1) := by
        have := Nat.lt_mul_div_succ v hr
        rw [hq] at this; exact this
      generalize hm : (r + q) / 2 = m at *
      have h2 : r + q + 1 ≤ 2 * m + 2 := by omega
      have : r * (q + 1) ≤ (m + 1) * (m + 1) := by
        have e : 4 * (r * (q + 1)) ≤ (r + (q + 1)) * (r + (q + 1)) := by
          rcases Nat.le_total r (q + 1) with h | h
          · obtain ⟨d, hd⟩ := Nat.le.dest h
            rw [← hd]; grind
          · obtain ⟨d, hd⟩ := Nat.le.dest h
            rw [← hd]; grind
        have e' : (r + (q + 1)) * (r + (q + 1)) ≤ (2 * m + 2) * (2 * m + 2) :=
          Nat.mul_le_mul (by omega) (by omega)
        have e'' : (2 * m + 2) * (2 * m + 2) = 4 * ((m + 1) * (m + 1)) := by grind
        omega
      omega

/-- `integer_sqrt` returns the floor of the square root. -/
theorem isqrt_floor (v : Nat) : isqrt v * isqrt v ≤ v ∧ v < (isqrt v + 1) * (isqrt v + 1) := by
  unfold isqrt
  split
  · rename_i h; subst h; decide
  · rename_i h
    refine sqrtFrom_le v (Nat.pos_of_ne_zero h) v v ?_ (Nat.le_refl v) (Nat.pos_of_ne_zero h)
    have : v + 1 ≤ (v + 1) * (v + 1) := Nat.le_mul_of_pos_right _ (Nat.succ_pos v)
    omega

end Iroha.Isi.Governance.Public
