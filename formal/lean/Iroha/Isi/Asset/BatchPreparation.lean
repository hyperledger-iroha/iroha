import Iroha.Core.Catalog

/-! Independent batch legs catch preparation refusals inside the existing transaction
overlay. Earlier successful writes in the refusing leg remain visible to later legs. -/

namespace Iroha.Isi.Asset.Batch

def attempt : Prog σ α → Prog σ (Except Err α)
  | .ret a => pure (.ok a)
  | .fail e => pure (.error e)
  | .view k => .view fun w => attempt (k w)
  | .setFam s k => .setFam s (attempt k)
  | .setAuthz a k => .setAuthz a (attempt k)
  | .ledger e k => .view fun w => match e.apply w.ledger with
    | .error f => pure (.error f)
    | .ok _ => .ledger e (attempt k)

/-- Read the final overlay on both outcomes, including prefix effects of a refused leg. -/
def observed : Prog σ α → World σ → Except Err α × World σ
  | .ret a, w => (.ok a,w)
  | .fail e, w => (.error e,w)
  | .view k, w => observed (k w) w
  | .setFam s k, w => observed k {w with fam := s}
  | .setAuthz a k, w => observed k {w with authz := a}
  | .ledger e k, w => match e.apply w.ledger with
    | .error f => (.error f,w)
    | .ok l => observed k {w with ledger := l}

theorem run_attempt (p : Prog σ α) (w : World σ) : (attempt p).run w = .ok (observed p w) := by
  induction p generalizing w with
  | ret a => rfl
  | fail e => rfl
  | view k ih => exact ih w w
  | setFam s k ih => exact ih _
  | setAuthz a k ih => exact ih _
  | ledger e k ih =>
    simp only [attempt, observed, Prog.run]
    cases h : e.apply w.ledger <;> simp [Prog.run, h, ih]

theorem attempt_ok {p : Prog σ α} {w v : World σ} {r : Except Err α} :
    (attempt p).run w = .ok (r,v) ↔ observed p w = (r,v) := by rw [run_attempt]; simp

theorem attempt_within {p : Prog σ α} {c : Effects} (h : p.Within c) : (attempt p).Within c := by
  induction p with
  | ret a => trivial
  | fail e => trivial
  | view k ih => exact fun w => ih _ (h w)
  | setFam s k ih => exact ⟨h.1, ih h.2⟩
  | setAuthz a k ih => exact ⟨h.1, ih h.2⟩
  | ledger e k ih =>
    intro w
    cases hw : e.apply w.ledger with
    | error f => simp [hw, Prog.Within.pure]
    | ok l => simp only [hw]; exact ⟨h.1,ih h.2⟩

theorem changed_prefix_is_visible (s : σ) (e : Err) (w : World σ) :
    (attempt (.setFam s (.fail e) : Prog σ Unit)).run w = .ok (.error e,{w with fam := s}) := rfl

end Iroha.Isi.Asset.Batch
