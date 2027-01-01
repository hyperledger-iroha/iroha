import Iroha.Isi.Privacy.Governance

/-! PGC bootstrap from an open, authenticated invocation. The original signed source supplies
the action table, slot declarations and occurrences. The detached Execute route is closed.
Only the native verification and the canonical encoding/hash functions are parameters. -/
namespace Iroha.Isi.Privacy.Pgc

structure Account where
  key : Nat
  left : Nat
  right : Nat
  deriving DecidableEq, Inhabited

structure Payload where
  group : RootGroup
  epoch : Nat
  root : Nat
  supply : Nat
  accounts : List Account
  deriving DecidableEq

structure Request where
  body : Payload
  action : Nat
  slot : Nat
  deriving DecidableEq

def Payload.valid (b : Payload) : Bool :=
  b.group.valid && b.group.protocol == .pgc && b.root != 0 && b.epoch == 1 &&
  decide (0 < b.supply ∧ b.supply ≤ u32Max) && [16,32,64].contains b.accounts.length &&
  b.accounts.all (fun r => r.key != 0 && r.left != 0 && r.right != 0) &&
  decide ((b.accounts.map Account.key).Pairwise (· < ·))

structure Slot where
  index : Nat
  length : Nat
  proofKind : Bool
  actionProofRole : Bool
  deriving Inhabited

structure Action where
  invocation : Nat
  /-- None binds to the transaction authority. -/
  explicitAuthority : Option AccountId
  wire : String
  administrative : Bool
  inputs : Nat
  slots : List Slot
  deriving Inhabited

structure Invocation where
  active : Bool
  binding : Nat
  actor : AccountId
  sourceAuthority : AccountId
  sourceNetwork : Option Nat
  /-- Exact original signed transaction identity for canonical intent hashing. -/
  source : Nat
  actions : Nat → Option Action
  occurrences : Nat → Option (List UInt8)
  issued : List Nat
  consumed : List Nat
  completed : List Nat

structure InvariantRow where
  supply : Nat
  root : Nat
  bootstrap : Nat
  proof : Nat

structure Origin where
  bootstrap : Nat
  proof : Nat
  height : Nat

structure State where
  ctx : BlockCtx
  genesis : Option Nat
  network : Nat
  protocols : Protocol → Option ProtocolPolicy
  policy : Consensus.Policy
  budget : Budget
  frame : Invocation
  invariants : RootGroup → Option InvariantRow
  accounts : RootGroup → List (Account × Nat × Origin)
  roots : RootGroup → List (Nat × Nat × Origin)
  heads : RootGroup → Option (Nat × Nat × Origin × Option (Nat × Nat) × Nat)

structure Verified where
  supply : Nat
  count : Nat
  tableDigest : Nat
  deriving DecidableEq

structure Crypto where
  frameBytes : Request → Option Nat
  digest : Payload → Option Nat
  point : Nat → Bool
  root : RootGroup → Nat → Nat → List Account → Option Nat
  material : Protocol → Bool
  intent : Nat → Option Nat
  statement : Nat → Action → Option Nat
  tableDigest : Payload → Option Nat
  /-- The compiled native PGC profile and generator parameters are fixed in this function. -/
  verifies : Payload → Nat → Nat → Nat → List UInt8 → Option Verified
  proofDigest : List UInt8 → Option Nat

def actionAt (s : State) (r : Request) := (s.frame.actions r.action).getD default
def slotAt (s : State) (r : Request) := (actionAt s r).slots.headD default
def proofAt (s : State) (r : Request) := (s.frame.occurrences (slotAt s r).index).getD []
def size (c : Crypto) (s : State) (r : Request) := (c.frameBytes r).getD 0 + (slotAt s r).length

def checks (c : Crypto) (r : Request) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  let b := r.body
  let f := s.frame
  let a := actionAt s r
  let sl := slotAt s r
  let d := c.digest b
  let proof := proofAt s r
  let tx := c.intent f.source
  let st := tx.bind (fun t => c.statement t a)
  let td := c.tableDigest b
  [((c.frameBytes r).isSome && decide ((c.frameBytes r).getD 0 ≤ u64Max), .malformed),
   (b.valid && d.isSome, .malformed), (f.active, .policy), ((f.actions r.action).isSome, .notFound),
   (a.invocation == f.binding, .policy), (a.explicitAuthority.getD f.sourceAuthority == f.actor, .unauthorized),
   (a.wire == "iroha.privacy.bootstrap_pgc_accounts.v1" && a.administrative && a.inputs == d.getD 0, .policy),
   (!f.completed.contains r.action, .alreadyExists), (r.slot == 0 && a.slots.length == 1, .malformed),
   (sl.proofKind && sl.actionProofRole, .malformed), (!f.issued.contains sl.index, .alreadyExists),
   (decide (size c s r ≤ u64Max), .arithmetic), (s.budget.admits (size c s r), .policy),
   (admitted c.material s.protocols .pgc s.ctx.height, .policy),
   ((s.heads b.group).isNone, .alreadyExists), ((s.invariants b.group).isNone, .policy),
   ((s.roots b.group).isEmpty, .policy), ((s.accounts b.group).isEmpty, .policy),
   (b.accounts.all (fun x => c.point x.key && c.point x.left && c.point x.right), .verification),
   (c.root b.group b.epoch b.supply b.accounts == some b.root, .policy), (s.genesis.isSome, .notFound),
   (st.isSome, .malformed), (f.sourceNetwork == some s.network && s.genesis == some s.network, .policy),
   (!f.consumed.contains sl.index, .alreadyExists), ((f.occurrences sl.index).isSome, .notFound),
   (proof.any (· != 0) && decide (0 < proof.length ∧ proof.length ≤ 4*1024*1024), .policy),
   (td.isSome && c.verifies b s.network r.action (st.getD 0) proof ==
       some ⟨b.supply,b.accounts.length,td.getD 0⟩, .verification),
   ((c.proofDigest proof).isSome, .malformed),
   (d.getD 0 != 0 && (c.proofDigest proof).getD 0 != 0 && s.ctx.height != 0, .policy),
   (s.policy.retention != 0, .policy)]

