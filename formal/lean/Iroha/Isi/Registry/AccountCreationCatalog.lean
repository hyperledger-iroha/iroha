import Iroha.Isi.Registry.AccountCreation
import Iroha.Isi.Registry.AccountFrame

/-! Identity invariants over every history of account registrations: accounts are never removed
or registered twice, a UAID keeps the account it was first bound to, an opaque identifier keeps
its first UAID, and no registration changes a permission or a total. -/
namespace Iroha.Isi.Registry.AccountCreation
open Iroha.Isi.Account
open Iroha.Isi.Account.Alias

theorem bind_ok {x : Check α} {f : α → Check β} {b : β} (h : (x >>= f) = .ok b) :
    ∃ a, x = .ok a ∧ f a = .ok b := by
  cases x with
  | error e => cases h
  | ok a => exact ⟨a,rfl,h⟩

theorem check_ok {c : Bool} {e : Err} {u : Unit} (h : check c e = .ok u) : c = true := by
  cases c <;> simp [check] at h ⊢

structure Identity (w : World State) (i : Payload) : Prop where
  absent : w.ledger.account i.account = false
  unreserved : LifecycleAccount.reserved i.metadata = false
  retail : w.fam.retiredRetail i.account = false
  fxFree : fxCheck w.fam i.account = .ok ()
  sccpFree : w.fam.sccpEscrows.contains i.account = false
  uaidFree : uaidCheck w.fam i = .ok ()
  bounded : ∀ kv ∈ i.metadata, w.fam.ctx.fits kv.2 = true

theorem identity_ok {w : World State} {i : Payload} (h : identityChecks w i = .ok ()) :
    Identity w i := by
  simp only [identityChecks] at h
  obtain ⟨_,h1,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨_,h2,h⟩ := bind_ok h
  obtain ⟨_,h3,h⟩ := bind_ok h
  obtain ⟨_,_,h⟩ := bind_ok h
  obtain ⟨⟨⟩,h4,h⟩ := bind_ok h
  obtain ⟨_,h5,h⟩ := bind_ok h
  obtain ⟨⟨⟩,h6,h⟩ := bind_ok h
  exact ⟨by simpa using check_ok h2,by simpa using check_ok h1,by simpa using check_ok h3,h4,
    by simpa using check_ok h5,h6,by simpa [List.all_eq_true] using check_ok h⟩

theorem opaque_free {s : State} {seen ks : List Nat} (h : opaqueFresh s seen ks = .ok ()) :
    ∀ k ∈ ks, s.opaqueUaid k = none := by
  induction ks generalizing seen with
  | nil => simp
  | cons k rest ih =>
    simp only [opaqueFresh] at h
    obtain ⟨_,_,h⟩ := bind_ok h
    obtain ⟨_,hn,h⟩ := bind_ok h
    intro j hj
    rcases List.mem_cons.1 hj with rfl | hj
    · simpa using check_ok hn
    · exact ih h j hj

/-- The registered account's own rows, and every account table outside the two identity maps. -/
theorem inserted_tables (s : State) (l : Ledger) (i : Payload) (b : Bindings) :
    (inserted s l i b).details = put s.details i.account (some i.toIdentity) ∧
    (inserted s l i b).dir.uaidAccounts =
      (match i.uaid with | some u => put s.dir.uaidAccounts u (some i.account) | none => s.dir.uaidAccounts) ∧
    (inserted s l i b).opaqueUaid =
      (match i.uaid with
        | some u => fun k => if i.opaqueIds.contains k then some u else s.opaqueUaid k
        | none => s.opaqueUaid) ∧
    (inserted s l i b).maintenance = s.maintenance := by
  unfold inserted
  cases hu : i.uaid <;> cases hl : i.label <;> exact ⟨rfl,rfl,rfl,rfl⟩

theorem created_tables (s : State) (i : Payload) :
    (created s i).details = s.details ∧ (created s i).dir.uaidAccounts = s.dir.uaidAccounts ∧
    (created s i).opaqueUaid = s.opaqueUaid ∧ (created s i).maintenance = s.maintenance := by
  unfold created
  cases hu : i.uaid <;> exact ⟨rfl,rfl,rfl,rfl⟩

