import Iroha.Isi.Governance.ContractProposals
import Iroha.Isi.Governance.Closed
import Iroha.Isi.Runtime.ChangeSets

/-!
# Runtime-upgrade proposals and SCCP route governance

`RT` holds what `change_set::admit_proposal` and `containment::record_review` read and write. The
successor projection over the selection, scheduled change sets and published definitions
is represented by `applies`. Admission supplies the engine rule for the executing block.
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
  applies : Iroha.Isi.Runtime.ChangeSets.EngineRule → ChangeSet → Bool
  /-- Committed width and the projected owner transition at proposal admission.
  Scheduling reads the then-current policy again. Neither value enters the proposal. -/
  window : Nat
  spartan : ChangeSet → Bool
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

/-- The exclusive end must be representable even for an exact-height cutover. -/
def validProposalWindow (r : RT) (c : ChangeSet) : Bool :=
  let width := if r.spartan c then 1 else r.window
  decide (0 < width ∧ c.effective + width ≤ 18446744073709551615)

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
        (c.id.isSome, .malformed),
        (r.applies (Iroha.Isi.Runtime.ChangeSets.admissionEngine s.height) c, .policy),
        (validProposalWindow r c, .policy)]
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
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeRuntimeUpgradeProposal",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn propose_runtime_upgrade(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn admit_proposal(",
    "crates/iroha_core/src/runtime/change_set.rs::fn admit_projection<S>(",
    "crates/iroha_data_model/src/block/header.rs::pub const fn is_genesis(",
    "crates/iroha_core/src/runtime/change_set.rs::impl EngineRule {",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_under<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn due_records(",
    "crates/iroha_core/src/runtime/change_set.rs::fn project_ordered_records<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_at_projection<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::pub(super) fn checked_support_window(",
    "crates/iroha_core/src/runtime/change_set.rs::fn spartan_cutover(",
    "crates/iroha_core/src/runtime/containment.rs::pub fn record_review("]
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
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeEndorsedRuntimeUpgradeProposal",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn propose_runtime_upgrade(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn admit_proposal(",
    "crates/iroha_core/src/runtime/change_set.rs::fn admit_projection<S>(",
    "crates/iroha_data_model/src/block/header.rs::pub const fn is_genesis(",
    "crates/iroha_core/src/runtime/change_set.rs::impl EngineRule {",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_under<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn due_records(",
    "crates/iroha_core/src/runtime/change_set.rs::fn project_ordered_records<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_at_projection<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::pub(super) fn checked_support_window(",
    "crates/iroha_core/src/runtime/change_set.rs::fn spartan_cutover(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn check_provenance(",
    "crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn check_change_set_provenance("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once, endorsed]

end ProposeEndorsedRuntimeUpgradeProposal

namespace ProposeSccpRouteGovernance
variable {R : Type}

def permission : Perm := ⟨"CanProposeSccpRouteGovernance", []⟩

/-- Only a route registration reserves a destination word. Only releasing stranded funds may
register a recipient or move escrow and its settlement charges. The first profile of an attested
network registers the escrow account of its route. Client changes project every
action with a LightClient subject, and attestations project their deployment's source network.
The remaining table actions include quarantine. Payloads bind the other action fields. -/
inductive Action where
  | registerRoute (word payload : Nat)
  | releaseStranded (payload : Nat)
  | changeClient (network payload : Nat)
  | attestProgress (route payload : Nat)
  | updateTables (payload : Nat)
  deriving DecidableEq

structure Input where
  network : Nat
  /-- Canonically ordered subjects and base revisions, as checked by `validate_static`. -/
  bases : List (Nat × Nat)
  actions : List Action

inductive ValueEffect where
  | register (recipient : AccountId)
  | move (src dst : AssetKey) (amount : Nat)

def ValueEffect.event : ValueEffect → LedgerEvent
  | .register a => .account a true
  | .move s t q => .move s t q

/-- Operator anchor and cause passed to each action. The position follows every ordinary
position of this block. -/
structure Binding where
  proposal : Nat
  certificate : Nat
  height : Nat
  timestampMs : Nat
  position : Nat := u32Max

