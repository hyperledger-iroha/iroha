import Iroha.Core.Catalog

/-!
# Exact settlement consent

Only the decoding of canonical permission parameters is supplied externally. Collection, role
membership, matching the complete intent, deduplication of matching buckets, and rejection of
ambiguous scopes are explicit. The typed permission name is checked before payload decoding.
-/

namespace Iroha.Isi.Custody.Settlement

structure BusinessId where
  owner : AccountId
  reference : Nat
  deriving DecidableEq

structure Consent where
  id : BusinessId
  digest : Nat
  source : AssetKey
  deriving DecidableEq

abbrev DecodeConsent := List Nat → Option Consent

def permissionList (z : Authz) (a : AccountId) : List Perm :=
  z.direct a ++ (z.roles a).flatMap (fun r => (z.rolePerms r).getD [])

def sources (decode : DecodeConsent) (z : Authz) (a : AccountId) (id : BusinessId) (digest : Nat) :
    List AssetKey :=
  ((permissionList z a).filterMap (fun p =>
    if p.name = "CanExecuteSettlement" then (decode p.scope).bind fun c =>
      if c.id = id ∧ c.digest = digest then some c.source else none
    else none)).eraseDups

def selectSource (decode : DecodeConsent) (z : Authz) (a : AccountId) (id : BusinessId)
    (digest : Nat) (owner : AccountId) (asset : AssetDefId) : Option AssetKey :=
  match (sources decode z a id digest).filter (fun k => k.account == owner && k.definition == asset) with
  | [k] => some k
  | _ => none

theorem selectSource_unique {decode : DecodeConsent} {z : Authz} {a owner : AccountId}
    {id : BusinessId} {digest : Nat} {asset : AssetDefId} {k : AssetKey}
    (h : selectSource decode z a id digest owner asset = some k) :
    k ∈ sources decode z a id digest ∧ k.account = owner ∧ k.definition = asset ∧
      ∀ j ∈ sources decode z a id digest, j.account = owner → j.definition = asset → j = k := by
  unfold selectSource at h
  split at h <;> try contradiction
  rename_i src he
  cases h
  have hmem : k ∈ (sources decode z a id digest).filter
      (fun k => k.account == owner && k.definition == asset) := by rw [he]; simp
  simp only [List.mem_filter, Bool.and_eq_true, beq_iff_eq] at hmem
  refine ⟨hmem.1, hmem.2.1, hmem.2.2, ?_⟩
  intro j hj ho hd
  have hm : j ∈ (sources decode z a id digest).filter
      (fun k => k.account == owner && k.definition == asset) := List.mem_filter.mpr ⟨hj, by simp [ho, hd]⟩
  simpa [he] using hm

theorem sources_authority {decode : DecodeConsent} {z : Authz} {a : AccountId}
    {id : BusinessId} {digest : Nat} {k : AssetKey}
    (h : k ∈ sources decode z a id digest) :
    ∃ p, z.holds a p = true ∧ p.name = "CanExecuteSettlement" ∧
      decode p.scope = some ⟨id, digest, k⟩ := by
  simp only [sources, List.mem_eraseDups, List.mem_filterMap] at h
  obtain ⟨p, hp, hc⟩ := h
  have hh : z.holds a p = true := by
    simp only [permissionList, List.mem_append, List.mem_flatMap] at hp
    simp only [Authz.holds, Bool.or_eq_true]
    rcases hp with hd | ⟨r, hr, hps⟩
    · exact Or.inl (by simpa using hd)
    · right
      refine List.any_eq_true.mpr ⟨r, hr, ?_⟩
      cases he : z.rolePerms r <;> simp_all
  refine ⟨p, hh, ?_⟩
  by_cases hn : p.name = "CanExecuteSettlement" <;>
    simp [hn] at hc ⊢
  cases hd : decode p.scope with
  | none => simp [hd] at hc
  | some c =>
    cases c with
    | mk ci cd ck =>
      by_cases hi : ci = id <;> by_cases hdig : cd = digest <;>
        simp [hd, hi, hdig] at hc ⊢
      exact hc

end Iroha.Isi.Custody.Settlement
