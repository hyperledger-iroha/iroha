import Iroha.Isi.Asset.NumericFee
import Iroha.Isi.Asset.NumericFeeFrame

/-! Standalone transfer admission, transcript reservation, principal and deferred payment
observation. An explicit second entry into the same preparer serves the batch dispatcher. -/
namespace Iroha.Isi.Asset.Numeric

def ordinaryReceive (a : AccountId) (dst : AssetKey) (q : Nat) :=
  admit a dst.account (some (dst.definition,q))

def prepareUser (a : AccountId) (src dst : AssetKey) (q : Nat) : Prog State Plan :=
  prepare a src dst q true (ordinaryReceive a dst q) .payment none

def transferClass : Effects := {fam := true, moves := true, burns := true, authz := true, registers := true}

theorem prepareUser_within (a s t q) : (prepareUser a s t q).Within transferClass :=
  prepare_within transferClass rfl rfl _ _ _ _ _ _ _ _ (admit_within transferClass rfl rfl rfl rfl rfl a t.account (some (t.definition,q)))

/-- The Initial executor checks the submitted source with `can_transfer_asset`.
A matching signed swap uses the source owner as the effective debit authority.
Other non-owners need a registered account for the grant lookup. The numeric
handler then checks the current-scope key before applying its routing hint. -/
def transferOwner (w : W) (a : AccountId) (src : AssetKey) : Except Err AssetKey := do
  check (a == src.account || w.ledger.account a) .notFound
  check (sourceAuthority w a src) .unauthorized
  resolvedOwner w a src

theorem transferOwner_ok (w a src key) :
    transferOwner w a src = .ok key ↔
      (a = src.account ∨ w.ledger.account a = true) ∧ sourceAuthority w a src = true ∧
      Routing.resolve w.fam.routing w.ledger src = .ok key ∧ sourceAuthority w a key = true := by
  have step {α β : Type} {r : Except Err α} {f : α → Except Err β} {x : β} :
      (r >>= f) = .ok x ↔ ∃ y, r = .ok y ∧ f y = .ok x := by
    cases r <;> simp [Bind.bind,Except.bind]
  have gate {b : Bool} {e : Err} {u : Unit} : check b e = .ok u ↔ b = true := by
    cases b <;> simp [check]
  simp [transferOwner,resolvedOwner,step,gate,Pure.pure,Except.pure]

def Transfer.exec (a : AccountId) (src : AssetKey) (to : AccountId) (q : Nat) : Prog State Unit := do
  let dst := AssetKey.mk to src.definition .global
  let _ ← read (fun w => transferOwner w a src)
  let p ← prepare a src dst q true (ordinaryReceive a dst q) .payment none
  let hash ← read (fun w => lookup w.fam.callHash .policy)
  wrap a hash p

def Transfer.Transition (a : AccountId) (src : AssetKey) (to : AccountId) (q : Nat) (w v : W) : Prop :=
  let dst := AssetKey.mk to src.definition .global
  ∃ key p m hash, transferOwner w a src = .ok key ∧
    Prepared a src dst q true (ordinaryReceive a dst q) .payment none w p m ∧
    lookup m.fam.callHash .policy = .ok hash ∧
    Transcript.Wrapped transcriptLens maintenanceLens a hash [p.toTranscript] (applyPlan p false) m () v

theorem Transfer.ok (a s t q w v) :
    (Transfer.exec a s t q).run w = .ok ((),v) ↔ Transfer.Transition a s t q w v := by
  isi_ok [Transfer.exec,Transfer.Transition,read_ok,prepare_ok,wrap,Transcript.wrap_ok]

/-- Every user plan settles the holding authorized in the receiver hook's successor. -/
theorem prepared_user_authority {a s t q receive act purpose w p v}
    (ok : Prepared a s t q true receive act purpose w p v) :
    ∃ m, receive.run w = .ok ((),m) ∧ sourceAuthority m a p.source = true := by
  obtain ⟨_,m,⟨src,dst⟩,_,_,admitOk,keys,_,_,plan⟩ := ok
  refine ⟨m,admitOk,?_⟩
  rw [(prepared_endpoints plan).1]
  exact ((routedMovement_ok ..).mp keys).2 rfl

