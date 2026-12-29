import FastpqDeployFrame
import FastpqDeployCompared

/-! Ordered transaction seal across repeated OutputProposal operations.
The callback can decline or retry work. It cannot choose a digest.
A worker uses the caller's chain and its own registry. Publication and
the later read are distinct checks, possibly with different profiles.

TODO: derive the stable per-profile encodings from the Rust borrow,
registry lifetime, TLS and serializer semantics. The model treats missing
resources and ineligible fast paths as misses and observes validation
and final serializer failures. It describes callbacks that return. -/

-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::impl OrderedDigest {
-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::pub fn checked(&self)
-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::pub fn prepare_ordered_digest_during<T>(
-- Rust: crates/iroha_data_model/src/block/output_proposal.rs::pub fn ordered_transaction_digest(
-- Rust: crates/iroha_core/src/state/output_seal.rs::let execution = proposal.prepare_ordered_digest_during(
namespace Fastpq.Security.DeployProposal
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployOrdered (cap commit scratch domain)
open DecoderRefinement (writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 400000

/-- A live Arc allocation identity. A wire registry number is insufficient.
Use successor to keep the null pointer distinct from every live identity. -/
structure Stamp where
  chain : UInt16
  registry : Option (Fin (2^64-1))
  deriving DecidableEq

def pointer : Option (Fin (2^64-1)) → Nat
  | none => 0
  | some id => id.val+1

theorem pointerEq (a b : Option (Fin (2^64-1))) : pointer a = pointer b ↔ a = b := by
  cases a <;> cases b <;> simp [pointer]
  exact ⟨Fin.ext,fun h => congrArg Fin.val h⟩

structure View where
  unmetered : Bool
  flags : Bool
  stamp : Stamp

def root (v : View) : Bool := v.unmetered && !v.flags

def current (saved : Stamp) (v : View) : Bool :=
  root v && saved.chain == v.stamp.chain &&
    pointer saved.registry == pointer v.stamp.registry

theorem usable (saved : Stamp) (v : View) :
    current saved v = true ↔ root v = true ∧ saved = v.stamp := by
  simp only [current,Bool.and_eq_true,beq_iff_eq,pointerEq]
  cases saved
  cases v with
  | mk _ _ s => cases s; simp [and_assoc]

abbrev Writer := Stamp → List Bytes
structure Cache where
  stamp : Stamp
  hash : Hash
abbrev Saved := Option Cache

structure Attempt where
  start : View
  finish : View
  plainExternal : Bool
  compact : Bool
  prepaid : Bool
  closedTransfers : Bool
  ordinary : Bool
  comparisonAvailable : Bool
  parts : DeployFrame.Parts
  split : DeployFrame.Split
  scratchAvailable : Bool

structure Offer where
  caller : View
  wire : Option Bytes
  jobs : List Attempt

inductive Event where
  | check (caller : View) (passed allExternal : Bool)
  | prepare (offer : Offer)

structure Owner where
  verified : Bool
  saved : Saved

structure Reader where
  view : View
  scratchAvailable : Bool
  serializerOK : Bool

noncomputable section

def Valid (write : Writer) (saved : Saved) : Prop :=
  ∀ c, saved = some c → commit (write c.stamp) (write c.stamp) = some c.hash

theorem empty (write : Writer) : Valid write none := by
  intro c eq; cases eq

def short (xs : List Bytes) (available : Bool) : Option Hash := do
  if available then
    let chunks ← scratch cap xs
    return HashWriter.newFromChunks PaymentDigest.payment (domain :: writeLE 8 xs.length :: chunks)
  else none

theorem shortOk {xs available h} (ok : short xs available = some h) :
    commit xs xs = some h := by
  unfold short at ok
  split at ok
  · obtain ⟨chunks,written,eq⟩ := Option.bind_eq_some_iff.mp ok
    exact (DeployOrdered.transfer xs chunks written).trans eq
  · cases ok

def fromWire (xs : List Bytes) (wire : Option Bytes) (j : Attempt) : Option Hash := do
  let b ← wire
  if !j.prepaid && j.compact && j.closedTransfers && j.ordinary && j.comparisonAvailable then
    let payload ← DeployFrame.compare j.parts j.split xs b
    DeployCompared.run payload xs.length cap
  else none

theorem wireOk {xs wire j h} (ok : fromWire xs wire j = some h) :
    commit xs xs = some h := by
  obtain ⟨b,_,run⟩ := Option.bind_eq_some_iff.mp ok
  split at run
  · obtain ⟨raw,matchesWire,ok⟩ := Option.bind_eq_some_iff.mp run
    have eq := (DeployFrame.compared.mp matchesWire).2.2.2
    rw [eq] at ok
    exact DeployCompared.agrees (header := j.parts.blockHeader) (tail := j.parts.tail) ok
  · cases run

def work (xs : List Bytes) (wire : Option Bytes) (j : Attempt) :=
  match fromWire xs wire j with
  | some h => some h
  | none => short xs j.scratchAvailable

theorem worked {xs wire j h} (ok : work xs wire j = some h) :
    commit xs xs = some h := by
  unfold work at ok
  split at ok
  · next eq => exact (wireOk eq).trans ok
  · exact shortOk ok

def candidate (write : Writer) (o : Offer) (j : Attempt) : Saved := do
  if root j.start && j.plainExternal then
    let s : Stamp := ⟨o.caller.stamp.chain,j.start.stamp.registry⟩
    let h ← work (write s) o.wire j
    if current s j.finish then some ⟨s,h⟩ else none
  else none

theorem installed (write : Writer) (o : Offer) (j : Attempt) :
    Valid write (candidate write o j) := by
  intro c eq
  unfold candidate at eq
  split at eq
  · obtain ⟨h,used,same⟩ := Option.bind_eq_some_iff.mp eq
    split at same
    · cases same; exact worked used
    · cases same
  · cases eq

/-- The closure's private slot starts empty. Once populated, later
invocations leave it alone. A declined job never takes the old slot. -/
def run (write : Writer) (o : Offer) : List Attempt → Saved
  | [] => none
  | j::js =>
    match candidate write o j with
    | some c => some c
    | none => run write o js

theorem scheduled (write : Writer) (o : Offer) (jobs : List Attempt) :
    Valid write (run write o jobs) := by
  induction jobs with
  | nil => exact empty write
  | cons j js ih =>
    rw [run]
    split
    · next slot => rw [← slot]; exact installed write o j
    · exact ih

def offered (write : Writer) (x : Owner) (o : Offer) : Bool :=
  decide (256 ≤ (write o.caller.stamp).length) && x.verified && root o.caller

def step (write : Writer) (x : Owner) : Event → Owner
  | .check v pass external =>
    if root v && pass && external then { x with verified := true } else x
  | .prepare o =>
    if offered write x o then { x with saved := run write o o.jobs } else x

theorem declined (write : Writer) (x : Owner) (o : Offer) (skip : o.jobs = []) :
    (step write x (.prepare o)).saved =
      if offered write x o then none else x.saved := by
  simp only [step,skip,run]
  split <;> rfl

theorem preserved (write : Writer) (x : Owner) (e : Event) (ok : Valid write x.saved) :
    Valid write (step write x e).saved := by
  cases e with
  | check v pass external => simp only [step]; split <;> exact ok
  | prepare o =>
    simp only [step]
    split
    · exact scheduled write o o.jobs
    · exact ok

def replay (write : Writer) (history : List Event) :=
  history.foldl (step write) ⟨false,none⟩

theorem invariant (write : Writer) (history : List Event) :
    Valid write (replay write history).saved := by
  suffices ∀ x : Owner, Valid write x.saved →
      Valid write (history.foldl (step write) x).saved from
    this ⟨false,none⟩ (empty write)
  induction history with
  | nil => exact fun _ h => h
  | cons e es ih => exact fun x h => ih _ (preserved write x e h)

def cached (saved : Saved) (v : View) : Option Hash := do
  let c ← saved
  if current c.stamp v then some c.hash else none

theorem cachedOk {write : Writer} {saved v h} (valid : Valid write saved)
    (hit : cached saved v = some h) :
    commit (write v.stamp) (write v.stamp) = some h := by
  obtain ⟨c,stored,eq⟩ := Option.bind_eq_some_iff.mp hit
  split at eq
  · next same =>
    rw [← ((usable _ _).mp same).2]
    exact (valid c stored).trans eq
  · cases eq

def fallback (write : Writer) (r : Reader) : Option Hash :=
  match short (write r.view.stamp) r.scratchAvailable with
  | some h => some h
  | none => if r.serializerOK then commit (write r.view.stamp) (write r.view.stamp) else none

def read (write : Writer) (saved : Saved) (r : Reader) : Option Hash :=
  match cached saved r.view with
  | some h => some h
  | none => fallback write r

def ordered (write : Writer) (history : List Event) (r : Reader) :=
  read write (replay write history).saved r

theorem sealed {write history r h} (ok : ordered write history r = some h) :
    commit (write r.view.stamp) (write r.view.stamp) = some h := by
  unfold ordered read at ok
  split at ok
  · next hit => exact (cachedOk (invariant _ _) hit).trans ok
  · unfold fallback at ok
    split at ok
    · next hit => exact (shortOk hit).trans ok
    · split at ok
      · exact ok
      · cases ok

theorem canonical (write : Writer) (history : List Event) (r : Reader)
    (available : r.serializerOK = true) :
    ordered write history r = commit (write r.view.stamp) (write r.view.stamp) := by
  unfold ordered read
  split
  · next hit => exact (cachedOk (invariant _ _) hit).symm
  · unfold fallback
    split
    · next hit => exact (shortOk hit).symm
    · simp only [available,↓reduceIte]

#print axioms pointerEq
#print axioms usable
#print axioms empty
#print axioms shortOk
#print axioms wireOk
#print axioms worked
#print axioms installed
#print axioms scheduled
#print axioms declined
#print axioms preserved
#print axioms invariant
#print axioms cachedOk
#print axioms sealed
#print axioms canonical
end
end Fastpq.Security.DeployProposal
