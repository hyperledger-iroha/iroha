import Iroha.Isi.Runtime.Common

/-! Scheduled change sets, containment records and the tables the change-set instructions share.
Identities, digests and signatures are parameters; so is the projection of a change set on the
selection it will meet. The projection includes lifecycle support for every due record and
the proposed successor. The caller determines which selection must supply that engine. -/

namespace Iroha.Isi.Runtime.ChangeSets

inductive Root | universal | dataspace (id : Nat) deriving DecidableEq

/-- The committed engine is required even when a scheduled step could install it.
Only admission of a genesis plan can use each step's projected predecessor. -/
inductive EngineRule | committed | met deriving BEq, DecidableEq

/-- `EngineRule::of` uses the executing block's height, never a proposed effective height.
Attestation, child administration and activation keep the committed rule. -/
def admissionEngine (height : Nat) : EngineRule :=
  if height = 1 then .met else .committed

theorem admissionEngine_after_genesis {height : Nat} (later : 1 < height) :
    admissionEngine height = .committed := by
  simp [admissionEngine, Nat.ne_of_gt later]

/-- A change set. `named` are the definitions its transitions address directly and `wires` the wire
identifiers it binds or unbinds; `disables` is `needs_disable_notice`. -/
structure ChangeSet where
  id : Nat
  network : Nat
  root : Root
  effective : Nat
  predecessor : Nat
  successor : Nat
  disables : Bool
  /-- Projection observation of the predecessor and successor at admission. -/
  spartan : Bool
  named : List Nat
  wires : List Nat
  deriving DecidableEq

structure Notice where
  blocks : Nat
  ms : Nat
  cushion : Nat
  deriving DecidableEq

inductive Status
  | scheduled | cancelled (h : Nat) | activated (h : Nat) | lapsed (h : Nat)
  deriving DecidableEq

structure Attestation where
  network : Nat
  root : Root
  changeSet : Nat
  predecessor : Nat
  successor : Nat
  validFrom : Nat
  validUntil : Nat
  testedCheckpoint : Nat
  validator : Nat
  /-- Release digest and signature. -/
  rest : Nat
  deriving DecidableEq

structure Record where
  changeSet : ChangeSet
  status : Status
  proposedMs : Nat
  approvedHeight : Nat
  approvedMs : Nat
  notice : Notice
  /-- Frozen at enactment, independently of the proposal notice. -/
  window : Nat
  attestations : List Attestation

structure Binding where
  wire : Nat
  interface : Nat
  implementation : Nat
  deriving DecidableEq

/-- The review a containment receives from a proposed or approved change set. -/
structure Contained where
  definitions : List Nat
  active : Bool
  review : Option (Nat × Nat)

/-- `ChildRootIdentityV1`. -/
structure ChildRoot where
  network : Nat
  parent : Nat
  dataspace : Nat
  instanceId : Nat
  deriving DecidableEq

/-- `ChildRuntimeAdminPolicyV1`; `sized` is its canonical-encoding bound. -/
structure AdminPolicy where
  revision : Nat
  admins : List Nat
  threshold : Nat
  activation : Notice
  disable : Notice
  window : Nat
  provenance : Option (List Nat × Nat)
  sized : Bool
  deriving DecidableEq

/-- `ChildRuntimeAdminStateV1`. -/
structure Admin where
  root : ChildRoot
  policy : AdminPolicy
  nextNonce : Nat
  deriving DecidableEq

/-- Independent receipt slots for the owner-authorized Taira activations. -/
inductive Activation | timeIronwood | readScope | parliamentBootstrap | kernelAdoption | profileCutover
  deriving DecidableEq

/-- A retained certificate: the plan identity and the change set it authorizes. -/
structure Certificate where
  plan : Nat
  changeSet : ChangeSet
  notice : Notice
  chain : Nat
  network : Nat
  authorization : Nat
  committee : List Nat
  expiresMs : Nat
  /-- The exact canonical frame stored as the receipt. -/
  frame : Nat
  /-- Account named by the Parliament bootstrap plan. The other activation kinds ignore it. -/
  runtimeProposer : AccountId
  deriving DecidableEq

structure State where
  network : Nat
  height : Nat
  nowMs : Nat
  committee : List Nat
  /-- Identity of the executing selection and its bindings. -/
  selection : Nat
  bindings : List Binding
  records : Nat → Option Record
  /-- `world.runtime_containments`, by identity. -/
  containments : Nat → Option Contained
  /-- `child_runtime_admin_entrypoint`: wire tag and fingerprint of the sole signed instruction. -/
  childEntry : Option (Nat × Nat)
  /-- `ordinary_context`. -/
  ordinary : Bool
  /-- The child-admin service, its storage and the lifecycle are selected. -/
  childService : Bool
  /-- `authenticated_identity` of a data-space root. -/
  identity : Option ChildRoot
  /-- `validate_child_foundation` of the committed foundation parameter. -/
  foundation : Bool
  admin : Option Admin
  /-- Universal root of an owner-authorized Taira deployment. The exact deployment check is
  activation-specific (`Crypto.certified`). Neither public genesis grants candidate testing
  authority. The chain and frozen ordered roster are checked separately. -/
  taira : Bool
  chain : Nat
  roster : List Nat
  /-- `taira_activation_entrypoint`. -/
  boundary : Option (Activation × Nat)
  /-- Retained Taira certificates in `smart_contract_state`. -/
  receipts : Activation → Option Certificate
  /-- Authenticated execution scope of the original signed transaction. -/
  globalScope : Bool := false
  /-- Committed account lookup for the bootstrap proposer. -/
  registeredAccount : AccountId → Bool := fun _ => false
  /-- Operator fixed by the signed genesis of a later network on the Taira chain. The two
  deployments with a recorded Parliament decision have `taira` instead and never both. -/
  operator : Option AccountId := none