theorem Transfer.within (a s t q) : (Transfer.exec a s t q).Within transferClass := by
  let dst := AssetKey.mk t s.definition .global
  have hp := prepare_within transferClass rfl rfl a s dst q true (ordinaryReceive a dst q) .payment none
    (admit_within transferClass rfl rfl rfl rfl rfl a t (some (s.definition,q)))
  unfold Transfer.exec
  effects [read_within,hp,wrap_within transferClass rfl rfl]

theorem Transfer.authority (a s t q w v) (h : (Transfer.exec a s t q).run w = .ok ((),v)) :
    ∃ k, Routing.resolve w.fam.routing w.ledger s = .ok k ∧ sourceAuthority w a k := by
  obtain ⟨k,_,_,_,hk,_⟩ := (Transfer.ok ..).mp h
  exact ⟨k,((transferOwner_ok ..).mp hk).2.2⟩

/-- Admission can burn a configured creation fee. Supply conservation therefore includes all
actually executed burns in the shared event trace. The principal itself has zero supply delta. -/
theorem Transfer.conservation (a s t q w v) (h : (Transfer.exec a s t q).run w = .ok ((),v))
    (d : AssetDefId) : v.ledger.supply d + burnedBy d ((Transfer.exec a s t q).trace w) = w.ledger.supply d := by
  let es := (Transfer.exec a s t q).trace w
  have he : ∀ e ∈ es, transferClass.allows e = true := (Transfer.within ..).trace_allows w
  have noMint : ∀ e ∈ es, e.minted d = 0 := by
    intro e hs
    have := he e hs
    cases e <;> simp_all [transferClass,Effects.allows,LedgerEvent.minted]
  have zero (xs : List LedgerEvent) (h : ∀ e ∈ xs, e.minted d = 0) : mintedBy d xs = 0 := by
    induction xs with
    | nil => rfl
    | cons e rest ih =>
      change e.minted d + mintedBy d rest = 0
      rw [h e List.mem_cons_self, ih (fun x hx => h x (List.mem_cons_of_mem _ hx))]
  have hm := zero es noMint
  have hr : ∀ e ∈ es, e.retires d = false := by
    intro e hs
    have := he e hs
    cases e <;> simp_all [transferClass,Effects.allows,LedgerEvent.retires]
  have hs := run_supply h d hr
  change v.ledger.supply d + burnedBy d es = w.ledger.supply d + mintedBy d es at hs
  simpa only [hm,Nat.add_zero] using hs

/-- Deterministic transcript flush and reservation before a standalone transfer enters apply. -/
def ReservedFor (a : AccountId) (call : Nat) (p : Plan) (w entry : W) : Prop :=
  ∃ flushed reserved occ,
    Transcript.flushState w.fam.transcript w.fam.maintenance.transcripts = .ok flushed ∧
    Transcript.prepare flushed a call [p.toTranscript] = .ok (reserved,occ) ∧
    entry = {w with fam := {w.fam with
      maintenance := {w.fam.maintenance with transcripts := []}, transcript := reserved}}

/-- From the registered handler to the actual principal call: transcript reservation, payment
observation and both repeated settlements preserve precisely the ledger used for preparation. -/
theorem Transfer.no_stale_fee_delta {a s t q w v} (ok : (Transfer.exec a s t q).run w = .ok ((),v))
    (keyed : ∀ m, (ordinaryReceive a ⟨t,s.definition,.global⟩ q).run w = .ok ((),m) →
      Maintenance.Keyed m.fam.maintenance) :
    ∃ p prepared call entered r n applied m,
      Prepared a s ⟨t,s.definition,.global⟩ q true (ordinaryReceive a ⟨t,s.definition,.global⟩ q)
        .payment none w p prepared ∧
      lookup prepared.fam.callHash .policy = .ok call ∧ ReservedFor a call p prepared entered ∧
      Recorded p entered r ∧
      (settle p.source).run r = .ok ((),n) ∧ (settle p.destination).run n = .ok ((),applied) ∧
      (principal p).run applied = .ok ((),m) ∧ applied.ledger = prepared.ledger ∧
      aligned applied.ledger p = true := by
  obtain ⟨_,p,prepared,call,_,hp,hashOk,wrapped⟩ := (Transfer.ok ..).mp ok
  obtain ⟨ready,agreement⟩ := prepared_ready hp keyed
  obtain ⟨flushed,reserved,occ,_,flushOk,reserveOk,body,_⟩ := wrapped
  obtain ⟨r,n,x,m,observe,src,dst,principalOk,_⟩ := applyPlan_window body
  have ⟨hkey,hs,hd⟩ := ready
  let entered : W := {prepared with fam := {prepared.fam with
    transcript := reserved, maintenance := {prepared.fam.maintenance with transcripts := []}}}
  have enteredReady : ReadyPlan entered.fam.maintenance p := ⟨hkey,hs,hd⟩
  have same := ready_window_ledger enteredReady observe src dst
  exact ⟨p,prepared,call,entered,r,n,x,m,hp,hashOk,⟨flushed,reserved,occ,flushOk,reserveOk,rfl⟩,
    observe,src,dst,principalOk,same,same ▸ agreement⟩

