import FastpqDeployTapeMagnitude
import FastpqDeployTapePayment

/-! Replace the typed numeric oracle with loads from the prepared
quantity objects and their little-endian digit arrays. Closure is
pointwise for every active amount and every tape in the archive. The
reader has a separate numeric view of the addresses, so the proof
does not require writing quantities over the original snapshot.

TODO: derive the digit addresses from Rust and prove a common live
allocation history for the two views and the charge ledger. -/

-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
namespace Fastpq.Security.DeployTapeReader
open DeployTapeStorage (Region Separate Memory store view)
open DeployTapeMagnitude (allocations recover active)
open DeployTapeSlots (quantity image)
open DeployTapeConcrete (layout)
open DeployTapeHeap (State regions)
open DeployArchiveRead (Full Tape Media)
open DeployPrepare (Entry maxWord)
open DeployContext (encode)
open FundedTape (Quantity)
set_option maxRecDepth 8192
set_option maxHeartbeats 520000

structure Placement (rs : List Region) where
  ptr : Nat → Nat
  separate : Separate (allocations rs ptr)
  fits : ∀ a, active rs a = true → ptr a < 2^64

variable {rs : List Region}

def numeric (p : Placement rs) (m : Memory) := (store (allocations rs p.ptr) m).bytes

theorem recovered (p : Placement rs) (m : Memory) (a : Nat)
    (good : EffectQuantity.Valid (quantity layout rs a)) :
    recover rs (numeric p m) a = some (quantity layout rs a) := by
  unfold recover
  split
  · rename_i on
    exact (DeployTapeMagnitude.exactBytes p.separate m on (p.fits a on) good).1
  · rename_i off
    exact congrArg some (DeployTapeMagnitude.inactive rs a (Bool.eq_false_iff.mpr off)).symm

noncomputable section
variable {s : State} {r : Full} {P : Type} [DecidableEq P]
  {c : DeployArchiveRecord.Context P} {lim : DeployArchiveRecord.Limits} {file : Media}

theorem all (read : DeployArchiveRead.recover c lim file = some r)
    (p : Placement (regions s r)) (a : Nat) :
    recover (regions s r) (numeric p s.initial) a =
      some (quantity layout (regions s r) a) :=
  recovered p _ _ (DeployTapeAmounts.all read s a)

def query (read : DeployArchiveRead.recover c lim file = some r)
    (p : Placement (regions s r)) (a : Nat) : Quantity :=
  (recover (regions s r) (numeric p s.initial) a).get
    (Option.isSome_iff_exists.mpr ⟨_,all read p a⟩)

theorem exactReader (read : DeployArchiveRead.recover c lim file = some r)
    (p : Placement (regions s r)) :
    query read p = quantity layout (regions s r) := by
  funext a
  exact Option.some.inj ((Option.some_get _).trans (all read p a))

def physical (read : DeployArchiveRead.recover c lim file = some r)
    (p : Placement (regions s r)) :=
  DeployTapeRealize.bytes (image layout (regions s r) s.initial) (query read p)

theorem same (read : DeployArchiveRead.recover c lim file = some r)
    (p : Placement (regions s r)) :
    physical read p = DeployTapeRealize.material layout (regions s r) s.initial := by
  unfold physical
  rw [exactReader]
  rfl

def run (read : DeployArchiveRead.recover c lim file = some r)
    (p : Placement (regions s r)) :=
  let m := DeployTapePayload.memory (physical read p)
  DeployTapeNative.run (view m) (DeployTapeHeader.result m)
    (DeployTapeHeap.record s) (DeployTapeHeader.source r.manifest.source) (encode lim.effects)

/-- Apply to the loop and selected entry proved by DeployTapePayment.joined. -/
theorem joined {i : Nat} {t : Tape} {l : SourceAdmission.Leaf} {e : Entry}
    (read : DeployArchiveRead.recover c lim file = some r)
    (p : Placement (regions s r))
    (pass : DeployTapeConcrete.run s r lim = maxWord)
    (paid : DeployTapeConcrete.Readback s r i t l e) :
    run read p = maxWord ∧
    DeployTapeHeader.digest (DeployTapePayload.memory (physical read p)) e.effects = some l.digest ∧
    (∀ j item, t.effects[j]? = some item →
      DeployTapePayload.projected (physical read p) (s.nested i + 512*j) = item) ∧
    ∀ a, active (regions s r) a = true →
      DeployTapeMagnitude.body (numeric p s.initial) a =
        some (EffectQuantity.body (quantity layout (regions s r) a)) := by
  unfold run
  rw [same]
  exact ⟨pass,paid.digest,fun j item hit => (paid.projected j item hit).2.1,
    fun a on => (DeployTapeMagnitude.exactBytes p.separate s.initial on (p.fits _ on)
      (DeployTapeAmounts.all read s a)).2⟩

#print axioms recovered
#print axioms all
#print axioms exactReader
#print axioms same
#print axioms joined
end
end Fastpq.Security.DeployTapeReader
