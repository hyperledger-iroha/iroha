import Iroha.Isi.Registry.TriggerRegistrationRights

/-! Baseline RegisterBox::Trigger, including the Initial executor's boxed branch. The native
registration call has no preauthorized contract subject and captures ordinary deferred consent.
The Created event, lifecycle journal and nonconsensus prepared-VM cache allocation are omitted.
Checked increments that would panic in Rust have no successful successor in this model. -/
namespace Iroha.Isi.Registry.TriggerRegistration
open Metadata (put Guards update)

def outputGuards (s : State) (r : Action) : Guards :=
  [(s.output.valid s.codec.terminalBytes,.policy)] ++
  (if (s.ids r.id).isSome || (s.c10 r.id).isSome then [] else
    let k := r.filter.kind
    match k with
    | .pipeline | .time =>
      let cap := if k == .time then s.output.time else s.output.pipeline
      [(decide (total s k < 2^32),.arithmetic), (decide (total s k < cap.toNat),.policy)]
    | _ => [])

def scopeGuards (w : World State) (a : AccountId) (r : Action) : Guards :=
  match r.filter with
  | .data f => [(owns w.fam r.owner f || global w.authz a r.owner,.unauthorized),
     (decide (total w.fam .data < 4096),.policy), (decide (combinedData w.fam r.owner < 64),.policy)]
  | _ => []

def metadataGuards (s : State) (r : Action) : Guards :=
  let bound := (s.metadataBound.map UInt64.toNat).getD 1048576
  r.metadata.toList.flatMap (fun (k,v) =>
    [(!Metadata.Trigger.reserved k,.policy), (decide (v.utf8ByteSize ≤ bound),.policy)])

def actionGuards (s : State) (r : Action) : Guards :=
  (match r.filter with
  | .schedule _ (some n) => [(n != 0,.policy),(decide (s.cadence ≤ n),.policy)]
  | _ => []) ++
  [(r.retryPolicy.isNone || r.filter.isSchedule,.policy), ((progress s r).isSome,.malformed)] ++
  (if (progress s r).join.isSome then [(s.depth == 0,.policy),(r.filter.isSchedule,.policy)] else []) ++
  [(r.filter.kind != .time || !r.body.calls.any (pinned s),.policy),
   (r.filter != .pipeline .other,.policy)] ++ metadataGuards s r ++
  (match r.filter with
   | .schedule _ none => [(r.repeats == some 1,.arithmetic)] | _ => [])

def wellFormed (s : State) (m : Fields) : Bool :=
  let g := m.get? "__data_scope_authorization_grantee_v1"
  match (m.get? "__data_scope_authorization_v1").bind s.codec.u64 with
  | some 0 => g.isNone
  | some 1 => (g.bind s.codec.decodeAccount).isSome
  | _ => false

def storeGuards (s : State) (a : AccountId) (r : Action) : Guards :=
  (match r.filter with
  | .data _ => [((s.ids r.id).isNone,.alreadyExists), (wellFormed s (metadata s a r),.policy),
       (decide (baselineCount s .data < 4096),.policy), (decide (ownedData s r.owner < 64),.policy)]
  | .schedule .. | .precommit => [(decide (baselineCount s .time < 4096) || (s.ids r.id).isSome,.policy)]
  | _ => []) ++
  [((s.ids r.id).isNone,.alreadyExists)] ++
  (match r.body with
   | .ivm p => [((s.blobs (s.codec.blobHash p.bytes)).all (fun b => b.2.2.toNat < 2^64-1),.arithmetic)]
   | .proved _ => [(false,.closed)] | _ => []) ++
  [(decide (s.generation.toNat < 2^64-1),.arithmetic)]

def guards (w : World State) (a : AccountId) (r : Action) : Guards :=
  let s := w.fam
  let iw := ironwood s.ironwoodGroups s.consentContext.executing.installed
  [(admitted s false a,.unauthorized), (!r.body.items.needsIronwood || iw,.policy)] ++ outputGuards s r ++
    [(r.repeats != some 0,.policy), (!r.body.items.signedDebit iw 65,.policy)] ++
    r.body.policy r.metadata.toList s.cycleBound ++ scopeGuards w a r ++
    [(authority w a r.owner,.unauthorized)] ++ actionGuards s r ++
    [((s.c10 r.id).isNone,.alreadyExists), ((prepare s r).isSome,.policy)] ++ storeGuards s a r

