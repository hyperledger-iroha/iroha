import Iroha.Isi.Witness.RegistryDefinition
import Iroha.Isi.Registry.LifecycleUnregisterDefinition

/-! Base world of the retirement witnesses. `retireState` starts from the all-empty retention
tables and installs one definition, gold (two decimals, owned by alice, in the domain
`wonderland`), held by bob (5 units, the complete supply), with every index row a registration and
a mint leave behind, and the pinned monetary policy of another definition (xor). -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry

/-- Every table empty, every opaque function constant. (`intro` precedes `default`: the default of
`α → Option α` is `some`.) -/
macro "fill_state" : tactic => `(tactic| repeat' first
  | exact none | exact [] | exact .ok none | exact .ok [] | intro _ | exact default | constructor)

def wonderland : LifecycleDefinition.Domain := ("wonderland", "universal")
def holder : AccountId := ⟨2⟩
def xor : AssetDefId := ⟨90⟩
def goldKey : AssetKey := ⟨holder, gold, .global⟩
def goldUnits : Nat := 5 * 10 ^ 28

def emptyRetirement : LifecycleRetirement.State := by fill_state

/-- The pinned fee and staking currency of the validation-fee and NPoS policies is xor. -/
def xorPolicy : LifecycleRetention.PolicyCut := ⟨some xor, some ⟨xor, "stake"⟩, none, none⟩

def lastTables : LifecycleRetention.Last :=
  {emptyRetirement.last with
    voting := xor, citizenship := xor, viralReward := xor, oracleReward := xor, oracleSlash := xor,
    oracleDisputeBond := xor, policies := ⟨"header", none, xorPolicy, xorPolicy⟩}

def firstTables : LifecycleRetention.FirstTables :=
  {emptyRetirement.first with context := ⟨5, 3, none⟩}

def mintGold : Perm := ⟨"CanMintAssetWithDefinition", [20]⟩

def decodeGold (p : Perm) : Option LifecycleRetirement.Target :=
  if p.scope = [20] then some (.definition gold) else none

def goldRow : LifecycleDefinition.Details := ⟨goldInput, alice, "TransparentOnly", [], none⟩

def retireState : LifecycleRetirement.State :=
  {emptyRetirement with
    first := firstTables, last := lastTables, decodeScope := decodeGold, keys := [goldKey],
    reserves := {emptyRetirement.reserves with
      permanent := ⟨1, fun d => some d.id, fun _ _ => none⟩},
    definitionAsset := fun k => k = goldKey, count := fun d => if d = gold then some 1 else none,
    holder := fun d a => d = gold ∧ a = holder, nonzeroHolder := fun d a => d = gold ∧ a = holder,
    domainAsset := fun d k => d = wonderland ∧ k = goldKey,
    rows := fun d => if d = gold then some goldRow else none,
    domains := fun d => if d = gold then some wonderland else none,
    byDomain := fun d k => d = wonderland ∧ k = gold,
    byOwner := fun a d => a = alice ∧ d = gold,
    incarnation := fun d => if d = gold then some 3 else none}

def retireLedger : Ledger :=
  ⟨fun d => if d = gold then some ⟨some 2⟩ else none,
   fun k => if k = goldKey then some goldUnits else none,
   fun d => if d = gold then goldUnits else 0, fun a => a = alice || a = holder⟩

/-- The owner also holds the mint permission of the definition, which retirement revokes. -/
def retireAuthz : Authz :=
  {emptyAuthz with direct := fun a => if a = alice then [mintGold] else []}

def retireWorld : World LifecycleRetirement.State := ⟨retireLedger, retireAuthz, retireState⟩

end Iroha.Isi.Witness.Registry
