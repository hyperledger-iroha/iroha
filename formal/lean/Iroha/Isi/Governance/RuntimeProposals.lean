import Iroha.Isi.Governance.ContractProposals
import Iroha.Isi.Governance.Closed

/-!
# Runtime-upgrade proposals and the closed SCCP route proposal

`RT` holds what `change_set::admit_proposal` and `containment::record_review` read and write. The
successor projection (`change_set::successor` over selection, scheduled change sets and published
definitions) is the runtime family's own state machine; here it is the predicate `applies`.
-/

namespace Iroha.Isi.Governance.Proposal

structure ChangeSet where
  /-- `None` when the canonical encoding fails. -/
  id : Option Nat
  network : Nat
  universal : Bool
  effective : Nat
  /-- `needs_disable_notice`. -/
  disables : Bool
  /-- Definitions named by the transitions, and wires they bind or unbind. -/
  direct : List Nat
  wires : List Nat
  deriving DecidableEq

inductive RAction where
  | schedule (c : ChangeSet)
  | cancel (id : Nat)
  deriving DecidableEq

structure Containment where
  active : Bool
  contained : List Nat
  review : Option (Nat × Nat)

/-- `RuntimeNoticeV1`: its block floor and its remaining content. -/
structure Notice where
  blocks : Nat
  rest : Nat

structure RT where
  /-- Committed `(activation, disable)` notices. -/
  policy : Option (Notice × Notice)
  /-- `none` malformed; `some none` not committed; else trusted signers and threshold. -/
  provenance : Option (Option (List Nat × Nat))
  scheduled : Nat → Bool
  applies : ChangeSet → Bool
  /-- `bound_to(selection, wire)`. -/
  boundTo : Nat → List Nat
  containments : Nat → Option Containment
  nowMs : Nat

structure Endorsement where
  changeSet : Nat
  signer : Nat
  /-- The signature verifies. -/
  ok : Bool

/-- `check_provenance`. -/
def provenanceChecks (r : RT) (x : RAction) (es : List Endorsement) : List (Bool × Err) :=
  (r.provenance.isSome, .malformed) ::
  match x, r.provenance.bind id with
  | .schedule c, some (signers, threshold) =>
    [(decide (es.length ≤ signers.length), .policy), (c.id.isSome, .malformed),
     (decide (threshold ≤ (signers.eraseDups.filter (fun k =>
        es.any (fun e => some e.changeSet == c.id && e.signer == k && e.ok))).length), .verification)]
  | _, _ => [(es.isEmpty, .policy)]

/-- The notice an action needs under the committed policy. -/
def noticeOf (p : Notice × Notice) : RAction → Notice
  | .schedule c => if c.disables then p.2 else p.1
  | .cancel _ => p.1

/-- `admit_proposal`: `es = none` is the baseline instruction, which checks no provenance. -/
def admitChecks (s : State RT) (x : RAction) (es : Option (List Endorsement)) : List (Bool × Err) :=
  let r := s.runtime
  (r.policy.isSome, .policy) ::
  ((match es with
    | some es => provenanceChecks r x es
    | none => []) ++
   (match x with
    | .schedule c => [(c.network == s.network, .policy), (c.universal, .policy),
        (r.policy.all (fun p => decide (s.height + (noticeOf p x).blocks ≤ c.effective)), .policy),
        (c.id.isSome, .malformed), (r.applies c, .policy)]
    | .cancel id => [(r.scheduled id, .notFound)]))

/-- `record_review`. -/
def reviewed (x : RAction) (s : State RT) : State RT :=
  match x with
  | .cancel _ => s
  | .schedule c =>
    let hit := c.direct ++ c.wires.flatMap s.runtime.boundTo
    let mark : Containment → Containment := fun k =>
      if k.active && k.contained.any hit.contains then { k with review := some (c.id.getD 0, s.height) }
      else k
    { s with runtime := { s.runtime with containments := fun i => (s.runtime.containments i).map mark } }

def canPropose : Perm := ⟨"CanProposeRuntimeChangeSet", []⟩

/-- Canonical content of an action and a notice. -/
structure RuntimeCodec where
  action : RAction → Nat
  notice : Notice → Nat

def runtimeKind (rc : RuntimeCodec) (a : AccountId) (x : RAction) (s : State RT) : Kind :=
  .runtime a (rc.action x) (rc.notice ((s.runtime.policy.map (noticeOf · x)).getD ⟨0, 0⟩)) s.runtime.nowMs

/-- A retained runtime proposal must have the same operator and action. -/
def sameRuntime (rc : RuntimeCodec) (a : AccountId) (x : RAction) (r : Row) : Bool :=
  match r.kind with
  | .runtime o act _ _ => o == a && act == rc.action x
  | _ => false

def runtimeChecks (a : AccountId) (x : RAction) (es : Option (List Endorsement))
    (w : World (State RT)) : List (Bool × Err) :=
  (w.authz.holds a canPropose, .unauthorized) :: admitChecks w.fam x es