def after (w : World State) (a : AccountId) (r : Action) : State :=
  let s := w.fam
  let k := r.filter.kind
  let ref := (loaded s r.body).getD default
  let row : Row := ⟨r.owner, r.repeats, r.retryPolicy, none, r.filter, r.filterEncoding,
    metadata s a r, ref, match ref with | .ivm _ => none | _ => s.codec.inlineDigest ref⟩
  let next := s.generation + 1
  let keys := match r.filter with | .data f => f.keys | _ => []
  { s with rows := put s.rows k ((s.rows k).insert r.id row)
           ids := put s.ids r.id (some k)
           active := put s.active k (put (s.active k) r.id (active s r))
           generation := next
           generations := put s.generations r.id (some next)
           eligibility := if k == .data then
             put s.eligibility r.id (some (if active s r then next else UInt64.ofNat (2^64-1))) else s.eligibility
           postings := fun key id => (keys.contains key && r.id == id) || s.postings key id
           blobs := match r.body with
             | .ivm p =>
               let h := s.codec.blobHash p.bytes
               let value := match s.blobs h with
                 | some (bytes, code, count) => (bytes, code, count+1)
                 | none => (p.bytes,s.codec.codeHash p.bytes,1)
               put s.blobs h (some value)
             | _ => s.blobs
           consents := match (prepare s r).join with
             | some consent => put s.consents r.id (some consent)
             | none => s.consents
           permissions := if s.consentContext.height == 1 then s.permissions else
             {s.permissions with cache := put s.permissions.cache a (some (summary w a))} }

def register (a : AccountId) (r : Action) : Prog State Unit :=
  update (fun w => guards w a r) (fun w => after w a r)

