import Iroha.Isi.Privacy.Roots

/-! Orchard and Ironwood share the compact frontier and the three-protocol public reserve
index. A bootstrap allocates no spending allowance. The retained Ironwood activation plan is
compared with the original payload, chain, activated change set and selected successor. A pool is
founded only on an empty account that nothing else pays from. -/

namespace Iroha.Isi.Privacy.Pools

inductive Kind where | orchard | ironwood deriving DecidableEq, Repr
def Kind.protocol : Kind → Protocol | .orchard => .orchard | .ironwood => .ironwood

structure Bootstrap where
  pool : Nat
  reserve : AssetKey
  deriving DecidableEq, Repr

def group (k : Kind) (b : Bootstrap) : RootGroup := ⟨k.protocol, .pool b.pool, .note⟩

structure Route where
  transaction : Option DataSpaceId
  world : Option DataSpaceId
  restricted : AssetDefId → Bool
  /-- Alias of the owning domain's data space. Zero denotes the universal alias. -/
  domain : AssetDefId → Option Nat
  catalog : Nat → Option DataSpaceId
  /-- Direct data space and its immutable asset incarnation. -/
  direct : AssetDefId → Option (DataSpaceId × Nat)
  incarnation : AssetDefId → Option Nat

def Route.admits (r : Route) (id : AssetKey) : Bool :=
  let d := id.definition
  let universal := DataSpaceId.mk 0
  r.transaction == r.world && match r.restricted d, id.scope with
  | false, .global => r.transaction.all (· == universal)
  | true, .dataspace space =>
    space != universal &&
    (match r.direct d, r.domain d with
     | some (home, inc), none => home != universal && decide (1 < inc) && inc % 2 == 1 &&
         r.incarnation d == some inc && home == space
     | none, some dom =>
         (if dom = 0 then some universal else r.catalog dom).all (fun home => home == universal || home == space)
     | _, _ => false) &&
    r.transaction.all (fun t => t == universal || t == space)
  | _, _ => false

structure Certificate where
  pool : Bootstrap
  network : Nat
  chain : Nat
  change : Nat
  successor : Nat

structure Activation where
  stored : Option Nat
  network : Nat
  chain : Nat
  activated : Nat → Bool
  selection : Nat

structure StateRow where
  digest : Nat
  reserve : AssetKey
  epoch : Nat
  root : Nat
  treeSize : Nat
  leaf : Option Nat
  ommers : List Nat
  deriving DecidableEq, Repr

structure Owner where
  group : RootGroup
  digest : Nat
  deriving DecidableEq, Repr

structure Custody where
  asset : AssetKey
  owner : Owner
  allowance : Nat
  deriving DecidableEq, Repr

structure State extends Roots.State where
  budget : Budget
  route : Route
  activation : Activation
  pools : RootGroup → Option StateRow
  nullifiers : RootGroup → List Nat
  /-- The three custody key ranges are indexed by protocol and canonical asset digest. -/
  custody : Protocol × Nat → Option Custody
  /-- What `ensure_privacy_pool_reserve_available` reads besides the balance: whether something else
  pays from the bucket. These are a native, SCCP or FX corridor escrow, the SoraFS reserve, a game,
  a KAGEMUSHA reserve, an account of a committed policy (fees, staking, the SoraFS treasury,
  validation fees, moderation) and the account of a contract. `none` if a record is unreadable. -/
  inUse : AssetKey → Option Bool

structure Crypto where
  bytes : Kind → Bootstrap → Option Nat
  digest : Kind → Bootstrap → Option Nat
  emptyRoot : Nat
  reserveHash : AssetKey → Option Nat
  material : Protocol → Bool
  decodeCertificate : Nat → Option Certificate
  changeId : Nat → Option Nat
  selectedId : Nat → Option Nat

def certified (c : Crypto) (s : State) (k : Kind) (b : Bootstrap) : Bool :=
  k == .ironwood && ((s.activation.stored.bind c.decodeCertificate).any fun plan =>
    plan.pool == b && plan.network == s.activation.network && plan.chain == s.activation.chain &&
    (c.changeId plan.change).any s.activation.activated &&
    c.selectedId s.activation.selection == some plan.successor)

def mayBootstrap (c : Crypto) (s : State) (k : Kind) (b : Bootstrap) (authz : Authz) (a : AccountId) : Bool :=
  certified c s k b || s.ctx.initialGenesis || authz.holds a canEnactGovernance

def vacant (rows : Protocol × Nat → Option Custody) (digest : Option Nat) : Bool :=
  digest.any fun h => [Protocol.ironwood, .orchard, .ivm].all fun p => (rows (p,h)).isNone