def proposeRuntime (c : Codec) (rc : RuntimeCodec) (a : AccountId) (x : RAction)
    (es : Option (List Endorsement)) : Prog (State RT) Unit :=
  propose c (runtimeChecks a x es) a (runtimeKind rc a x) (fun _ => sameRuntime rc a x) (reviewed x)

def RuntimeOk (c : Codec) (rc : RuntimeCodec) (a : AccountId) (x : RAction)
    (es : Option (List Endorsement)) (w w' : World (State RT)) : Prop :=
  ((∀ g ∈ runtimeChecks a x es w, g.1 = true) ∧
    ∀ g ∈ submitChecks c a (runtimeKind rc a x w.fam) (sameRuntime rc a x) (reviewed x w.fam),
      g.1 = true) ∧
  w' = { w with fam := submitted c a (runtimeKind rc a x w.fam) (reviewed x w.fam) }

theorem reviewed_keeps (x : RAction) (s : State RT) :
    (reviewed x s).proposals = s.proposals ∧ (reviewed x s).height = s.height ∧
      (reviewed x s).feeIndex = s.feeIndex := by
  cases x <;> exact ⟨rfl, rfl, rfl⟩

theorem runtime_extends {c rc a x es w w'} (h : RuntimeOk c rc a x es w w') :
    Extends w.fam w'.fam := by
  obtain ⟨_, rfl⟩ := h
  obtain ⟨hp, hh, _⟩ := reviewed_keeps x w.fam
  obtain ⟨h₁, h₂⟩ := submitted_extends c a (runtimeKind rc a x w.fam) (reviewed x w.fam)
  exact ⟨h₁.trans hh, fun id r hr => h₂ id r (hp ▸ hr)⟩

namespace ProposeRuntimeUpgradeProposal

def exec (c : Codec) (rc : RuntimeCodec) (a : AccountId) (x : RAction) : Prog (State RT) Unit :=
  proposeRuntime c rc a x none

theorem ok_iff (c : Codec) (rc : RuntimeCodec) (a : AccountId) (x : RAction)
    (w w' : World (State RT)) :
    (exec c rc a x).run w = .ok ((), w') ↔ RuntimeOk c rc a x none w w' := by
  unfold exec proposeRuntime RuntimeOk; exact propose_ok ..

theorem within (c : Codec) (rc : RuntimeCodec) (a : AccountId) (x : RAction) :
    (exec c rc a x).Within Effects.tables := by
  unfold exec proposeRuntime; exact propose_within _ _ _ _ _ _

theorem authority {c rc a x w w'} (h : (exec c rc a x).run w = .ok ((), w')) :
    w.authz.holds a canPropose = true :=
  ((ok_iff ..).1 h).1.1 (w.authz.holds a canPropose, .unauthorized) (by simp [runtimeChecks])

theorem once {c rc a x w w'} (h : (exec c rc a x).run w = .ok ((), w')) :
    Extends w.fam w'.fam := runtime_extends ((ok_iff ..).1 h)

/-- A scheduled change set targets this network's universal root and keeps its notice. -/
theorem noticed {c rc a k w w'} (h : (exec c rc a (.schedule k)).run w = .ok ((), w')) :
    k.network = w.fam.network ∧ k.universal = true ∧ ∃ p, w.fam.runtime.policy = some p ∧
      w.fam.height + (noticeOf p (.schedule k)).blocks ≤ k.effective := by
  have hc := ((ok_iff ..).1 h).1.1
  have h₀ := hc (w.fam.runtime.policy.isSome, .policy) (by simp [runtimeChecks, admitChecks])
  have h₁ := hc (k.network == w.fam.network, .policy) (by simp [runtimeChecks, admitChecks])
  have h₂ := hc (k.universal, .policy) (by simp [runtimeChecks, admitChecks])
  have h₃ := hc (w.fam.runtime.policy.all (fun p => decide
    (w.fam.height + (noticeOf p (.schedule k)).blocks ≤ k.effective)), .policy)
    (by simp [runtimeChecks, admitChecks])
  obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h₀
  exact ⟨by simpa using h₁, h₂, p, hp, by simpa [hp] using h₃⟩

def withProvenance (p : Option (Option (List Nat × Nat))) (s : State RT) : State RT :=
  { s with runtime := { s.runtime with provenance := p } }

