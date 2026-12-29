import FastpqDeployRegistry
import FastpqDeployExecutor
import FastpqDeployCold
import FastpqDeployCross

/-! Core units 46 and 32 and FASTPQ unit 06. Trace the captured job
through direct and queued calls. A defined verifier return cannot be
mistaken for an empty job, a caught panic or the excluded niche. No
initialized value is required for padding bytes in the 472-byte image.

TODO: derive the successful injection, eventual signal and visibility of
the exact published job from the scheduler, memory ordering and runtime.
The local byte-copy semantics require live disjoint objects and defined
pointer fields. The proof tracks completed paths, not their liveness. -/

-- Rust: crates/iroha_core/src/fastpq/lane.rs::impl FastpqProofEngine for RealProofEngine
-- Rust: crates/fastpq_prover/src/backend/offline_compact/execution_effect.rs::pub fn verify_quantity_ordinary_artifact(
namespace Fastpq.Security.DeployHandoff
open DeployPool (Inputs Load)
open DeployResult (Image)
open DeployCross (Word littleEndian)
set_option maxHeartbeats 600000
set_option maxRecDepth 4096

/-- For each registry choice, recover the operands from the actual
submitted closure. The executing worker may differ from the submitter. -/
def invocation (m : Load) (a : Inputs) (out submitter executor latch dst : Nat) :=
  let c := DeployWorker.enter m a out
  match DeployRegistry.route m submitter c with
  | [3,13] => DeployExecutor.invoke .cold (DeployCold.submit c latch).fields executor dst
  | [3,8,14] => (DeployRegistry.operands c dst).map Prod.snd
  | [3,8,26] => DeployExecutor.invoke .cross (DeployCross.fields c) executor dst
  | _ => none

theorem arguments (m : Load) (a : Inputs) (out submitter executor latch dst : Nat)
    (live : a.data ≠ 0) (worker : executor ≠ 0) :
    invocation m a out submitter executor latch dst = some {a with expected := dst} := by
  unfold invocation
  dsimp only
  rw [DeployRegistry.choice]
  by_cases idle : submitter = 0
  · simp only [idle, ↓reduceIte]
    exact DeployExecutor.submitted .cold a executor dst live worker
  · by_cases localPool : m (submitter+272) = m (a.limits+264)
    · simp only [idle, localPool, ↓reduceIte]
      rfl
    · simp only [idle, localPool, ↓reduceIte]
      exact DeployExecutor.submitted .cross a executor dst live worker

theorem statement (x : Image) (a : Inputs) (dst : Nat) :
    DeployExecutor.expectedBytes x a.expected dst = DeployRegistry.moved x a.expected dst ∧
    (∀ i : Fin 216, DeployExecutor.expectedBytes x a.expected dst (dst+8+i.val) =
      x (a.expected+8+i.val)) := ⟨rfl,DeployRegistry.tail x a.expected dst⟩

def number (bytes : List UInt8) :=
  bytes.foldr (fun b rest => b.toNat + rest * 256) 0

theorem representation (bytes : List UInt8) :
    bytes.foldr (fun b (rest : Word) => BitVec.ofNat 64 b.toNat + rest * 256) 0 =
      BitVec.ofNat 64 (number bytes) := by
  unfold number
  induction bytes with
  | nil => rfl
  | cons b bs ih =>
    rw [List.foldr_cons, ih, List.foldr_cons, BitVec.ofNat_add, BitVec.ofNat_mul]
    rfl

/-- Read the first word from the verifier's actual result image. The
all-ones variant and the upper bound on the high byte are exactly the
two alternatives in the LLVM range predicate used by unit 06. -/
theorem valid (x : Image) (h : DeployResult.defined x) :
    ∃ w, littleEndian (fun i => x i.val) = some w ∧
      (w.toNat < 2^63 ∨ w.toNat = 2^64-1) := by
  rcases h.2.1 with ones | ⟨b7,h7,small⟩
  · have f : (fun i : Fin 8 => x i.val) = fun _ => some 255 := by
      funext i
      simpa using ones i
    rw [f]
    exact ⟨0xffffffffffffffff, by decide, .inr (by decide)⟩
  obtain ⟨b0,h0⟩ := Option.isSome_iff_exists.mp (h.1 0 (by decide))
  obtain ⟨b1,h1⟩ := Option.isSome_iff_exists.mp (h.1 1 (by decide))
  obtain ⟨b2,h2⟩ := Option.isSome_iff_exists.mp (h.1 2 (by decide))
  obtain ⟨b3,h3⟩ := Option.isSome_iff_exists.mp (h.1 3 (by decide))
  obtain ⟨b4,h4⟩ := Option.isSome_iff_exists.mp (h.1 4 (by decide))
  obtain ⟨b5,h5⟩ := Option.isSome_iff_exists.mp (h.1 5 (by decide))
  obtain ⟨b6,h6⟩ := Option.isSome_iff_exists.mp (h.1 6 (by decide))
  let bytes := [b0,b1,b2,b3,b4,b5,b6,b7]
  have read : (List.finRange 8).mapM (fun i => x i.val) = some bytes := by
    rw [show List.finRange 8 = [⟨0, by decide⟩, ⟨1, by decide⟩, ⟨2, by decide⟩,
      ⟨3, by decide⟩, ⟨4, by decide⟩, ⟨5, by decide⟩,
      ⟨6, by decide⟩, ⟨7, by decide⟩] by decide]
    simp only [List.mapM_cons, h0, h1, h2, h3, h4, h5, h6, h7]
    rfl
  have bound : number bytes < 2^63 := by
    simp only [number, bytes, List.foldr_cons, List.foldr_nil]
    have bound0 := UInt8.toNat_lt b0
    have bound1 := UInt8.toNat_lt b1
    have bound2 := UInt8.toNat_lt b2
    have bound3 := UInt8.toNat_lt b3
    have bound4 := UInt8.toNat_lt b4
    have bound5 := UInt8.toNat_lt b5
    have bound6 := UInt8.toNat_lt b6
    omega
  refine ⟨BitVec.ofNat 64 (number bytes), ?_, .inl ?_⟩
  · unfold littleEndian
    rw [read]
    exact congrArg some (representation bytes)
  · rw [BitVec.toNat_ofNat, Nat.mod_eq_of_lt (by omega)]
    exact bound

theorem ordinary (w : Word) (legal : w.toNat < 2^63 ∨ w.toNat = 2^64-1) :
    w ≠ 0x8000000000000000 ∧ w ≠ 0x8000000000000001 ∧ w ≠ 0x8000000000000002 := by
  refine ⟨?_,?_,?_⟩ <;> intro eq <;> subst w <;> revert legal <;> decide

/-- Compute the receiver's header from the exact bytes written by the
executor. Only the eight header bytes are needed for this step. -/
theorem header (r : DeployExecutor.Route) (old value : Image) :
    let p := DeployExecutor.payload r (DeployExecutor.write r old value)
    littleEndian (fun i => p i.val) = littleEndian (fun i => value i.val) := by
  intro p
  apply congrArg littleEndian
  funext i
  exact DeployExecutor.returned r old value ⟨i.val, by omega⟩

/-- For either latch, completed retrieval agrees with a direct return at
every byte of the result object. The normal observation is the job image
after the executor's writes. No equality of padding values is assumed. -/
theorem sameResult (slot inner job old : Image) (sync : DeployCross.Sync)
    (ready : DeployCross.ready sync) (defined : DeployResult.defined inner) :
    let value := (DeployResult.run slot inner).2 0
    let lock := DeployExecutor.write .cold job value
    let spin := DeployExecutor.write .cross job value
    let p := DeployExecutor.payload .cold lock
    ∃ w ret,
      littleEndian (fun i => p i.val) = some w ∧
      (∀ data vt, DeployCold.finish old (.completed p w.toNat data vt) =
        .returned (DeployCold.copyResult old p)) ∧
      DeployCross.run spin old sync = some ret ∧
      ∀ i : Fin 472, DeployCold.copyResult old p i.val = value i.val ∧
        ret i.val = value i.val := by
  intro value lock spin p
  have good : DeployResult.defined value := (DeployResult.preserved slot inner).2.2.mpr defined
  obtain ⟨w, read, legal⟩ := valid value good
  have visible : ∀ i : Fin 472, spin (48 + i.val) = value i.val :=
    DeployExecutor.returned .cross job value
  obtain ⟨ret, ok, agree⟩ :=
    DeployCross.published spin old value sync ready visible w read (ordinary w legal)
  refine ⟨w,ret,(header .cold job value).trans read, ?_,ok,fun i => ⟨?_,agree i⟩⟩
  · intro data vt
    simp only [DeployCold.finish, DeployCold.legal _ legal]
  · exact DeployCold.synchronized old lock value (DeployExecutor.returned .cold job value) i

/-- In the panic case the stored tag decodes to the panic niche on both
routes. This branch cannot produce an ordinary verification result. -/
theorem caught (job old panic : Image) (sync : DeployCross.Sync)
    (ready : DeployCross.ready sync) (data vt : Nat) (live : data ≠ 0) (present : vt ≠ 0) :
    let lock := DeployExecutor.write .cold job (DeployExecutor.caught panic)
    let spin := DeployExecutor.write .cross job (DeployExecutor.caught panic)
    let p := DeployExecutor.payload .cold lock
    littleEndian (fun i => p i.val) = some 0x8000000000000002 ∧
    DeployCold.finish old (.completed p (2^63+2) data vt) = .propagate data vt ∧
    DeployCross.exit spin sync = .resumePanic ∧ DeployCross.run spin old sync = none := by
  intro lock spin p
  have tag : littleEndian (fun i => DeployExecutor.caught panic i.val) =
      some 0x8000000000000002 := by
    have eq : (fun i : Fin 8 => DeployExecutor.caught panic i.val) =
        (fun i => some (UInt8.ofNat (DeployExecutor.panicTag / 256^i.val))) := by
      funext i
      simp [DeployExecutor.caught, i.isLt]
    rw [eq]
    decide
  have cross : DeployCross.read spin = some 0x8000000000000002 :=
    (header .cross job (DeployExecutor.caught panic)).trans tag
  have escape : DeployCross.exit spin sync = .resumePanic := by
    rw [DeployCross.synchronized spin sync ready, cross]
    exact DeployCross.sentinel.2.2.1
  refine ⟨(header .cold job _).trans tag, ?_,escape,?_⟩
  · rw [(DeployCold.rejected old p data vt).2.2.2]
    simp [live,present]
  · simp [DeployCross.run, escape]

#print axioms header
#print axioms sameResult
#print axioms caught
#print axioms arguments
#print axioms statement
#print axioms representation
#print axioms valid
#print axioms ordinary
end Fastpq.Security.DeployHandoff
