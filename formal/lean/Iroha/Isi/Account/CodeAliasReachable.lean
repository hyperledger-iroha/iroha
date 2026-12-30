import Iroha.Isi.Account.CodeAlias

/-! Every reachable canonical contract alias names just one address, including after arbitrary
clears, lease renewals, rebindings of one address, and same-target replays. -/
namespace Iroha.Isi.Account.ContractAlias

def Coherent (s : State) : Prop :=
  ∀ addr row, s.bindings addr = some row → s.aliases row.name = some addr

theorem coherent_unique {s : State} (h : Coherent s) {a b x y}
    (ha : s.bindings a = some x) (hb : s.bindings b = some y) (hn : x.name = y.name) :
    a = b := by
  have hx := h a x ha
  have hy := h b y hb
  rw [hn,hy] at hx
  exact (Option.some.inj hx).symm

private theorem lease_allows {s addr n expiry}
    (h : leaseChecks s addr n expiry = .ok ()) : (s.aliases n).all (· == addr) = true := by
  cases expiry <;> unfold leaseChecks at h <;>
    simp only [Alias.check] at h <;> repeat first | split at h | contradiction
  all_goals first | assumption | cases h

private theorem preserves {s addr name expiry} (hc : Coherent s)
    (free : ∀ n, name = some n → (s.aliases n).all (· == addr) = true) :
    Coherent (afterState s addr name expiry) := by
  intro other row h
  by_cases same : other = addr
  · subst other
    cases name <;> simp [afterState, Alias.put] at h ⊢
    subst row
    simp
  · have before : s.bindings other = some row := by
      cases name <;> simpa [afterState,Alias.put,same] using h
    have index := hc other row before
    have distinct (old : Binding) (saved : s.bindings addr = some old) : row.name ≠ old.name := by
      intro eq
      exact same (coherent_unique hc before saved eq)
    cases name with
    | none =>
      cases old : s.bindings addr with
      | none => simpa [afterState,old] using index
      | some prior => simpa [afterState,old,Alias.put,distinct prior old] using index
    | some n =>
      have different : row.name ≠ n := by
        intro eq
        have hf := free n rfl
        rw [← eq,index] at hf
        exact same (by simpa using hf)
      cases old : s.bindings addr with
      | none => simpa [afterState,old,Alias.put,different] using index
      | some prior =>
        by_cases heq : prior.name = n <;>
          simp [afterState,old,Alias.put,different,heq,distinct prior old,index]

inductive Step : World State → World State → Prop
  | set {a addr n expiry w t} : (exec a addr n expiry).run w = .ok ((),t) → Step w t

theorem step_coherent {w t : World State} (h : Step w t) (hc : Coherent w.fam) : Coherent t.fam := by
  cases h with
  | set run =>
    obtain ⟨hg,rfl⟩ := (ok_iff ..).mp run
    apply preserves hc
    rintro n rfl
    exact lease_allows hg.2.2.2

inductive Reach (w : World State) : World State → Prop
  | refl : Reach w w
  | next {mid t} : Reach w mid → Step mid t → Reach w t

theorem reachable_coherent {w t : World State} (h : Reach w t) (hc : Coherent w.fam) :
    Coherent t.fam := by
  induction h with
  | refl => exact hc
  | next _ hs ih => exact step_coherent hs ih

theorem reachable_unique {w t : World State} (h : Reach w t) (hc : Coherent w.fam)
    {a b x y} (ha : t.fam.bindings a = some x) (hb : t.fam.bindings b = some y)
    (hn : x.name = y.name) : a = b :=
  coherent_unique (reachable_coherent h hc) ha hb hn

end Iroha.Isi.Account.ContractAlias
