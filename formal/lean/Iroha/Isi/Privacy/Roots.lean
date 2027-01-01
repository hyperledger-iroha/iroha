import Iroha.Isi.Privacy.Governance

/-! Generic publication. The only generically publishable role in the release is the
Bootle–Lantern revocation root. The provenance projection below is its governance record.
Other namespaces are framed pointwise. -/
namespace Iroha.Isi.Privacy.Roots

structure Provenance where
  digest : Nat
  height : Nat
  deriving DecidableEq, Repr

structure Entry where
  epoch : Nat
  root : Nat
  provenance : Provenance
  deriving DecidableEq, Repr

structure Head extends Entry where
  anchor : Option (Nat × Nat)
  count : Nat
  deriving DecidableEq, Repr

structure State where
  ctx : BlockCtx
  policy : Consensus.Policy
  storage : StorageSelection
  protocols : Protocol → Option ProtocolPolicy
  heads : RootGroup → Option Head
  history : RootGroup → List Entry

structure Crypto where
  material : Protocol → Bool
  digest : RootKey → Option Nat

def Head.valid (h : Head) : Bool :=
  decide (0 < h.count ∧ h.count ≤ u32Max ∧ 0 < h.epoch ∧ h.epoch ≤ u64Max) &&
  h.root != 0 && h.provenance.digest != 0 && h.provenance.height != 0 &&
  h.anchor.all (fun (epoch,root) => epoch != 0 && root != 0 && decide (epoch < h.epoch))

def checks (c : Crypto) (k : RootKey) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  let old := s.heads k.group
  let rows := s.history k.group
  let cap := s.policy.retention
  [(k.group.protocol != .ironwood || s.storage.ironwood, .policy), (k.valid, .malformed),
   (k.group.role != .pgc, .policy), (k.group.role != .registry, .policy),
   (k.group.protocol != .x509, .policy),
   (admitted c.material s.protocols k.group.protocol s.ctx.height, .policy),
   (k.group.role == .revocation || k.group.role == .ca, .policy),
   (old.all (fun h => decide (h.epoch < k.epoch)), .policy),
   (match old with
      | some h => (RootKey.mk k.group h.epoch h.root).valid &&
        (rows.find? (fun e => e.epoch == h.epoch && e.root == h.root)).map Entry.provenance
          == some h.provenance
      | none => rows.isEmpty, .policy),
   ((c.digest k).isSome, .malformed), ((c.digest k).getD 0 != 0 && s.ctx.height != 0, .policy),
   (cap != 0, .policy), (!rows.any (fun r => r.epoch == k.epoch && r.root == k.root), .alreadyExists),
   (!rows.any (fun r => r.epoch == k.epoch), .policy), (rows.all (fun r => decide (r.epoch < k.epoch)), .policy),
   (decide (rows.length + 1 ≤ u64Max), .arithmetic), (decide (rows.length + 1 ≤ cap), .policy),
   (old.all Head.valid, .policy), (old.all (fun h => decide (h.count + 1 ≤ u32Max)), .arithmetic)]

def after (c : Crypto) (k : RootKey) (w : World State) : State :=
  let s := w.fam
  let e : Entry := ⟨k.epoch, k.root, ⟨(c.digest k).getD 0, s.ctx.height⟩⟩
  let old := s.heads k.group
  let head : Head := ⟨e, old.bind Head.anchor, (old.map Head.count).getD 0 + 1⟩
  {s with heads := putRow s.heads k.group (some head),
          history := putRow s.history k.group (s.history k.group ++ [e])}

def exec (c : Crypto) (a : AccountId) (k : RootKey) : Prog State Unit :=
  governedWrite State.ctx a (checks c k) (after c k)

theorem ok_iff (c : Crypto) (a : AccountId) (k : RootKey) (w w' : World State) :
    (exec c a k).run w = .ok ((), w') ↔ Governed State.ctx a w ∧
    (∀ g ∈ checks c k w, g.1 = true) ∧ w' = {w with fam := after c k w} :=
  governedWrite_ok ..

theorem within (c : Crypto) (a : AccountId) (k : RootKey) : (exec c a k).Within Effects.tables :=
  governedWrite_within _ _ _ _

theorem authority (h : (exec c a k).run w = .ok ((), w')) : Governed State.ctx a w :=
  ((ok_iff ..).1 h).1

theorem newer_than_all (h : (exec c a k).run w = .ok ((), w')) :
    ∀ e ∈ w.fam.history k.group, e.epoch < k.epoch := by
  have hg := ((ok_iff ..).1 h).2.1
  have ht := hg ((w.fam.history k.group).all (fun r => decide (r.epoch < k.epoch)), .policy)
    (by simp [checks])
  simpa using ht

def Coherent (s : State) : Prop := ∀ g,
  (s.heads g).map Head.count = (if (s.history g).isEmpty then none else some (s.history g).length)

theorem coherent_after (h : (exec c a k).run w = .ok ((), w')) (hc : Coherent w.fam) :
    Coherent w'.fam := by
  obtain ⟨_, _, rfl⟩ := (ok_iff ..).1 h
  intro g
  by_cases hg : g = k.group
  · subst g
    specialize hc k.group
    cases ht : w.fam.history k.group <;> cases hh : w.fam.heads k.group <;>
      simp_all [after, putRow]
  · simpa [after, putRow, hg] using hc g

inductive Reachable (start : World State) : World State → Prop
  | initial : Reachable start start
  | publish : Reachable start w → (exec c a k).run w = .ok ((), w') → Reachable start w'

theorem reachable_coherent (hc : Coherent start.fam) (h : Reachable start w) : Coherent w.fam := by
  induction h with
  | initial => exact hc
  | publish _ hs ih => exact coherent_after hs ih

isi "iroha.privacy.publish_root.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for PublishPrivacyRootV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn planned_privacy_root_count_v1", "crates/iroha_core_privacy/src/privacy_state.rs::pub fn plan_privacy_root_history_update_v1", "crates/iroha_core_privacy/src/privacy_state.rs::impl PrivacyRootHeadRecordV1", "crates/iroha_data_model/src/privacy/protocol.rs::impl PrivacyRuntimeRootPublicationV1", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core/src/runtime.rs::pub(crate) fn ensure_privacy_protocol_storage_v1", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::pub(super) fn ensure_privacy_governance", "crates/iroha_core/src/smartcontracts/isi/privacy/governance_authorization.rs::fn has_exact_permission(", "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn account_holds(", "crates/iroha_core/src/state.rs::fn account_roles_iter<'slf>(", "crates/iroha_core/src/state/range_bounds.rs::impl<'role> RoleIdByAccountBounds<'role> {"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [newer_than_all, coherent_after]

end Iroha.Isi.Privacy.Roots
