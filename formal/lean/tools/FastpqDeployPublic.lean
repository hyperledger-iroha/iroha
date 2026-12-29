import FastpqDeployPolicy

/-! Deploy unit 06 implements the public-statement policy with five
unsigned minima. The verifier in unit 07 calls the same function at
three sites. This file follows the values into the digest argument,
the effects and rows guards, and the first 40 bytes of the bundle limits.

The input memory maps byte addresses to the natural values of i64 words.
The write-only return slot is disjoint and addressed relative to zero.
TODO: derive pointer validity, memory stability and these call observations
from execution of the linked image. The calls below are conditional on
reaching their blocks. They do not imply a successful statement digest. -/

-- Rust: crates/fastpq_prover/src/backend/offline_compact/execution_effect.rs::pub(in crate::backend) fn public_policy(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::impl Default for ExecutionEffectLimits
-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
namespace Fastpq.Security.DeployPublic
open DeployPool (Load Reg)
open DeployResult (Image)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

structure Policy where
  effects : Nat
  rows : Nat
  bytes : Nat
  keys : Nat
  steps : Nat
  deriving DecidableEq

inductive Op where
  | gep (dst src offset : Nat)
  | load (dst address : Nat)
  | umin (dst src ceiling : Nat)
  | store (src address : Nat)

def ops : List Op :=
  [.gep 3 1 56, .load 4 3, .umin 5 4 128,
   .gep 6 1 64, .load 7 6, .umin 8 7 256,
   .gep 9 1 72, .load 10 9, .umin 11 10 262144,
   .gep 12 1 80, .load 13 12, .umin 14 13 256,
   .gep 15 1 88, .load 16 15, .umin 17 16 1024,
   .store 5 0, .gep 18 0 8, .store 8 18, .gep 19 0 16, .store 11 19,
   .gep 20 0 24, .store 14 20, .gep 21 0 32, .store 17 21]

def set (m : Load) (index value : Nat) : Load :=
  fun i => if i = index then value else m i

def step (m : Load) (state : Reg × Load) : Op → Reg × Load
  | .gep dst src offset => (set state.1 dst (state.1 src + offset), state.2)
  | .load dst address => (set state.1 dst (m (state.1 address)), state.2)
  | .umin dst src ceiling => (set state.1 dst (min (state.1 src) ceiling), state.2)
  | .store src address => (state.1, set state.2 (state.1 address) (state.1 src))

def run (m : Load) (limits : Nat) (old : Load) : Load :=
  let args := set (fun _ => 0) 1 limits
  (ops.foldl (step m) (args,old)).2

def unpack (out : Load) : Policy := ⟨out 0, out 8, out 16, out 24, out 32⟩

def policy (m : Load) (limits : Nat) := unpack (run m limits (fun _ => 0))

theorem written (m old : Load) (limits : Nat) :
    unpack (run m limits old) = policy m limits := rfl

theorem minima (m : Load) (limits : Nat) :
    policy m limits =
      ⟨min (m (limits+56)) 128, min (m (limits+64)) 256, min (m (limits+72)) 262144,
       min (m (limits+80)) 256, min (m (limits+88)) 1024⟩ := rfl

theorem configured (m : Load) (base cap worker : Nat) :
    policy (DeployWorker.fresh m base cap worker) (base+16) =
      ⟨128,256,262144,256,1024⟩ := by
  rw [minima]
  simp only [Nat.add_assoc]
  rw [DeployWorker.initializedWord m base cap worker (16+56) 128 rfl rfl,
      DeployWorker.initializedWord m base cap worker (16+64) 256 rfl rfl,
      DeployWorker.initializedWord m base cap worker (16+72) 262144 rfl rfl,
      DeployWorker.initializedWord m base cap worker (16+80) 256 rfl rfl,
      DeployWorker.initializedWord m base cap worker (16+88) 1024 rfl rfl]
  rfl

/-- The same five minima follow from the little-endian byte image of
the engine, independently of the abstract word map. -/
theorem configuredBytes (old : Image) (base cap worker : Nat) :
    policy (DeployContext.read64 (DeployPolicy.write old base cap worker)) (base+16) =
      ⟨128,256,262144,256,1024⟩ := by
  rw [minima]
  simp only [Nat.add_assoc]
  rw [DeployPolicy.word old base cap worker 9 128 (by decide) rfl,
      DeployPolicy.word old base cap worker 10 256 (by decide) rfl,
      DeployPolicy.word old base cap worker 11 262144 (by decide) rfl,
      DeployPolicy.word old base cap worker 12 256 (by decide) rfl,
      DeployPolicy.word old base cap worker 13 1024 (by decide) rfl]
  rfl

/-- Caller block, output slot, input register, normal and unwind successors. -/
def sites : List (Nat × Nat × Nat × Nat × Nat) :=
  [(141,26,55,152,134), (165,25,55,168,134), (184,19,55,191,134)]

def argument (call : DeployPool.Call) := call.fields[16 / 8]?

theorem source (m : Load) (bytes : Image) (a : DeployPool.Inputs) :
    argument (DeployPool.capture m bytes a) = some a.limits := rfl

/-- At a reached site, %55 is the third word of the closure. A missing
slot or absent closure argument has no value in the projection. -/
def slot (m : Load) (call : DeployPool.Call) (id : Nat) : Option Load := do
  let limits ← argument call
  if sites.any (fun s => s.2.1 == id && s.2.2.1 == 55) then
    return run m limits (fun _ => 0)
  else none

def uses (m : Load) (call : DeployPool.Call) : Option (Nat × Nat × Nat × Policy) := do
  let digest ← slot m call 26
  let counts ← slot m call 25
  let bundle ← slot m call 19
  return (digest 16, counts 0, counts 8, unpack bundle)

theorem delivered (m : Load) (bytes : Image) (a : DeployPool.Inputs) :
    let p := policy m a.limits
    uses m (DeployPool.capture m bytes a) = some (p.bytes,p.effects,p.rows,p) := rfl

theorem engine (a : DeployDecode.Inputs) (base cap worker : Nat) :
    let x := DeployPolicy.captured a base cap worker
    uses x.mem (DeployPool.capture x.mem x.bytes x.args) =
      some (262144,128,256,⟨128,256,262144,256,1024⟩) := by
  intro x
  rw [delivered]
  have h : policy x.mem x.args.limits = ⟨128,256,262144,256,1024⟩ :=
    configured a.mem base cap worker
  rw [h]

/-- Normal successors after the two unsigned greater-than comparisons. -/
def guard (p : Policy) (effects rows : Nat) : Nat :=
  if effects > p.effects then 319 else if rows > p.rows then 319 else 184

theorem permitted (m : Load) (limits effects rows : Nat) :
    guard (policy m limits) effects rows = 184 ↔
      effects ≤ m (limits+56) ∧ effects ≤ 128 ∧ rows ≤ m (limits+64) ∧ rows ≤ 256 := by
  rw [minima]
  simp only [guard]
  split <;> first | omega | split <;> omega

#print axioms written
#print axioms minima
#print axioms configured
#print axioms configuredBytes
#print axioms source
#print axioms delivered
#print axioms engine
#print axioms permitted
end Fastpq.Security.DeployPublic