/-- The baseline instruction is admitted whatever provenance policy is committed. The finding
discusses the consequence. -/
theorem provenance_not_checked {c rc a x w w'} (p : Option (Option (List Nat × Nat)))
    (h : (exec c rc a x).run w = .ok ((), w')) :
    ∃ v, (exec c rc a x).run { w with fam := withProvenance p w.fam } = .ok ((), v) := by
  obtain ⟨⟨h₁, h₂⟩, _⟩ := (ok_iff ..).1 h
  refine ⟨_, (ok_iff ..).2 ⟨⟨?_, ?_⟩, rfl⟩⟩
  · cases x <;> exact h₁
  · cases x <;> exact h₂

isi "iroha.instruction.v1::governance::ProposeRuntimeUpgradeProposal" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeRuntimeUpgradeProposal", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn propose_runtime_upgrade(", "crates/iroha_core/src/runtime/change_set.rs::pub fn admit_proposal(", "crates/iroha_core/src/runtime/change_set.rs::pub fn admit<S>(", "crates/iroha_core/src/runtime/containment.rs::pub fn record_review("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once, noticed]
  property := [provenance_not_checked]

end ProposeRuntimeUpgradeProposal

namespace ProposeEndorsedRuntimeUpgradeProposal

def exec (c : Codec) (rc : RuntimeCodec) (a : AccountId) (x : RAction) (es : List Endorsement) :
    Prog (State RT) Unit := proposeRuntime c rc a x (some es)

theorem ok_iff (c : Codec) (rc : RuntimeCodec) (a : AccountId) (x : RAction)
    (es : List Endorsement) (w w' : World (State RT)) :
    (exec c rc a x es).run w = .ok ((), w') ↔ RuntimeOk c rc a x (some es) w w' := by
  unfold exec proposeRuntime RuntimeOk; exact propose_ok ..

theorem within (c : Codec) (rc : RuntimeCodec) (a : AccountId) (x : RAction)
    (es : List Endorsement) : (exec c rc a x es).Within Effects.tables := by
  unfold exec proposeRuntime; exact propose_within _ _ _ _ _ _

theorem authority {c rc a x es w w'} (h : (exec c rc a x es).run w = .ok ((), w')) :
    w.authz.holds a canPropose = true :=
  ((ok_iff ..).1 h).1.1 (w.authz.holds a canPropose, .unauthorized) (by simp [runtimeChecks])

theorem once {c rc a x es w w'} (h : (exec c rc a x es).run w = .ok ((), w')) :
    Extends w.fam w'.fam := runtime_extends ((ok_iff ..).1 h)

/-- Under a committed policy at least `threshold` distinct trusted signers endorsed this exact
change set. -/
theorem endorsed {c rc a k es w w' signers threshold}
    (h : (exec c rc a (.schedule k) es).run w = .ok ((), w'))
    (hp : w.fam.runtime.provenance = some (some (signers, threshold))) :
    threshold ≤ (signers.eraseDups.filter (fun s =>
      es.any (fun e => some e.changeSet == k.id && e.signer == s && e.ok))).length := by
  have hc := ((ok_iff ..).1 h).1.1
  have := hc (decide (threshold ≤ (signers.eraseDups.filter (fun s =>
    es.any (fun e => some e.changeSet == k.id && e.signer == s && e.ok))).length), .verification)
    (by simp [runtimeChecks, admitChecks, provenanceChecks, hp])
  exact of_decide_eq_true this

isi "iroha.instruction.v1::governance::ProposeEndorsedRuntimeUpgradeProposal" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeEndorsedRuntimeUpgradeProposal", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn propose_runtime_upgrade(", "crates/iroha_core/src/runtime/change_set.rs::pub fn admit_proposal(", "crates/iroha_core/src/runtime/change_set.rs::pub fn check_provenance(", "crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn check_change_set_provenance("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once, endorsed]

end ProposeEndorsedRuntimeUpgradeProposal

namespace ProposeSccpRouteGovernance
variable {R : Type}

def permission : Perm := ⟨"CanProposeSccpRouteGovernance", []⟩

/-- `valid` is `validate_static(network)`, a pure check. The gate behind it,
`parliament_binding_ballot_available()`, is the constant `false`, so the preflight and the storage
step after it are unreachable. -/
def checks (a : AccountId) (valid : Nat → Bool) (w : World (State R)) : List (Bool × Err) :=
  [(w.authz.holds a permission || bondedCitizen w.fam a, .unauthorized),
   (valid w.fam.network, .malformed)]

def exec (a : AccountId) (valid : Nat → Bool) : Prog (State R) Unit := closedAfter (checks a valid)

theorem refused (a : AccountId) (valid : Nat → Bool) (w : World (State R)) :
    (exec a valid).run w = .error ((verdict (checks a valid w)).getD .closed) :=
  closedAfter_refuses _ _

theorem within (a : AccountId) (valid : Nat → Bool) :
    (exec a valid : Prog (State R) Unit).Within Effects.none := closedAfter_within _

/-- While the binding ballot is unavailable no SCCP route change can even be proposed. -/
theorem never (a : AccountId) (valid : Nat → Bool) (w w' : World (State R)) :
    (exec a valid).run w ≠ .ok ((), w') := by rw [refused]; simp

isi "iroha.instruction.v1::governance::ProposeSccpRouteGovernance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeSccpRouteGovernance", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_sccp_route_governance_proposer(", "crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs::pub const fn parliament_binding_ballot_available("]
  model := exec
  refusal := [refused]
  effects := [within]
  invariant := [never]

end ProposeSccpRouteGovernance
end Iroha.Isi.Governance.Proposal
