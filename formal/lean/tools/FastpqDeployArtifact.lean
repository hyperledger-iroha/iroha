import FastpqDeployGate
import FastpqDeployOperand
import FastpqDeployEquality
import FastpqDeployPublic

/-! Body of the deployed ordinary verifier, FASTPQ unit 07. The
inputs to the decoder, complete-statement digest, bundle scope and
finalizer come from distinct fields. An offered artifact never supplies
the expected leaf pointer, expected digest or public policy.

This is an interpretation of projected instructions with stable
readable objects. The function arguments in Calls are the observations
at the invoked boundaries. TODO: refine these calls to the decoder,
hash, child proof computations and finalizer, including their memory
effects, and prove the host loads and comparator are defined. -/

-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::pub(in crate::backend) fn verify(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::pub(in crate::backend) fn verify(
namespace Fastpq.Security.DeployArtifact

open DeployContext (read64)
open DeployResult (Image ones)
open DeployGate (Run Passed checks Represents)
open DeployEquality (field readLeaf)
open DeployOperand (savedDigest)
set_option maxRecDepth 8192
set_option maxHeartbeats 450000

structure Child where
  args : DeployPool.Inputs
  view : Image
  input : Image
  frame : Nat × Nat
  count : Nat
  publicPolicy : DeployPublic.Policy
  decodeCap : Nat

structure Final where
  kind : Bool
  profile : Image
  digest : Image
  data : Nat
  count : Nat
  frame : Nat × Nat
  checked : Image

structure Calls where
  normal : Nat → Bool
  profile : Image
  decode : Nat → Nat → Image → Nat → Image
  digest : Image → Nat → Image
  /-- The middle argument names the origin of the 120 policy bytes.
  Preflight reads a local copy at %208. This call model observes the
  policy contents, without assuming equal pointer identities. -/
  preflight : Nat → Nat → Nat → Image
  frameLength : Image → Image
  bundle : Child → Image
  finish : Final → Image

structure Frame where
  m : DeployPool.Load
  atAddr : Nat → Image
  args : DeployPool.Inputs
  record : Image
  artifactAddr : Nat
  viewAddr : Nat
  calls : Calls

def policy (x : Frame) := DeployPublic.policy x.m x.args.limits
def decoded (x : Frame) :=
  x.calls.decode x.args.data x.args.count x.calls.profile x.args.limits
def offered (x : Frame) : Image := fun i => decoded x (384+i)
def expected (x : Frame) := x.atAddr (read64 x.record 0)
def statement (x : Frame) := DeployOperand.view (decoded x) x.artifactAddr
def digest (x : Frame) := x.calls.digest (statement x) (policy x).bytes
def effects (x : Frame) := read64 (decoded x) 40
def rows (x : Frame) := read64 (decoded x) 16
def wireBytes (x : Frame) := read64 (decoded x) 376
def cap (x : Frame) := x.m (x.args.limits+216)

def child (x : Frame) : Child :=
  ⟨x.args,statement x,DeployOperand.inputs x.record x.viewAddr,
   DeployOperand.bundleFrame (decoded x),effects x,policy x,cap x⟩

def finalArgs (x : Frame) : Final :=
  ⟨false,x.calls.profile,savedDigest (digest x),x.args.data,x.args.count,
   DeployOperand.bundleFrame (decoded x),DeployOperand.checked (x.calls.bundle (child x))⟩

def result (x : Frame) := x.calls.finish (finalArgs x)

def sourceTest (x : Frame) (pc : Nat) :=
  match DeployEquality.path.find? (fun e => e.label == pc) with
  | some e => DeployEquality.evaluate (offered x) (expected x) e.test
  | none => x.calls.normal pc

/-- Branch polarity follows the successor leading to %312. The two
length checks at 166 and 246 read different objects. The former reads
the offered transition count. The latter doubles the effect count. -/
def pass (x : Frame) : Nat → Bool
  | 56 => decide (¬ ones (decoded x) 0 8)
  | 155 => decide (ones (digest x) 0 2)
  | 159 => DeployEquality.equalBytes (field (savedDigest (digest x)) 0 32) (field x.record 40 32)
  | 168 => decide (effects x ≤ (policy x).effects)
  | 166 => decide (rows x ≤ (policy x).rows)
  | 191 => decide (DeployPool.pool x.m x.args.reservation = DeployPool.pool x.m x.args.budget)
  | 228 => decide (wireBytes x ≤ x.m (x.args.limits+104))
  | 241 => decide (ones (x.calls.preflight (effects x) (x.args.limits+96) (cap x)) 0 2)
  | 246 => decide (2 * effects x ≤ x.m (x.args.limits+144))
  | 256 => decide (ones (x.calls.frameLength (statement x)) 0 1)
  | 268 => decide (read64 (x.calls.frameLength (statement x)) 8 ≤ x.m (x.args.limits+152))
  | 296 => decide (¬ ones (x.calls.bundle (child x)) 0 8)
  | 306 => decide (¬ ones (result x) 0 8)
  | pc => sourceTest x pc

theorem copiedLeaf (x : Frame) (i : Fin 240) :
    DeployOperand.artifact (decoded x) (384+i.val) = offered x i.val :=
  DeployOperand.decoded _ _ (by omega)

theorem source (x : Frame) (passed : Passed (pass x) checks) :
    readLeaf (offered x) = readLeaf (expected x) := by
  apply (DeployEquality.accepted _ _).mp
  simp only [DeployEquality.tests,DeployEquality.testList,DeployEquality.path,List.map_cons,
    List.map_nil,List.all_cons,List.all_nil,Bool.and_eq_true,id_eq]
  exact ⟨passed 64 (by decide),passed 76 (by decide),passed 82 (by decide),passed 88 (by decide),
    passed 94 (by decide),passed 100 (by decide),passed 105 (by decide),passed 110 (by decide),
    passed 116 (by decide),passed 118 (by decide),passed 124 (by decide),passed 129 (by decide),
    passed 136 (by decide),True.intro⟩

theorem compared (x : Frame) (passed : Passed (pass x) checks) (i : Fin 32) :
    (finalArgs x).digest i.val = x.record (40+i.val) ∧
    digest x (2+i.val) = x.record (40+i.val) := by
  have h := (DeployEquality.byteComparison _ _).mp (passed 159 (by decide))
  simp only [field,List.map_inj_left,List.mem_range] at h
  have eq : savedDigest (digest x) i.val = x.record (40+i.val) := by
    simpa only [Nat.zero_add] using h i.val i.isLt
  exact ⟨eq,(DeployOperand.digestBytes _ i).symm.trans eq⟩

theorem bounds (x : Frame) (passed : Passed (pass x) checks) :
    effects x ≤ 128 ∧ rows x ≤ 256 ∧ (policy x).bytes ≤ 262144 ∧
    wireBytes x ≤ x.m (x.args.limits+104) ∧
    2*effects x ≤ x.m (x.args.limits+144) ∧ 2*effects x < 2^63 ∧
    read64 (x.calls.frameLength (statement x)) 8 ≤ x.m (x.args.limits+152) := by
  have capLaw (m : DeployPool.Load) (limits a b : Nat)
      (e : a ≤ (DeployPublic.policy m limits).effects)
      (r : b ≤ (DeployPublic.policy m limits).rows) :
      a ≤ 128 ∧ b ≤ 256 ∧ (DeployPublic.policy m limits).bytes ≤ 262144 ∧ 2*a < 2^63 := by
    rw [DeployPublic.minima] at e r ⊢
    change a ≤ min _ 128 at e
    change b ≤ min _ 256 at r
    have small := (Nat.le_min.mp e).2
    exact ⟨small,(Nat.le_min.mp r).2,Nat.min_le_right _ _,by omega⟩
  have e : effects x ≤ (policy x).effects := by
    apply of_decide_eq_true
    exact passed 168 (by decide)
  have r : rows x ≤ (policy x).rows := by
    apply of_decide_eq_true
    exact passed 166 (by decide)
  obtain ⟨a,b,c,d⟩ := capLaw x.m x.args.limits (effects x) (rows x) e r
  refine ⟨a,b,c,?_,?_,d,?_⟩
  · apply of_decide_eq_true
    exact passed 228 (by decide)
  · apply of_decide_eq_true
    exact passed 246 (by decide)
  · apply of_decide_eq_true
    exact passed 268 (by decide)

theorem nested (x : Frame) (passed : Passed (pass x) checks) :
    ¬ ones (decoded x) 0 8 ∧ ones (digest x) 0 2 ∧
    DeployPool.pool x.m x.args.reservation = DeployPool.pool x.m x.args.budget ∧
    ones (x.calls.preflight (effects x) (x.args.limits+96) (cap x)) 0 2 ∧
    ones (x.calls.frameLength (statement x)) 0 1 ∧
    ¬ ones (x.calls.bundle (child x)) 0 8 ∧ ¬ ones (result x) 0 8 :=
  ⟨of_decide_eq_true (passed 56 (by decide)),of_decide_eq_true (passed 155 (by decide)),
   of_decide_eq_true (passed 191 (by decide)),of_decide_eq_true (passed 241 (by decide)),
   of_decide_eq_true (passed 256 (by decide)),of_decide_eq_true (passed 296 (by decide)),
   of_decide_eq_true (passed 306 (by decide))⟩

theorem invoked (x : Frame) (passed : Passed (pass x) checks) :
    x.calls.normal 5 ∧ x.calls.normal 50 ∧ x.calls.normal 141 ∧ x.calls.normal 152 ∧
    x.calls.normal 165 ∧ x.calls.normal 184 ∧ x.calls.normal 236 ∧ x.calls.normal 255 ∧
    x.calls.normal 278 ∧ x.calls.normal 299 :=
  ⟨passed 5 (by decide),passed 50 (by decide),passed 141 (by decide),passed 152 (by decide),
   passed 165 (by decide),passed 184 (by decide),passed 236 (by decide),passed 255 (by decide),
   passed 278 (by decide),passed 299 (by decide)⟩

theorem consistentInputs (x : Frame) :
    (child x).view = statement x ∧ (finalArgs x).data = x.args.data ∧
    (finalArgs x).count = x.args.count ∧ (finalArgs x).frame = (child x).frame ∧
    (∀ i : Fin 224, (child x).input (8+i.val) = x.record i.val) ∧
    (∀ i : Fin 296, (finalArgs x).checked i.val = x.calls.bundle (child x) i.val) :=
  ⟨rfl,rfl,rfl,rfl,(DeployOperand.boundBytes _ _).2,DeployOperand.checkedBytes _⟩

theorem forwarded (x : Frame) (slot : Image) (passed : Passed (pass x) checks) :
    ∃ o, Run (pass x) 355 o ∧ Represents o (result x) (result x) ∧
      ¬ ones ((DeployResult.run slot (result x)).2 0) 0 8 := by
  have h : ¬ ones (result x) 0 8 := of_decide_eq_true (passed 306 (by decide))
  exact ⟨.copied,DeployGate.reaches passed,fun _ => rfl,
    fun eq => h ((DeployResult.preserved slot _).1.mp eq)⟩

#print axioms copiedLeaf
#print axioms source
#print axioms compared
#print axioms bounds
#print axioms nested
#print axioms invoked
#print axioms consistentInputs
#print axioms forwarded
end Fastpq.Security.DeployArtifact
