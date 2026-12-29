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

/-- The named host policies of `SyscallPolicy`. -/
inductive Profile where
  | abiV1 | lifecycle | genericCarrier | oracle | axtPair
  deriving DecidableEq, Inhabited

/-- `IvmProfileId::IMPLEMENTED`, in descriptor order. The oracle policy has a compiled
identity but is not a selectable host. -/
def Profile.implemented : List Profile := [.abiV1, .lifecycle, .genericCarrier, .axtPair]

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
  /-- Published host-profile definitions. Any other definition has no row. -/
  hosts : Nat → Option Host
  /-- Compiled definition identities. The all-zero identity names no definition. -/
  hostId : Profile → Nat
  abiHash : Profile → Nat
  /-- Compiled schedules. The paired host binds its own schedule. -/
  metering : Profile → Nat
  /-- Published definitions read by the receipt-service rule. -/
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

/-- `axt_source_receipts::selected` returned `Ok(true)`. A disabled service and an invalid
selection both leave the receipts inactive. -/
def Runtime.receipts (r : Runtime) : Bool :=
  Registry.DeferredCapture.receiptSelection r.selection r.published r.axt == some true

/-- The paired host also needs active source receipts. Selecting its definition alone grants
no authority to share one proof between two spends. -/
def Runtime.activates (r : Runtime) (p : Profile) (id : Nat) : Bool :=
  id != 0 && id == r.hostId p && (p != .axtPair || r.receipts) && (r.hosts id).any (fun h =>
    h.version == 1 && h.abiHash == r.abiHash p && h.metering == r.metering p)

/-- `is_selected`: the ordinary host is implicit. The descriptor-owned generic carrier is never
selected for a contract, whatever the root activates. -/
def Runtime.selects (r : Runtime) (p : Profile) : Bool :=
  Profile.implemented.contains p && p != .genericCarrier &&
    (p == .abiV1 || r.selection.active.any (r.activates p))

/-- `IvmProfileId::of_abi_hash`: the first implemented host with the advertised hash. -/
def Runtime.declared (r : Runtime) (hash : Nat) : Option Profile :=
  Profile.implemented.find? (fun p => r.abiHash p == hash)

/-- Implemented hosts have distinct ABI descriptors. This is a premise on the compiled hashes,
which the Rust test `every_named_policy_has_a_distinct_abi_hash` checks. -/
def Runtime.DistinctHosts (r : Runtime) : Prop :=
  ∀ p ∈ Profile.implemented, ∀ q ∈ Profile.implemented, r.abiHash p = r.abiHash q → p = q

theorem Runtime.selects_abiV1 (r : Runtime) : r.selects .abiV1 = true := rfl

theorem Runtime.never_selects_carrier (r : Runtime) : r.selects .genericCarrier = false := rfl

theorem Runtime.never_selects_oracle (r : Runtime) : r.selects .oracle = false := rfl

/-- A selected paired host has active receipts and its exact published definition. -/
theorem Runtime.selects_axtPair {r : Runtime} (h : r.selects .axtPair = true) :
    r.receipts = true ∧ r.hostId .axtPair ∈ r.selection.active ∧
    r.hosts (r.hostId .axtPair) = some ⟨1, r.abiHash .axtPair, r.metering .axtPair⟩ := by
  simp only [selects, Bool.and_eq_true, Bool.or_eq_true, List.any_eq_true] at h
  obtain ⟨_, h | ⟨id, active, h⟩⟩ := h
  · exact absurd h (by decide)
  simp only [activates, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq, bne_self_eq_false,
    Bool.false_eq_true, false_or, Option.any_eq_true] at h
  obtain ⟨⟨⟨_, rfl⟩, receipts⟩, ⟨version, hash, metering⟩, row, ⟨rfl, rfl⟩, rfl⟩ := h
  exact ⟨receipts, active, row⟩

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

/-- `resolve_artifact`: a header that names a selected host resolves to it. All other headers
reach the ordinary ABI V1 verifier, which still authenticates the hash. -/
def profile (s : State) (b : Bytes) : Profile :=
  (((s.verify.advertisedHash b).bind s.runtime.declared).filter s.runtime.selects).getD .abiV1

/-- Artifact bytes only ever resolve to a host that the root selects. -/
theorem profile_selected (s : State) (b : Bytes) : s.runtime.selects (profile s b) = true := by
  unfold profile
  cases h : ((s.verify.advertisedHash b).bind s.runtime.declared).filter s.runtime.selects with
  | none => exact s.runtime.selects_abiV1
  | some p => exact (Option.filter_eq_some_iff.mp h).2

