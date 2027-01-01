import Iroha.Isi.Registry.MetadataNft

/-! NFT removal, permission cleanup, index frames and the custody invariant across registration,
deletion and both metadata instructions. The final domain read is deliberately after deletion.
An error drops the transaction overlay. -/
namespace Iroha.Isi.Registry.Metadata.Nft

def associated (s : State) (i : Id) (p : Perm) : Bool :=
  ["CanUnregisterNft", "CanTransferNft", "CanModifyNftMetadata"].contains p.name &&
    decodedNft s p == some i

def keep (s : State) (i : Id) (ps : List Perm) := ps.filter (fun p => !associated s i p)

def cleaned (w : World State) (i : Id) : Authz :=
  {w.authz with
   direct := fun a => keep w.fam i (w.authz.direct a)
   rolePerms := fun r => (w.authz.rolePerms r).map (keep w.fam i)}

def cleanedTables (w : World State) (i : Id) : State :=
  let affectedRole := fun r => ((w.authz.rolePerms r).getD []).any (associated w.fam i)
  {w.fam with
   directEntry := fun a =>
     if (w.authz.direct a).any (associated w.fam i) && ((cleaned w i).direct a).isEmpty then
       false else w.fam.directEntry a
   roleEpochs := fun r p =>
     if affectedRole r && !(((cleaned w i).rolePerms r).getD []).contains p then
       none else w.fam.roleEpochs r p
   cache := fun a =>
     if (w.authz.direct a).any (associated w.fam i) || (w.authz.roles a).any affectedRole then
       (w.fam.cache a).map (fun _ => Summary.cleared) else w.fam.cache a}

def erase (s : State) (i : Id) : State :=
  {s with
   rows := put s.rows i none
   byOwner := match s.rows i with | none => s.byOwner | some row => put s.byOwner (row.owner, i) false
   byDomain := put s.byDomain (i.domain,i) false}

def pre (w : World State) (a : AccountId) (i : Id) : Guards :=
  auth w a i (token "CanUnregisterNft" i) w.fam.ctx.genesis ++
    [((w.fam.custodyByNft i).isNone, .policy)]

def unregister (a : AccountId) (i : Id) : Prog State Unit := do
  let w ← view
  checks (pre w a i)
  setAuthz (cleaned w i)
  setFam (cleanedTables w i)
  require (w.fam.rows i).isSome .notFound
  setFam (erase (cleanedTables w i) i)
  require (w.fam.domains i.domain).isSome .notFound