theorem registered_tables {who i} {w v : World State} (h : (exec who i).run w = .ok ((),v)) :
    v.ledger.account = put w.ledger.account i.account true ∧
    v.fam.details = put w.fam.details i.account (some i.toIdentity) ∧
    v.fam.dir.uaidAccounts =
      (match i.uaid with | some u => put w.fam.dir.uaidAccounts u (some i.account) | none => w.fam.dir.uaidAccounts) ∧
    v.fam.opaqueUaid =
      (match i.uaid with
        | some u => fun k => if i.opaqueIds.contains k then some u else w.fam.opaqueUaid k
        | none => w.fam.opaqueUaid) := by
  obtain ⟨_,b,_,_,n,hn,rfl⟩ := (ok ..).1 h
  obtain ⟨a1,a2,a3,_⟩ := inserted_tables w.fam w.ledger i b
  obtain ⟨b1,b2,b3,_⟩ := created_tables {(insertedWorld w i b).fam with maintenance := n.fam} i
  refine ⟨?_,b1.trans a1,b2.trans a2,b3.trans a3⟩
  have hb := (Reopen.exec_within (source (insertedWorld w i b).fam) i.account)
  exact AccountFrame.accounts hb rfl hn

/-- An account identity is registered at most once, whoever signs the second attempt. -/
theorem no_replay {who i} {w v : World State} (h : (exec who i).run w = .ok ((),v))
    (other : AccountId) (j : Payload) (same : j.account = i.account) :
    ∀ z, (exec other j).run v ≠ .ok ((),z) := by
  intro z run
  have absent := (identity_ok ((ok ..).1 run).1).absent
  rw [(registered_tables h).1,same] at absent
  simp [put] at absent

theorem uaid_fresh {who i} {w v : World State} (h : (exec who i).run w = .ok ((),v)) {u}
    (hu : i.uaid = some u) : w.fam.dir.uaidAccounts u = none ∧
      v.fam.dir.uaidAccounts u = some i.account := by
  have free := (identity_ok ((ok ..).1 h).1).uaidFree
  simp only [uaidCheck,hu] at free
  refine ⟨by simpa using check_ok free,?_⟩
  rw [(registered_tables h).2.2.1,hu]
  simp [put]

/-- A bound UAID keeps its account. -/
theorem uaid_stable {who i} {w v : World State} (h : (exec who i).run w = .ok ((),v)) {u a}
    (bound : w.fam.dir.uaidAccounts u = some a) : v.fam.dir.uaidAccounts u = some a := by
  rw [(registered_tables h).2.2.1]
  cases hu : i.uaid with
  | none => exact bound
  | some x =>
    by_cases e : u = x
    · subst e
      rw [(uaid_fresh h hu).1] at bound
      cases bound
    · simpa [put,e] using bound

/-- A bound opaque identifier keeps its UAID; an identifier without a UAID binds nothing. -/
theorem opaque_stable {who i} {w v : World State} (h : (exec who i).run w = .ok ((),v)) {k u}
    (bound : w.fam.opaqueUaid k = some u) : v.fam.opaqueUaid k = some u := by
  rw [(registered_tables h).2.2.2]
  cases hu : i.uaid with
  | none => exact bound
  | some x =>
    obtain ⟨_,_,_,ho,_⟩ := (ok ..).1 h
    simp only [opaqueChecks,hu,Option.isSome_some,if_true] at ho
    by_cases hm : k ∈ i.opaqueIds
    · rw [opaque_free ho k hm] at bound
      cases bound
    · simpa [hm] using bound

inductive Step : World State → World State → Prop
  | register (who i) (h : (exec who i).run w = .ok ((),v)) : Step w v

abbrev Reachable := Metadata.Reach Step

theorem reachable_accounts {w v} (h : Reachable w v) {a} (live : w.ledger.account a = true) :
    v.ledger.account a = true := by
  induction h with
  | refl => exact live
  | next _ s ih =>
    cases s with
    | register _ _ ok =>
      rw [(registered_tables ok).1]
      unfold put
      split <;> simp_all

