import FastpqDeployArtifact

/-! Public inputs checked inside the ordinary execution-effect bundle.
Unit 07 passes a view, source leaf and an independent 216-byte expectation
to ExecutionEffectBatch::new in unit 05. The latter calls the source
wrapper in unit 06. Block 58 of its inner preparation routine branches on
the typed equality function in that same unit. We interpret its two word
comparisons by equality of initialized representations and its four
memcmp calls by the zero-result byte contract of DeployEquality.

The model follows normal call returns as far as the preparation copy at
block 94. It uses the loaded child view for the pointer at input offset 0
and observes the raw replies to the wire, source, digest and funded calls.
The word loads and address lookups describe a stable, readable frame.
TODO: verify those callees and loads, TLS scope installation and cleanup,
the remaining batch and bundle operations, and the linked comparator.
Reaching block 94 alone does not decide the bundle or the outer verifier. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::impl ExecutionEffectBatch
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn prepare_source_execution_effect_view(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn prepare_execution_effect_view(
namespace Fastpq.Security.DeployView

open DeployResult (Image ones)
open DeployContext (read64)
open DeployArtifact (Child Frame)
open DeployEquality (field equalBytes byteComparison fieldRange)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

/-- Emitted order of the i64, i128 and four 32-byte comparisons. -/
def tests : List (Nat × Nat) := [(144,8),(128,16),(0,32),(32,32),(64,32),(96,32)]

def publicEq (x y : Image) :=
  tests.all fun p => equalBytes (field x p.1 p.2) (field y p.1 p.2)

theorem comparison (x y : Image) :
    publicEq x y = true ↔ ∀ i : Fin 152, x i.val = y i.val := by
  simp only [publicEq, tests, List.all_cons, List.all_nil, Bool.and_eq_true,
    and_true, byteComparison, fieldRange]
  constructor
  · rintro ⟨slot,id,old,new,perm,tx⟩ i
    by_cases a : i.val < 32
    · exact old _ (by omega) a
    by_cases b : i.val < 64
    · exact new _ (by omega) b
    by_cases c : i.val < 96
    · exact perm _ (by omega) c
    by_cases d : i.val < 128
    · exact tx _ (by omega) d
    by_cases e : i.val < 144
    · exact id _ (by omega) e
    exact slot _ (by omega) i.isLt
  · intro same
    refine ⟨?_,?_,?_,?_,?_,?_⟩
    all_goals intro i lo hi; exact same ⟨i, by omega⟩

def shift (x : Image) (off : Nat) : Image := fun i => x (off+i)

structure Calls where
  m : DeployPool.Load
  atAddr : Nat → Image
  wireLimits : Child → Image
  wireDecode : (Nat × Nat) → Image → Image
  wireCheck : Child → Image → Image
  leafCheck : Nat → Image → Image → Image
  preflight : Nat → Nat → Nat → DeployPublic.Policy → Image
  digest : Image → Nat → Image
  effectsCheck : Nat → Image → Nat → Image
  prepare : Nat → Image → DeployPublic.Policy → Nat → Nat → Image
  sameRows : Nat → Nat → Nat → Bool

def common (c : Child) (r : Calls) :=
  decide (DeployPool.pool r.m c.args.reservation = DeployPool.pool r.m c.args.budget)

def effects (c : Child) := read64 c.view 16
def presented (c : Child) := shift c.view 24
def expected (c : Child) := shift c.input 16
def trusted (c : Child) := shift (expected c) 64

def clamp (p : DeployPublic.Policy) : DeployPublic.Policy :=
  ⟨min p.effects 128, min p.rows 256, min p.bytes 262144, min p.keys 256, min p.steps 1024⟩

/-- The wire decode returns its 56-byte value at +8. The vector length
at +16 inside that value supplies the roots count in batch argument 5.
The subtraction in block 42 is the low word of count minus one. -/
def batch (c : Child) (r : Calls) :=
  let limits := r.wireLimits c
  let wire := r.wireDecode c.frame (shift limits 8)
  let payload := shift wire 8
  let count := r.m (effects c + 16)
  decide (ones limits 0 2) && decide (ones wire 0 1) &&
  decide (ones (r.wireCheck c payload) 0 2) &&
  common c r && decide (read64 payload 16 = (count + (2^64-1)) % 2^64) &&
  decide (count ≤ min (r.m (c.args.limits+96)) 128)

def source (c : Child) (r : Calls) :=
  let leaf := r.atAddr (read64 c.input 8)
  common c r &&
  decide (ones (r.leafCheck (effects c) (presented c) leaf) 0 2) &&
  equalBytes (field (expected c) 0 32) (field leaf 120 32)

def before (c : Child) (r : Calls) :=
  let p := clamp c.publicPolicy
  let checked := r.preflight (effects c) (read64 c.view 0) (read64 c.view 8) p
  let reply := r.digest c.view p.bytes
  common c r && decide (ones checked 0 2) && decide (ones reply 0 2) &&
  equalBytes (field reply 8 32) (field (expected c) 32 32)

def after (c : Child) (r : Calls) :=
  let p := clamp c.publicPolicy
  let checked := r.effectsCheck (effects c) (expected c) p.bytes
  let reply := r.prepare (effects c) (presented c) p c.args.budget c.args.reservation
  decide (ones checked 0 2) && decide (¬ ones reply 0 8) &&
  decide (read64 reply 16 = read64 c.view 8) &&
  r.sameRows (read64 reply 8) (read64 c.view 0) (read64 c.view 8) &&
  equalBytes (field reply (112+376) 32) (field c.view 176 32)

def verify (c : Child) (calls : Calls) : Bool :=
  batch c calls && source c calls && before c calls &&
  publicEq (presented c) (trusted c) && after c calls

theorem childAgreement (c : Child) (calls : Calls) (ok : verify c calls = true)
    (i : Fin 152) : c.view (24+i.val) = c.input (80+i.val) := by
  simp only [verify, Bool.and_eq_true] at ok
  have eq := (comparison _ _).mp ok.1.2 i
  unfold presented trusted expected shift at eq
  rw [show 80+i.val = 16+(64+i.val) by omega]
  exact eq

theorem agreement (x : Frame) (calls : Calls)
    (ok : verify (DeployArtifact.child x) calls = true) (i : Fin 152) :
    DeployArtifact.decoded x (176+i.val) = x.record (72+i.val) := by
  have left := (DeployOperand.viewBytes (DeployArtifact.decoded x) x.artifactAddr).2.2
    ⟨i.val,by omega⟩
  have right := (DeployOperand.boundBytes x.record x.viewAddr).2 ⟨72+i.val,by omega⟩
  have eq := childAgreement _ _ ok i
  rw [show 80+i.val = 8+(72+i.val) by omega] at eq
  exact left.symm.trans (eq.trans right)

#print axioms comparison
#print axioms childAgreement
#print axioms agreement
end Fastpq.Security.DeployView
