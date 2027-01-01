import Iroha.Isi.Registry.TriggerExecutionDfs

/-! Composition of boxed Initial admission, use-time lookup, invocation under the registered
owner, depth-first traversal, publication of the original caller's event and conditional
repeat consumption. Child instruction/VM execution is the explicit Runtime interface.
All value movement by that interface uses Core ledger events. -/
namespace Iroha.Isi.Registry.TriggerExecution
open Metadata (checks checks_ok)

def publish (w : World State) (id : Nat) (a : AccountId) (args : String) : World State :=
  {w with fam := {w.fam with published := w.fam.published ++ [.called id a args]}}

def finish (w : World State) (id : Nat) (a : AccountId) (args : String) (saved : UInt64) :=
  project w (settle (publish w id a args) id saved)

def execute (rt : Runtime) (a : AccountId) (id : Nat) (args : String) : Prog State Unit := do
  let w ← view
  let gate := gateWorld w id
  checks (TriggerCall.guards a id args gate)
  let saved := generation w.fam id
  setFam (admitted w a id)
  let r ← expect (row w.fam .byCall id) .notFound
  invoke rt id r (.manual id a args) 0
  cascade rt
  let post ← view
  setTables (settle (publish post id a args) id saved)

private theorem unit_exists {p : Unit → Prop} : (∃ u, p u) ↔ p () :=
  ⟨fun ⟨(),h⟩ => h, fun h => ⟨(),h⟩⟩

/-- The intermediate worlds are the successful child invocation and its entire DFS. The
successor is the exact published and settled post-DFS world. -/
theorem execute_ok (rt a id args) (w w' : World State) :
    (execute rt a id args).run w = .ok ((),w') ↔
      (∀ g ∈ TriggerCall.guards a id args (gateWorld w id), g.1 = true) ∧
      ∃ r, row w.fam .byCall id = some r ∧
      ∃ body, (invoke rt id r (.manual id a args) 0).run {w with fam := admitted w a id} = .ok ((),body) ∧
      ∃ post, (cascade rt).run body = .ok ((),post) ∧ w' = finish post id a args (generation w.fam id) := by
  isi_ok [execute,checks_ok,setTables_ok,finish,project,unit_exists]

theorem execute_within (rt a id args) {c : Effects} (hf : c.fam = true) (ha : c.authz = true)
    (children : ∀ i, (rt.child i).Within c) : (execute rt a id args).Within c := by
  unfold execute
  effects [Prog.Within.setFam hf, Metadata.checks_within, invoke_within rt _ _ _ _ hf children,
    cascade_within rt hf ha children, setTables_within _ hf ha]

theorem execute_authority {rt a id args w w'} (h : (execute rt a id args).run w = .ok ((),w')) :
    let g := gateWorld w id
    Trigger.initial g.fam.triggers = true ∨ Trigger.owner g.fam.triggers id = some a ∨
    w.ledger.account a = true ∧ w.authz.holds a ⟨"CanExecuteTrigger",[id]⟩ = true := by
  have gs := ((execute_ok ..).1 h).1
  let g := gateWorld w id
  exact TriggerCall.authority ((TriggerCall.admit_ok a id args g {g with fam := TriggerCall.beforeBody a id g}).2 ⟨gs,rfl⟩)

theorem execute_use_time_authority {rt a id args w w'} (h : (execute rt a id args).run w = .ok ((),w')) :
    let g := gateWorld w id
    ∃ r, TriggerCall.action g.fam id = some r ∧ r.enabled.read = true ∧
      (g.fam.detail r.payload).repeats ≠ some 0 ∧
      (r.owner = a ∨ id ∈ (TriggerCall.hydrated g.fam.triggers.permissions w.authz a).executeTriggers) := by
  let g := gateWorld w id
  exact TriggerCall.use_time_authority ((TriggerCall.admit_ok a id args g {g with fam := TriggerCall.beforeBody a id g}).2
    ⟨((execute_ok ..).1 h).1,rfl⟩)

