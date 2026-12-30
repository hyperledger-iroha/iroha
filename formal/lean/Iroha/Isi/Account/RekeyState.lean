import Iroha.Isi.Account.RekeyPreflight
import Iroha.Isi.Account.RekeyAccountRows
import Iroha.Isi.Account.RekeyRetailBalances
import Iroha.Isi.Account.RekeyObjects
import Iroha.Isi.Account.RekeyPermissions
import Iroha.Isi.Account.RekeyEvidence
import Iroha.Isi.Account.RekeyFastpq
import Iroha.Isi.Account.RekeyMembers
import Iroha.Isi.Account.RekeyTriggers
import Iroha.Isi.Registry.AccountRemovalReferences
import Iroha.Isi.Registry.MultisigTerminal

/-! One state for the complete controller change. Each table has a single owner; the phase
models see it through a lens. `signers` is refreshed from the directory before signatories are
registered and absorbed afterwards. `retained`, `sellers`, `buyers` and `reserves` are tables
that name the account and that no phase writes. The preflight reads the monetary policy of
`retained` and no phase reads the rest. The maintenance indices and the
relocation indexes are two projections of the same holder tables. -/
namespace Iroha.Isi.Account.Rekey.Whole
open Iroha.Isi.Account.Alias (Bindings put)

structure Codec where
  pre : Preflight.Codec
  members : Members.Codec
  retail : Retail.Codec
  rewards : Rewards.Codec
  evidence : Evidence.Codec
  fastpq : Fastpq.Codec
  filters : Triggers.Filters
  order : References.Order
  decoder : Permissions.Decoder
  multisig : Iroha.Isi.Registry.Multisig.Codec

structure State where
  admission : Admission.State
  proposals : Iroha.Isi.Registry.Multisig.State
  sorafs : Retention.Authority
  day : Retention.Retail
  custody : Retention.Custody
  bonds : Bonds.State
  historyKeys : Preflight.HistoryKeys
  /-- The root selects typed Kaigi calls. -/
  typedCalls : Bool := false
  parliament : Parliament.State
  receipts : List Retention.Receipt
  privacy : Iroha.Isi.Registry.LifecycleReserveRetention.Custody
  leases : Leases.Namespace
  assetKeys : List AssetKey
  dir : Directory.State
  data : AccountId → Option AccountRows.Data
  sequence : AccountId → Option UInt64
  native : Native.State
  indexes : Indexes.State
  owners : Ownership.State
  refs : References.Tables
  retail : Retail.State
  rewards : Rewards.State
  fastpq : Fastpq.State
  triggers : Triggers.State
  roles : Iroha.Isi.Registry.Permissions.State
  memberships : AccountId → Option (Option (List AccountId))
  signers : Members.SignerState
  /-- Domain owners read by role configuration; refreshed from `owners` with `signers`. -/
  homeOwners : Nat → Option AccountId
  fees : Reopen.PolicySource
  retained : Iroha.Isi.Registry.AccountRemoval.References
  sellers : AccountId → List Nat
  buyers : AccountId → List Nat
  /-- Permanent or policy reserve markers keyed by the custody account. -/
  reserves : AccountId → Option Nat

def rowsLens : Lens State AccountRows.State where
  get s := ⟨s.data,s.dir.bindings,s.native,s.sequence⟩
  put s r := {s with data := r.data, dir := {s.dir with bindings := r.aliases}, native := r.native
                     sequence := r.sequence}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def tablesLens : Lens State Iroha.Isi.Registry.Permissions.Tables where
  get s := s.roles.toTables
  put s t := {s with roles := {s.roles with toTables := t}}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def indexLens : Lens State Indexes.State where
  get := State.indexes
  put s t := {s with indexes := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def retailLens : Lens State Retail.State where
  get := State.retail
  put s t := {s with retail := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def rewardsLens : Lens State Rewards.State where
  get := State.rewards
  put s t := {s with rewards := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def fastpqLens : Lens State Fastpq.State where
  get := State.fastpq
  put s t := {s with fastpq := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def bondsLens : Lens State Bonds.State where
  get := State.bonds
  put s t := {s with bonds := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def proposalsLens : Lens State Iroha.Isi.Registry.Multisig.State where
  get := State.proposals
  put s t := {s with proposals := t}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def membersLens : Lens State Members.State where
  get s := ⟨s.native,s.memberships,s.signers,s.retail.m,s.fees,s.roles,s.homeOwners⟩
  put s m := {s with
    native := m.native, memberships := m.memberships, signers := m.signers
    retail := {s.retail with m := m.maintenance}, fees := m.fees, roles := m.roles, homeOwners := m.domains}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def preflightView (w : World State) : World Preflight.State :=
  let s := w.fam
  ⟨w.ledger,w.authz,⟨s.sorafs,s.day,s.custody,s.bonds,s.historyKeys,s.dir.bindings,s.parliament,
    s.refs.referenda,s.receipts,s.privacy,s.dir.kaigi,s.leases,s.assetKeys,s.refs.lane,s.retained.monetary,
    s.typedCalls⟩⟩

def spaceKey (k : Nat × String) : Alias.ScopeKey := (⟨k.1⟩,k.2)

/-- Bare signatory registration reads the migrated directory, data and continuity rows. -/
def refreshSigners (c : Codec) (s : State) : State :=
  let b := s.dir.bindings
  {s with homeOwners := s.owners.owner .domain, signers := {s.signers with
    history := Preflight.predecessors c.pre b s.historyKeys
    retiredRetail := fun a => (s.retail.retired a).isSome
    uaidAccounts := s.dir.uaidAccounts
    details := fun a => (s.data a).map fun d => ⟨a,d.metadata,b.uaid a,d.opaqueIds⟩
    additional := fun a => (b.byOwner a).map fun k => (k.space.id,k.domain)
    directory := fun a => (b.scopeDirectory a).map fun e => ⟨e.spaces.map (·.id),e.keys.map fun k => (k.1.id,k.2)⟩
    scopeAccounts := fun k a => b.scopeAccounts (spaceKey k) a
    scopeCounts := fun k => b.scopeCounts (spaceKey k)}}

def absorbSigners (l : Ledger) (s : State) : State :=
  let b := s.dir.bindings
  let t := s.signers
  {s with
    data := fun a => match t.details a with
      | some i => some ((s.data a).getD ⟨i.metadata,i.opaqueIds⟩)
      | none => s.data a
    dir := {s.dir with
      accounts := l.account
      bindings := {b with
        scopeDirectory := fun a => (t.directory a).map fun e => ⟨e.spaces.map (⟨·⟩),e.keys.map spaceKey⟩
        scopeAccounts := fun k a => t.scopeAccounts (k.1.id,k.2) a
        scopeCounts := fun k => t.scopeCounts (k.1.id,k.2)}}}

def sub (L : Lens Γ σ) (w : World Γ) : World σ := ⟨w.ledger,w.authz,L.get w.fam⟩
def merge (L : Lens Γ σ) (w : World Γ) (v : World σ) : World Γ := ⟨v.ledger,v.authz,L.put w.fam v.fam⟩

theorem lift_ok {L : Lens Γ σ} {p : Prog σ α} {w v : World Γ} {a : α} :
    (p.lift L).run w = .ok (a,v) ↔ ∃ n, p.run (sub L w) = .ok (a,n) ∧ v = merge L w n := by
  rw [Prog.run_lift]
  unfold sub merge
  cases h : p.run ⟨w.ledger,w.authz,L.get w.fam⟩ with
  | error e => simp
  | ok pair => rcases pair with ⟨b,m⟩; simp; grind

end Iroha.Isi.Account.Rekey.Whole
