import Iroha.Isi.Account.AliasReachable

/-! Agreement checks for primary-label scope caches and the independently held SNS lease. -/
namespace Iroha.Isi.Account.Alias

theorem Primary.finish_scope_kept {s v : Bindings} {a old next}
    (h : Primary.finish s a old next = .ok v) : v.scopeDirectory = s.scopeDirectory := by
  by_cases same : old = next
  · simp [Primary.finish,same] at h; subst v; rfl
  · cases next with
    | none => simp [Primary.finish,same] at h; subst v; rfl
    | some k =>
      let m := {s with primaryLabel := put s.primaryLabel a (some k)}
      cases hm : reassigned m k a with
      | error e =>
        change reassigned {s with primaryLabel := put s.primaryLabel a (some k)} k a = _ at hm
        simp [Primary.finish,same,hm] at h
      | ok row =>
        change reassigned {s with primaryLabel := put s.primaryLabel a (some k)} k a = _ at hm
        simp [Primary.finish,same,hm] at h; subst v; rfl

/-- Native primary CAS only writes the primary and history. A change in the recomputed
spaces consequently leaves an initially aligned materialized entry stale. -/
theorem Primary.scope_cache_disagrees (a id expected next) (w v : World Bindings)
    (h : (Primary.exec a id expected next).run w = .ok ((),v))
    (aligned : ((w.fam.scopeDirectory id).map ScopeEntry.spaces) = some (deriveEntry w.fam id).spaces)
    (changed : (deriveEntry v.fam id).spaces ≠ (deriveEntry w.fam id).spaces) :
    ((v.fam.scopeDirectory id).map ScopeEntry.spaces) ≠ some (deriveEntry v.fam id).spaces := by
  obtain ⟨_,_,_,_,_,_,_,s,hf,rfl⟩ := (Primary.exec_ok ..).mp h
  change (s.scopeDirectory id).map ScopeEntry.spaces ≠ some (deriveEntry s id).spaces
  rw [Primary.finish_scope_kept hf,aligned]
  intro eq
  exact changed (Option.some.inj eq).symm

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