theorem register_ok (a r) (w w' : World State) :
    (register a r).run w = .ok ((),w') ↔
      (∀ g ∈ guards w a r, g.1 = true) ∧ w' = {w with fam := after w a r} :=
  Metadata.update_ok ..

theorem register_within (a r) : (register a r).Within Effects.tables := Metadata.update_within _ _

theorem register_authority {w w' : World State} {a r} (h : (register a r).run w = .ok ((),w')) :
    w.fam.consentContext.height = 1 ∨ a = r.owner ∨ r.owner ∈ (summary w a).registerAuthorities := by
  have hg := ((register_ok ..).1 h).1
  have hp := hg (authority w a r.owner,.unauthorized) (by simp [guards])
  simpa [authority, Bool.or_eq_true, or_assoc] using hp

theorem register_authority_token {w w' : World State} {a r} (sound : CacheSound w)
    (h : (register a r).run w = .ok ((),w')) :
    w.fam.consentContext.height = 1 ∨ a = r.owner ∨ w.authz.holds a ⟨"CanRegisterTrigger",[r.owner.id]⟩ = true := by
  simpa [summary_right w sound] using register_authority h

/-- After block 1 the submitting account itself must be let through by the committed list. Owning the
trigger or holding `CanRegisterTrigger` does not replace it. -/
theorem register_admitted {w w' : World State} {a r} (h : (register a r).run w = .ok ((),w')) :
    w.fam.consentContext.height = 1 ∨ w.fam.registrars = .absent ∨
      ∃ l, w.fam.registrars = .listed l ∧ a ∈ l := by
  have hp := ((register_ok ..).1 h).1 (admitted w.fam false a,.unauthorized) (by simp [guards])
  simpa [admitted, TriggerPolicy.admitted_iff] using hp

theorem register_data_scope {w w' : World State} {a r f} (h : (register a r).run w = .ok ((),w'))
    (hf : r.filter = .data f) :
    (owns w.fam r.owner f = true ∨ global w.authz a r.owner = true) ∧
    total w.fam .data < 4096 ∧ combinedData w.fam r.owner < 64 := by
  have hg := ((register_ok ..).1 h).1
  have hs : ∀ g ∈ scopeGuards w a r, g.1 = true :=
    fun g mem => hg g (by simp only [guards, List.mem_append, List.mem_cons]; simp [mem])
  simpa [scopeGuards,hf] using hs

theorem registered_id {w w' : World State} {a r} (h : (register a r).run w = .ok ((),w')) :
    w.fam.ids r.id = none ∧ w'.fam.ids r.id = some r.filter.kind ∧
    w'.fam.generations r.id = some (w.fam.generation + 1) := by
  obtain ⟨hg,rfl⟩ := (register_ok ..).1 h
  have hp := hg ((w.fam.ids r.id).isNone,.alreadyExists) (by simp [guards,storeGuards])
  exact ⟨by simpa using hp, by simp [after,put], by simp [after,put]⟩

/-- Whenever consent is captured, the persisted record binds the registered owner and passes
the restriction checks in both the canonical and the actual executing selection. -/
theorem registered_consent_checked {w w' : World State} {a r record}
    (ok : (register a r).run w = .ok ((),w')) (captured : prepare w.fam r = some (some record)) :
    w'.fam.consents r.id = some record ∧ record.authority = r.owner ∧
    DeferredCapture.checkAt record.expectation w.fam.consentContext.canonical w.fam.consentContext.height = true ∧
    DeferredCapture.checkAt record.expectation w.fam.consentContext.executing w.fam.consentContext.height = true := by
  obtain ⟨_,rfl⟩ := (register_ok ..).1 ok
  refine ⟨by simp [after,captured,put], ?_⟩
  cases hen : DeferredCapture.enabled w.fam.consentContext with
  | none => simp [prepare,hen] at captured
  | some enabled =>
    cases enabled with
    | false => simp [prepare,hen] at captured
    | true =>
      cases hr : loaded w.fam r.body with
      | none => simp [prepare,hen,hr] at captured
      | some ref =>
        cases hed : w.fam.codec.consentIdentity ref with
        | none => simp [prepare,hen,hr,hed] at captured
        | some identity =>
          cases hc : DeferredCapture.prepare w.fam.consentContext r.body.items.wires r.body.opaqueConsent with
          | none => simp [prepare,hen,hr,hc] at captured
          | some opt =>
            cases opt with
            | none => simp [prepare,hen,hr,hed,hc] at captured
            | some e =>
              have hr : (⟨r.owner,identity,e⟩ : Consent) = record := by
                simpa [prepare,hen,hr,hed,hc] using captured
              subst record
              exact ⟨rfl, DeferredCapture.prepared_checks_both hc⟩

inductive Step : World State → World State → Prop where
  | install {w w' a r} : (register a r).run w = .ok ((),w') → Step w w'

theorem register_cache_sound {w w' : World State} {a r} (sound : CacheSound w)
    (ok : (register a r).run w = .ok ((),w')) : CacheSound w' := by
  obtain ⟨_, rfl⟩ := (register_ok ..).1 ok
  intro who c read hydrated o
  by_cases genesis : w.fam.consentContext.height = 1
  · exact sound who c (by simpa [after,genesis] using read) hydrated o
  · by_cases same : who = a
    · subst who
      have eq : summary w a = c := by simpa [after,genesis,put] using read
      subst c
      exact summary_right w sound a o
    · exact sound who c (by simpa [after,genesis,put,same] using read) hydrated o

theorem reachable_cache_sound {w w' : World State} (sound : CacheSound w)
    (h : Metadata.Reach Step w w') : CacheSound w' := by
  induction h with
  | refl => exact sound
  | next _ step ih => cases step with | install ok => exact register_cache_sound ih ok

/-- Successful registration histories retain every earlier ID and its original event family. -/
theorem reachable_registered {w w' : World State} (h : Metadata.Reach Step w w') {id k}
    (old : w.fam.ids id = some k) : w'.fam.ids id = some k := by
  induction h with
  | refl => exact old
  | next _ step ih =>
    cases step with
    | @install a r ok =>
      by_cases eq : id = r.id
      · have missing := (registered_id ok).1
        rw [←eq, ih] at missing
        contradiction
      · obtain ⟨_,rfl⟩ := (register_ok ..).1 ok
        simpa [after,put,eq] using ih

isi "iroha.register" / "Trigger" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::impl Execute for Register<Trigger>",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn registration_metadata(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(super) fn ensure_admitted(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::fn read(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn register_trigger_internal_with_consent(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn account_owns_data_trigger_scope(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn enforce_data_trigger_scope_and_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn enforce_ivm_trigger_program_policy(",
    "crates/ivm_abi/src/metadata/program_header.rs::pub(super) fn parse(",
    "crates/iroha_core/src/smartcontracts/ivm.rs::pub(crate) fn validate_zk_trace_bound(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn enforce_trigger_metadata_limits(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn add_data_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn add_time_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn add_to<F:",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn data_trigger_filter_index_keys(",
    "crates/iroha_core/src/state/output_capacity.rs::pub(crate) fn validate_execution_output_registration(",
    "crates/iroha_data_model/src/block/output_budget.rs::pub fn maximum_network_inputs(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn is_enacted_validation_fee_payout_invocation(",
    "crates/iroha_core/src/deferred_authority.rs::fn instructions_derive_sccp_outbound_record",
    "crates/iroha_core/src/runtime/ironwood/admission.rs::pub(crate) fn instruction_requires_ironwood(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn prepare_trigger_action(",
    "crates/iroha_core/src/state.rs::fn ensure_permission_summary(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/deferred_authority.rs::fn is_sccp_signed_debit(",
    "crates/iroha_core/src/deferred_authority.rs::fn registered_trigger_executable("]
  model := register
  characterization := [register_ok]
  effects := [register_within]
  authority := [register_authority, register_authority_token, register_data_scope, register_admitted]
  invariant := [registered_id, registered_consent_checked, register_cache_sound]

end Iroha.Isi.Registry.TriggerRegistration