/-- Pure wire checks, hashing, the individual native action kernels and the route value guard.
The kernels consume the tables and ledger produced by preceding actions. A release returns its
optional recipient registration and all escrow and maintenance movements in execution order. -/
structure Env where
  /-- Action-specific static field checks and canonical integer bounds within their payloads. -/
  validPayload : Input → Bool
  subject : Action → Nat
  /-- `SccpNetworkV1::source_chain`: the network whose light client authenticates a route. -/
  sourceChain : (route : Nat) → Nat
  fingerprint : Input → Nat
  operatorCertificate : AccountId → Nat → Nat → Nat
  timestampMs : Nat
  tableAction : Binding → Action → Nat → Ledger → Option Nat
  /-- The escrow that a client change opens over these tables: `escrow::open_attested_route`. -/
  opensRoute : (network payload tables : Nat) → Option AccountId
  release : Binding → Nat → Nat → Ledger → Option (Nat × List ValueEffect)
  capture : Nat → Ledger → Option Nat
  balanced : Nat → Nat → Ledger → Bool

def selected (s : SccpGovernanceState) (a : AccountId) : Bool :=
  s.initialized && s.operator == some (some a)

def words (i : Input) : List Nat := i.actions.filterMap fun
  | .registerRoute word _ => some word
  | _ => none

/-- `mixed_client_progress`: revisions advance after the entire batch, so either
ordering of an attestation and a change to the client of its route's source chain is
inadmissible. Several routes can share that client. -/
def mixedClientProgress (e : Env) (i : Input) : Bool :=
  i.actions.any fun
    | .attestProgress n _ => i.actions.any fun
      | .changeClient m _ => m == e.sourceChain n
      | _ => false
    | _ => false

def staticValid (e : Env) (i : Input) (network : Nat) : Bool :=
  let heads := i.bases.map Prod.fst
  let subjects := i.actions.map e.subject
  i.network == network && !i.actions.isEmpty && decide (i.actions.length ≤ 16) &&
    decide (words i).Nodup && decide (heads.Pairwise (· < ·)) &&
    heads.all subjects.contains && subjects.all heads.contains &&
    i.bases.all (fun p => decide (p.2 ≤ jsonMax)) && e.validPayload i

/-- A malformed operator parameter is read only on an initialized network. Otherwise the ordinary
proposer/validity checks precede the unavailable Parliament binding ballot. -/
def fallback (e : Env) (a : AccountId) (i : Input) (w : World (State R)) : Err :=
  if w.fam.sccp.initialized && w.fam.sccp.operator == some none then .malformed
  else (verdict [(w.authz.holds a permission || bondedCitizen w.fam a, .unauthorized),
          (staticValid e i w.fam.network, .malformed)]).getD .closed

/-- Each action sees the effects of the actions before it. Failure discards the overlay. -/
def runActions (e : Env) (b : Binding) :
    List Action → Nat → Ledger → Option (Nat × Ledger × List ValueEffect)
  | [], t, l => some (t, l, [])
  | action :: rest, t, l => do
    let (next, ops) ← match action with
      | .releaseStranded payload => e.release b payload t l
      | .changeClient n payload => (e.tableAction b action t l).map fun m =>
          (m, (e.opensRoute n payload t).toList.map .register)
      | _ => (e.tableAction b action t l).map fun n => (n, [])
    let nextLedger ← (replay (ops.map ValueEffect.event) l).toOption
    let (last, finalLedger, later) ← runActions e b rest next nextLedger
    return (last, finalLedger, ops ++ later)