/-- If the body or any chained callback changes the generation, completion publishes the event
and preserves the entire post-DFS registry, permission state, and ledger. -/
theorem execute_replacement {rt a id args w w'} (h : (execute rt a id args).run w = .ok ((),w')) :
    ∃ r body post, row w.fam .byCall id = some r ∧
    (invoke rt id r (.manual id a args) 0).run {w with fam := admitted w a id} = .ok ((),body) ∧
    (cascade rt).run body = .ok ((),post) ∧
    (generation post.fam id ≠ generation w.fam id → w' = publish post id a args) := by
  obtain ⟨_, r, hr, body, hb, post, hd, rfl⟩ := (execute_ok ..).1 h
  refine ⟨r,body,post,hr,hb,hd,?_⟩
  intro changed
  unfold finish
  rw [replaced_settles_unchanged (publish post id a args) id (generation w.fam id) changed]
  rfl

structure Completed where
  before : World State
  afterWorld : World State
  caller : AccountId
  id : Nat
  args : String

inductive History (rt : Runtime) : World State → List Completed → World State → Prop where
  | nil (w) : History rt w [] w
  | add {start log w w' a id args} : History rt start log w →
      (execute rt a id args).run w = .ok ((),w') →
      History rt start (⟨w,w',a,id,args⟩ :: log) w'

/-- Every completed manual invocation in any successful history records a post-cascade
snapshot for which a replaced ID escapes the earlier incarnation's repeat debit. -/
theorem reachable_replacements {rt start log w} (h : History rt start log w) :
    ∀ c ∈ log, ∃ r body post, row c.before.fam .byCall c.id = some r ∧
    (invoke rt c.id r (.manual c.id c.caller c.args) 0).run
      {c.before with fam := admitted c.before c.caller c.id} = .ok ((),body) ∧
    (cascade rt).run body = .ok ((),post) ∧
    (generation post.fam c.id ≠ generation c.before.fam c.id → c.afterWorld = publish post c.id c.caller c.args) := by
  induction h with
  | nil => simp
  | add _ ok ih =>
    intro c hm
    rcases List.mem_cons.mp hm with rfl | old
    · exact execute_replacement ok
    · exact ih c old

/-- Numerical effects are exactly replayed from the child program's issued ledger events. -/
theorem execute_backed {rt a id args w w'} (h : (execute rt a id args).run w = .ok ((),w'))
    {keys : List AssetKey} (unique : keys.Nodup)
    (covers : ∀ k ∈ touchedKeys ((execute rt a id args).trace w), k ∈ keys)
    (before : w.ledger.Backed keys) : w'.ledger.Backed keys :=
  run_backed h unique covers before

isi "iroha.execute_trigger" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::impl Execute for ExecuteTrigger",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn enforce_payload_limit(",
    "crates/iroha_core/src/state.rs::pub(crate) fn execute_called_trigger(",
    "crates/iroha_core/src/state.rs::fn execute_trigger_event(",
    "crates/iroha_core/src/state.rs::fn execute_data_triggers_dfs_within_journal(",
    "crates/iroha_core/src/state.rs::fn capture_data_event_scan(",
    "crates/iroha_core/src/state.rs::fn next_data_trigger_match(",
    "crates/iroha_core/src/state.rs::fn charge_trigger_work_gas(",
    "crates/iroha_core/src/state.rs::fn decrease_trigger_repeats_and_cleanup(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn decrease_repeats",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn remove_zeros<",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set_lifecycle_journal.rs::pub(super) fn lifecycle_remove_depleted(",
    "crates/iroha_core/src/state/c10_trigger_runtime.rs::pub(super) fn consume_c10_repeat(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_c10_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_trigger_associated_permissions_for_ids(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn is_permission_trigger_associated_with_any(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn trigger_expectation(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn trigger_ready_in_transaction(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority("]
  model := execute
  characterization := [execute_ok]
  effects := [execute_within]
  authority := [execute_authority,execute_use_time_authority]
  conservation := [execute_backed]
  invariant := [execute_replacement]

end Iroha.Isi.Registry.TriggerExecution
