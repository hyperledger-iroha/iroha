import Iroha.Core.Witness
import Iroha.Isi.Finance.RwaControls
import Iroha.Isi.Finance.RwaRegister
import Iroha.Isi.Finance.RwaMerge
import Iroha.Isi.Finance.RwaMetadataBound

/-! Success witnesses of the single-table RWA instructions: registration, freeze/unfreeze,
hold/release, redemption, control replacement, metadata changes and merge.

The base world has one lot (domain 0, id hash 5) owned by account 1, with account 2 as a configured
controller. The lot holds 10 units, 4 of them held, and every control is enabled. -/

namespace Iroha.Isi.Witness.Rwa
open Iroha.Isi.Finance.Rwa

theorem rep (n : Nat) (h : n = 1 ∨ n = 2 ∨ n = 3 ∨ n = 4 ∨ n = 10) : representable n = true := by
  rcases h with rfl | rfl | rfl | rfl | rfl <;> decide +kernel

def q1 : Quantity := ⟨1, rep 1 (by simp)⟩
def q2 : Quantity := ⟨2, rep 2 (by simp)⟩
def q3 : Quantity := ⟨3, rep 3 (by simp)⟩
def q10 : Quantity := ⟨10, rep 10 (by simp)⟩

def owner : AccountId := ⟨1⟩
def ctrl : AccountId := ⟨2⟩
def lotId : Id := ⟨0, 5⟩
def otherId : Id := ⟨0, 6⟩

def allControls : Controls := {accounts := [ctrl], freeze := true, hold := true, redeem := true}

def lot : Lot :=
  ⟨10, ⟨none⟩, "ref", none, [("a", "x")], [], allControls, owner, false, 4⟩

def tables : Tables where
  rows := fun i => if i = lotId then some lot else none
  byOwner := fun p => p.1 == owner && p.2 == lotId
  byStatus := fun p => p.1.isNone && p.2 == lotId
  byFrozen := fun p => !p.1 && p.2 == lotId
  domain := fun d => d == 0
  metadataLimit := none
  callHash := some 1
  ordinal := 0
  hashId := fun _ _ _ => 9

def world : World Tables :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩, ⟨fun _ => [], fun _ => [], fun _ => none⟩, tables⟩

/-- New lot of 10 units with one positive same-domain parent. -/
def new : Register.New := ⟨0, q10, ⟨none⟩, "bond-1", none, [("k", "v")], [⟨lotId, q1⟩], allControls⟩

theorem register_succeeds : (Register.exec owner new).succeeds world = true := by decide +kernel
witness "iroha.rwa" / "Register" := register_succeeds

theorem freeze_succeeds : (Freeze.exec ctrl lotId).succeeds world = true := by decide +kernel
witness "iroha.rwa" / "Freeze" := freeze_succeeds

/-- Same lot, already frozen. -/
def frozenWorld : World Tables :=
  {world with fam := {tables with rows := fun i => if i = lotId then some {lot with frozen := true} else none}}

theorem unfreeze_succeeds : (Unfreeze.exec ctrl lotId).succeeds frozenWorld = true := by decide +kernel
witness "iroha.rwa" / "Unfreeze" := unfreeze_succeeds

theorem hold_succeeds : (Hold.exec ctrl lotId q3).succeeds world = true := by decide +kernel
witness "iroha.rwa" / "Hold" := hold_succeeds

theorem release_succeeds : (Release.exec ctrl lotId q3).succeeds world = true := by decide +kernel
witness "iroha.rwa" / "Release" := release_succeeds

theorem redeem_succeeds : (Redeem.exec owner lotId q3).succeeds world = true := by decide +kernel
witness "iroha.rwa" / "Redeem" := redeem_succeeds

theorem controls_succeeds :
    (SetControls.exec owner lotId {accounts := [], freeze := true}).succeeds world = true := by
  decide +kernel
witness "iroha.rwa" / "SetControls" := controls_succeeds

theorem setKey_succeeds : (SetKeyValue.exec owner lotId "b" "y").succeeds world = true := by
  decide +kernel
witness "iroha.rwa" / "SetKeyValue" := setKey_succeeds

theorem removeKey_succeeds : (RemoveKeyValue.exec owner lotId "a").succeeds world = true := by
  decide +kernel
witness "iroha.rwa" / "RemoveKeyValue" := removeKey_succeeds

/-- Two parent lots (3 and 2 units) merge into one child of 5 units. -/
def mergeTables : Tables :=
  {tables with rows := fun i =>
      if i = lotId then some {lot with held := 0} else if i = otherId then some {lot with held := 0} else none}

def mergeWorld : World Tables := {world with fam := mergeTables}

theorem merge_succeeds :
    (Merge.exec owner ⟨[⟨lotId, q3⟩, ⟨otherId, q2⟩], "merged", none, [("m", "{}")]⟩).succeeds
      mergeWorld = true := by decide +kernel
witness "iroha.rwa" / "Merge" := merge_succeeds

end Iroha.Isi.Witness.Rwa
