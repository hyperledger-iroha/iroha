import Iroha.Isi.Registry.MetadataCommon
import Iroha.Isi.Registry.TriggerPolicy

/-! Metadata of baseline and C10 triggers. On the baseline path the ID directory chooses the
typed store. C10 lookup has precedence. The transaction execution marker, active indexes and
eligibility generations are included. MetadataChanged events and the lifecycle journal that
encodes before/after images for block output are omitted. These results concern the handler's
world projection before block publication. A checked generation increment that would panic in
Rust has no successful successor and is represented by the arithmetic error class. -/
namespace Iroha.Isi.Registry.Metadata.Trigger

inductive Kind where
  | data | pipeline | time | byCall
  deriving DecidableEq

structure Action where
  owner : AccountId
  metadata : Fields
  /-- Contract call address/entrypoint. Other executable forms are not inspected here. -/
  invocation : Option (Nat × String)
  /-- None represents indefinite repetition. -/
  repeats : Option UInt32

structure C10Action where
  action : Action
  event : Kind

structure Payout where
  contract : Nat
  pool : Nat
  treasury : AccountId
  entry : String

structure Proposal where
  enacted : Bool
  payout : Option Payout

structure State where
  ctx : Context
  /-- The committed list of accounts that may register triggers. -/
  registrars : TriggerPolicy.Registrars
  /-- Governance proposals in storage iteration order. -/
  proposals : List Proposal
  ids : Nat → Option Kind
  rows : Kind → Nat → Option Action
  c10 : Nat → Option C10Action
  activeIds : Kind → Nat → Bool
  generation : UInt64
  eligibility : Nat → Option UInt64
  c10CapturePresent : Bool
  /-- Separate Norito JSON projections preserve the bool-then-u64 decode order. -/
  decodeBool : String → Option Bool
  decodeU64 : String → Option UInt64

def enabled (s : State) (r : Action) : Bool :=
  match r.metadata "__enabled" with
  | none => true
  | some x =>
    match s.decodeBool x with
    | some b => b
    | none => (s.decodeU64 x).any (· != 0)

def active (s : State) (r : Action) : Bool := r.repeats != some 0 && enabled s r

def binding (s : State) (addr : Nat) : Option Payout :=
  s.proposals.findSome? fun p =>
    if p.enacted then p.payout.filter (fun b => b.contract == addr || b.pool == addr) else none

def pinned (s : State) (id : Nat) : Bool := Id.run do
  let some r := s.rows .time id | return false
  let some (addr, entry) := r.invocation | return false
  let some b := binding s addr | return false
  return r.owner == b.treasury && entry == b.entry && enabled s r

def reserved (k : String) : Bool :=
  ["__registered_block_height", "__registered_at_ms", "__billing_deferred_at_ms",
   "__data_scope_authorization_v1",
   "__data_scope_authorization_grantee_v1", "__native_progress_remaining"].contains k

-- Only native Time maintenance can advance an unselected billing occurrence.
example : reserved "__billing_deferred_at_ms" = true := by decide

/-- The authoritative native row selected by the two-store lookup. -/
def target (s : State) (id : Nat) : Option (Kind × Action) :=
  ((s.c10 id).map (fun c => (c.event,c.action))).orElse (fun _ => (s.ids id).bind fun e =>
    (s.rows e id).map (fun r => (e,r)))

def token (id : Nat) : Perm := ⟨"CanModifyTriggerMetadata", [id]⟩

def admission (w : World State) (a : AccountId) (id : Nat) : Guards :=
  let who := (target w.fam id).map (fun x => x.2.owner)
  if w.fam.ctx.genesis then [] else
    [(who.isSome, .unauthorized)] ++
    (if who == some a then [] else
      [(w.ledger.account a, .notFound), (w.authz.holds a (token id), .unauthorized)])

def changed (row : Action) (k : String) (v : Option String) : Action :=
  {row with metadata := put row.metadata k v}

def reenabled (s : State) (id : Nat) (k : String) (v : Option String) : Bool :=
  (target s id).any fun (e,r) => e == .data && !active s r && active s (changed r k v)

/-- Writing a value asks the committed list about the submitting account. So does removing the enabled
flag, because a missing flag means enabled. Removing any other key stays open. -/
def listGuards (s : State) (a : AccountId) (k : String) (v : Option String) : Guards :=
  if v.isSome || k == "__enabled" then
    [(TriggerPolicy.admitted s.registrars (s.ctx.height == 1) false a, .unauthorized)]
  else []