/-- The paired host is never used on a root without active source receipts. -/
theorem profile_axtPair_receipts (s : State) (b : Bytes) (h : profile s b = .axtPair) :
    s.runtime.receipts = true :=
  (Runtime.selects_axtPair (h ▸ profile_selected s b)).1

theorem profile_ne_carrier (s : State) (b : Bytes) : profile s b ≠ .genericCarrier := fun h =>
  absurd (h ▸ profile_selected s b) (by simp [Runtime.never_selects_carrier])

theorem profile_ne_oracle (s : State) (b : Bytes) : profile s b ≠ .oracle := fun h =>
  absurd (h ▸ profile_selected s b) (by simp [Runtime.never_selects_oracle])

/-- Every selected host is reachable: its exact header resolves to it. -/
theorem profile_of_selects {s : State} {b : Bytes} {p : Profile} (distinct : s.runtime.DistinctHosts)
    (named : s.verify.advertisedHash b = some (s.runtime.abiHash p))
    (selected : s.runtime.selects p = true) : profile s b = p := by
  have member : p ∈ Profile.implemented := by
    simp only [Runtime.selects, Bool.and_eq_true, List.contains_iff_mem] at selected
    exact selected.1.1
  have found : s.runtime.declared (s.runtime.abiHash p) = some p := by
    cases h : s.runtime.declared (s.runtime.abiHash p) with
    | none => exact absurd (List.find?_eq_none.mp h p member) (by simp)
    | some q =>
      have same := List.find?_some h
      exact congrArg some (distinct q (List.mem_of_find?_eq_some h) p member (by simpa using same))
  simp [profile, named, found, Option.filter, selected]

/-- The common header binds the selected host policy. Only a ZK trace declares a
positive bound. Upgrades authenticate both current-format artifacts. A retained
predecessor with an exact retired stamp is recognized only for replacement. -/
def State.admit (s : State) (p : Profile) (b : Bytes) : Option Verified := do
  guard (s.verify.advertisedHash b == some (s.runtime.abiHash p))
  let v ← s.verify.artifact p s.budget b
  guard (v.zk == decide (0 < v.cycles))
  return v

/-- An admitted artifact names a host that the root selects. An unselected named host falls back
to the ordinary verifier, which refuses its header. -/
theorem State.admit_selects {s : State} {b : Bytes} {p : Profile} (distinct : s.runtime.DistinctHosts)
    (admitted : (s.admit (profile s b) b).isSome) (member : p ∈ Profile.implemented)
    (named : s.verify.advertisedHash b = some (s.runtime.abiHash p)) :
    s.runtime.selects p = true := by
  have selected := profile_selected s b
  have resolved : profile s b ∈ Profile.implemented := by
    simp only [Runtime.selects, Bool.and_eq_true, List.contains_iff_mem] at selected
    exact selected.1.1
  have hash : s.verify.advertisedHash b = some (s.runtime.abiHash (profile s b)) := by
    by_cases h : s.verify.advertisedHash b = some (s.runtime.abiHash (profile s b))
    · exact h
    · simp [State.admit, h, guard, failure] at admitted
  rw [named, Option.some.injEq] at hash
  exact distinct p member _ resolved hash ▸ selected

/-- An artifact for the paired host is admitted only while the root's source receipts are active. -/
theorem State.admit_paired_receipts {s : State} {b : Bytes} (distinct : s.runtime.DistinctHosts)
    (admitted : (s.admit (profile s b) b).isSome)
    (named : s.verify.advertisedHash b = some (s.runtime.abiHash .axtPair)) :
    s.runtime.receipts = true :=
  (Runtime.selects_axtPair (State.admit_selects distinct admitted (by decide) named)).1

/-- No deployed contract is admitted under the descriptor-owned carrier. -/
theorem State.never_admits_carrier {s : State} {b : Bytes} (distinct : s.runtime.DistinctHosts)
    (named : s.verify.advertisedHash b = some (s.runtime.abiHash .genericCarrier)) :
    s.admit (profile s b) b = none := by
  cases h : s.admit (profile s b) b with
  | none => rfl
  | some v =>
    exact absurd (State.admit_selects distinct (by simp [h]) (by decide) named)
      (by simp [Runtime.never_selects_carrier])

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