/-- Preflight compares every base head and rejects any previously used destination word
and any attestation batched with changes to the verifier for the same source chain.
Enactment checks the native cause and escrow balance, applies actions in order and increments
each distinct subject exactly once. Static validation binds the canonical base keys to the
action subjects before preflight reads the live revision of each key. -/
def prepare (e : Env) (a : AccountId) (i : Input) (w : World (State R)) :
    Except Err (SccpGovernanceState × List ValueEffect) := do
  let s := w.fam.sccp
  unless staticValid e i w.fam.network do throw .malformed
  unless i.bases.all (fun p => s.revision p.1 == p.2) && !(words i).any s.wordUsed &&
      !mixedClientProgress e i do throw .policy
  let proposal := e.fingerprint i
  let cert := e.operatorCertificate a w.fam.height proposal
  if cert == 0 || proposal == 0 then throw .verification
  let some prior := e.capture s.tables w.ledger | throw .policy
  let b : Binding := { proposal, certificate := cert, height := w.fam.height, timestampMs := e.timestampMs }
  let some (tables, l, ops) := runActions e b i.actions s.tables w.ledger | throw .policy
  unless e.balanced prior tables l do throw .policy
  unless i.bases.all (fun p => decide (s.revision p.1 < u64Max)) do throw .arithmetic
  let next : SccpGovernanceState :=
    { s with
      tables := tables
      revision := fun key =>
        if i.bases.any (fun p => p.1 == key) then s.revision key + 1 else s.revision key
      wordUsed := fun key => s.wordUsed key || (words i).contains key }
  return (next, ops)

/-- Commit the overlay's ledger operations and the SCCP tables together. -/
def commit (next : State R) : List ValueEffect → Prog (State R) Unit
  | [] => setFam next
  | op :: ops => .ledger op.event (commit next ops)