def guards (w : World State) (a : AccountId) (id : Nat) (k : String) (v : Option String) : Guards :=
  let r := target w.fam id
  admission w a id ++
    [(!pinned w.fam id, .policy)] ++ listGuards w.fam a k v ++
    [(!reserved k, .policy), (k != "native_progress_attempts", .policy)] ++
    (match v with | some x => [(w.fam.ctx.fits x, .policy)] | none => []) ++
    [(r.isSome, .notFound)] ++
    (if v.isNone then [((r.bind (fun x => x.2.metadata k)).isSome, .notFound)] else []) ++
    (if reenabled w.fam id k v then [(decide (w.fam.generation.toNat + 1 < 2^64), .arithmetic)] else [])

def after (s : State) (id : Nat) (k : String) (v : Option String) : State :=
  let s' := match s.c10 id with
    | some c => {s with c10CapturePresent := true,
                         c10 := put s.c10 id (some {c with action := changed c.action k v})}
    | none => match s.ids id with
      | none => s
      | some e => match s.rows e id with
        | none => s
        | some r =>
          let next := changed r k v
          {s with rows := put s.rows e (put (s.rows e) id (some next)),
                  activeIds := put s.activeIds e (put (s.activeIds e) id (active s next))}
  if reenabled s id k v then
    {s' with generation := s.generation + 1,
             eligibility := put s.eligibility id (some (s.generation + 1))}
  else s'

def exec (a : AccountId) (id : Nat) (k : String) (v : Option String) : Prog State Unit :=
  update (fun w => guards w a id k v) (fun w => after w.fam id k v)

