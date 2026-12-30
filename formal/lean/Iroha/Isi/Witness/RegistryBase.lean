import Iroha.Core.Witness
import Iroha.Isi.Registry.LifecycleDefinition

/-! Success witnesses of asset-definition registration (ordinary in a domain, and direct in a
data space): the shared registry state `defState`, an SNS record owning data space 5 and a public
lane for it. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.LifecycleDefinition Iroha.Isi.Registry.LifecycleNamespace
open Iroha.Isi.Registry.Metadata (Context)

def alice : AccountId := ⟨1⟩
def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩
/-- Alice exists. -/
def aliceLedger : Ledger := {emptyLedger with account := fun a => a = alice}

def dsRow : Row :=
  ⟨1, 0x1003, "dsp", 77, alice, 1, false, none, 1000, 1000, 1000, some (some 5)⟩

def dir0 : Directory :=
  ⟨[⟨0, "universal", none, 0⟩, ⟨5, "dsp", none, 0⟩], [(77, some dsRow)], 10, fun s => some s,
    fun _ _ s => if s = "dsp" then 77 else 88, fun _ => 5⟩

def publicLane (space : Nat) : Lane :=
  ⟨0, none, space, true, true, "lane", 0, 0, 0, 0, 0, [], 0⟩

def geometry0 : Geometry :=
  ⟨⟨5, 3, none⟩, 5, none, none, none, none, none, none, [publicLane 5], [publicLane 5], 1, 1,
    [], [], [], [], 0, 0, [], false, 0⟩

def defState : State :=
  ⟨dir0, geometry0, fun d => if d = ("wonderland", "universal") then some alice else none,
   fun _ => none, fun _ => none, fun _ _ => false, fun _ _ => false, fun _ => none, fun _ => none,
   fun _ => none, fun _ => [], fun _ => [], fun _ => [], fun _ => none, fun _ => none,
   fun _ => false, fun _ => none, 1, none, 0, 0, fun d n => some (d, n), fun _ _ _ => 0,
   fun _ _ _ _ _ => 3⟩

def defWorld : World State := ⟨aliceLedger, emptyAuthz, defState⟩

/-- The same registry with both routes pointing at data space 5. -/
def directWorld : World State :=
  ⟨aliceLedger, emptyAuthz, {defState with geometry := {geometry0 with txRoute := some 5, worldRoute := some 5}}⟩


end Iroha.Isi.Witness.Registry