theorem Transfer.positive {a s t q w v} (ok : (Transfer.exec a s t q).run w = .ok ((),v)) :
    q ≠ 0 := by
  obtain ⟨_,_,_,_,_,⟨_,_,_,_,pre,_⟩,_⟩ := (Transfer.ok ..).mp ok
  intro zero
  simp [preAdmission,zero,check,Bind.bind,Except.bind] at pre

namespace Transfer

/-- Projection of a successful `signed_debit` resolution for a direct SoraSwap call.
The signer, global asset, amount and address come from the checked call. The subject is
derived from the address. Signed-call authentication, image, ABI and custody checks are
assumptions of this projection. A completed mismatch supplies no debit. -/
structure SignedDebit where
  address : Nat
  subject : AccountId
  selector : String
  signer : AccountId
  definition : AssetDefId
  amount : Nat

/-- Initial executor inputs after the host has validated the effect's live binding.
Snapshot IDs represent equality of the complete authorization snapshots. The instruction
index counts only queued instructions, since each consumes the slot even on a mismatch.
The optional runtime context records the address, entrypoint and subject. -/
structure Origin where
  debit : Option SignedDebit
  genesis : Bool
  instructionIndex : Nat
  rootSnapshot : Option Nat
  effectSnapshot : Option Nat
  rootAnyone : Bool
  context : Option (Nat × String × AccountId)

def usesDebit (o : Origin) (a : AccountId) (s : AssetKey) (t : AccountId) (q : Nat) : Bool :=
  !o.genesis && o.instructionIndex == 0 && o.rootSnapshot.isSome &&
    o.effectSnapshot == o.rootSnapshot && o.rootAnyone && o.debit.any fun d =>
      o.context == some (d.address, d.selector, a) && a == d.subject &&
      s == ⟨d.signer, d.definition, .global⟩ && t == a && q != 0 &&
      (q == d.amount || (d.selector == "swap_exact_in" && q < d.amount))

/-- Only the native movement changes authority. Both branches use the same registered
transfer program, including receiver admission, custody, controls and the transcript. -/
def debitAuthority (o : Origin) (a : AccountId) (s : AssetKey) (t : AccountId) (q : Nat) :=
  if usesDebit o a s t q then s.account else a

theorem later_instruction (o : Origin) (a s t q) (later : o.instructionIndex ≠ 0) :
    exec (debitAuthority o a s t q) s t q = exec a s t q := by
  simp [debitAuthority, usesDebit, later]

