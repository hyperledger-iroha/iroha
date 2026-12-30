import Iroha.Isi.Witness.RegistryTriggerRegister
import Iroha.Isi.Registry.TriggerExecution

/-! Success witness of manual trigger execution. Bob, who holds `CanExecuteTrigger` for alice's
by-call trigger 4, fires it. Its body (the model's runtime parameter) runs under alice's authority,
pays bob 30 units of definition 10 and emits an account event. The event fires alice's one-shot data
trigger 9, whose body pays bob another 5 units. Afterwards trigger 9 is depleted and removed, one of
the two repeats of trigger 4 is consumed and bob's call is published. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry Iroha.Isi.Registry.TriggerRegistration
open Iroha.Isi.Registry.TriggerExecution

def caller : AccountId := ⟨2⟩
def purse (a : AccountId) : AssetKey := ⟨a, ⟨10⟩, .global⟩

/-- Alice holds 100 units of definition 10, bob none. -/
def callLedger : Ledger :=
  ⟨fun d => if d = ⟨10⟩ then some ⟨none⟩ else none, fun k => if k = purse alice then some 100 else none,
   fun d => if d = ⟨10⟩ then 100 else 0, fun a => a = alice || a = caller⟩

/-- Field 0 of an event is its account. -/
def accountEvent : Event :=
  ⟨1, fun f => if f = 0 then some alice.id else none, [.subject .account (some alice.id)]⟩

def callBody : Loaded := .instructions (.cons .ordinary (some "iroha.transfer") 30 .nil .nil)
def chainBody : Loaded := .instructions (.cons .ordinary (some "iroha.transfer") 5 .nil .nil)

/-- The runtime executes the two transfer bodies; the manual one also emits the account event. -/
def transferChild (i : Invocation) : Prog TriggerExecution.State Unit :=
  match i.source with
  | .manual .. => do
    ledger (.move (purse i.authority) (purse caller) 30)
    modifyFam fun s => {s with pending := s.pending ++ [accountEvent]}
  | .data _ => ledger (.move (purse i.authority) (purse caller) 5)

theorem transferChild_firings (i : Invocation) (w w' : World TriggerExecution.State)
    (h : (transferChild i).run w = .ok ((), w')) : w.fam.firings ≤ w'.fam.firings := by
  unfold transferChild at h
  split at h
  all_goals
    simp only [ledger, modifyFam, Bind.bind, Prog.bind, Prog.run] at h
    split at h
    · cases h
    · cases h
      exact Nat.le_refl _

def transferRuntime : Runtime := ⟨transferChild, transferChild_firings⟩

/-- A manual trigger with two repeats. -/
def callRow : Row := ⟨alice, some 2, none, none, .byCall, 40, {}, callBody, none⟩

/-- A one-shot trigger on alice's account, registered by alice herself (scope authorization 0). -/
def chainRow : Row :=
  ⟨alice, some 1, none, none, .data (.subject .account (some alice.id)), 90,
   ({} : Fields).insert "__data_scope_authorization_v1" "0", chainBody, none⟩

def callRegistry : TriggerRegistration.State :=
  {regState with
    codec := {regCodec with u64 := fun s => if s = "0" then some 0 else none}
    ids := fun i => if i = 4 then some .byCall else if i = 9 then some .data else none
    rows := fun k => match k with
      | .byCall => ({} : Std.TreeMap Nat Row).insert 4 callRow
      | .data => ({} : Std.TreeMap Nat Row).insert 9 chainRow
      | _ => {}
    generation := 7
    generations := fun i => if i = 4 then some 3 else if i = 9 then some 6 else none }

def callState : TriggerExecution.State :=
  { reg := callRegistry, c10Payload := fun _ => callRow, c10Proved := fun _ => false,
    committedHashes := [1], payloadLimit := none,
    detail := fun p => if p = 40 then ⟨some 4, some alice, .no⟩ else
      ⟨none, none, .field 0 (some alice.id)⟩
    postings := fun k => if k = .subject .account (some alice.id) then [9] else []
    pending := [], published := [], deletedBytes := fun _ => 0, deletedFields := fun _ _ => none,
    txGas := 0, previousGas := 0, blockLimit := 1000, firings := 0, maxDepth := 4, markedC10 := false,
    lifecycleJournal := false, lifecycleSealed := false, currentConsents := fun _ => none }

def callWorld : World TriggerExecution.State :=
  ⟨callLedger, {emptyAuthz with direct := fun a => if a = caller then [⟨"CanExecuteTrigger", [4]⟩] else []},
   callState⟩

theorem execute_trigger_succeeds :
    (execute transferRuntime caller 4 "{}").succeeds callWorld = true := by decide +kernel

/-- Bob holds 35 units, alice 65; trigger 9 is gone, trigger 4 has one repeat left; one data trigger
was fired and the only published event is bob's call. -/
def executed (w : World TriggerExecution.State) : Bool :=
  w.ledger.bal (purse caller) == some 35 && w.ledger.bal (purse alice) == some 65 &&
    (row w.fam .data 9).isNone && (w.fam.reg.ids 9).isNone &&
    (row w.fam .byCall 4).any (·.repeats == some 1) && w.fam.firings == 1 && w.fam.pending.isEmpty &&
    (match w.fam.published with
      | [.called id who args] => id == 4 && who == caller && args == "{}"
      | _ => false)

theorem execute_trigger_effect :
    (match (execute transferRuntime caller 4 "{}").run callWorld with
      | .ok ((), w) => executed w | .error _ => false) = true := by decide +kernel

witness "iroha.execute_trigger" := execute_trigger_succeeds

end Iroha.Isi.Witness.Registry
