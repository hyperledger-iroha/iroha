import FastpqDeployDecode
import FastpqDeployWorker

/-! What the Core worker supplies to the deploy verifier. Use the constructor's
actual ordered words, with an arbitrary configured sidecar cap, Arc base,
worker pointer and initial memory. The verifier position in the closure
points to the start of the engine. The cached check is separate from
cumulative accounting and the nested bundle and segment charge ceilings.

TODO: derive the disjointness, unchanged memory and actual execution of
this captured job by Rayon from the scheduler and linked instructions.
Theorems about captured data do not assert that the job ran. -/

-- Rust: crates/iroha_core/src/fastpq/lane.rs::impl FastpqProofEngine for RealProofEngine
-- Rust: crates/norito/src/core/budget_scope.rs::fn chained_node
namespace Fastpq.Security.DeployPolicy
open DeployContext (read64 encode)
open DeployResult (Image)
open DeployDecode (Inputs Started)
set_option maxHeartbeats 240000
set_option maxRecDepth 8192

/-- Expand each initialized word to little-endian bytes. Leave the suffix
containing the proving policy and all surrounding memory alone. -/
def write (old : Image) (base cap worker : Nat) : Image := fun i =>
  if base ≤ i then
    let off := i - base
    match (DeployWorker.initialized cap worker)[off / 8]? with
    | none => old i
    | some n => encode n (off % 8)
  else old i

theorem outside (old : Image) (base cap worker i : Nat)
    (separate : i < base ∨ base + 288 ≤ i) : write old base cap worker i = old i := by
  unfold write
  split
  · have h : (DeployWorker.initialized cap worker).length ≤ (i - base) / 8 := by
      rw [show (DeployWorker.initialized cap worker).length = 36 by rfl]
      omega
    simp only [List.getElem?_eq_none h]
  · rfl

theorem word (old : Image) (base cap worker j n : Nat) (fits : n < 2^64)
    (slot : (DeployWorker.initialized cap worker)[j]? = some n) :
    read64 (write old base cap worker) (base + 8*j) = n := by
  apply DeployContext.readWritten _ _ _ _ _ fits
  intro i hi
  have index : (base + 8*j + i - base) / 8 = j := by omega
  have rem : (base + 8*j + i - base) % 8 = i := by omega
  simp [write, show base ≤ base + 8*j + i by omega, index, rem, slot]

/-- Engine field offsets are relative to the Arc data pointer. -/
theorem policy (old : Image) (base cap worker : Nat) :
    let read := read64 (write old base cap worker)
    let p := base + 16
    read p = min cap 1048576 ∧ read (p+136) = 134217728 ∧ read (p+216) = 67108864 ∧
    read (p+224) = 20971520 ∧ read (p+232) = 20971520 ∧ read (p+240) = 31457280 ∧
    read (p+248) = 201326592 ∧ read (p+256) = 32 :=
  ⟨word old base cap worker 2 (min cap 1048576) (by omega) rfl,
   word old base cap worker 19 134217728 (by decide) rfl,
   word old base cap worker 29 67108864 (by decide) rfl,
   word old base cap worker 30 20971520 (by decide) rfl,
   word old base cap worker 31 20971520 (by decide) rfl,
   word old base cap worker 32 31457280 (by decide) rfl,
   word old base cap worker 33 201326592 (by decide) rfl,
   word old base cap worker 34 32 (by decide) rfl⟩

def captured (a : Inputs) (base cap worker : Nat) : Inputs :=
  {a with args := {a.args with limits := base + 16},
          mem := DeployWorker.fresh a.mem base cap worker,
          bytes := write a.bytes base cap worker}

/-- The out address is forwarded, the worker registry comes from offset
264, and the fourth captured word names the verification policy. -/
theorem job (a : Inputs) (base cap worker out : Nat) :
    let x := captured a base cap worker
    let call := DeployWorker.enter x.mem x.args out
    call.out = out ∧ call.registry = worker + 128 ∧
    DeployWorker.unpack call.fields = some x.args ∧
    x.args.limits = base + 16 ∧ x.args.budget = a.args.budget ∧
    x.args.reservation = a.args.reservation := by
  intro x call
  exact ⟨rfl, DeployWorker.registry a.mem x.args base cap worker out rfl,
    (DeployWorker.closure ..).2, rfl, rfl, rfl⟩

/-- These five words reach the 72-byte context. The captured depth
occupies the next two words, including the layer's relative-depth base. -/
theorem installed (a : Inputs) (base cap worker : Nat) (s : Started)
    (hp : a.ptr < 2^64) (hd : a.tls 48 < 2^64)
    (ok : DeployDecode.start (captured a base cap worker) = some s) :
    let r := read64 s.localBytes
    (r 16, r 24, r 32, r 40, r 48, r 56, r 64) =
      (20971520, 20971520, 31457280, 201326592, 32, a.tls 48, a.tls 48) := by
  have layout := DeployDecode.entered (captured a base cap worker) s hp hd ok
  have copied := DeployDecode.originalWord (captured a base cap worker) s layout
  obtain ⟨_, _, _, seq, field, count, alloc, depth⟩ := policy a.bytes base cap worker
  have a0 : read64 s.localBytes 16 = 20971520 := (copied 0 (by decide)).trans seq
  have a1 : read64 s.localBytes 24 = 20971520 := (copied 8 (by decide)).trans field
  have a2 : read64 s.localBytes 32 = 31457280 := (copied 16 (by decide)).trans count
  have a3 : read64 s.localBytes 40 = 201326592 := (copied 24 (by decide)).trans alloc
  have a4 : read64 s.localBytes 48 = 32 := (copied 32 (by decide)).trans depth
  exact Prod.ext a0 (Prod.ext a1 (Prod.ext a2 (Prod.ext a3 (Prod.ext a4
    (Prod.ext layout.base layout.depth)))))

theorem cached (a : Inputs) (base cap worker : Nat) (s : Started)
    (hp : a.ptr < 2^64) (hd : a.tls 48 < 2^64)
    (ok : DeployDecode.start (captured a base cap worker) = some s)
    (parent : DeployLayers.TLS) (field sequence depth : Nat)
    (bound : depth ≤ DeployLayers.maximum) :
    DeployLayers.admits (DeployLayers.tighten parent (read64 s.localBytes))
        field sequence depth ↔
    DeployLayers.admits parent field sequence depth ∧
      field ≤ 20971520 ∧ sequence ≤ 20971520 ∧ depth - a.tls 48 ≤ 32 := by
  obtain ⟨_, _, _, seq, size, _, _, nesting⟩ := policy a.bytes base cap worker
  have result := DeployDecode.summary (captured a base cap worker) s hp hd ok parent field sequence depth bound
  simp only [captured] at result
  rw [size, seq, nesting] at result
  exact result

#print axioms outside
#print axioms word
#print axioms policy
#print axioms job
#print axioms installed
#print axioms cached
end Fastpq.Security.DeployPolicy