theorem unregister_ok (a i) (w w' : World State) :
    (unregister a i).run w = .ok ((), w') ↔
    (∀ g ∈ pre w a i, g.1 = true) ∧ (w.fam.rows i).isSome = true ∧
    (w.fam.domains i.domain).isSome = true ∧
    w' = ⟨w.ledger, cleaned w i, erase (cleanedTables w i) i⟩ := by
  isi_ok [unregister, checks_ok]

theorem unregister_within (a i) :
    (unregister a i).Within {fam := true, authz := true} := by unfold unregister; effects [checks_within]

theorem unregister_authority (a i) {w w' : World State}
    (h : (unregister a i).run w = .ok ((), w')) :
    Authorized w a i (token "CanUnregisterNft" i) w.fam.ctx.genesis := by
  apply ownerOrToken_authority
  intro g hg
  exact ((unregister_ok _ _ _ _).1 h).1 g (List.mem_append_left _ hg)

theorem unregister_exact (a i) {w w' : World State}
    (h : (unregister a i).run w = .ok ((), w')) (holder : AccountId) (p : Perm) :
    (p ∈ w'.authz.direct holder ↔ p ∈ w.authz.direct holder ∧ associated w.fam i p = false) ∧
    (∀ r, p ∈ (w'.authz.rolePerms r).getD [] ↔
          p ∈ (w.authz.rolePerms r).getD [] ∧ associated w.fam i p = false) ∧
    w'.authz.roles = w.authz.roles := by
  obtain ⟨_, _, _, rfl⟩ := (unregister_ok _ _ _ _).1 h
  refine ⟨by simp [cleaned, keep], ?_, rfl⟩
  intro r
  cases hr : w.authz.rolePerms r <;> simp [cleaned, keep, hr]

theorem unregister_removed (a i) {w w' : World State}
    (h : (unregister a i).run w = .ok ((), w')) (row : Row) (hr : w.fam.rows i = some row) :
    w'.fam.rows i = none ∧ w'.fam.byOwner (row.owner,i) = false ∧
      w'.fam.byDomain (i.domain,i) = false := by
  obtain ⟨_, _, _, rfl⟩ := (unregister_ok _ _ _ _).1 h
  simp [erase, cleanedTables, put, hr]

isi "iroha.unregister" / "Nft" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/nft.rs::impl Execute for Unregister<Nft>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_unregister_nft_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn authority_owns_domain(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/nft_custody.rs::pub(crate) fn ensure_nft_unreserved(",
    "crates/iroha_core/src/smartcontracts/isi/nft.rs::pub(crate) fn remove_nft_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/nft.rs::fn is_permission_nft_associated(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn remove_nft_entry(",
    "crates/iroha_core/src/state.rs::pub(crate) fn untrack_nft_owner(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>("]
  model := unregister
  characterization := [unregister_ok]
  effects := [unregister_within]
  authority := [unregister_authority]
  invariant := [unregister_exact, unregister_removed]

inductive Step : World State → World State → Prop
  | create (a i m) (h : (register a i m).run w = .ok ((),w')) : Step w w'
  | delete (a i) (h : (unregister a i).run w = .ok ((),w')) : Step w w'
  | metadata (a i k v) (h : (edit a i k v).run w = .ok ((),w')) : Step w w'

theorem step_reserved {w w' : World State} (h : Step w w') (q : Id)
    (held : (w.fam.custodyByNft q).isSome = true) :
    w'.fam.custodyByNft q = w.fam.custodyByNft q ∧ w'.fam.rows q = w.fam.rows q := by
  cases h with
  | create a i m h =>
    obtain ⟨g, rfl⟩ := (register_ok _ _ _ _ _).1 h
    have free := g ((w.fam.custodyByNft i).isNone, .policy) (by simp [registerGuards])
    have hne : q ≠ i := by intro e; subst i; cases hh : w.fam.custodyByNft q <;> simp_all
    exact ⟨rfl, by simp [insert, put, hne]⟩
  | delete a i h =>
    obtain ⟨g, _, _, rfl⟩ := (unregister_ok _ _ _ _).1 h
    have free := g ((w.fam.custodyByNft i).isNone, .policy) (by simp [pre])
    have hne : q ≠ i := by intro e; subst i; cases hh : w.fam.custodyByNft q <;> simp_all
    exact ⟨rfl, by simp [erase, put, hne, cleanedTables]⟩
  | metadata a i k v h =>
    have free := meta_unreserved _ _ _ _ h
    have hne : q ≠ i := by intro e; subst i; simp [free] at held
    obtain ⟨_, rfl⟩ := (meta_ok _ _ _ _ _ _).1 h
    exact ⟨rfl, by simp [writeContent, put, hne]⟩

/-- Arbitrarily interleaved NFT registry/metadata commands keep both the owner and the complete
content of every NFT already in native custody. -/
theorem reachable_reserved {start stop : World State} (h : Reach Step start stop) (q)
    (held : (start.fam.custodyByNft q).isSome = true) :
    stop.fam.custodyByNft q = start.fam.custodyByNft q ∧ stop.fam.rows q = start.fam.rows q := by
  induction h with
  | refl => exact ⟨rfl, rfl⟩
  | next _ hs ih =>
    obtain ⟨hc, hr⟩ := step_reserved hs q (ih.1 ▸ held)
    exact ⟨hc.trans ih.1, hr.trans ih.2⟩

end Iroha.Isi.Registry.Metadata.Nft