/-- `ensure_privacy_pool_reserve_available`: nothing else pays from the reserve, and it is empty. -/
def unused (inUse : AssetKey → Option Bool) (l : Ledger) (r : AssetKey) : Bool :=
  inUse r == some false && (l.bal r).getD 0 == 0

theorem unused_iff {inUse : AssetKey → Option Bool} {l : Ledger} {r : AssetKey} :
    unused inUse l r = true ↔ inUse r = some false ∧ (l.bal r).getD 0 = 0 := by
  simp [unused]

def checks (c : Crypto) (k : Kind) (a : AccountId) (b : Bootstrap) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  let bytes := c.bytes k b
  let g := group k b
  let digest := c.digest k b
  [(mayBootstrap c s k b w.authz a, .unauthorized), (k != .ironwood || s.storage.ironwood, .policy),
   (bytes.isSome && decide (bytes.getD 0 ≤ u64Max), .malformed), (s.budget.admits (bytes.getD 0), .policy),
   (b.pool != 0 && b.reserve.scope != .dataspace ⟨0⟩, .malformed),
   (admitted c.material s.protocols k.protocol s.ctx.height, .policy),
   ((w.ledger.spec b.reserve.definition).isSome, .notFound), (s.route.admits b.reserve, .policy),
   (w.ledger.account b.reserve.account, .notFound), ((s.heads g).isNone, .alreadyExists),
   ((s.pools g).isNone && (s.history g).isEmpty && (s.nullifiers g).isEmpty, .policy),
   (digest.isSome, .malformed), (digest.getD 0 != 0 && c.emptyRoot != 0, .policy),
   (vacant s.custody (c.reserveHash b.reserve), .policy), (unused s.inUse w.ledger b.reserve, .policy),
   (s.ctx.height != 0, .policy),
   (s.policy.retention != 0, .policy)]

def after (c : Crypto) (k : Kind) (b : Bootstrap) (w : World State) : State :=
  let s := w.fam
  let g := group k b
  let digest := (c.digest k b).getD 0
  let row : StateRow := ⟨digest, b.reserve, 1, c.emptyRoot, 0, none, []⟩
  let origin : Roots.Entry := ⟨1, c.emptyRoot, ⟨digest,s.ctx.height⟩⟩
  {s with pools := putRow s.pools g (some row),
          budget := s.budget.charge ((c.bytes k b).getD 0),
          custody := putRow s.custody (k.protocol, (c.reserveHash b.reserve).getD 0)
            (some ⟨b.reserve, ⟨g,digest⟩, 0⟩),
          history := putRow s.history g [origin],
          heads := putRow s.heads g (some ⟨origin,none,1⟩)}

def exec (k : Kind) (c : Crypto) (a : AccountId) (b : Bootstrap) : Prog State Unit := do
  let w ← view
  checkAll (checks c k a b w)
  setFam (after c k b w)

