import FastpqDeployLockPublication
import FastpqDeployRecover
import FastpqDeployGate

/-! Recover the caller's tag and artifact length from the initialized
result bytes. Abstract the two publication traces by their actual
read-from, release and coherence events, keeping the reader's image
distinct from the executor's. This covers normal retrieval only.

TODO: derive the memory-order rules, unaliased single-use slot and
coherent interval traces from the linked runtime. A submitted job
need not terminate. -/

-- Rust: crates/iroha_core/src/fastpq/lane/durable.rs::pub(super) fn recover_next(
-- Rust: crates/iroha_core/src/fastpq/lane/background.rs::pub(super) fn run<T: Send>(
namespace Fastpq.Security.DeployDelivery
open DeployResult (Image ones)
open DeployContext (read64)
open DeployPublication (Coherent Resume)
open DeployRecover (Observation Accepted)
set_option maxHeartbeats 1300000
set_option maxRecDepth 4096

/-- The caller's result buffer is either filled by the direct call,
or by one of the two actual job copy sequences. -/
inductive Returned (value : Image) : Image → Prop
  | direct : Returned value value
  | spin {init actual old ret last older src sync base}
      (history : DeployPublication.Trace (.signal (DeployExecutor.write .cross init value))
        last older)
      (rf : src ∈ last :: older) (resumed : Resume base src sync)
      (coherence : Coherent 48 (src = .exchange) init (DeployExecutor.write .cross init value) actual)
      (read : DeployCross.run actual old sync = some ret) : Returned value ret
  | lock {init actual latch r xs g old}
      (owner : DeployLockPublication.Serialized (.signal (DeployExecutor.write .cold init value))
        latch (DeployLock.Release.raw r) xs)
      (ok : (DeployLock.waitReset latch r (DeployLock.samples latch false xs)).exit = .normal g)
      (coherence : Coherent 56 (DeployLockPublication.Released latch r xs)
        init (DeployExecutor.write .cold init value) actual) :
      Returned value (DeployCold.copyResult old (DeployExecutor.payload .cold actual))

theorem agreement {value dest} (path : Returned value dest) (i : Fin 472) :
    dest i.val = value i.val := by
  cases path with
  | direct => rfl
  | spin history rf resumed coh read =>
    have eq := DeployPublication.visible history rf (DeployPublication.acquired resumed).1 coh i
    exact (DeployCross.returned _ _ _ _ read i).trans (eq.trans (DeployExecutor.returned .cross _ _ i))
  | lock owner ok coh =>
    exact DeployCold.synchronized _ _ value
      (fun j => (DeployLockPublication.visible owner ok coh j).trans
        (DeployExecutor.returned .cold _ _ j)) i

theorem fields {value dest} (path : Returned value dest) :
    read64 dest 0 = read64 value 0 ∧ read64 dest 456 = read64 value 456 := by
  constructor
  all_goals apply DeployRecover.sameWord; intro i; exact agreement path ⟨_,by omega⟩

theorem failure (x : Image) (err : ones x 0 8) : read64 x 0 = 2^64-1 := by
  have h : read64 x 0 = read64 (fun _ => some 255) 0 :=
    DeployRecover.sameWord _ _ _ _ err
  rw [h]
  decide

/-- Once Core has selected block 198 the inner result cannot have
come from a refusal, even if the caller's prior contents were arbitrary. -/
theorem copied (o : Observation) (slot inner final : Image) {pass origin}
    (path : DeployGate.Run pass 355 origin)
    (body : DeployGate.Represents origin final inner)
    (received : Returned ((DeployResult.run slot inner).2 0) o.verified)
    (accepted : Accepted o) :
    DeployGate.Passed pass DeployGate.checks ∧
    (∀ i : Fin 472, o.verified i.val = final i.val) ∧
    read64 final 456 = read64 o.record 16 := by
  have good : ¬ ones ((DeployResult.run slot inner).2 0) 0 8 := by
    intro err
    exact accepted.2.2.1 ((fields received).1.trans (failure _ err))
  obtain ⟨checks,same⟩ := DeployGate.accepted final inner slot path body good
  have agree : ∀ i : Fin 472, o.verified i.val = final i.val :=
    fun i => (agreement received i).trans (same i)
  have len : read64 o.verified 456 = read64 final 456 :=
    DeployRecover.sameWord _ _ _ _ (fun i => agree ⟨456+i.val,by omega⟩)
  exact ⟨checks,agree,len.symm.trans accepted.2.2.2⟩

theorem noAdvance (o : Observation) (slot inner final : Image) {pass origin}
    (path : DeployGate.Run pass 355 origin) (body : DeployGate.Represents origin final inner)
    (received : Returned ((DeployResult.run slot inner).2 0) o.verified)
    (miss : ¬ DeployGate.Passed pass DeployGate.checks) :
    DeployRecover.cursorAfter o = o.cursor :=
  DeployRecover.unchanged o (fun ok => miss (copied o slot inner final path body received ok).1)

#print axioms agreement
#print axioms fields
#print axioms failure
#print axioms copied
#print axioms noAdvance
end Fastpq.Security.DeployDelivery
