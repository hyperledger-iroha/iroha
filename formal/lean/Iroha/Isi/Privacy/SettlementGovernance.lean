import Iroha.Isi.Privacy.Protocol

/-! Private settlement governance. Hashes are represented by the numeric value of the
big-endian bytes, so the sentinel `Hash::prehashed([0;32])` is one. The compact frontier stores
the last leaf and exactly those past sibling hashes selected by its position. -/

namespace Iroha.Isi.Privacy.Settlement

structure Route where
  space : Nat
  lane : Nat
  incarnation : Nat
  deriving DecidableEq, Inhabited

structure Lane where
  space : Nat
  incarnation : Nat
  activeFrom : Nat
  closing : Option Nat

structure PoolKey where
  route : Route
  id : Nat
  deriving DecidableEq, Inhabited

structure Revision where
  audit : Nat
  epoch : Nat
  number : Nat
  activation : Nat
  retirement : Option Nat
  digest : Nat
  deriving DecidableEq, Inhabited

def Revision.active (r : Revision) (h : Nat) : Bool :=
  decide (r.activation ≤ h) && r.retirement.all (fun t => decide (h < t))

def Revision.valid (r : Revision) : Bool :=
  r.audit != 1 && r.epoch != 0 && r.number != 0 && r.activation != 0 &&
  r.retirement.all (fun t => decide (r.activation < t)) && r.digest != 1

def Revision.follows (b a : Revision) : Bool :=
  b.audit != a.audit && decide (a.epoch < b.epoch) && b.digest != a.digest &&
  decide (a.activation < b.activation) && a.active (b.activation - 1)

structure Governance where
  version : Nat
  key : PoolKey
  asset : Nat
  current : Revision
  prior : List Revision := []
  deriving DecidableEq, Inhabited

def Governance.validFields (g : Governance) : Bool :=
  g.version == 1 && g.key.route.space != 0 && g.key.route.incarnation != 1 &&
  g.key.id != 0 && g.asset != 1 && g.current.valid

def Governance.valid (g : Governance) : Bool :=
  g.validFields && g.prior.length + 1 == g.current.number &&
  g.prior.zipIdx.all (fun (r, i) => r.valid && r.number == i+1) &&
  (g.prior.zip (g.prior ++ [g.current]).tail).all (fun (a,b) => b.follows a)

structure Frontier where
  size : Nat
  leaf : Option Nat
  ommers : List Nat
  deriving DecidableEq, Inhabited

structure Pool where
  version : Nat
  key : PoolKey
  governance : Nat
  epoch : Nat
  root : Nat
  frontier : Frontier
  deriving DecidableEq, Inhabited

inductive Origin where
  | governance (digest height : Nat)
  | settlement (reference : Nat)
  deriving DecidableEq

structure Crypto where
  profile : Protocol → Bool
  settlementProfile : Bool
  /-- Canonical program-id derivation can fail before constructing the namespace. -/
  programId : Option Nat
  /-- SHA-256 over the encoded IVM namespace, pool id and commitment. -/
  leafHash : Nat → Nat → Nat → Option Nat
  emptyLeaf : Nat
  /-- SHA-256 over the node domain, level, left node and right node. -/
  combine : Nat → Nat → Nat → Nat

/-- Hash the last leaf up to level 32. A set bit in its position consumes a stored
left sibling. A clear bit uses the empty right subtree of that level. -/
def Crypto.root (c : Crypto) (f : Frontier) : Nat :=
  let idx := f.size-1
  let top := (List.range 32).foldl (fun (current,empty,siblings) level =>
    let nextEmpty := c.combine level empty empty
    if idx.testBit level then
      (c.combine level (siblings.head?.getD empty) current,nextEmpty,siblings.tail)
    else
      (c.combine level current empty,nextEmpty,siblings))
    (f.leaf.getD c.emptyLeaf,c.emptyLeaf,f.ommers)
  top.1

