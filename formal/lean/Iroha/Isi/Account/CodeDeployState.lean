import Iroha.Isi.Account.CodeActivate
import Iroha.Isi.Account.Reopen
import Iroha.Isi.Registry.LifecycleAccount

/-! Atomic deployment preflight. Metadata strings stand for canonical JSON values and the
network-dependent address derivation is cryptographic. The grace-expired raw alias remains
available for cleanup even though the compare-and-set treats it as absent. -/
namespace Iroha.Isi.Account.Deploy
open Alias (Check check need)

structure Input where
  nonce : Nat
  addr : Nat
  hash : Nat
  name : ContractAlias.Name
  expiry : Option Nat
  previous : Option Nat

structure State where
  activation : Activation.Context
  registry : Iroha.Isi.Registry.LifecycleAccount.State
  wallet : Iroha.Isi.Asset.Maintenance.State
  reopenSource : Reopen.PolicySource
  /-- Absent parameter or canonical decoded protected-namespace list. -/
  namespaces : Option (Option (List String))

structure Environment where
  callbacks : Activation.Environment
  derive : Nat → AccountId → Nat → DataSpaceId → Option Nat
  decodeNonce : String → Option Nat
  roundtrip : ∀ n, n ≤ Code.u64Max → decodeNonce (toString n) = some n

def registryLens : Lens State Iroha.Isi.Registry.LifecycleAccount.State where
  get := State.registry
  put s r := {s with registry := r}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def walletLens : Lens State Iroha.Isi.Asset.Maintenance.State where
  get := State.wallet
  put s r := {s with wallet := r}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def activationLens : Lens State Activation.Context where
  get := State.activation
  put s r := {s with activation := r}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def instanceLens : Lens State Instance.State where
  get s := s.activation.core
  put s r := {s with activation := {s.activation with core := r}}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def aliasLens : Lens State ContractAlias.State where
  get s := s.activation.aliases
  put s r := {s with activation := {s.activation with aliases := r}}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def metadata (s : State) (who : AccountId) :=
  ((s.registry.details who).getD (Iroha.Isi.Registry.LifecycleAccount.bare who [])).metadata

def nonceKey := "contract_deploy_nonce"

def nonce (e : Environment) (s : State) (who : AccountId) : Check Nat := do
  let some v := (metadata s who).lookup nonceKey | return 0
  let n ← need (e.decodeNonce v) .malformed
  check (n ≤ Code.u64Max) .malformed
  return n

def writeNonce (s : State) (who : AccountId) (n : Nat) : State :=
  let r := s.registry
  let acc := (r.details who).getD (Iroha.Isi.Registry.LifecycleAccount.bare who [])
  let md := (nonceKey,toString n) :: acc.metadata.filter (·.1 != nonceKey)
  let row := {acc with metadata := md}
  {s with registry := {r with details := Code.put r.details who (some row)}}

theorem read_written (e : Environment) (s : State) (a : AccountId) (n : Nat) (hn : n ≤ Code.u64Max) :
    nonce e (writeNonce s a n) a = .ok n := by
  have h : e.decodeNonce n.repr = some n := e.roundtrip n hn
  simp [nonce,metadata,writeNonce,Code.put,Alias.need,Alias.check,h]
  change (if n ≤ Code.u64Max then Except.ok () else Except.error Err.malformed).map (fun _ => n) = _
  simp [hn, Except.map]

def aliasState (s : State) : ContractAlias.State :=
  {s.activation.aliases with
    addressSpace := fun a => (s.activation.core.addressSpace a).map DataSpaceId.mk
    instances := s.activation.core.binding.instances}

def aliasWorld (w : World State) : World ContractAlias.State := ⟨w.ledger,w.authz,aliasState w.fam⟩

def guardedNamespace (e : Environment) (s : State) (addr : Nat) : Check Unit := do
  let protectedNames ← need (s.namespaces.getD (some [])) .malformed
  for n in protectedNames do
    check (!n.isEmpty && n.toList.all fun c => c.toNat > 32 && c.toNat < 127) .malformed
  check protectedNames.Nodup .malformed
  let space := s.activation.core.addressSpace addr
  let restrict := protectedNames.contains "*" || protectedNames.contains (e.callbacks.codec.addressText addr) ||
    space.any (fun id => protectedNames.contains ("dataspace:" ++ toString id) ||
      protectedNames.any (fun ns => (s.activation.aliases.dir.byName ns).any (fun ds => ds == ⟨id⟩)))
  check (!restrict)

def compareTarget (s : State) (i : Input) (id : DataSpaceId) : Check (Option Nat) := do
  let a := aliasState s
  let raw := a.aliases i.name
  let live ← match raw with
    | none => pure none
    | some old => do
      let row ← need (a.bindings old) .policy
      check (row.name == i.name)
      return if Activation.expired a.dir.now row then none else some old
  check (live == i.previous) .malformed
  check (live != some i.addr)
  if let some old := live then
    check ((← need (a.addressSpace old) .malformed) == id)
    check ((a.instances old).isSome)
  return raw

structure Prepared where
  raw : Option Nat
  c10 : Bool

def priorTarget (e : Environment) (who : AccountId) (i : Input) (w : World State) : Check (Option Nat) := do
  let a := aliasWorld w
  let id ← ContractAlias.components a.fam i.name
  let addressSpace ← need (a.fam.addressSpace i.addr) .malformed
  check (addressSpace == id) .malformed
  let expected ← need (e.derive w.fam.registry.network who i.nonce id) .malformed
  check (expected == i.addr) .malformed
  check ((a.fam.instances i.addr).isNone)
  check (i.expiry.all (a.fam.dir.now < ·)) .malformed
  compareTarget w.fam i id

def preflight (e : Environment) (who : AccountId) (i : Input) (w : World State) : Check Prepared := do
  let a := aliasWorld w
  let raw ← priorTarget e who i w
  ContractAlias.manage a who i.name
  ContractAlias.available a.fam i.name
  let m ← Activation.manifest w.fam.activation i.addr i.hash
  return ⟨raw,m.c10⟩

end Iroha.Isi.Account.Deploy
