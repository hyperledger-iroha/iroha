import Iroha.Isi.Asset.FiHistorical

/-! Assertion of a current FI snapshot. The link-approval selector observes its proposed
controller. The transfer selector observes the controller in the currently stored wallet link.
Both observe all selected rows, including absence, disabled relations and stale revisions. -/
namespace Iroha.Isi.Asset.Fi

structure Current where
  floor : Floor
  incarnation : Nat
  uid : Nat
  hash : Nat

def selectedAddress (t : Target) (l : Option Link) : Option Nat :=
  match t with
  | .approval v _ => v.controller
  | .transfer .. => l.bind Link.controller

def makeSnapshot (t : Target) (q : Current) (w : World Observation) : Snapshot :=
  let (d,a,f,r) := t.key
  let s := w.fam
  let l := value (s.links (d,a))
  { asset := d, incarnation := (s.incarnation d).getD 0, wallet := a,
    uid := q.uid, fiAccount := f, ref := r, binding := value (s.binding (d,a)),
    policy := value (s.policy (d,q.uid)), fi := value (s.fi (d,f)),
    att := value (s.att (d,a,f,r)), link := l,
    controller := (selectedAddress t l).bind fun c => (observedSubject w c true).map (c,·) }

def sizeOfRow (r : Row α) := (r.map Frame.size).getD 0

/-- Each selected frame is charged against the remaining budget before its canonical decode. -/
def readChecks (remaining : Nat) (r : Row α) : Checks :=
  [(sizeOfRow r ≤ remaining,.policy), (r.all (fun f => f.decoded.isSome),.policy)]

def contextChecks (a : AccountId) (t : Target) (q : Current) (w : World Observation) : Checks :=
  let (d,wallet,f,r) := t.key
  let s := w.fam
  let b := s.binding (d,wallet)
  let p := s.policy (d,q.uid)
  let fi := s.fi (d,f)
  let atst := s.att (d,wallet,f,r)
  let l := s.links (d,wallet)
  let left1 := s.ceiling - sizeOfRow b
  let left2 := left1 - sizeOfRow p
  let left3 := left2 - sizeOfRow fi
  let left4 := left3 - sizeOfRow atst
  let left5 := left4 - sizeOfRow l
  let sn := makeSnapshot t q w
  let controllerChecks := match selectedAddress t sn.link with
    | none => []
    | some c =>
      let binding := s.bindingForAddress c
      let size := (binding.bind s.bindingFrameSize).getD 0
      [(binding.all (fun x => fits (s.bindingFrameSize x) left5),.policy),
       (sizeOfRow s.handshake ≤ left5 - size,.policy),
       ((s.instanceHash c).isNone || !s.handshakeDeferred,.policy),
       (sn.controller.all (fun (address,subject) => s.addressCopies address && s.accountCopies subject),.policy)]
  limits s ++ [(t.valid,.policy)] ++ authorized a d wallet false w ++ floorChecks s q.floor ++
    [(fits (s.targetSize t) s.ceiling,.policy)] ++
    readChecks s.ceiling b ++ readChecks left1 p ++ readChecks left2 fi ++ readChecks left3 atst ++
    readChecks left4 l ++ controllerChecks ++
    [(incarnationValid q.incarnation,.policy),
     (s.incarnation d == some q.incarnation && q.uid != 0,.policy),
     (sn.binding.all (fun v => v.asset == d && v.wallet == wallet && v.uid == q.uid),.policy),
     (sn.binding.isNone || sn.policy.any (fun v => v.accounts.contains wallet),.policy),
     (sn.policy.all (fun v => policyShape v && v.asset == d && v.uid == q.uid &&
       (sn.binding.isSome || !v.accounts.contains wallet)),.policy),
     (sn.fi.all (fiValid (d,f)),.policy),
     (sn.att.all (fun v => v.key == t.key && v.rev != 0),.policy),
     (sn.link.all (fun v => linkShape v && v.key == (d,wallet)),.policy),
     (s.accountCopies wallet && s.accountCopies f,.policy),
     (fits (s.snapshotSize sn) s.ceiling,.policy), (s.snapshotHash sn == some q.hash,.policy)]

def assertApproval (a : AccountId) (v : Link) (expected : Nat) (q : Current) :=
  observe (contextChecks a (.approval v expected) q)

def assertTransfer (a : AccountId) (i : Offramp) (f : AccountId) (r x y : Nat) (q : Current) :=
  observe (contextChecks a (.transfer i f r x y) q)

