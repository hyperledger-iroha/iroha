import Iroha.Isi.Account.AliasReachable

/-! Agreement checks for primary-label scope caches and the independently held SNS lease. -/
namespace Iroha.Isi.Account.Alias

/-- The successful no-op branch returns before refreshing any directory row. -/
theorem Primary.noop (a id expected next) (w v : World Bindings)
    (h : (Primary.exec a id expected next).run w = .ok ((),v))
    (same : w.fam.primaryLabel id = next.map Resolved.label) : v = w := by
  obtain ⟨_,_,_,_,_,_,_,s,hf,rfl⟩ := (Primary.exec_ok ..).mp h
  simp [Primary.finish,same] at hf
  subst s
  rfl

/-- A change refreshes both spaces and domain keys. An unchanged label preserves
the existing entry, so initial agreement suffices for either successful path. -/
theorem Primary.scope_cache_agrees (a id expected next) (w v : World Bindings)
    (h : (Primary.exec a id expected next).run w = .ok ((),v))
    (aligned : w.fam.scopeDirectory id = some (deriveEntry w.fam id)) :
    v.fam.scopeDirectory id = some (deriveEntry v.fam id) := by
  by_cases same : w.fam.primaryLabel id = next.map Resolved.label
  · rw [Primary.noop _ _ _ _ _ _ h same]
    exact aligned
  · exact Primary.scope_after_change _ _ _ _ _ _ h same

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
