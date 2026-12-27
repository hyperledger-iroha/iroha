import Iroha.Isi.Account.AliasReachable

/-! Agreement checks for primary-label scope caches and the independently held SNS lease. -/
namespace Iroha.Isi.Account.Alias

/-- Changing or clearing the primary writes a fresh directory entry. Replacing the
alias history after a successful reassignment does not affect the derived scope. -/
theorem Primary.finish_scope_refreshed {s v : Bindings} {a old next}
    (h : Primary.finish s a old next = .ok v) (changed : old ≠ next) :
    v.scopeDirectory a = some (deriveEntry v a) := by
  cases next with
  | none =>
    simp [Primary.finish,changed] at h
    subst v
    exact Primary.setLabel_scope s a none
  | some k =>
    cases hm : reassigned (Primary.setLabel s a (some k)) k a with
    | error e => simp [Primary.finish,changed,hm] at h
    | ok row =>
      simp [Primary.finish,changed,hm] at h
      subst v
      exact Primary.setLabel_scope s a (some k)

/-- A successful compare-and-set preserves agreement with the live scope directory.
A no-op keeps its original entry. -/
theorem Primary.scope_cache_agrees (a id expected next) (w v : World Bindings)
    (h : (Primary.exec a id expected next).run w = .ok ((),v))
    (aligned : w.fam.scopeDirectory id = some (deriveEntry w.fam id)) :
    v.fam.scopeDirectory id = some (deriveEntry v.fam id) := by
  obtain ⟨_,_,_,_,_,_,_,s,hf,rfl⟩ := (Primary.exec_ok ..).mp h
  by_cases same : w.fam.primaryLabel id = next.map Resolved.label
  · simp [Primary.finish,same] at hf
    subst s
    exact aligned
  · exact Primary.finish_scope_refreshed hf same

theorem Rebind.lease_kept (a alias old next) (w v : World Bindings)
    (h : (Rebind.exec a alias old next).run w = .ok ((),v)) :
    v.fam.directory = w.fam.directory := by
  obtain ⟨_,_,_,_,_,s,hf,rfl⟩ := (Rebind.exec_ok ..).mp h
  by_cases e : old = next
  · simp [Rebind.finish,e] at hf; cases hf; rfl
  · simp only [Rebind.finish,if_neg e] at hf
    cases hr : reassigned (bindLabel w.ledger w.fam alias.label next) alias.label next with
    | error err => simp [hr] at hf
    | ok r =>
      simp [hr] at hf; subst s
      cases he : w.fam.owner alias.label <;> simp [replaceHistory,bindLabel,refresh,he]

/-- Binding ownership can change independently of the active lease. Strict resolution
requires agreement between these tables. -/
theorem Rebind.lease_binding_disagree (a alias old next) (w v : World Bindings) (r : Record)
    (h : (Rebind.exec a alias old next).run w = .ok ((),v))
    (lease : w.fam.directory.active alias.target = .ok r) (neq : r.owner ≠ next) :
    v.fam.directory.active alias.target = .ok r ∧ v.fam.owner alias.label ≠ some r.owner := by
  refine ⟨by rwa [Rebind.lease_kept _ _ _ _ _ _ h],?_⟩
  rw [Rebind.owner_after _ _ _ _ _ _ h,if_pos rfl]
  exact fun eq => neq (Option.some.inj eq).symm

end Iroha.Isi.Account.Alias