theorem assertApproval_ok (a v n q) (w w' : World Observation) :
    (assertApproval a v n q).run w = .ok ((),w') ↔
    passed (contextChecks a (.approval v n) q w) = true ∧ w' = w := observe_ok _ _ _

theorem assertTransfer_ok (a i f r x y q) (w w' : World Observation) :
    (assertTransfer a i f r x y q).run w = .ok ((),w') ↔
    passed (contextChecks a (.transfer i f r x y) q w) = true ∧ w' = w := observe_ok _ _ _

theorem assertApproval_within (a v n q) : (assertApproval a v n q).Within Effects.none := observe_within _
theorem assertTransfer_within (a i f r x y q) :
    (assertTransfer a i f r x y q).Within Effects.none := observe_within _

private theorem current_owner_hash {a t q w} (h : passed (contextChecks a t q w) = true) :
    w.fam.owner t.key.1 = a ∧
    w.fam.snapshotHash (makeSnapshot t q w) = some q.hash := by
  simp [passed, contextChecks, authorized] at h
  grind

theorem assertApproval_authority {a v n q w w'} (h : (assertApproval a v n q).run w = .ok ((),w')) :
    w.fam.owner v.asset = a := (current_owner_hash ((assertApproval_ok _ _ _ _ _ _).1 h).1).1

theorem assertApproval_snapshot {a v n q w w'} (h : (assertApproval a v n q).run w = .ok ((),w')) :
    w.fam.snapshotHash (makeSnapshot (.approval v n) q w) = some q.hash :=
  (current_owner_hash ((assertApproval_ok _ _ _ _ _ _).1 h).1).2

theorem assertTransfer_authority {a i f r x y q w w'}
    (h : (assertTransfer a i f r x y q).run w = .ok ((),w')) : w.fam.owner i.asset = a :=
  (current_owner_hash ((assertTransfer_ok _ _ _ _ _ _ _ _ _).1 h).1).1

theorem assertTransfer_snapshot {a i f r x y q w w'}
    (h : (assertTransfer a i f r x y q).run w = .ok ((),w')) :
    w.fam.snapshotHash (makeSnapshot (.transfer i f r x y) q w) = some q.hash :=
  (current_owner_hash ((assertTransfer_ok _ _ _ _ _ _ _ _ _).1 h).1).2

isi "iroha.asset.fi.context.assert.v1" / "LinkApproval" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::impl Execute for AssertAssetFiContextV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn current(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn target_selection(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn current_snapshot_bounded(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn snapshot_from_rows(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn selected_controller<",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn authorize(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn floor(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn within_limits<T>(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn bounded_frame<T:",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn read<T:",
    "crates/iroha_core/src/smartcontracts/code.rs::fn try_borrow_active_contract_subject_for_observation<",
    "crates/iroha_data_model/src/smart_contract.rs::pub fn is_held_at(",
    "crates/iroha_core/src/executor/root_scope.rs::fn ensure_committed_artifact_scope_with(",
    "crates/iroha_core/src/sumeragi/lanes/routing.rs::fn read_committed_root_scope(",
    "crates/iroha_sumeragi/src/availability.rs::pub fn validate(&self)",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn validate_link_shape("]
  model := assertApproval
  characterization := [assertApproval_ok]
  effects := [assertApproval_within]
  authority := [assertApproval_authority]
  invariant := [assertApproval_snapshot]

isi "iroha.asset.fi.context.assert.v1" / "Transfer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::impl Execute for AssertAssetFiContextV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn current(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn target_selection(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn current_snapshot_bounded(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn snapshot_from_rows(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn selected_controller<",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn authorize(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn floor(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn within_limits<T>(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn bounded_frame<T:",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn read<T:",
    "crates/iroha_core/src/smartcontracts/code.rs::fn try_borrow_active_contract_subject_for_observation<",
    "crates/iroha_data_model/src/smart_contract.rs::pub fn is_held_at(",
    "crates/iroha_core/src/executor/root_scope.rs::fn ensure_committed_artifact_scope_with(",
    "crates/iroha_core/src/sumeragi/lanes/routing.rs::fn read_committed_root_scope(",
    "crates/iroha_sumeragi/src/availability.rs::pub fn validate(&self)",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn validate_link_shape("]
  model := assertTransfer
  characterization := [assertTransfer_ok]
  effects := [assertTransfer_within]
  authority := [assertTransfer_authority]
  invariant := [assertTransfer_snapshot]

end Iroha.Isi.Asset.Fi