structure Crypto where
  verify : Attestation → Bool
  /-- `successor_under` and the ordered child projection, including the engine rule.
  `successor_at_projection` retains the predecessor after all earlier scheduled records.
  Ironwood checks that predecessor. The node's later release support check is separate. -/
  projects : EngineRule → Nat → List (Nat × Record) → ChangeSet → Bool
  /-- Taira certificates require the exact chain and network authorized for this activation
  kind, a decision matching all owner pins, and all signatures over a canonical plan. -/
  certified : Activation → Certificate → Bool
  ownerDigest : Nat
  /-- Digest naming the rule under which the genesis operator decides the Parliament activation. -/
  operatorRule : Nat
  /-- Exact release draft checked against this World and its published definitions. Under the operator
  rule also that no other change set is scheduled. -/
  authorized : Activation → State → ChangeSet → Bool
  framed : Certificate → Bool

/-- `record_attestation`: replace the validator's earlier attestation in the sorted list. -/
def recordAtt (a : Attestation) (l : List Attestation) : List Attestation :=
  l.filter (fun x => decide (x.validator < a.validator)) ++
    a :: l.filter (fun x => decide (a.validator < x.validator))

def addressed (s : State) (cs : ChangeSet) : List Nat :=
  cs.named ++ (s.bindings.filter (fun b => cs.wires.contains b.wire)).flatMap
    (fun b => [b.interface, b.implementation])

/-- `record_review`: every active containment whose definitions the change set addresses. -/
def reviewed (s : State) (cs : ChangeSet) : Nat → Option Contained := fun i =>
  (s.containments i).map fun c =>
    if c.active && c.definitions.any (addressed s cs).contains
    then { c with review := some (cs.id, s.height) } else c

def isScheduled (s : State) (id : Nat) : Bool := (s.records id).any (·.status == .scheduled)

/-- Lexicographic comparison of the signed expiry and tested checkpoint.
The checkpoint breaks expiry ties. Equal pairs permit a fresh signature. -/
abbrev AtLeast (a old : Attestation) : Prop :=
  old.validUntil < a.validUntil ∨
    (old.validUntil = a.validUntil ∧ old.testedCheckpoint ≤ a.testedCheckpoint)

/-- Only earlier evidence for this signer constrains the incoming statement. -/
def noRegression (a : Attestation) (xs : List Attestation) : Bool :=
  xs.all fun old => decide (old.validator = a.validator → AtLeast a old)

theorem noRegression_iff {a xs} :
    noRegression a xs = true ↔ ∀ old ∈ xs, old.validator = a.validator → AtLeast a old := by
  simp only [noRegression, List.all_eq_true, decide_eq_true_eq]

theorem atLeast_trans {a b c : Attestation} (ab : AtLeast a b) (bc : AtLeast b c) : AtLeast a c := by
  unfold AtLeast at *
  omega

/-- Nonzero policy width and representable exclusive end. -/
def validWindow (start width : Nat) : Bool :=
  decide (0 < width ∧ start + width ≤ u64Max)

/-- `check_attestation`, in order, for the record `r`. -/
def attestationChecks (c : Crypto) (s : State) (id : Nat) (r : Record) (a : Attestation) : Guards :=
  [(r.status == .scheduled, .policy),
   (a.changeSet == id && a.predecessor == r.changeSet.predecessor &&
     a.successor == r.changeSet.successor && a.network == r.changeSet.network &&
     a.root == r.changeSet.root, .policy),
   (s.committee.contains a.validator, .unauthorized),
   (validWindow r.changeSet.effective r.window, .policy),
   (decide (a.validFrom ≤ r.changeSet.effective) &&
     decide (r.changeSet.effective + r.window ≤ a.validUntil), .policy),
   (noRegression a r.attestations, .policy),
   (c.verify a, .verification)]

/-- `change_set::attest` on the record table. -/
def attestGuards (c : Crypto) (a : Attestation) (s : State) : Guards :=
  (isScheduled s a.changeSet, .policy) ::
    (match s.records a.changeSet with
     | some r => attestationChecks c s a.changeSet r a
     | none => [])

def attestAfter (a : Attestation) (s : State) : State :=
  match s.records a.changeSet with
  | some r => { s with records := put s.records a.changeSet
                         (some { r with attestations := recordAtt a r.attestations }) }
  | none => s

