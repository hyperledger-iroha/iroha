import Iroha.Core.Catalog
import Iroha.Isi.Registry.DeferredCapture
import Std.Data.TreeMap

/-! Contract artifact tables, ordered read-only checks, and submission authority. -/
namespace Iroha.Isi.Account.Code

/-- Scoped artifact identity. Hash values are represented by their equality identities. -/
structure Artifact where
  space : Nat
  hash : Nat
  deriving BEq, DecidableEq, Ord, Inhabited

abbrev Bytes := List UInt8

structure Descriptor where
  size : Nat
  count : Nat
  deriving BEq, DecidableEq, Inhabited

/-- All signed fields, with the remaining typed content identified by exact canonical encoding. -/
structure Content where
  codeHash : Option Nat
  abiHash : Option Nat
  fields : Nat
  deriving BEq, DecidableEq, Inhabited

structure Manifest where
  content : Content
  /-- Public key and signature. -/
  provenance : Option (Nat × Nat)
  deriving BEq, DecidableEq, Inhabited

/-- The selectable contract profiles in the ABI V1 descriptor order. The generic
carrier belongs to descriptor execution and the Oracle candidate is dormant. -/
inductive Profile where
  | abiV1 | lifecycle | axtPair
  deriving BEq, DecidableEq, Inhabited

structure Host where
  version : Nat
  abiHash : Nat
  metering : Nat
  deriving Inhabited

structure Runtime where
  /-- The selected service governs registration and result encoding. -/
  c10ServicesProfiles : List Nat
  selection : Registry.DeferredCapture.Selection
  /-- Implementations mapped to the native IVM_C10 module by the release catalog. -/
  c10Implementations : List Nat
  hosts : Nat → Option Host
  hostId : Profile → Nat
  abiHash : Profile → Nat
  metering : Profile → Nat
  published : Registry.DeferredCapture.Published
  axt : Registry.DeferredCapture.AxtRequirements

def Runtime.service (r : Runtime) := r.c10ServicesProfiles.contains r.selection.services

def codeWire := "iroha.smart_contract.code.c10.register.v1"
def triggerWire := "iroha.trigger.c10.register.v1"

/-- Direct registration follows dispatch, which has already checked completion authority. -/
def Runtime.c10Binding (r : Runtime) (wire : String) : Option Registry.DeferredCapture.Binding := do
  guard r.service
  let b ← Registry.DeferredCapture.bindFor r.selection wire
  guard (r.c10Implementations.contains b.implementation)
  return b

/-- Activation and nested trigger installation create new work without a registration envelope. -/
def Runtime.newC10Registration (r : Runtime) (wire : String) (height : UInt64) : Bool :=
  (r.c10Binding wire).any fun b =>
    r.selection.restrictions.all fun x =>
      !((x.id == b.interface || x.id == b.implementation) && Registry.DeferredCapture.blocked x height)

def Runtime.c10HostId (r : Runtime) := r.hostId .abiV1

def Runtime.activates (r : Runtime) (p : Profile) (id : Nat) : Bool :=
  id != 0 && id == r.hostId p &&
    (p != .axtPair ||
      Registry.DeferredCapture.receiptSelection r.selection r.published r.axt == some true) &&
    (r.hosts id).any (fun h =>
      h.version == 1 && h.abiHash == r.abiHash p && h.metering == r.metering p)

structure Verified where
  cycles : Nat
  zk : Bool
  hash : Nat
  manifest : Content
  /-- Conversion to the C10 entrypoint schema refuses a baseline rejection filter. -/
  containsBaselineRejectionFilter : Bool
  deriving Inhabited

/-- Pure byte and signature checks at the artifact boundary. Execution budget is explicit.
The artifact checker encompasses static IVM admission, including control flow, interface and
literal validation. No theorem below establishes correctness of that checker. -/
structure Verifiers where
  advertisedHash : Bytes → Option Nat
  artifact : Profile → Nat → Bytes → Option Verified
  signature : Bool → Nat → Manifest → Bool

