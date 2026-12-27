import Iroha.Isi.Runtime.Retirement

/-! Retirement receipts over every history of finalizations, block-start censuses and governed
exclusions: once written, a receipt stays and keeps its exclusion height. -/

namespace Iroha.Isi.Runtime.Obligation

/-- `record_block` after its checks: unknown definitions enter the census, needed ones move forward. -/
def census (e : Env) (owners : List AccountId) (ids : List Nat) (start : Nat) (s : State) : State :=
  let needed := (selectedNeeded e s).getD [] ++ (required e owners s).getD []
  { s with rows := fun d => match s.rows d with
      | none => if ids.contains d then some ⟨start, some s.height, none, none⟩ else none
      | some r => if ids.contains d && needed.contains d
          then some { r with lastRequired := some s.height, governedExcludedAt := none } else some r }

/-- `record_governed_exclusions`: exclusion heights of rows change, receipts do not. An identity
this root never published gets its first row here, with no needed height and no receipt. -/
def Exclusions (s t : State) : Prop :=
  ∀ d, (s.rows d = none ∧ t.rows d = none) ∨
    (s.rows d = none ∧ s.defs d = none ∧ ∃ start h, t.rows d = some ⟨start, none, some h, none⟩) ∨
    ∃ r x, s.rows d = some r ∧ t.rows d = some { r with governedExcludedAt := x }

inductive RetireStep (e : Env) : World State → World State → Prop
  | retire {w w' ids owners a d} : (retire e ids owners a d).run w = .ok ((), w') → RetireStep e w w'
  | census {w : World State} {owners ids start} : blockStart e owners w.fam = true →
      RetireStep e w { w with fam := census e owners ids start w.fam }
  | govern {w : World State} {t} : Exclusions w.fam t → RetireStep e w { w with fam := t }
  /-- Everything that leaves the census alone: registrations, later heights, new definitions. -/
  | other {w : World State} {t} : t.rows = w.fam.rows → RetireStep e w { w with fam := t }

def Retired (d x : Nat) (w : World State) : Prop :=
  ∃ r q, w.fam.rows d = some r ∧ r.receipt = some q ∧ q.excludedAt = x

theorem step_retired {e : Env} {d x : Nat} {w w' : World State} (p : Retired d x w)
    (st : RetireStep e w w') : Retired d x w' := by
  obtain ⟨r, q, hr, hq, hx⟩ := p
  cases st with
  | @retire w' ids owners a d' h =>
    by_cases eq : d = d'
    · subst eq
      obtain ⟨r', h1, h2, h3⟩ := retire_receipt h
      rw [hr] at h1; cases h1
      exact ⟨_, _, h2, rfl, by rw [h3 q hq, hx]⟩
    · obtain ⟨_, rfl⟩ := (retire_ok ..).1 h
      exact ⟨r, q, by simp [retireAfter, put, eq, hr], hq, hx⟩
  | @census owners ids start _ =>
    by_cases c : (ids.contains d && ((selectedNeeded e w.fam).getD [] ++ (required e owners w.fam).getD []).contains d) = true
    · exact ⟨{ r with lastRequired := some w.fam.height, governedExcludedAt := none }, q,
        by simp only [census, hr, if_pos c], hq, hx⟩
    · exact ⟨r, q, by simp only [census, hr, if_neg c], hq, hx⟩
  | govern g =>
    rcases g d with ⟨h, _⟩ | ⟨h, _⟩ | ⟨r', y, h1, h2⟩
    · rw [hr] at h; cases h
    · rw [hr] at h; cases h
    · rw [hr] at h1; cases h1; exact ⟨_, q, h2, hq, hx⟩
  | other h => exact ⟨r, q, by show _ = _; rw [h]; exact hr, hq, hx⟩

/-- Retirement is permanent in every reachable state. -/
theorem reach_retired {e : Env} {d x : Nat} {w w' : World State} (h : Reach (RetireStep e) w w')
    (p : Retired d x w) : Retired d x w' :=
  h.invariant (P := Retired d x) (fun a b => step_retired a b) p

theorem retire_keeps_retired {e ids owners a d d' x} {w w' : World State} (p : Retired d' x w)
    (h : (retire e ids owners a d).run w = .ok ((), w')) : Retired d' x w' := step_retired p (.retire h)

/-- A finalized definition is retired from then on. -/
theorem retire_retires {e ids owners a d} {w w' : World State}
    (h : (retire e ids owners a d).run w = .ok ((), w')) : ∃ x, Retired d x w' := by
  obtain ⟨r, _, h2, _⟩ := retire_receipt h
  exact ⟨_, _, _, h2, rfl, rfl⟩

/-- A block start that passes leaves every receipt's definition outside the live graph. -/
theorem census_safe {e : Env} {owners : List AccountId} {s : State} (h : blockStart e owners s = true) {d : Nat}
    {r : Row} {q : Receipt} (hr : s.rows d = some r) (hq : r.receipt = some q) :
    ∃ n m, selectedNeeded e s = some n ∧ required e owners s = some m ∧ d ∉ n ∧ d ∉ m := by
  unfold blockStart at h
  cases hn : selectedNeeded e s with
  | none => simp [hn] at h
  | some n =>
    cases hm : required e owners s with
    | none => simp [hn, hm] at h
    | some m =>
      simp only [hn, hm, List.all_eq_true] at h
      refine ⟨n, m, rfl, rfl, ?_, ?_⟩ <;> intro mem
      · have := h d (List.mem_append.2 (Or.inl mem)); simp [hr, hq] at this
      · have := h d (List.mem_append.2 (Or.inr mem)); simp [hr, hq] at this

end Iroha.Isi.Runtime.Obligation