theorem reachable_identities {w v} (h : Reachable w v) :
    (∀ u a, w.fam.dir.uaidAccounts u = some a → v.fam.dir.uaidAccounts u = some a) ∧
    (∀ k u, w.fam.opaqueUaid k = some u → v.fam.opaqueUaid k = some u) ∧
    v.authz = w.authz ∧ v.ledger.supply = w.ledger.supply := by
  induction h with
  | refl => exact ⟨fun _ _ h => h,fun _ _ h => h,rfl,rfl⟩
  | next _ s ih =>
    cases s with
    | register _ _ ok =>
      obtain ⟨a,b,c,d⟩ := ih
      obtain ⟨e,f⟩ := conservation ok
      exact ⟨fun u x h => uaid_stable ok (a u x h),fun k u h => opaque_stable ok (b k u h),
        f.trans c,e.trans d⟩

theorem reachable_once {w v} (h : Reachable w v) {a} (live : w.ledger.account a = true)
    (who : AccountId) (i : Payload) (same : i.account = a) :
    ∀ z, (exec who i).run v ≠ .ok ((),z) := by
  intro z run
  have absent := (identity_ok ((ok ..).1 run).1).absent
  rw [same,reachable_accounts h live] at absent
  cases absent

theorem memberships (s : Rekey.Directory.State) (u : Nat) (a : AccountId) (rows)
    (owner : s.uaidAccounts u = some a) (hr : s.manifests.lookup u = some rows) :
    (rebuildMemberships s u).bindings.uaidSpaces u =
      rows.filterMap (fun (d,m) => if m.active && m.hash != 1 then some (d,[a]) else none) := by
  unfold rebuildMemberships
  simp only [owner,hr]
  exact if_pos rfl

/-- Nothing ties a UAID to the registered controller. Whoever first registers a fresh account
with a UAID that already has an active manifest becomes the member of that data space. -/
theorem uaid_claim_counterexample {who i} {w v : World State}
    (h : (exec who i).run w = .ok ((),v)) {u d m rows} (hu : i.uaid = some u)
    (hr : w.fam.dir.manifests.lookup u = some rows) (hm : (d,m) ∈ rows)
    (active : m.active = true) (nonzero : m.hash ≠ 1) :
    (d,[i.account]) ∈ v.fam.dir.bindings.uaidSpaces u := by
  obtain ⟨_,b,_,_,n,_,rfl⟩ := (ok ..).1 h
  have owner : (insertedWorld w i b).fam.dir.uaidAccounts u = some i.account := by
    have := (inserted_tables w.fam w.ledger i b).2.1
    rw [hu] at this
    exact (congrFun this u).trans (by simp [put])
  have man : (insertedWorld w i b).fam.dir.manifests.lookup u = some rows := by
    have : (inserted w.fam w.ledger i b).dir.manifests = w.fam.dir.manifests := by
      unfold inserted
      cases i.uaid <;> cases i.label <;> rfl
    exact this ▸ hr
  have mem := memberships (insertedWorld w i b).fam.dir u i.account rows owner man
  have final : (created {(insertedWorld w i b).fam with maintenance := n.fam} i).dir.bindings.uaidSpaces u =
      (rebuildMemberships (insertedWorld w i b).fam.dir u).bindings.uaidSpaces u := by
    unfold created
    rw [hu]
    rfl
  show (d,[i.account]) ∈ (created {(insertedWorld w i b).fam with maintenance := n.fam} i).dir.bindings.uaidSpaces u
  rw [final,mem]
  exact List.mem_filterMap.2 ⟨(d,m),hm,by simp [active,nonzero]⟩

isi "iroha.register" / "Account" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for Register<Account> {",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn precheck_register_account(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_account_alias_lease(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(super) fn purge_stale_account_label_state(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn ensure_controller_policy(",
    "crates/iroha_core/src/alias/mod.rs::pub fn authority_can_manage_account_alias(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn ensure_account_id_is_not_retired_rekey_predecessor(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn is_fx_corridor_escrow_account(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn ensure_not_rekeyed(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn reopen_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn rebuild_space_directory_bindings(&mut self, uaid: UniversalAccountId) {",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_account_alias_binding(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_account_rekey_record("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [label_authority, unlabelled_permissionless]
  conservation := [conservation]
  invariant := [no_replay, uaid_fresh, uaid_stable, opaque_stable, reachable_once]
  property := [registered_tables, uaid_claim_counterexample]

end Iroha.Isi.Registry.AccountCreation