/-- When the contract has no ordinary source authority, the signed input must match
and the owner's transfer must itself succeed. Only `swap_exact_in` permits a partial fill. -/
theorem grant_free_iff (o : Origin) (a s t q w v)
    (missing : ¬ ∃ k, Routing.resolve w.fam.routing w.ledger s = .ok k ∧ sourceAuthority w a k) :
    (exec (debitAuthority o a s t q) s t q).run w = .ok ((),v) ↔
      o.genesis = false ∧ o.instructionIndex = 0 ∧ o.rootSnapshot.isSome = true ∧
      o.effectSnapshot = o.rootSnapshot ∧ o.rootAnyone = true ∧
      (∃ d, o.debit = some d ∧ o.context = some (d.address, d.selector, a) ∧ a = d.subject ∧
        s = ⟨d.signer, d.definition, .global⟩ ∧ t = a ∧ q ≠ 0 ∧
        (q = d.amount ∨ d.selector = "swap_exact_in" ∧ q < d.amount)) ∧
      Transition s.account s t q w v := by
  have ordinary : (exec a s t q).run w ≠ .ok ((),v) := fun h => missing (authority a s t q w v h)
  have guarded : (exec (debitAuthority o a s t q) s t q).run w = .ok ((),v) ↔
      usesDebit o a s t q = true ∧ Transition s.account s t q w v := by
    by_cases h : usesDebit o a s t q = true
    · simp [debitAuthority, h, ok]
    · simp [debitAuthority, h, ordinary]
  rw [guarded]
  cases hd : o.debit <;> simp [usesDebit, hd, and_assoc]

end Transfer

isi "iroha.transfer" / "Asset" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset.rs::impl Execute for Transfer<Asset, Quantity, Account>",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn extract_transfer_asset(",
    "crates/iroha_core/src/executor/swap_output.rs::pub(super) fn signed_debit(",
    "crates/iroha_core/src/executor/swap_output.rs::fn resolve(",
    "crates/iroha_core/src/executor/swap_output.rs::fn input(",
    "crates/iroha_core/src/executor/swap_output.rs::pub(super) fn authorizes(",
    "crates/iroha_core/src/smartcontracts/ivm/host.rs::pub(crate) fn apply_to_transaction_with_lifecycle(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn execute_user_numeric_asset_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn transaction_user(",
    "crates/iroha_core/src/state.rs::fn stored_asset_definition<'world>(",
    "crates/iroha_core/src/state.rs::pub(crate) fn asset_quantity_fields<'world>(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericTransferPlan {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::impl PreparedNumericAssetMovement {",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn precheck_numeric_asset_transfer_delta_exact_with_control_policy(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn apply_prechecked_numeric_asset_transfer_delta_exact(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn prepare_privacy_reserve_allowance_update(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_resolved_numeric_asset_transfer_policies(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_user_numeric_asset_source_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_transfer_asset(",
    "crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(super) fn ensure_receiving_account(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub(crate) fn ensure_receiving_id_was_not_given_up(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn resolve_numeric_asset_transfer_scope(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn record_payment(",
    "crates/iroha_core/src/retail_fee.rs::fn settle_balance_until(",
    "crates/iroha_core/src/state/prepared_transfer_transcript.rs::pub(crate) fn apply_with_prepared_transfer_transcripts<T>(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn assert_numeric_spec_with(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_usage_policy_for_accounts<'a>(",
    "crates/iroha_core/src/state.rs::pub fn numeric_spec_for(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_numeric_asset_transfer_availability(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn check_numeric_asset_availability_for_nonzero_transfer(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_numeric_asset_holding_limit_for_account(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn active_control_record(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn prepare_outbound_asset_transfer_control_update(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn bucket_start_ms(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(super) fn prepare_retail_daily_usage_update(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub(crate) fn usage_for_exact_in_transaction(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub(crate) fn put_usage(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn read_with<",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode_record<",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn decode_usage(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::impl norito::core::DecodeRecordFields<Usage",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::fn quantity(",
    "crates/iroha_core/src/state/retail_daily_limit_state/admitted.rs::impl AdmittedUsage {",
    "crates/iroha_primitives/src/numeric/prepared_quantity.rs::impl<E> DecodeField<0, BigInt> for NumericPlanFields",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn transfer_source_dataspace_hint(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/retail_fee.rs::fn registry(",
    "crates/iroha_core/src/retail_fee.rs::fn project(",
    "crates/iroha_core/src/retail_fee.rs::fn funds_available(",
    "crates/iroha_core/src/retail_fee.rs::pub fn write_account("]
  model := Transfer.exec
  characterization := [Transfer.ok]
  effects := [Transfer.within]
  authority := [Transfer.authority,Transfer.grant_free_iff,Transfer.later_instruction]
  conservation := [Transfer.conservation]
  property := [Transfer.no_stale_fee_delta,Transfer.positive]

end Iroha.Isi.Asset.Numeric
