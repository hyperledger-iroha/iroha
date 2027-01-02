import Iroha.Isi.Witness.PrivacyBase
import Iroha.Isi.Privacy.PolicyClosure
import Iroha.Isi.Privacy.Schedules
import Iroha.Isi.Privacy.Pools

/-! Success witnesses of the privacy governance schedules (consensus policy, Ironwood limits, generic
protocol limits), root publication and the Orchard and Ironwood pool bootstraps. The authority holds
`CanEnactGovernance`; the block is not the initial genesis. -/

namespace Iroha.Isi.Witness.PrivacyPolicy
open Iroha.Isi.Privacy Iroha.Isi.Witness.Privacy

def world {σ : Type} (s : σ) : World σ := ⟨emptyLedger, govAuthz, s⟩

/-! ## Consensus policy -/

section Consensus
open Consensus

theorem consensus_succeeds :
    (exec gov 20 { limits with retainedRootCount := 32 }).succeeds (world (⟨ctx, policy, []⟩ : State)) = true := by
  decide +kernel

witness "iroha.privacy.schedule_consensus_policy_update.v1" := consensus_succeeds

end Consensus

/-! ## Ironwood limits and generic protocol limits -/

def schedState : Schedules.State := ⟨ctx, storage, fun _ => none, none, []⟩

theorem ironwood_succeeds : (Schedules.ironwood gov 20 1).succeeds (world schedState) = true := by
  decide +kernel

witness "iroha.privacy.schedule_ironwood_limits_update.v1" := ironwood_succeeds

section Closure
open Closure

def closureState : State := ⟨schedState, 0, 0, ""⟩
def codec : Codec := ⟨fun _ => none, fun _ => none, fun _ => none⟩

/-- Lower the PGC proof ceiling from 64 to 32. -/
theorem closure_succeeds :
    (exec codec gov ⟨.pgc, by decide⟩ 20 ⟨⟨.pgc, [32, 8]⟩, by decide⟩).succeeds (world closureState) = true := by
  decide +kernel

witness "iroha.privacy.schedule_protocol_limits_update.v1" := closure_succeeds

end Closure

/-! ## Root publication -/

section Roots
open Roots

def rootState : State := ⟨ctx, policy, storage, fun _ => none, fun _ => none, fun _ => []⟩
def rootCrypto : Crypto := ⟨fun _ => true, fun _ => some 7⟩

/-- The first revocation root of a Bootle-Lantern issuer policy. -/
theorem publish_succeeds :
    (exec rootCrypto gov ⟨⟨.bootle, .issuerPolicy 1 2, .revocation⟩, 1, 5⟩).succeeds (world rootState) = true := by
  decide +kernel

witness "iroha.privacy.publish_root.v1" := publish_succeeds

end Roots

/-! ## Pool bootstraps -/

section PoolBootstraps
open Pools

def route : Route :=
  ⟨some ⟨0⟩, some ⟨0⟩, fun _ => false, fun _ => none, fun _ => none, fun _ => none, fun _ => none⟩

def poolState : State :=
  ⟨⟨ctx, policy, storage, fun _ => none, fun _ => none, fun _ => []⟩, budget, route,
    ⟨none, 0, 0, fun _ => false, 0⟩, fun _ => none, fun _ => [], fun _ => none, fun _ => some false⟩

def poolCrypto : Crypto :=
  ⟨fun _ _ => some 100, fun _ _ => some 7, 3, fun _ => some 8, fun _ => true, fun _ => none, fun _ => none,
    fun _ => none⟩

/-- Reserve of definition 3 held by account 2. -/
def poolWorld : World State :=
  ⟨⟨fun d => if d = ⟨3⟩ then some ⟨none⟩ else none, fun _ => none, fun _ => 0, fun a => a == ⟨2⟩⟩, govAuthz,
    poolState⟩

def bootstrap : Bootstrap := ⟨1, ⟨⟨2⟩, ⟨3⟩, .global⟩⟩

theorem orchard_succeeds : (Orchard.run poolCrypto gov bootstrap).succeeds poolWorld = true := by
  decide +kernel

witness "iroha.privacy.bootstrap_orchard_pool.v1" := orchard_succeeds

theorem ironwood_pool_succeeds : (Ironwood.run poolCrypto gov bootstrap).succeeds poolWorld = true := by
  decide +kernel

witness "iroha.privacy.bootstrap_ironwood_pool.v1" := ironwood_pool_succeeds

/-- An account that something else pays from, an unreadable record and an existing balance each refuse
both pools. An empty balance row does not. -/
theorem occupied_reserve_refused :
    let founds := fun (use : Option Bool) (balance : Option Nat) =>
      let w := { poolWorld with
        ledger := { poolWorld.ledger with bal := fun k => if k = bootstrap.reserve then balance else none }
        fam := { poolState with inUse := fun k => if k = bootstrap.reserve then use else some false } }
      ((Orchard.run poolCrypto gov bootstrap).succeeds w, (Ironwood.run poolCrypto gov bootstrap).succeeds w)
    founds (some true) none = (false, false) ∧ founds none none = (false, false) ∧
      founds (some false) (some 1) = (false, false) ∧ founds (some false) (some 0) = (true, true) := by
  decide +kernel

end PoolBootstraps

end Iroha.Isi.Witness.PrivacyPolicy
