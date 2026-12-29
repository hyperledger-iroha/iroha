import Iroha.Isi.Registry.AccountCreation
import Iroha.Isi.Registry.AccountFrame

/-! Identity invariants over every history of account registrations: accounts are never removed
or registered twice, a UAID keeps the account it was first bound to, an opaque identifier keeps
its first UAID, and no registration changes a permission. A registration admits an ID by its
class and the controller it reveals and records that controller; only a multisig registration
outside the initial genesis pays the implicit-creation fee, and a fee that is transferred, not
burned, keeps every total. -/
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
  controlled : ∃ policy, w.fam.crypto = some policy ∧
    controllerChecks w.fam policy i.account i.controller = .ok ()
  retail : w.fam.retiredRetail i.account = false
  fxFree : fxCheck w.fam i.account = .ok ()
  sccpFree : w.fam.sccpEscrows.contains i.account = false
  uaidFree : uaidCheck w.fam i = .ok ()

theorem identity_ok {w : World State} {i : Payload} (hp : controllerPrecheck w i = .ok ())
    (hr : identityRest w.fam i = .ok ()) : Identity w i := by
  simp only [controllerPrecheck] at hp
  obtain ⟨_,h1,hp⟩ := bind_ok hp
  obtain ⟨_,_,hp⟩ := bind_ok hp
  obtain ⟨_,h2,hp⟩ := bind_ok hp
  obtain ⟨policy,hc,hp⟩ := bind_ok hp
  simp only [identityRest] at hr
  obtain ⟨_,h3,hr⟩ := bind_ok hr
  obtain ⟨_,_,hr⟩ := bind_ok hr
  obtain ⟨⟨⟩,h4,hr⟩ := bind_ok hr
  obtain ⟨_,h5,h6⟩ := bind_ok hr
  have e : w.fam.crypto = some policy := by
    cases hx : w.fam.crypto with
    | none => rw [hx] at hc; cases hc
    | some q => rw [hx] at hc; cases hc; rfl
  exact ⟨by simpa using check_ok h2,by simpa using check_ok h1,⟨policy,e,hp⟩,
    by simpa using check_ok h3,h4,by simpa using check_ok h5,h6⟩

/-- A small multisig under implicit receipt can only be registered on an authenticated
global root, regardless of member weight, quorum or the fee program. -/
theorem small_multisig_requires_global {charge who i} {w v : World State} {q ms o}
    (h : (exec charge who i).run w = .ok ((),v))
    (controller : i.controller = some (.multisig q ms)) (few : ms.length < 2)
    (ordinary : w.fam.initialGenesis = false) (policy : w.fam.admission = .ok o)
    (implicit : (o.getD {}).implicitReceive = true) : w.fam.globalRoot = .ok true := by
  obtain ⟨_,_,_,hl,_⟩ := (ok ..).1 h
  have members : i.multisigMembers = some ms.length := by simp [Payload.multisigMembers,controller]
  unfold Limited at hl
  rw [if_pos ⟨by simp [members],ordinary⟩] at hl
  obtain ⟨_,hp,_⟩ := hl
  unfold registrationPolicy at hp
  obtain ⟨_,ho,root⟩ := bind_ok hp
  rw [policy] at ho
  cases ho
  simp [implicit,members,few] at root
  cases hr : w.fam.globalRoot with
  | error e => rw [hr] at root; cases root
  | ok b =>
    cases b with
    | false => rw [hr] at root; cases root
    | true => rfl

/-- The limits change the creation count, and of the ledger only what the fee program changes. -/
theorem limited_fam {charge a} {w l : World State} (h : Limited charge a w l) :
    ∃ n, l.fam = {w.fam with createdTx := n} := by
  unfold Limited at h
  split at h
  · obtain ⟨_,_,_,_,_,rfl⟩ := h
    exact ⟨_,rfl⟩
  · rw [h]
    exact ⟨w.fam.createdTx,rfl⟩

theorem limited_accounts {charge : Fee → Prog Unit Unit} {a}
    (hc : ∀ f, (charge f).Within feeClass) {w l : World State} (h : Limited charge a w l) :
    l.ledger.account = w.ledger.account := by
  unfold Limited at h
  split at h
  · obtain ⟨o,_,m,hm,_,rfl⟩ := h
    revert hm
    cases (o.getD {}).fee with
    | none =>
      intro hm
      simp only [Iroha.Isi.Asset.Admission.feeProg,pure_ok_iff] at hm
      rw [hm.2]
    | some f => exact fun hm => AccountFrame.accounts (hc f) rfl hm
  · rw [h]