theorem ok_iff (a id k v) (w w' : World State) :
    (exec a id k v).run w = .ok ((), w') ↔
    (∀ g ∈ guards w a id k v, g.1 = true) ∧ w' = {w with fam := after w.fam id k v} :=
  update_ok _ _ _ _

theorem within (a id k v) : (exec a id k v).Within Effects.tables := update_within _ _

def Authorized (w : World State) (a : AccountId) (id : Nat) : Prop :=
  w.fam.ctx.genesis = true ∨ (target w.fam id).map (fun x => x.2.owner) = some a ∨
    w.ledger.account a = true ∧ w.authz.holds a (token id) = true

theorem authority (a id k v) {w w' : World State} (h : (exec a id k v).run w = .ok ((),w')) :
    Authorized w a id := by
  have allg := ((ok_iff _ _ _ _ _ _).1 h).1
  have g : ∀ p ∈ admission w a id, p.1 = true := fun p hp =>
    allg p (by simp only [guards, List.mem_append]; grind)
  by_cases hg : w.fam.ctx.genesis = true
  · exact Or.inl hg
  by_cases ho : (target w.fam id).map (fun x => x.2.owner) = some a
  · exact Or.inr (Or.inl ho)
  exact Or.inr (Or.inr ⟨g (w.ledger.account a, .notFound) (by simp [admission, hg, ho]),
    g (w.authz.holds a (token id), .unauthorized) (by simp [admission, hg, ho])⟩)

/-- After block 1 a written value, and the removal of the enabled flag, come from an account that the
committed list lets through. -/
theorem written_admitted (a id k v) {w w' : World State} (writes : v.isSome ∨ k = "__enabled")
    (h : (exec a id k v).run w = .ok ((),w')) :
    w.fam.ctx.height = 1 ∨ w.fam.registrars = .absent ∨ ∃ l, w.fam.registrars = .listed l ∧ a ∈ l := by
  have hp := ((ok_iff _ _ _ _ _ _).1 h).1
    (TriggerPolicy.admitted w.fam.registrars (w.fam.ctx.height == 1) false a, .unauthorized)
    (by simp [guards, listGuards, writes])
  simpa [TriggerPolicy.admitted_iff] using hp

/-- A change rewrites the metadata of its own target. Every other trigger stays as it was. -/
theorem target_after (s : State) (id k v q) : target (after s id k v) q =
    if q = id then (target s id).map (fun x => (x.1, changed x.2 k v)) else target s q := by
  have other (e : Kind) (x : Option Action) (e' : Kind) (ne : q ≠ id) :
      put s.rows e (put (s.rows e) id x) e' q = s.rows e' q := by
    unfold put; split
    · rename_i same; subst same; simp [ne]
    · rfl
  cases hc : s.c10 id with
  | some c =>
    by_cases eq : q = id
    · subst eq; simp only [after, hc]; split <;> simp only [target, hc, put, if_true] <;> rfl
    · simp only [after, hc]; split <;> simp only [target, put, eq, if_false]
  | none =>
    cases hi : s.ids id with
    | none =>
      by_cases eq : q = id
      · subst eq; simp only [after, hc, hi]; split <;> simp only [target, hc, hi, if_true] <;> rfl
      · simp only [after, hc, hi]; split <;> simp only [target]
    | some e =>
      cases hr : s.rows e id with
      | none =>
        by_cases eq : q = id
        · subst eq; simp only [after, hc, hi, hr]; split <;> simp only [target, hc, hi, if_true] <;>
            simp only [Option.bind, hr] <;> rfl
        · simp only [after, hc, hi, hr]; split <;> simp only [target]
      | some r =>
        by_cases eq : q = id
        · subst eq; simp only [after, hc, hi, hr]; split <;> simp only [target, hc, hi, if_true] <;>
            simp only [Option.bind, put, if_true, hr] <;> rfl
        · simp only [after, hc, hi, hr]; split <;> simp only [target, other _ _ _ eq]

/-- What a metadata change leaves alone: which triggers exist, their owners and their repeats. -/
def outline (s : State) (id : Nat) : Option (Kind × AccountId × Option UInt32) :=
  (target s id).map fun x => (x.1, x.2.owner, x.2.repeats)

theorem outline_kept (a id k v) {w w' : World State} (h : (exec a id k v).run w = .ok ((),w')) (q : Nat) :
    outline w'.fam q = outline w.fam q := by
  obtain ⟨_, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  simp only [outline, target_after]
  split
  · rename_i same; subst same; cases target w.fam q <;> rfl
  · rfl

/-- Whether a stored trigger can run. -/
def running (s : State) (id : Nat) : Bool := (target s id).any fun x => active s x.2

/-- Removing any key but the enabled flag neither wakes nor stops a trigger. -/
theorem running_kept (a id k) (other : k ≠ "__enabled") {w w' : World State}
    (h : (exec a id k none).run w = .ok ((),w')) (q : Nat) : running w'.fam q = running w.fam q := by
  obtain ⟨_, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  have codec (r : Action) : active (after w.fam id k none) r = active w.fam r := by
    have b : (after w.fam id k none).decodeBool = w.fam.decodeBool := by
      unfold after; dsimp only; repeat' split
      all_goals rfl
    have n : (after w.fam id k none).decodeU64 = w.fam.decodeU64 := by
      unfold after; dsimp only; repeat' split
      all_goals rfl
    simp only [active, enabled, b, n]
  have flag (r : Action) : active w.fam (changed r k none) = active w.fam r := by
    simp [active, enabled, changed, put, other.symm]
  simp only [running, codec, target_after]
  split
  · rename_i same; subst same; cases target w.fam q <;> simp [flag]
  · rfl

theorem generation_after (s : State) (id k v) :
    (after s id k v).generation = if reenabled s id k v then s.generation + 1 else s.generation := by
  unfold after
  split <;> simp_all
  repeat first | rfl | split

theorem generation_monotone (a id k v) {w w' : World State} (h : (exec a id k v).run w = .ok ((), w')) :
    w.fam.generation.toNat ≤ w'.fam.generation.toNat := by
  obtain ⟨g, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  simp only [generation_after]
  by_cases re : reenabled w.fam id k v = true
  · have bound := g (decide (w.fam.generation.toNat + 1 < 2^64), .arithmetic) (by simp [guards, re])
    simp only [decide_eq_true_eq] at bound
    simp [re, UInt64.toNat_add, Nat.mod_eq_of_lt bound]
  · simp [re]

inductive Step : World State → World State → Prop
  | metadata (a id k v) (h : (exec a id k v).run w = .ok ((),w')) : Step w w'

theorem reachable_eligibility_generation {w w' : World State} (h : Reach Step w w') :
    w.fam.generation.toNat ≤ w'.fam.generation.toNat := by
  induction h with
  | refl => exact Nat.le_refl _
  | next _ hs ih => cases hs with | metadata _ _ _ _ he => exact Nat.le_trans ih (generation_monotone _ _ _ _ he)

namespace Set
def run (a : AccountId) (id : Nat) (k : String) (val : String) : Prog State Unit := exec a id k (some val)
theorem characterization (a id k val) (w w' : World State) :
    (run a id k val).run w = .ok ((), w') ↔
    (∀ g ∈ guards w a id k (some val), g.1 = true) ∧ w' = {w with fam := after w.fam id k (some val)} :=
  ok_iff _ _ _ _ _ _
theorem effect (a id k val) : (run a id k val).Within Effects.tables := within _ _ _ _
theorem authorized (a id k val) {w w' : World State} (h : (run a id k val).run w = .ok ((),w')) :
    Authorized w a id := authority _ _ _ _ h
theorem admitted (a id k val) {w w' : World State} (h : (run a id k val).run w = .ok ((),w')) :
    w.fam.ctx.height = 1 ∨ w.fam.registrars = .absent ∨ ∃ l, w.fam.registrars = .listed l ∧ a ∈ l :=
  written_admitted _ _ _ _ (Or.inl rfl) h
theorem generation (a id k val) {w w' : World State} (h : (run a id k val).run w = .ok ((),w')) :
    w.fam.generation.toNat ≤ w'.fam.generation.toNat := generation_monotone _ _ _ _ h
isi "iroha.set_key_value" / "Trigger" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::impl Execute for SetKeyValue<Trigger>",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn trigger_belongs_to(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_trigger_metadata_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_trigger_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn is_enacted_validation_fee_payout_trigger(",
    "crates/iroha_core/src/validation_fee.rs::fn enacted_payout_binding_for_contract<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(super) fn ensure_metadata_key_is_not_reserved(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn trigger_enabled_from_value<E>(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn try_inspect_by_id_mut<F, R, E>(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn set_active_id_by_event_type(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn advance_registration_generation(",
    "crates/iroha_core/src/state/c10_trigger_runtime.rs::pub(crate) fn update_c10_trigger<R>(",
    "crates/iroha_core/src/state/c10_execution.rs::pub(crate) fn mark_c10_execution(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(super) fn ensure_admitted(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [authorized, admitted]
  invariant := [generation]
end Set

namespace Remove
def run (a : AccountId) (id : Nat) (k : String) : Prog State Unit := exec a id k none
theorem characterization (a id k) (w w' : World State) :
    (run a id k).run w = .ok ((), w') ↔
    (∀ g ∈ guards w a id k none, g.1 = true) ∧ w' = {w with fam := after w.fam id k none} :=
  ok_iff _ _ _ _ _ _
theorem effect (a id k) : (run a id k).Within Effects.tables := within _ _ _ _
theorem authorized (a id k) {w w' : World State} (h : (run a id k).run w = .ok ((),w')) :
    Authorized w a id := authority _ _ _ _ h
/-- Removing the enabled flag can wake a disabled trigger, so the list is asked. -/
theorem admitted (a id) {w w' : World State} (h : (run a id "__enabled").run w = .ok ((),w')) :
    w.fam.ctx.height = 1 ∨ w.fam.registrars = .absent ∨ ∃ l, w.fam.registrars = .listed l ∧ a ∈ l :=
  written_admitted _ _ _ _ (Or.inr rfl) h
/-- The open removals, of every other key, neither wake nor stop a trigger. -/
theorem open_removal (a id k) (other : k ≠ "__enabled") {w w' : World State}
    (h : (run a id k).run w = .ok ((),w')) (q : Nat) : running w'.fam q = running w.fam q :=
  running_kept _ _ _ other h q
/-- A removal neither adds a trigger nor gives one more repeats. -/
theorem outline (a id k) {w w' : World State} (h : (run a id k).run w = .ok ((),w')) (q : Nat) :
    Trigger.outline w'.fam q = Trigger.outline w.fam q := outline_kept _ _ _ _ h q
theorem generation (a id k) {w w' : World State} (h : (run a id k).run w = .ok ((),w')) :
    w.fam.generation.toNat ≤ w'.fam.generation.toNat := generation_monotone _ _ _ _ h
isi "iroha.remove_key_value" / "Trigger" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::impl Execute for RemoveKeyValue<Trigger>",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn trigger_belongs_to(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_trigger_metadata_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_trigger_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn is_enacted_validation_fee_payout_trigger(",
    "crates/iroha_core/src/validation_fee.rs::fn enacted_payout_binding_for_contract<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(super) fn ensure_metadata_key_is_not_reserved(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn trigger_enabled_from_value<E>(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn try_inspect_by_id_mut<F, R, E>(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn set_active_id_by_event_type(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn advance_registration_generation(",
    "crates/iroha_core/src/state/c10_trigger_runtime.rs::pub(crate) fn update_c10_trigger<R>(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/registration_policy.rs::pub(super) fn ensure_admitted(",
    "crates/iroha_data_model/src/parameter/trigger_registration.rs::pub fn registrars(",
    "crates/iroha_core/src/state/c10_execution.rs::pub(crate) fn mark_c10_execution("]
  model := run
  characterization := [characterization]
  effects := [effect]
  authority := [authorized, admitted]
  invariant := [generation, outline, open_removal]
end Remove

end Iroha.Isi.Registry.Metadata.Trigger
