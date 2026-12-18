import Iroha.Isi.Account.CodeDeactivate
import Iroha.Isi.Account.CodeAlias

/-! Artifact, upgrade and lifecycle admission prior to installing a manifest's triggers.
All state guards use the retained binding, active instance, selected host and immutable
manifests. Compiler-interface fields are projections of the canonically decoded artifact. -/
namespace Iroha.Isi.Account.Activation
open Alias (Check check need)

structure Slot where
  name : String
  type : Nat
  isMap : Bool
  deriving DecidableEq

inductive Kind where
  | hajimari | kaizen | kotoage | view
  deriving DecidableEq

structure Interface where
  entrypoints : List (String × Kind)
  slots : List Slot

structure Pending where
  transition : Nat
  previous : Option Nat
  hash : Nat
  deriving DecidableEq

structure Context where
  core : Instance.State
  aliases : ContractAlias.State
  /-- Reverse index from subject to address. -/
  subjectAddresses : AccountId → Option Nat
  /-- Absent state path, or its canonical KLC1 payload (none on decoding failure). -/
  pending : Nat → Option (Option Pending)
  ordinal : Nat
  txIdentity : Nat
  transitionHash : Nat → Nat → Nat → Option Nat → Nat → Nat
  /-- Fixed header: magic matches, ABI version byte and advertised hash. -/
  header : Code.Profile → Code.Bytes → Option (Bool × Nat × Nat)
  interface : Code.Content → Interface

def artifactId (s : Context) (addr hash : Nat) : Check Code.Artifact := do
  return ⟨← need (s.core.addressSpace addr) .malformed,hash⟩

structure Admission where
  c10 : Bool
  manifest : Code.Manifest
  bytes : Code.Bytes

/-- First check for both the direct and deployment paths. -/
def manifest (s : Context) (addr hash : Nat) : Check Admission := do
  let k ← artifactId s addr hash
  let artifacts := s.core.artifacts
  let (c10,m) ← need (Instance.registered artifacts k)
  if c10 then check artifacts.runtime.c10Open
  let bytes ← need (artifacts.code k)
  let p := if c10 then .c10 else Code.profile artifacts bytes
  let v ← need (artifacts.verify.artifact p artifacts.budget bytes) .verification
  check (v.hash == hash) .verification
  if c10 then check (!v.containsBaselineRejectionFilter) .malformed
  check (m.content == v.manifest) .verification
  return ⟨c10,m,bytes⟩

def retiredABI (s : Context) (k : Code.Artifact) : Bool := Id.run do
  let a := s.core.artifacts
  let some b := a.code k | return false
  let p := Code.profile a b
  let some (magic,version,hash) := s.header p b | return false
  return magic && version == 1 && hash != a.runtime.abiHash p

def admittedInterface (s : Context) (k : Code.Artifact) : Check Interface := do
  let a := s.core.artifacts
  let (c10,m) ← need (Instance.registered a k)
  let b ← need (a.code k)
  let p := Code.profile a b
  let v ← need (a.verify.artifact p a.budget b) .verification
  check (v.hash == k.hash && c10 == (p == .c10) &&
    (!c10 || !v.containsBaselineRejectionFilter) && m.content == v.manifest) .verification
  return s.interface v.manifest

def compatible (old new : Interface) : Bool :=
  (old.slots.map Slot.name).Nodup && (new.slots.map Slot.name).Nodup &&
    old.slots.all (fun slot =>
      (new.slots.find? (fun t => t.name == slot.name)).any (fun t => t.type == slot.type)) &&
    new.slots.all (fun slot => slot.isMap || old.slots.any (fun t => t.name == slot.name) ||
      new.entrypoints.any (fun e => e.2 == Kind.kaizen))

def upgrade (s : Context) (addr old new : Nat) : Check Unit := do
  let prior ← artifactId s addr old
  let next ← artifactId s addr new
  if retiredABI s prior then
    let _ ← admittedInterface s next
  else
    let before ← admittedInterface s prior
    let later ← admittedInterface s next
    check (compatible before later)

/-- `fetch_contract_lifecycle_binding` never treats an inconsistent retained
binding or an orphaned active instance as a vacant address. -/
def fetchSubject (w : World Context) (addr : Nat) : Check (Option Contract.Binding) := do
  let c := w.fam.core.binding
  let some b := c.bindings addr | do
    check ((c.instances addr).isNone)
    return none
  check (b.subject == c.subjectId addr && b.lifecycle.valid)
  check (w.ledger.account b.subject) .notFound
  check (b.lifecycle.active == c.instances addr)
  return some b

/-- Activation requires a retained binding, including on reactivation. -/
def pinSubject (w : World Context) (addr : Nat) : Check (Contract.Binding × Context) := do
  let s := w.fam
  let b ← need (← fetchSubject w addr)
  check ((s.subjectAddresses b.subject).all (· == addr))
  if (s.subjectAddresses b.subject).isSome then return (b,s)
  let out := {s with subjectAddresses := Code.put s.subjectAddresses b.subject (some addr)}
  return (b,out)

structure Plan where
  admission : Admission
  binding : Contract.Binding
  existing : Option Nat
  pending : Option Pending
  ordinal : Nat
  /-- Returned after subject-index repair and C10 admission marking. -/
  pinned : Context

def plan (w : World Context) (addr hash : Nat) : Check Plan := do
  let admission ← manifest w.fam addr hash
  let (binding,s) ← pinSubject w addr
  let art := s.core.artifacts
  let s := {s with core := {s.core with artifacts :=
    {art with c10Marked := art.c10Marked || admission.c10}}}
  let current := s.core.binding.instances addr
  if current == some hash then return ⟨admission,binding,current,none,s.ordinal,s⟩
  let retained := binding.lifecycle.retained
  let pending : Option Pending ← match s.pending addr with
    | none => pure none
    | some decoded => some <$> need decoded .malformed
  if let some p := pending then
    check (retained == some p.hash)
    check (hash == p.hash)
  if let some old := retained then
    if old != hash then upgrade s addr old hash
  if current.isSome then check (!Instance.pinned s.core addr)
  let entrypoints := (s.interface admission.manifest.content).entrypoints
  let stage := match retained with
    | none => entrypoints.any (fun e => e.2 == Kind.hajimari)
    | some old => old != hash && entrypoints.any (fun e => e.2 == Kind.kaizen)
  -- Rust Option::or evaluates its candidate even if a suspended pending marker is present.
  if stage then
    check (s.ordinal < Code.u64Max) .arithmetic
    let id := s.transitionHash s.txIdentity s.ordinal addr retained hash
    return ⟨admission,binding,current,pending.orElse (fun _ => some ⟨id,retained,hash⟩),s.ordinal+1,s⟩
  return ⟨admission,binding,current,pending,s.ordinal,s⟩

end Iroha.Isi.Account.Activation