structure State where
  /-- Absent or undecodable max_contract_code_bytes takes the 16 MiB default. -/
  capParameter : Option Nat
  /-- Pointer width for checked usize arithmetic, either 32 or 64 on supported peers. -/
  pointerMax : Nat
  c10Marked : Bool
  cycleCeiling : Nat
  budget : Nat
  runtime : Runtime
  verify : Verifiers
  /-- Public keys in the submitting account controller. -/
  controllerKeys : AccountId → List Nat
  code : Artifact → Option Bytes
  manifests : Artifact → Option Manifest
  c10Manifests : Artifact → Option Manifest
  c10Hosts : Artifact → Option Nat
  /-- Active-instance rows with the address's decoded data space and its active code hash. -/
  instances : List (Option Nat × Nat)
  descriptors : AccountId → Std.TreeMap Artifact Descriptor
  chunks : AccountId → Artifact → Nat → Option Bytes

def cap (s : State) := s.capParameter.getD (16 * 1024 * 1024)

/-- Resolve the first matching ABI hash before checking the selected root.
The ordinary parser authenticates the header even when a named host is unavailable. -/
def profile (s : State) (b : Bytes) : Profile :=
  let hash := s.verify.advertisedHash b
  let declared := [Profile.abiV1, .lifecycle, .axtPair].find?
    (fun p => hash == some (s.runtime.abiHash p))
  match declared with
  | some p => if p == .abiV1 || s.runtime.selection.active.any (s.runtime.activates p)
              then p else .abiV1
  | none => .abiV1

/-- The common header binds the selected host policy. Only a ZK trace declares a
positive bound. Upgrades authenticate both current-format artifacts. A retained
predecessor with an exact retired stamp is recognized only for replacement. -/
def State.admit (s : State) (p : Profile) (b : Bytes) : Option Verified := do
  guard (s.verify.advertisedHash b == some (s.runtime.abiHash p))
  let v ← s.verify.artifact p s.budget b
  guard (v.zk == decide (0 < v.cycles))
  return v

/-- Upload, manifest registration and activation each use the current committed ceiling. -/
def State.allowsTrace (s : State) (v : Verified) : Bool :=
  !v.zk || v.cycles ≤ s.cycleCeiling

def inUse (s : State) (k : Artifact) : Bool := s.instances.contains (some k.space, k.hash)

def put {K V : Type} [DecidableEq K] (t : K → V) (k : K) (v : V) : K → V :=
  fun q => if q = k then v else t q

abbrev Checks := List (Bool × Err)

/-- Preserve first-refusal order while collecting the successful path's pure conditions. -/
def checkAll {σ : Type} : Checks → Prog σ Unit
  | [] => pure ()
  | (b,e) :: rest => do require b e; checkAll rest

theorem checkAll_ok {σ : Type} (cs : Checks) (w t : World σ) :
    (checkAll cs).run w = .ok ((),t) ↔ cs.all Prod.fst ∧ t = w := by
  induction cs generalizing w t with
  | nil => simp [checkAll, eq_comm]
  | cons x xs ih =>
    rcases x with ⟨b,e⟩
    cases b <;> simp [checkAll, ih]

theorem checkAll_within {σ : Type} (cs : Checks) (c : Effects) : (checkAll (σ := σ) cs).Within c := by
  induction cs with
  | nil => exact Prog.Within.pure ()
  | cons x xs ih => unfold checkAll; exact Prog.Within.bind (Prog.Within.require ..) (fun _ => ih)

/-- Evaluate every read-only check against its prestate and commit the table updates. -/
def checked (checks : World State → Checks) (afterState : State → State) : Prog State Unit := do
  let w ← view
  checkAll (checks w)
  setFam (afterState w.fam)

theorem checked_ok (cs : World State → Checks) (f : State → State) (w t : World State) :
    (checked cs f).run w = .ok ((),t) ↔ (cs w).all Prod.fst ∧ t = {w with fam := f w.fam} := by
  simp only [checked, bind_ok_iff, view_ok_iff, exists_and_left,
    exists_eq_left, and_assoc, setFam_ok_iff]
  constructor
  · rintro ⟨u,m,h,rfl⟩
    cases u
    obtain ⟨hc,rfl⟩ := (checkAll_ok _ _ _).mp h
    exact ⟨hc,rfl⟩
  · rintro ⟨h,rfl⟩
    exact ⟨(),w,(checkAll_ok _ _ _).mpr ⟨h,rfl⟩,rfl⟩

theorem checked_within (cs : World State → Checks) (f : State → State) :
    (checked cs f).Within Effects.tables := by
  unfold checked
  effects [checkAll_within]

end Iroha.Isi.Account.Code