/-- Carry the complete low subtrees, retaining the higher ommers unchanged. -/
def appendLeaf (c : Crypto) (program pool : Nat) (f : Frontier) (value : Nat) : Option Frontier := do
  guard (program != 0 && pool != 0 && value != 0 && decide (f.size < 2^32))
  let leaf ← c.leafHash program pool value
  if f.size == 0 then
    guard (f.leaf.isNone && f.ommers.isEmpty)
    return ⟨1,some leaf,[]⟩
  let old ← f.leaf
  let depth := ((List.range 32).takeWhile (f.size-1).testBit).length
  guard (decide (depth ≤ f.ommers.length))
  let parent := ((f.ommers.take depth).zipIdx).foldl (fun child (left,i) => c.combine i left child) old
  return ⟨f.size+1, some leaf,parent :: f.ommers.drop depth⟩

structure State where
  ctx : BlockCtx
  policy : Protocol → Option ProtocolPolicy
  lanes : Nat → Option Lane
  governance : PoolKey → Option Governance
  pools : PoolKey → Option Pool
  origins : PoolKey × Nat × Nat → Option Origin
  /-- Pools with a registered leg, projected from the output rows of the transaction's
  staged-lock map. -/
  registeredPools : List PoolKey
  /-- For each retained receipt, its final height and every leg's pool key: the ordinary receipts
  of `world.private_settlement_receipts` and the completed priced bundles of
  `world.priced_settlement_bundles` (`Iroha.Isi.PrivateSwap`). -/
  receiptLegs : List (Nat × List PoolKey)

def admittedNow (c : Crypto) (s : State) : Bool :=
  admitted c.profile s.policy .ivm s.ctx.height && c.settlementProfile &&
  ((s.policy .ivm).getD (.initial .ivm)).current.values == [2, 2]

def routeActive (s : State) (r : Route) : Bool :=
  let h := s.ctx.height - 1
  (s.lanes r.lane).any fun l =>
    h != 0 && r.lane != 0 && l.space == r.space && decide (l.activeFrom ≤ h) &&
    l.closing.all (fun x => decide (h < x)) && l.incarnation % 2 == 1 &&
    l.incarnation == r.incarnation

/-- The exact incarnation still exists, open or closing. Finalize continues a bundle whose
Register checked `routeActive`; the lane step keeps a closing incarnation that a registered
bundle names until the bundle is released. -/
def routePresent (s : State) (r : Route) : Bool :=
  (s.lanes r.lane).any fun l =>
    r.lane != 0 && l.space == r.space && l.incarnation % 2 == 1 &&
    l.incarnation == r.incarnation

def positions (n : Nat) : List Nat := (List.range 32).filter n.testBit

def frontierFor (c : Crypto) (p : PoolKey) (cs : List Nat) : Option Frontier := do
  let program ← c.programId
  if program == 0 || p.id == 0 || cs.isEmpty || !decide cs.Nodup || cs.contains 0 ||
      cs.length > 2^32 then none else
  cs.foldlM (appendLeaf c program p.id) ⟨0,none,[]⟩

def Pool.valid (c : Crypto) (p : Pool) : Bool :=
  p.version == 1 && p.key.id != 0 && p.key.route.incarnation != 1 && p.governance != 1 &&
  p.epoch != 0 && p.root != 0 && p.frontier.size != 0 &&
  c.programId.any (· != 0) && decide (p.frontier.size ≤ 2^32) && p.frontier.leaf.isSome &&
  p.frontier.ommers.length == (positions (p.frontier.size-1)).length && c.root p.frontier == p.root

/-- Fields checked by the instruction before consulting admission or routing. The public wire
validator tests literal zero bytes. Projection validation subsequently tests the marked sentinel. -/
def instructionFields (g : Governance) : Bool :=
  g.version == 1 && g.key.route.space != 0 && g.key.route.incarnation != 0 && g.key.id != 0 &&
  g.asset != 0 && g.current.audit != 0 && g.current.epoch != 0 && g.current.digest != 0 &&
  g.current.number != 0 && g.current.activation != 0 &&
  g.current.retirement.all (fun t => decide (g.current.activation < t))

def initialCommitments (cs : List Nat) : Bool :=
  !cs.isEmpty && decide (cs.length ≤ 4096) && !cs.contains 0 &&
  decide (cs.Pairwise (· < ·))