def after (c : Crypto) (r : Request) (w : World State) : State :=
  let s := w.fam
  let b := r.body
  let sl := slotAt s r
  let d := (c.digest b).getD 0
  let proof := (c.proofDigest (proofAt s r)).getD 0
  let origin : Origin := ⟨d, proof, s.ctx.height⟩
  {s with budget := s.budget.charge (size c s r),
          frame := {s.frame with issued := sl.index :: s.frame.issued,
                                 consumed := sl.index :: s.frame.consumed,
                                 completed := r.action :: s.frame.completed},
          invariants := putRow s.invariants b.group (some ⟨b.supply,b.root,d,proof⟩),
          accounts := putRow s.accounts b.group (b.accounts.map (fun x => (x,b.epoch,origin))),
          roots := putRow s.roots b.group [(b.epoch,b.root,origin)],
          heads := putRow s.heads b.group (some (b.epoch,b.root,origin,none,1))}

/-- The signed invocation route calls the handler with its actor as authority. -/
def exec (c : Crypto) (r : Request) : Prog State Unit := do
  let w ← view
  governedWrite State.ctx w.fam.frame.actor (checks c r) (after c r)

theorem ok_iff (c : Crypto) (r : Request) (w w' : World State) :
    (exec c r).run w = .ok ((), w') ↔ Governed State.ctx w.fam.frame.actor w ∧
    (∀ g ∈ checks c r w, g.1 = true) ∧ w' = {w with fam := after c r w} := by
  simp only [exec, run_bind, run_view]
  exact governedWrite_ok ..

theorem within (c : Crypto) (r : Request) : (exec c r).Within Effects.tables := by
  unfold exec
  exact Prog.Within.bind Prog.Within.view (fun _ => governedWrite_within _ _ _ _)

theorem authority (h : (exec c r).run w = .ok ((), w')) : Governed State.ctx w.fam.frame.actor w :=
  ((ok_iff ..).1 h).1

theorem fresh (h : (exec c r).run w = .ok ((), w')) :
    w.fam.heads r.body.group = none ∧ (w'.fam.invariants r.body.group).map InvariantRow.supply = some r.body.supply := by
  obtain ⟨_, hv, rfl⟩ := (ok_iff ..).1 h
  have hh := hv ((w.fam.heads r.body.group).isNone, .alreadyExists) (by simp [checks])
  exact ⟨by simpa using hh, by simp [after, putRow]⟩

def detached (_r : Request) : Prog State Unit := fail .policy
theorem refusal (r : Request) (w : World State) : (detached r).run w = .error .policy := rfl
theorem detached_effect (r : Request) : (detached r).Within Effects.none := trivial

isi "iroha.privacy.bootstrap_pgc_accounts.v1" / "OriginalSignedInvocation" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::pub(crate) fn execute_pgc_bootstrap(", "crates/iroha_core/src/executor/attachment_custody/pgc_bootstrap.rs::fn check_open_pgc_bootstrap(", "crates/iroha_core/src/executor/attachment_custody/pgc_bootstrap.rs::fn check_pgc_bootstrap(", "crates/iroha_core/src/executor/attachment_custody.rs::pub(crate) fn consume(", "crates/iroha_data_model/src/privacy/protocol.rs::impl PrivacyRuntimePgcAccountBootstrapV1", "crates/iroha_core_privacy/src/privacy_state/pgc_account_root.rs::pub fn derive_privacy_pgc_account_state_root_v1(", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(", "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(", "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(", "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [fresh]

isi "iroha.privacy.bootstrap_pgc_accounts.v1" / "Detached" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for BootstrapPrivacyPgcAccountsV1"]
  model := detached
  refusal := [refusal]
  effects := [detached_effect]

end Iroha.Isi.Privacy.Pgc