theorem commit_ok (next : State R) (ops : List ValueEffect) (w w' : World (State R)) :
    (commit next ops).run w = .ok ((), w') ↔
      ∃ l, replay (ops.map ValueEffect.event) w.ledger = .ok l ∧ w' = ⟨l, w.authz, next⟩ := by
  induction ops generalizing w with
  | nil =>
    simp [commit, replay]
    exact eq_comm
  | cons op ops ih =>
    simp only [commit, Prog.run, List.map_cons, replay]
    cases he : op.event.apply w.ledger with
    | error err => simp
    | ok l => exact ih { w with ledger := l }

def exec (e : Env) (a : AccountId) (i : Input) : Prog (State R) Unit := .view fun w =>
  if selected w.fam.sccp a then
    match prepare e a i w with
    | .error err => .fail err
    | .ok (next, ops) => commit { w.fam with sccp := next } ops
  else .fail (fallback e a i w)

theorem ok_iff (e : Env) (a : AccountId) (i : Input) (w w' : World (State R)) :
    (exec e a i).run w = .ok ((), w') ↔
      selected w.fam.sccp a = true ∧ ∃ next ops l, prepare e a i w = .ok (next, ops) ∧
        replay (ops.map ValueEffect.event) w.ledger = .ok l ∧
        w' = ⟨l, w.authz, { w.fam with sccp := next }⟩ := by
  unfold exec
  simp only [Prog.run]
  cases hs : selected w.fam.sccp a with
  | false => simp [Prog.run]
  | true =>
    simp only [if_true, true_and]
    cases hp : prepare e a i w with
    | error err => simp [Prog.run]
    | ok pair =>
      obtain ⟨next, ops⟩ := pair
      constructor
      · intro h
        obtain ⟨l, hr, hw⟩ := (commit_ok { w.fam with sccp := next } ops w w').1 h
        exact ⟨next, ops, l, rfl, hr, hw⟩
      · rintro ⟨n, xs, l, he, hr, hw⟩
        cases he
        exact (commit_ok _ _ _ _).2 ⟨l, hr, hw⟩

theorem authority {e a i} {w w' : World (State R)} (h : (exec e a i).run w = .ok ((), w')) :
    w.fam.sccp.initialized = true ∧ w.fam.sccp.operator = some (some a) := by
  simpa [selected] using ((ok_iff ..).1 h).1

theorem separate_progress {e a i} {w w' : World (State R)} (h : (exec e a i).run w = .ok ((), w')) :
    mixedClientProgress e i = false := by
  obtain ⟨_, _, _, _, hp, _⟩ := (ok_iff ..).1 h
  cases hm : mixedClientProgress e i with
  | false => rfl
  | true =>
    cases hs : staticValid e i w.fam.network <;> simp [prepare, hs, hm] at hp <;> cases hp

/-- On the ordinary Parliament route the first failure or the closed ballot always refuses. -/
theorem parliament_refuses (e : Env) (a : AccountId) (i : Input) (w : World (State R))
    (h : selected w.fam.sccp a = false) :
    (exec e a i).run w = .error (fallback e a i w) := by simp [exec, Prog.run, h]

def footprint : Effects := { fam := true, moves := true, registers := true }

theorem commit_within (next : State R) (ops : List ValueEffect) :
    (commit next ops).Within footprint := by
  induction ops with
  | nil => exact Prog.Within.setFam rfl _
  | cons op ops ih =>
    refine ⟨?_, ih⟩
    cases op <;> rfl

theorem within (e : Env) (a : AccountId) (i : Input) :
    (exec e a i : Prog (State R) Unit).Within footprint := by
  intro w
  dsimp only [exec]
  split
  · cases hp : prepare e a i w with
    | error err => trivial
    | ok pair => exact commit_within _ pair.2
  · trivial

/-- A release can register a recipient and transfer escrow, and a client change can open an
escrow. Both preserve every asset's supply. -/
theorem supply_kept {e a i} {w w' : World (State R)} (h : (exec e a i).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := by
  obtain ⟨_, _, ops, _, _, hr, rfl⟩ := (ok_iff ..).1 h
  refine replay_conserves_supply hr (fun ev he => ?_)
  obtain ⟨op, _, rfl⟩ := List.mem_map.1 he
  cases op <;> rfl

/-- Direct enactment may change escrow, accounts and SCCP, and leaves Parliament records alone. -/
theorem keeps_register {e a i} {w w' : World (State R)} (h : (exec e a i).run w = .ok ((), w')) :
    w'.fam.proposals = w.fam.proposals ∧ w'.fam.feeIndex = w.fam.feeIndex ∧
    w'.fam.height = w.fam.height := by
  obtain ⟨_, _, _, _, _, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨rfl, rfl, rfl⟩

isi "iroha.instruction.v1::governance::ProposeSccpRouteGovernance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeSccpRouteGovernance",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_sccp_route_governance_proposer(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs::pub(crate) fn parliament_binding_ballot_available(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::pub(crate) fn require_parliament_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::pub(crate) fn is_test_network_operator(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::pub(in crate::smartcontracts::isi) fn enact_as_operator(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::pub(super) fn preflight_rejection_in(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::fn mixed_client_progress(",
    "crates/iroha_data_model/src/bridge/sccp.rs::pub const fn source_chain(self)",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::fn enact_as(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::fn apply_action(",
    "crates/iroha_core/src/governance/parliament_anonymous/qualification.rs::fn verify(",
    "crates/iroha_core/src/governance/parliament_anonymous/schedule/latency.rs::fn ceiling(",
    "crates/iroha_core/src/governance/parliament_anonymous/schedule/latency.rs::pub(crate) fn qualified_sccp_attempt_latency_ms(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs::pub(super) fn shared_pass_active(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs::pub(crate) fn parliament_sccp_attempt_latency_ms(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::pub(crate) fn sccp_reconciliation_available(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::fn reviewed_reconciliation(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::fn require_attempt_hold(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::fn register_route(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance/registration.rs::pub(super) fn validate_available(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) fn ensure_route_asset(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub(super) fn open_attested_route(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn ensure_custody_account(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::fn release_stranded(",
    "crates/iroha_data_model/src/sccp/governance.rs::pub fn validate_static(&self, live: &NetworkId)",
    "crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs::fn shared_rejection_in("]
  model := exec
  characterization := [ok_iff]
  authority := [authority]
  effects := [within]
  conservation := [supply_kept]
  invariant := [keeps_register, separate_progress]
  property := [parliament_refuses]

end ProposeSccpRouteGovernance
end Iroha.Isi.Governance.Proposal