/-- Construct the exact publication plan; an exact replay keeps all three original rows,
including the original admission height. -/
def bootstrapPlan (c : Crypto) (s : State) (g : Governance) (cs : List Nat) : Option State := do
  if !g.valid || s.ctx.height == 0 || !g.current.active s.ctx.height then none else
  let frontier ← frontierFor c g.key cs
  let p := Pool.mk 1 g.key g.current.digest 1 (c.root frontier) frontier
  if !p.valid c then none else
  let rk := (g.key, 1, p.root)
  match s.governance g.key with
  | some existing =>
    if existing == g && s.pools g.key == some p &&
      (s.origins rk).any (fun origin => match origin with
        | .governance d h => d == g.current.digest && g.current.active h
        | .settlement _ => false) then some s else none
  | none =>
    if (s.pools g.key).isSome || (s.origins rk).isSome then none else
    some { s with governance := putRow s.governance g.key (some g)
                  pools := putRow s.pools g.key (some p)
                  origins := putRow s.origins rk (some (.governance g.current.digest s.ctx.height)) }

def activationChecks (c : Crypto) (s : State) (g : Governance) (cs : List Nat) :
    List (Bool × Err) :=
  [(instructionFields g, .malformed), (initialCommitments cs, .malformed),
   (admittedNow c s, .policy), (routeActive s g.key.route, .policy)]

def activate (c : Crypto) (a : AccountId) (payload : Governance) (cs : List Nat) : Prog State Unit := do
  ensureGovernance State.ctx a
  let s := (← view).fam
  let g := {payload with prior := []}
  checkAll (activationChecks c s g cs)
  setFam (← expect (bootstrapPlan c s g cs) .policy)

theorem governed_ok (a : AccountId) (w w' : World State) (u : Unit) :
    (ensureGovernance State.ctx a).run w = .ok (u,w') ↔ Governed State.ctx a w ∧ w' = w := by
  cases u
  exact ensureGovernance_ok_iff ..

theorem activate_ok (c : Crypto) (a : AccountId) (g : Governance) (cs : List Nat) (w w' : World State) :
    (activate c a g cs).run w = .ok ((), w') ↔
      Governed State.ctx a w ∧
      (∀ q ∈ activationChecks c w.fam {g with prior := []} cs, q.1 = true) ∧
      ∃ s, bootstrapPlan c w.fam {g with prior := []} cs = some s ∧ w' = {w with fam := s} := by
  isi_ok [activate, governed_ok, checkAll_ok]

theorem activate_effects (c : Crypto) (a : AccountId) (g : Governance) (cs : List Nat) :
    (activate c a g cs).Within Effects.tables := by
  unfold activate
  effects [ensureGovernance_within, checkAll_within]

theorem activate_authority {c a g cs w w'} (h : (activate c a g cs).run w = .ok ((),w')) :
    Governed State.ctx a w := ((activate_ok ..).1 h).1

theorem activate_commitments {c a g cs w w'} (h : (activate c a g cs).run w = .ok ((),w')) :
    cs.Pairwise (· < ·) ∧ 0 ∉ cs ∧ cs.length ≤ 4096 := by
  have hg := ((activate_ok ..).1 h).2.1
  have hc := hg (initialCommitments cs, .malformed) (by simp [activationChecks])
  simp only [initialCommitments, Bool.and_eq_true, Bool.not_eq_true', decide_eq_true_eq] at hc
  exact ⟨hc.2, by simpa using hc.1.2, hc.1.1.2⟩

isi "iroha.private_settlement.activate_pool.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::impl Execute for ActivatePrivateSettlementPoolV1", "crates/iroha_data_model/src/isi/private_settlement.rs::impl ActivatePrivateSettlementPoolV1", "crates/iroha_core/src/state.rs::pub(crate) fn bootstrap_private_settlement_pool_v1(", "crates/iroha_core/src/state.rs::fn ensure_private_settlement_admitted_v1(", "crates/iroha_core/src/state.rs::fn ensure_private_settlement_route_active_v1(", "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_pool_bootstrap_v1(", "crates/iroha_core_privacy/src/privacy_engines/proof_managed_accumulator.rs::pub fn build_proof_managed_frontier_v1(", "crates/iroha_data_model/src/nexus/private_settlement/context/governance.rs::pub fn validate_public_lineage(", "crates/iroha_data_model/src/nexus/private_settlement/context/authority.rs::pub fn private_settlement_native_route_v1(", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(", "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(", "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(", "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := activate
  characterization := [activate_ok]
  effects := [activate_effects]
  authority := [activate_authority]
  invariant := [activate_commitments]

end Iroha.Isi.Privacy.Settlement
