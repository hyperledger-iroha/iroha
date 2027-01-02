import Iroha.Isi.Witness.PrivacyBase
import Iroha.Isi.Privacy.ManagedTree

/-! Success witnesses of the three proof-managed pool bootstraps (FCMP++, IVM private note, PQ-MASP).
Each initializes one namespace from ordered genesis leaves; the IVM pool also registers a reserve
bucket of account 2. Curve and hash functions are constants chosen so that the frontier exists. -/

namespace Iroha.Isi.Witness.PrivacyManagedPools
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Managed Iroha.Isi.Witness.Privacy

def crypto : Crypto :=
  ⟨fun _ => some 100, fun _ => some 7, fun _ => true, fun _ => some 8, fun o => o.outputKey,
    fun _ => true, fun os => some (55 + os.length), fun _ _ => some 56, fun _ _ => some 57, fun _ _ => true,
    fun l p => p + l, 2, fun _ n => some n, fun l a b => a + b + l + 3⟩

def reserve : AssetKey := ⟨⟨2⟩, ⟨3⟩, .global⟩

def route : Pools.Route :=
  ⟨some ⟨0⟩, some ⟨0⟩, fun _ => false, fun _ => none, fun _ => none, fun _ => none, fun _ => none⟩

def state : State :=
  ⟨⟨ctx, policy, storage, fun _ => none, fun _ => none, fun _ => []⟩, budget, route, fun _ => none,
    fun _ => [], fun _ => [], fun _ => [], fun _ => [], fun _ => none, fun _ => some false⟩

def world : World State :=
  ⟨⟨fun d => if d = ⟨3⟩ then some ⟨none⟩ else none, fun _ => none, fun _ => 0, fun a => a == ⟨2⟩⟩, govAuthz,
    state⟩

theorem fcmp_succeeds :
    (MoneroFcmpPlusPlusV1.run crypto gov 1 ⟨3⟩ [⟨5, 6, 7⟩, ⟨8, 9, 10⟩]).succeeds world = true := by
  decide +kernel
witness "iroha.privacy.bootstrap_proof_managed_pool.v1" / "MoneroFcmpPlusPlusV1" := fcmp_succeeds

theorem ivm_succeeds :
    (IrohaIvmPrivateNoteStarkV1.run crypto gov 1 4 reserve [11, 12, 13]).succeeds world = true := by
  decide +kernel
witness "iroha.privacy.bootstrap_proof_managed_pool.v1" / "IrohaIvmPrivateNoteStarkV1" := ivm_succeeds

/-- The IVM pool is refused on a reserve that something else pays from, on an unreadable record and on
existing funds. A pool without a public reserve reads none of them. -/
theorem occupied_reserve_refused :
    let at_ := fun (use : Option Bool) (balance : Option Nat) =>
      { world with ledger := { world.ledger with bal := fun _ => balance }
                   fam := { state with inUse := fun _ => use } }
    let ivm := fun use balance =>
      (IrohaIvmPrivateNoteStarkV1.run crypto gov 1 4 reserve [11, 12, 13]).succeeds (at_ use balance)
    ivm (some true) none = false ∧ ivm none none = false ∧ ivm (some false) (some 1) = false ∧
      ivm (some false) (some 0) = true ∧
      (PqMaspStarkV1.run crypto gov 1 ⟨3⟩ [11, 12, 13]).succeeds (at_ (some true) (some 1)) = true := by
  decide +kernel

theorem masp_succeeds :
    (PqMaspStarkV1.run crypto gov 1 ⟨3⟩ [11, 12, 13]).succeeds world = true := by decide +kernel
witness "iroha.privacy.bootstrap_proof_managed_pool.v1" / "PqMaspStarkV1" := masp_succeeds

end Iroha.Isi.Witness.PrivacyManagedPools