/-- Everything one recorded attestation satisfies against its record. -/
structure Supports (c : Crypto) (s : State) (a : Attestation) (r : Record) : Prop where
  scheduled : r.status = .scheduled
  predecessor : a.predecessor = r.changeSet.predecessor
  successor : a.successor = r.changeSet.successor
  network : a.network = r.changeSet.network
  root : a.root = r.changeSet.root
  member : a.validator ∈ s.committee
  valid : validWindow r.changeSet.effective r.window = true
  window : a.validFrom ≤ r.changeSet.effective ∧ r.changeSet.effective + r.window ≤ a.validUntil
  monotone : noRegression a r.attestations = true
  verified : c.verify a = true

theorem attestGuards_ok {c : Crypto} {a : Attestation} {s : State} :
    (∀ g ∈ attestGuards c a s, g.1 = true) ↔
      ∃ r, s.records a.changeSet = some r ∧ Supports c s a r := by
  unfold attestGuards isScheduled
  cases h : s.records a.changeSet with
  | none => simp
  | some r =>
    simp only [Option.any_some, attestationChecks, List.forall_mem_cons, List.not_mem_nil,
      false_implies, implies_true, and_true, beq_iff_eq, Bool.and_eq_true, decide_eq_true_eq,
      List.contains_iff_mem, Option.some.injEq, exists_eq_left']
    constructor
    · rintro ⟨_, h1, ⟨⟨⟨⟨_, h2⟩, h3⟩, h4⟩, h5⟩, h6, valid, h8, rank, h9⟩
      exact ⟨h1, h2, h3, h4, h5, h6, valid, h8, rank, h9⟩
    · intro k
      exact ⟨k.scheduled, k.scheduled, ⟨⟨⟨⟨trivial, k.predecessor⟩, k.successor⟩, k.network⟩, k.root⟩,
        k.member, k.valid, k.window, k.monotone, k.verified⟩

/-! ## One attestation per validator -/

/-- Strictly sorted by validator, hence one entry per validator. -/
def Sorted : List Attestation → Prop
  | [] => True
  | a :: l => (∀ b ∈ l, a.validator < b.validator) ∧ Sorted l

theorem sorted_filter {p : Attestation → Bool} {l : List Attestation} (h : Sorted l) :
    Sorted (l.filter p) := by
  induction l with
  | nil => exact trivial
  | cons a l ih =>
    simp only [List.filter_cons]
    split
    · exact ⟨fun b hb => h.1 b (List.mem_filter.1 hb).1, ih h.2⟩
    · exact ih h.2

theorem sorted_append {l m : List Attestation} (hl : Sorted l) (hm : Sorted m)
    (lt : ∀ x ∈ l, ∀ y ∈ m, x.validator < y.validator) : Sorted (l ++ m) := by
  induction l with
  | nil => exact hm
  | cons a l ih =>
    refine ⟨?_, ih hl.2 (fun x hx => lt x (List.mem_cons_of_mem _ hx))⟩
    intro b hb
    rcases List.mem_append.1 hb with hb | hb
    · exact hl.1 b hb
    · exact lt a List.mem_cons_self b hb

theorem recordAtt_sorted {a : Attestation} {l : List Attestation} (h : Sorted l) :
    Sorted (recordAtt a l) := by
  refine sorted_append (sorted_filter h) ⟨?_, sorted_filter h⟩ ?_
  · intro b hb; simpa using (List.mem_filter.1 hb).2
  · intro x hx y hy
    have hx' : x.validator < a.validator := by simpa using (List.mem_filter.1 hx).2
    rcases List.mem_cons.1 hy with rfl | hy
    · exact hx'
    · have : a.validator < y.validator := by simpa using (List.mem_filter.1 hy).2
      omega

theorem mem_recordAtt {a x : Attestation} {l : List Attestation} (h : x ∈ recordAtt a l) :
    x = a ∨ (x ∈ l ∧ x.validator ≠ a.validator) := by
  rcases List.mem_append.1 h with h | h
  · have := List.mem_filter.1 h
    refine Or.inr ⟨this.1, ?_⟩
    have : x.validator < a.validator := by simpa using this.2
    omega
  · rcases List.mem_cons.1 h with rfl | h
    · exact Or.inl rfl
    · have := List.mem_filter.1 h
      refine Or.inr ⟨this.1, ?_⟩
      have : a.validator < x.validator := by simpa using this.2
      omega

theorem sorted_count {l : List Attestation} (h : Sorted l) (v : Nat) :
    (l.filter (fun a => a.validator == v)).length ≤ 1 := by
  induction l with
  | nil => simp
  | cons a l ih =>
    rw [List.filter_cons]
    split
    · rename_i e
      have e : a.validator = v := by simpa using e
      have : l.filter (fun a => a.validator == v) = [] := by
        rw [List.filter_eq_nil_iff]
        intro b hb; have := h.1 b hb; simp; omega
      simp [this]
    · exact ih h.2

end Iroha.Isi.Runtime.ChangeSets
