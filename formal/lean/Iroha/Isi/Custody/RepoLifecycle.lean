import Iroha.Isi.Custody.RepoPreparation

/-!
# Finality of repo rows across all three transitions

The relation projects away numeric execution. For open and close it permits publication after
any successful capability preparation. Any additional refusal at asset application can only
remove transitions from this relation. Margin calls use their complete execution.
-/

namespace Iroha.Isi.Custody.Repo

inductive Step : State → State → Prop where
  | initiate (enc : Encoding) (a : AccountId) (t : Terms) (tm : Nat) (w : World State)
      (p : Plan) (h : (Opening.prepare enc a t tm).run w = .ok (p, w)) :
      Step w.fam (store w.fam p.nextRow)
  | reverse (enc : Encoding) (a : AccountId) (id tm : Nat) (w : World State)
      (p : Plan) (h : (Closing.prepare enc a id tm).run w = .ok (p, w)) :
      Step w.fam (store w.fam p.nextRow)
  | margin (a : AccountId) (id tm : Nat) (w w' : World State)
      (h : (Margin.exec a id tm).run w = .ok ((), w')) : Step w.fam w'.fam

inductive Reachable (initial : State) : State → Prop where
  | initial : Reachable initial initial
  | step : Reachable initial s → Step s t → Reachable initial t

/-- Each retained row has the ID under which it was written. -/
def Keyed (s : State) : Prop := ∀ i g, s.agreements i = some g → g.id = i

private theorem store_keyed {s : State} (hs : Keyed s) (g : Agreement) : Keyed (store s g) := by
  intro i x hx
  simp only [store] at hx
  split at hx
  · cases hx; symm; assumption
  · exact hs _ _ hx

theorem Step.keyed {s t : State} (st : Step s t) (hs : Keyed s) : Keyed t := by
  cases st with
  | initiate => exact store_keyed hs _
  | reverse => exact store_keyed hs _
  | margin a id tm w w' h =>
    obtain ⟨_, _, _, _, _, _, _, _, _, _, rfl⟩ := (Margin.ok_iff ..).1 h
    exact store_keyed hs _

/-- No transition can replace a retained settled row. -/
theorem Step.terminal {s t : State} (st : Step s t) (hs : Keyed s)
    {id : Id} {r : Agreement} (hr : s.agreements id = some r) (closed : r.settled.isSome) :
    t.agreements id = some r := by
  cases st with
  | initiate enc a terms tm w p h =>
    obtain ⟨_, _, unused, same, _⟩ := Opening.consent enc a terms tm h
    have hi : p.nextRow.id = terms.id := congrArg Terms.id same
    have ne : id ≠ p.nextRow.id := by intro e; simp [e, hi, unused] at hr
    simpa [store, ne] using hr
  | reverse enc a i tm w p h =>
    obtain ⟨g, _, hg, active, _, _, _, hn, _⟩ := Closing.accepted_time h
    have ne : id ≠ g.id := by
      intro e
      rw [hs i g hg] at e
      subst i
      rw [hr] at hg
      cases hg
      cases r.settled <;> simp_all
    simp [store, hn, ne, hr]
  | margin a i tm w w' h =>
    obtain ⟨g, hg, _, active, _, _, _, _, _, _, rfl⟩ := (Margin.ok_iff ..).1 h
    have ne : id ≠ g.id := by
      intro e
      rw [hs i g hg] at e
      subst i
      rw [hr] at hg
      cases hg
      cases r.settled <;> simp_all
    simp [store, ne, hr]

theorem Reachable.keyed {initial s : State} (history : Reachable initial s)
    (h : Keyed initial) : Keyed s := by
  induction history with
  | initial => exact h
  | step _ st ih => exact st.keyed ih

theorem Reachable.terminal {initial s : State} (history : Reachable initial s)
    (h : Keyed initial) {id : Id} {r : Agreement}
    (row : initial.agreements id = some r) (closed : r.settled.isSome) :
    s.agreements id = some r := by
  induction history with
  | initial => exact row
  | step hist st ih => exact st.terminal (hist.keyed h) ih closed

end Iroha.Isi.Custody.Repo