/-- Every registration passed the identity checks. -/
theorem registered_identity {charge who i} {w v : World State}
    (h : (exec charge who i).run w = .ok ((),v)) : Identity w i := by
  obtain ⟨hp,hr,_⟩ := (ok ..).1 h
  exact identity_ok hp hr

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
    (inserted s l i b).maintenance = s.maintenance ∧ (inserted s l i b).records = s.records := by
  unfold inserted
  cases hu : i.uaid <;> cases hl : i.label <;> exact ⟨rfl,rfl,rfl,rfl,rfl⟩

theorem recorded_tables (s : State) (i : Payload) :
    (recorded s i).details = s.details ∧ (recorded s i).dir = s.dir ∧
    (recorded s i).opaqueUaid = s.opaqueUaid ∧ (recorded s i).maintenance = s.maintenance ∧
    (recorded s i).records =
      (match i.controller with | some c => put s.records i.account (some c) | none => s.records) := by
  unfold recorded
  cases i.controller <;> exact ⟨rfl,rfl,rfl,rfl,rfl⟩

theorem created_tables (s : State) (i : Payload) :
    (created s i).details = s.details ∧ (created s i).dir.uaidAccounts = s.dir.uaidAccounts ∧
    (created s i).opaqueUaid = s.opaqueUaid ∧ (created s i).maintenance = s.maintenance ∧
    (created s i).records = s.records := by
  unfold created
  cases hu : i.uaid <;> exact ⟨rfl,rfl,rfl,rfl,rfl⟩

theorem registered_tables {charge who i} (hc : ∀ p a f, (charge p a f).Within feeClass) {w v : World State}
    (h : (exec charge who i).run w = .ok ((),v)) :
    v.ledger.account = put w.ledger.account i.account true ∧
    v.fam.details = put w.fam.details i.account (some i.toIdentity) ∧
    v.fam.dir.uaidAccounts =
      (match i.uaid with | some u => put w.fam.dir.uaidAccounts u (some i.account) | none => w.fam.dir.uaidAccounts) ∧
    v.fam.opaqueUaid =
      (match i.uaid with
        | some u => fun k => if i.opaqueIds.contains k then some u else w.fam.opaqueUaid k
        | none => w.fam.opaqueUaid) ∧
    v.fam.records =
      (match i.controller with | some c => put w.fam.records i.account (some c) | none => w.fam.records) := by
  obtain ⟨_,_,l,hl,_,b,_,_,_,n,hn,rfl⟩ := (ok ..).1 h
  obtain ⟨k,hk⟩ := limited_fam hl
  have acc := limited_accounts (hc who i.account) hl
  obtain ⟨a1,a2,a3,_,a5⟩ := inserted_tables l.fam l.ledger i b
  obtain ⟨r1,r2,r3,_,r5⟩ := recorded_tables (inserted l.fam l.ledger i b) i
  obtain ⟨b1,b2,b3,_,b5⟩ := created_tables {(insertedWorld l i b).fam with maintenance := n.fam} i
  have d1 : l.fam.details = w.fam.details := by rw [hk]
  have d2 : l.fam.dir = w.fam.dir := by rw [hk]
  have d3 : l.fam.opaqueUaid = w.fam.opaqueUaid := by rw [hk]
  have d5 : l.fam.records = w.fam.records := by rw [hk]
  refine ⟨?_,?_,?_,?_,?_⟩
  · have hb := (Reopen.exec_within (source (insertedWorld l i b).fam) i.account)
    refine (AccountFrame.accounts hb rfl hn).trans ?_
    show put l.ledger.account i.account true = _
    rw [acc]
  · exact b1.trans (r1.trans (a1.trans (by rw [d1])))
  · refine b2.trans ((congrArg (fun d => d.uaidAccounts) r2).trans (a2.trans ?_))
    rw [d2]
  · refine b3.trans (r3.trans (a3.trans ?_))
    rw [d3]
  · refine b5.trans (r5.trans ?_)
    rw [a5,d5]

