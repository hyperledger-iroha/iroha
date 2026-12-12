import Iroha.Isi.Governance.SccpState

/-! The value guard around every SCCP instruction that moves escrow (`delegate_value_execute!`).
Solvency follows from the guard alone, whatever the movement kernel did. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

def guarded (e : Env P) (body : Prog (State P) Unit) : Prog (State P) Unit := do
  let w ← view
  require (captured e w.ledger w.fam) .policy
  body
  let w' ← view
  require (balanced e w.ledger w.fam w'.ledger w'.fam) .policy

theorem guarded_ok (e : Env P) (body : Prog (State P) Unit) (w w' : World (State P)) :
    (guarded e body).run w = .ok ((), w') ↔
      captured e w.ledger w.fam = true ∧ body.run w = .ok ((), w') ∧
      balanced e w.ledger w.fam w'.ledger w'.fam = true := by
  unfold guarded
  simp only [bind_ok_iff, view_ok_iff, require_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, _, m, hb, _, _, ⟨rfl, rfl⟩, hg, rfl⟩
    exact ⟨hc, hb, hg⟩
  · rintro ⟨hc, hb, hg⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, (), _, hb, _, _, ⟨rfl, rfl⟩, hg, rfl⟩

theorem guarded_within {c : Effects} {e : Env P} {body : Prog (State P) Unit} (h : body.Within c) :
    (guarded e body).Within c := by
  unfold guarded; effects [h]

theorem get_mem {κ α : Type} [DecidableEq κ] {t : Table κ α} {k : κ} {v : α} (h : t.get k = some v) :
    (k, v) ∈ t := by
  induction t with
  | nil => cases h
  | cons e t ih =>
    obtain ⟨k', v'⟩ := e
    simp only [Table.get] at h
    split at h
    · rename_i hk; cases h; rw [hk]; exact List.mem_cons_self
    · exact List.mem_cons_of_mem _ (ih h)

theorem unit_pos : 0 < unit := by unfold unit; exact Nat.pow_pos (by decide)

theorem units_of_covered {e : Env P} {l : Ledger} {t : Route} (h : covered e l t)
    (hb : backing t ≤ u128Max) : units e l t = some (backing t) := by
  unfold covered at h
  unfold units
  simp only [h, Nat.mul_mod_left, Nat.mul_div_cancel _ unit_pos, hb, and_self, if_true]

/-- Guarded executions keep every route's escrow equal to its liabilities plus stranded amounts. -/
theorem guarded_solvent {e : Env P} {body : Prog (State P) Unit} {w w' : World (State P)}
    (h : (guarded e body).run w = .ok ((), w')) (hs : Solvent e w) : Solvent e w' := by
  obtain ⟨hc, _, hg⟩ := (guarded_ok ..).1 h
  intro n t' ht'
  simp only [balanced, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq, captured] at hg hc
  obtain ⟨⟨hcap, _⟩, hall⟩ := hg
  obtain ⟨hu', _⟩ := hcap _ (get_mem ht')
  obtain ⟨heq, _⟩ := hall _ (get_mem ht')
  obtain ⟨q, hq⟩ := Option.isSome_iff_exists.1 hu'
  have hcov := units_covered hq
  simp only [hq, Option.getD_some] at heq
  cases hb : w.fam.routes.get n with
  | none =>
    simp only [hb, Option.bind_none, Option.getD_none, Option.map_none] at heq
    unfold covered
    rw [hcov]; congr 1; omega
  | some t =>
    obtain ⟨_, hbk⟩ := hc _ (get_mem hb)
    have hu := units_of_covered (hs n t hb) hbk
    simp only [hb, Option.bind_some, hu, Option.getD_some, Option.map_some] at heq
    unfold covered
    rw [hcov]; congr 1; omega

/-- A liability grows only within its governed cap. -/
theorem guarded_capped {e : Env P} {body : Prog (State P) Unit} {w w' : World (State P)}
    (h : (guarded e body).run w = .ok ((), w')) {n r : Nat} {x : Rev} (hx : rev w'.fam n r = some x) :
    x.liability ≤ ((rev w.fam n r).map Rev.liability).getD 0 ∨ x.liability ≤ x.cap := by
  obtain ⟨_, _, hg⟩ := (guarded_ok ..).1 h
  simp only [balanced, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at hg
  unfold rev at hx ⊢
  cases ht : w'.fam.routes.get n with
  | none => rw [ht] at hx; cases hx
  | some t =>
    rw [ht] at hx
    simp only [Option.bind_some] at hx
    exact (hg.2 _ (get_mem ht)).2 _ (get_mem hx)

/-- The sum of the liabilities of one route is covered by its escrow alone. -/
theorem liability_le_escrow {e : Env P} {w : World (State P)} (hs : Solvent e w) {n : Nat} {t : Route}
    (ht : w.fam.routes.get n = some t) : liabilities t * unit ≤ w.ledger.amount (escrowKey e t) := by
  rw [hs n t ht]
  exact Nat.mul_le_mul_right _ (Nat.le_add_right _ _)

/-! ## Incremental settlement after a reconciliation -/

/-- `iroha_sccp::v1::reconciliation::payout` before the availability cap, in exact arithmetic. -/
def payout (b d settled amount : Nat) : Nat :=
  amount * b / d + (if (settled * b) % d + (amount * b) % d ≥ d then 1 else 0)

/-- The incremental payout is the difference of two cumulative floors: the sum over any sequence of
claims telescopes to `⌊total · backing / denominator⌋`, so nothing is paid twice by rounding. -/
theorem payout_telescopes (b d settled amount : Nat) (hd : 0 < d) :
    settled * b / d + payout b d settled amount = (settled + amount) * b / d := by
  unfold payout
  rw [Nat.add_mul]
  generalize settled * b = x
  generalize amount * b = y
  have hx := Nat.div_add_mod x d
  have hy := Nat.div_add_mod y d
  have hxm := Nat.mod_lt x hd
  have hym := Nat.mod_lt y hd
  generalize hqx : x / d = qx at *
  generalize hqy : y / d = qy at *
  generalize hrx : x % d = rx at *
  generalize hry : y % d = ry at *
  have hsum : x + y = d * (qx + qy) + (rx + ry) := by rw [Nat.mul_add]; omega
  split
  · rename_i h
    have : x + y = (rx + ry - d) + d * (qx + qy + 1) := by
      rw [hsum, Nat.mul_add d (qx + qy) 1, Nat.mul_one]; omega
    rw [this, Nat.add_mul_div_left _ _ hd, Nat.div_eq_of_lt (by omega)]; omega
  · rename_i h
    have : x + y = (rx + ry) + d * (qx + qy) := by omega
    rw [this, Nat.add_mul_div_left _ _ hd, Nat.div_eq_of_lt (by omega)]; omega

/-- All claims together never draw more than the backing while their face stays in the denominator. -/
theorem payout_bounded (b d settled amount : Nat) (hd : 0 < d) (h : settled + amount ≤ d) :
    settled * b / d + payout b d settled amount ≤ b := by
  rw [payout_telescopes _ _ _ _ hd]
  exact Nat.div_le_of_le_mul (Nat.mul_le_mul_right b h)

end Iroha.Isi.Governance.Sccp