theorem ok_iff (k : Kind) (c : Crypto) (a : AccountId) (b : Bootstrap) (w w' : World State) :
    (exec k c a b).run w = .ok ((), w') ↔ (∀ g ∈ checks c k a b w, g.1 = true) ∧
    w' = {w with fam := after c k b w} := by isi_ok [exec, checkAll_ok]

theorem within (k : Kind) (c : Crypto) (a : AccountId) (b : Bootstrap) : (exec k c a b).Within Effects.tables := by
  unfold exec
  effects [checkAll_within]

theorem authority (h : (exec k c a b).run w = .ok ((), w')) :
    certified c w.fam k b = true ∨ Governed (fun s : State => s.ctx) a w := by
  have hv := ((ok_iff ..).1 h).1 _ (List.mem_cons_self (a := (mayBootstrap c w.fam k b w.authz a, Err.unauthorized)))
  simpa [mayBootstrap, Governed, or_assoc] using hv

theorem zero_allowance (h : (exec k c a b).run w = .ok ((), w')) :
    (w'.fam.custody (k.protocol, (c.reserveHash b.reserve).getD 0)).map Custody.allowance = some 0 ∧
    w'.ledger = w.ledger := by
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  simp [after, putRow]

/-- No pool shares its reserve with another payer, and none is founded on existing funds. -/
theorem unshared (h : (exec k c a b).run w = .ok ((), w')) :
    w.fam.inUse b.reserve = some false ∧ (w.ledger.bal b.reserve).getD 0 = 0 :=
  unused_iff.1 (((ok_iff ..).1 h).1 (unused w.fam.inUse w.ledger b.reserve, .policy) (by simp [checks]))

inductive Reachable (start : World State) : World State → Prop
  | initial : Reachable start start
  | bootstrap : Reachable start w → (exec k c a b).run w = .ok ((), w') → Reachable start w'

/-- Across any sequence of the two bootstraps, every custody allowance stays zero from an
initial index containing only zero allowances, whatever public funds other reserves hold. -/
theorem reachable_zero (hz : ∀ id, ((s.fam.custody id).map Custody.allowance).getD 0 = 0)
    (h : Reachable s w) : ∀ id, ((w.fam.custody id).map Custody.allowance).getD 0 = 0 := by
  induction h with
  | initial => exact hz
  | bootstrap _ hs ih =>
    obtain ⟨_, rfl⟩ := (ok_iff ..).1 hs
    intro id
    simp only [after, putRow]
    split <;> first | rfl | exact ih id

namespace Orchard
def run (c : Crypto) (a : AccountId) (b : Bootstrap) : Prog State Unit := exec .orchard c a b
theorem success (c : Crypto) (a : AccountId) (b : Bootstrap) (w w' : World State) :
    (run c a b).run w = .ok ((), w') ↔ (∀ g ∈ checks c .orchard a b w, g.1 = true) ∧
    w' = {w with fam := after c .orchard b w} := ok_iff .. 
theorem effect (c : Crypto) (a : AccountId) (b : Bootstrap) : (run c a b).Within Effects.tables :=
  within _ _ _ _
theorem authorized (h : (run c a b).run w = .ok ((), w')) :
    Governed (fun s : State => s.ctx) a w := by
  simpa [certified] using authority (k := .orchard) h
theorem unfunded (h : (run c a b).run w = .ok ((), w')) :
    (w'.fam.custody (.orchard, (c.reserveHash b.reserve).getD 0)).map Custody.allowance = some 0 ∧
    w'.ledger = w.ledger := zero_allowance (k := .orchard) h
theorem unsharedReserve (h : (run c a b).run w = .ok ((), w')) :
    w.fam.inUse b.reserve = some false ∧ (w.ledger.bal b.reserve).getD 0 = 0 := unshared (k := .orchard) h

isi "iroha.privacy.bootstrap_orchard_pool.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for BootstrapPrivacyOrchardPoolV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn prepare_privacy_public_reserve_custody_v1", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn privacy_public_reserve_owner_v1", "crates/iroha_core/src/smartcontracts/isi/asset/public_balance_scope.rs::pub(crate) fn validate_committed_public_balance_scope", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1", "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation(", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(", "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(", "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(", "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_privacy_pool_reserve_available(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn is_policy_account(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_no_custody_owner("]
  model := run
  characterization := [success]
  effects := [effect]
  authority := [authorized]
  invariant := [unfunded, unsharedReserve]
end Orchard

namespace Ironwood
def run (c : Crypto) (a : AccountId) (b : Bootstrap) : Prog State Unit := exec .ironwood c a b
theorem success (c : Crypto) (a : AccountId) (b : Bootstrap) (w w' : World State) :
    (run c a b).run w = .ok ((), w') ↔ (∀ g ∈ checks c .ironwood a b w, g.1 = true) ∧
    w' = {w with fam := after c .ironwood b w} := ok_iff .. 
theorem effect (c : Crypto) (a : AccountId) (b : Bootstrap) : (run c a b).Within Effects.tables :=
  within _ _ _ _
theorem authorized (h : (run c a b).run w = .ok ((), w')) :
    certified c w.fam .ironwood b = true ∨ Governed (fun s : State => s.ctx) a w := by
  exact authority (k := .ironwood) h
theorem unfunded (h : (run c a b).run w = .ok ((), w')) :
    (w'.fam.custody (.ironwood, (c.reserveHash b.reserve).getD 0)).map Custody.allowance = some 0 ∧
    w'.ledger = w.ledger := zero_allowance (k := .ironwood) h
theorem unsharedReserve (h : (run c a b).run w = .ok ((), w')) :
    w.fam.inUse b.reserve = some false ∧ (w.ledger.bal b.reserve).getD 0 = 0 := unshared (k := .ironwood) h

isi "iroha.privacy.bootstrap_ironwood_pool.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for iroha_data_model::isi::privacy::BootstrapPrivacyIronwoodPoolV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn prepare_privacy_public_reserve_custody_v1", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn privacy_public_reserve_owner_v1", "crates/iroha_core/src/smartcontracts/isi/asset/public_balance_scope.rs::pub(crate) fn validate_committed_public_balance_scope", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1", "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation(", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn certified_pool_bootstrap", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(", "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(", "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(", "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_privacy_pool_reserve_available(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn is_policy_account(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_no_custody_owner("]
  model := run
  characterization := [success]
  effects := [effect]
  authority := [authorized]
  invariant := [unfunded, unsharedReserve]
end Ironwood

end Iroha.Isi.Privacy.Pools