/-- An account identity is registered at most once, whoever signs the second attempt and
whatever controller it reveals. -/
theorem no_replay {charge who i} (hc : ∀ p a f, (charge p a f).Within feeClass) {w v : World State}
    (h : (exec charge who i).run w = .ok ((),v)) (charge' : Charge)
    (other : AccountId) (j : Payload) (same : j.account = i.account) :
    ∀ z, (exec charge' other j).run v ≠ .ok ((),z) := by
  intro z run
  have absent := (registered_identity run).absent
  rw [(registered_tables hc h).1,same] at absent
  simp [put] at absent

theorem uaid_fresh {charge who i} (hc : ∀ p a f, (charge p a f).Within feeClass) {w v : World State}
    (h : (exec charge who i).run w = .ok ((),v)) {u}
    (hu : i.uaid = some u) : w.fam.dir.uaidAccounts u = none ∧
      v.fam.dir.uaidAccounts u = some i.account := by
  have free := (registered_identity h).uaidFree
  simp only [uaidCheck,hu] at free
  refine ⟨by simpa using check_ok free,?_⟩
  rw [(registered_tables hc h).2.2.1,hu]
  simp [put]

/-- A bound UAID keeps its account. -/
theorem uaid_stable {charge who i} (hc : ∀ p a f, (charge p a f).Within feeClass) {w v : World State}
    (h : (exec charge who i).run w = .ok ((),v)) {u a}
    (bound : w.fam.dir.uaidAccounts u = some a) : v.fam.dir.uaidAccounts u = some a := by
  rw [(registered_tables hc h).2.2.1]
  cases hu : i.uaid with
  | none => exact bound
  | some x =>
    by_cases e : u = x
    · subst e
      rw [(uaid_fresh hc h hu).1] at bound
      cases bound
    · simpa [put,e] using bound

/-- A bound opaque identifier keeps its UAID; an identifier without a UAID binds nothing. -/
theorem opaque_stable {charge who i} (hc : ∀ p a f, (charge p a f).Within feeClass) {w v : World State}
    (h : (exec charge who i).run w = .ok ((),v)) {k u}
    (bound : w.fam.opaqueUaid k = some u) : v.fam.opaqueUaid k = some u := by
  rw [(registered_tables hc h).2.2.2.1]
  cases hu : i.uaid with
  | none => exact bound
  | some x =>
    obtain ⟨_,_,l,hl,_,_,_,ho,_⟩ := (ok ..).1 h
    obtain ⟨n,hn⟩ := limited_fam hl
    simp only [opaqueChecks,hu,Option.isSome_some,if_true] at ho
    by_cases hm : k ∈ i.opaqueIds
    · have := opaque_free ho k hm
      rw [hn] at this
      rw [this] at bound
      cases bound
    · simpa [hm] using bound

/-- How the class of an ID and the controller a registration reveals were checked. -/
theorem controller_ok {s : State} {policy a c} (h : controllerChecks s policy a c = .ok ()) :
    (s.accountClass a = .protocol → s.initialGenesis = true ∧ c = none) ∧
    (s.accountClass a = .multisig → c.isSome = true) ∧
    (∀ x, c = some x → s.controllers.account x = a) := by
  cases c with
  | none =>
    refine ⟨fun hp => ?_,fun hm => ?_,fun _ e => by cases e⟩
    · simp only [controllerChecks,hp] at h
      exact ⟨check_ok h,rfl⟩
    · simp only [controllerChecks,hm] at h
      cases h
  | some x =>
    simp only [controllerChecks] at h
    obtain ⟨_,_,h⟩ := bind_ok h
    obtain ⟨_,h2,h⟩ := bind_ok h
    obtain ⟨_,h3,_⟩ := bind_ok h
    refine ⟨fun hp => ?_,fun _ => rfl,fun y e => ?_⟩
    · have := check_ok h2
      simp [hp] at this
    · cases e
      simpa using check_ok h3

/-- A protocol ID is registered only by the initial genesis and without a controller; a multisig
ID only with its controller; a revealed controller binds to the ID and becomes its record. -/
theorem registered_controller {charge who i} (hc : ∀ p a f, (charge p a f).Within feeClass)
    {w v : World State} (h : (exec charge who i).run w = .ok ((),v)) :
    (w.fam.accountClass i.account = .protocol → w.fam.initialGenesis = true ∧ i.controller = none) ∧
    (w.fam.accountClass i.account = .multisig → ∃ c, i.controller = some c) ∧
    (∀ c, i.controller = some c →
      w.fam.controllers.account c = i.account ∧ v.fam.records i.account = some c) := by
  obtain ⟨_,_,hk⟩ := (registered_identity h).controlled
  obtain ⟨p,m,b⟩ := controller_ok hk
  refine ⟨p,fun hm => ?_,fun c e => ⟨b c e,?_⟩⟩
  · have := m hm
    cases e : i.controller with
    | none => rw [e] at this; cases this
    | some c => exact ⟨c,rfl⟩
  · rw [(registered_tables hc h).2.2.2.2,e]
    simp [put]

inductive Step : World State → World State → Prop
  | register (charge : Charge) (hc : ∀ p a f, (charge p a f).Within feeClass) (who i)
      (h : (exec charge who i).run w = .ok ((),v)) : Step w v

abbrev Reachable := Metadata.Reach Step

theorem reachable_accounts {w v} (h : Reachable w v) {a} (live : w.ledger.account a = true) :
    v.ledger.account a = true := by
  induction h with
  | refl => exact live
  | next _ s ih =>
    cases s with
    | register _ hc _ _ ok =>
      rw [(registered_tables hc ok).1]
      unfold put
      split <;> simp_all

theorem reachable_identities {w v} (h : Reachable w v) :
    (∀ u a, w.fam.dir.uaidAccounts u = some a → v.fam.dir.uaidAccounts u = some a) ∧
    (∀ k u, w.fam.opaqueUaid k = some u → v.fam.opaqueUaid k = some u) ∧
    v.authz = w.authz := by
  induction h with
  | refl => exact ⟨fun _ _ h => h,fun _ _ h => h,rfl⟩
  | next _ s ih =>
    cases s with
    | register _ hc _ _ ok =>
      obtain ⟨a,b,c⟩ := ih
      exact ⟨fun u x h => uaid_stable hc ok (a u x h),fun k u h => opaque_stable hc ok (b k u h),
        ((within hc _ _).authz_eq rfl ok).trans c⟩

theorem reachable_once {w v} (h : Reachable w v) {a} (live : w.ledger.account a = true)
    (charge : Charge) (who : AccountId) (i : Payload) (same : i.account = a) :
    ∀ z, (exec charge who i).run v ≠ .ok ((),z) := by
  intro z run
  have absent := (registered_identity run).absent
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
theorem uaid_claim_counterexample {charge who i} {w v : World State}
    (h : (exec charge who i).run w = .ok ((),v)) {u d m rows} (hu : i.uaid = some u)
    (hr : w.fam.dir.manifests.lookup u = some rows) (hm : (d,m) ∈ rows)
    (active : m.active = true) (nonzero : m.hash ≠ 1) :
    (d,[i.account]) ∈ v.fam.dir.bindings.uaidSpaces u := by
  obtain ⟨_,_,l,hl,_,b,_,_,_,n,_,rfl⟩ := (ok ..).1 h
  obtain ⟨k,hk⟩ := limited_fam hl
  obtain ⟨_,r2,_⟩ := recorded_tables (inserted l.fam l.ledger i b) i
  have owner : (insertedWorld l i b).fam.dir.uaidAccounts u = some i.account := by
    have := (inserted_tables l.fam l.ledger i b).2.1
    rw [hu] at this
    show (recorded (inserted l.fam l.ledger i b) i).dir.uaidAccounts u = _
    rw [r2]
    exact (congrFun this u).trans (by simp [put])
  have man : (insertedWorld l i b).fam.dir.manifests.lookup u = some rows := by
    have : (inserted l.fam l.ledger i b).dir.manifests = l.fam.dir.manifests := by
      unfold inserted
      cases i.uaid <;> cases i.label <;> rfl
    show (recorded (inserted l.fam l.ledger i b) i).dir.manifests.lookup u = _
    rw [r2,this,hk]
    exact hr
  have mem := memberships (insertedWorld l i b).fam.dir u i.account rows owner man
  have final : (created {(insertedWorld l i b).fam with maintenance := n.fam} i).dir.bindings.uaidSpaces u =
      (rebuildMemberships (insertedWorld l i b).fam.dir u).bindings.uaidSpaces u := by
    unfold created
    rw [hu]
    rfl
  show (d,[i.account]) ∈ (created {(insertedWorld l i b).fam with maintenance := n.fam} i).dir.bindings.uaidSpaces u
  rw [final,mem]
  exact List.mem_filterMap.2 ⟨(d,m),hm,by simp [active,nonzero]⟩

isi "iroha.register" / "Account" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::impl Execute for Register<Account> {",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn precheck_register_account(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn precheck_account_bindings(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(crate) fn register_account(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_registration_controller(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_revealed_controller_admitted(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn ensure_account_alias_lease(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::pub(super) fn purge_stale_account_label_state(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(crate) fn ensure_clear_curve_admitted(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(crate) fn apply_multisig_registration_limits(",
    "crates/iroha_core/src/executor/root_scope.rs::pub fn execution_root_scope(",
    "crates/iroha_core/src/alias/mod.rs::pub fn authority_can_manage_account_alias(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn ensure_account_id_is_not_retired_rekey_predecessor(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn fx_corridor_registry(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn fx_registry_references_escrow(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn is_fx_corridor_escrow_account(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn ensure_not_rekeyed(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn reopen_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn rebuild_space_directory_bindings(&mut self, uaid: UniversalAccountId) {",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_account_alias_binding(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_account_rekey_record(",
    "crates/iroha_core/src/state.rs::pub(crate) fn record_account_controller(",
    "crates/iroha_core/src/state.rs::fn policy_within_record_bound("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [label_authority, unlabelled_permissionless]
  conservation := [conservation]
  invariant := [no_replay, uaid_fresh, uaid_stable, opaque_stable, reachable_once]
  property := [registered_tables, registered_controller, fee_free, small_multisig_requires_global,
    uaid_claim_counterexample]

end Iroha.Isi.Registry.AccountCreation
