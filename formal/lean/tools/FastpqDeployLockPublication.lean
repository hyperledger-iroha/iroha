import FastpqDeployLock
import FastpqDeployPublication

/-! A caller outside Rayon can wait and reacquire its mutex arbitrarily
many times. For one use of its initially clear latch, a critical section
between consecutive observations can belong to the submitted job or
leave the flag untouched. The interval that enabled retrieval must
include the executor's native unlock. The order and coherence rules
are shared with the cross-registry proof.

TODO: prove the interval decomposition for actual mutex and condvar
operations, including guard lifetimes, reuse of the TLS slot and the
platform's unlock to reacquisition ordering. Notification failure and
poisoned observations have separate traces in DeployLock. -/

-- Rust: crates/iroha_core/src/fastpq/lane/background.rs::pub(super) fn run<T: Send>(
-- Rayon Core 1.13.0 src/latch.rs::LockLatch::wait_and_reset
namespace Fastpq.Security.DeployLockPublication

open DeployLock (Event Guard Interval Release samples waitReset)
open DeployResult (Image)
open DeployExecutor (Action)
open DeployPublication (Coherent)
set_option maxHeartbeats 800000
set_option maxRecDepth 4096

/-- Other actions may not assign true to this flag. A setter returning
normally must run on this latch, under the same native mutex. -/
def IntervalOf (act : Action) (latch raw : Nat) (x : Interval) : Prop :=
  Event.store (latch+9) true ∉ x.before ∨
  ∃ (slot : Image) (reply : DeployLock.Reply) (failed second : Bool) (r : Release) (g : Guard),
    act = .signal slot ∧ r.raw = raw ∧ g.mutex = latch ∧
    (DeployLock.set latch reply failed second r).exit = .normal g ∧
    x.before = (DeployLock.set latch reply failed second r).events

def Serialized (act : Action) (latch raw : Nat) (xs : List Interval) : Prop :=
  ∀ x ∈ xs, IntervalOf act latch raw x

/-- The native unlock occurs in the interval immediately preceding
the successful read. The unused tail cannot supply the event. -/
def Released (latch : Nat) (r : Release) (xs : List Interval) : Prop :=
  ∃ prior x tail, xs = prior ++ x :: tail ∧
    Event.unlock r.raw ∈ x.before ∧
    (waitReset latch r (samples latch false xs)).unused = samples latch true tail

theorem unlocked {act latch raw x}
    (owner : IntervalOf act latch raw x) (stored : Event.store (latch+9) true ∈ x.before) :
    (∃ slot, act = .signal slot) ∧
    ∃ earlier, x.before = earlier ++ [.loadNative latch,.unlock raw] := by
  rcases owner with untouched | ⟨slot,reply,failed,second,r,g,sig,addr,mutex,ok,eq⟩
  · contradiction
  obtain ⟨rfl,old,rfl⟩ := (DeployLock.setNormal _ _ _ _ _ _).mp ok
  rw [DeployLock.setter] at eq
  subst raw latch
  exact ⟨⟨slot,sig⟩,_,eq⟩

theorem acquired {act latch r xs g}
    (owner : Serialized act latch (Release.raw r) xs)
    (ok : (waitReset latch r (samples latch false xs)).exit = .normal g) :
    (∃ slot, act = .signal slot) ∧ Released latch r xs := by
  obtain ⟨prior,x,tail,split,stored,_,unused⟩ := DeployLock.signalled latch r xs g ok
  have member : x ∈ xs := by rw [split]; simp
  obtain ⟨writer,earlier,events⟩ := unlocked (owner x member) stored
  exact ⟨writer,prior,x,tail,split,by rw [events]; simp,unused⟩

theorem cleanup {slot latch r xs g}
    (owner : Serialized (.cleanup slot) latch (Release.raw r) xs) :
    (waitReset latch r (samples latch false xs)).exit ≠ .normal g := by
  intro ok
  obtain ⟨_,impossible⟩ := (acquired owner ok).1
  contradiction

theorem visible {init final actual latch r xs g}
    (owner : Serialized (.signal final) latch (Release.raw r) xs)
    (ok : (waitReset latch r (samples latch false xs)).exit = .normal g)
    (mem : Coherent 56 (Released latch r xs) init final actual) (i : Fin 472) :
    actual (56+i.val) = final (56+i.val) :=
  DeployPublication.latest mem i
    (.trans (.published i) (.trans (.synchronizes (acquired owner ok).2) (.retrieved i)))

/-- A real normal verifier image cannot enter the empty or panic
branches. The job is read at +56, eight bytes beyond the latch address. -/
theorem result (m : DeployPool.Load) (a : DeployPool.Inputs)
    (out worker dst latch : Nat) (init slot inner actual old : Image)
    (verify : DeployPool.Inputs → Option Image) (cleanupPair : Option Image)
    (live : a.data ≠ 0) (present : worker ≠ 0)
    (normal : verify {a with expected := dst} = some ((DeployResult.run slot inner).2 0))
    (defined : DeployResult.defined inner) {r xs g}
    (owner : Serialized (DeployExecutor.execute .cold (DeployWorker.enter m a out).fields
      worker dst init verify cleanupPair true) latch (Release.raw r) xs)
    (ok : (waitReset latch r (samples latch false xs)).exit = .normal g)
    (mem : Coherent 56 (Released latch r xs) init
      (DeployExecutor.write .cold init ((DeployResult.run slot inner).2 0)) actual) :
    let p := DeployExecutor.payload .cold actual
    ∃ w ret, DeployCross.littleEndian (fun i => p i.val) = some w ∧
      (∀ data vt, DeployCold.finish old (.completed p w.toNat data vt) = .returned ret) ∧
      ∀ i : Fin 472, ret i.val = (DeployResult.run slot inner).2 0 i.val := by
  intro p
  rw [DeployExecutor.resultPath .cold m a out worker dst init _ verify cleanupPair
    live present normal] at owner
  let value := (DeployResult.run slot inner).2 0
  have seen : ∀ i : Fin 472, actual (56+i.val) = value i.val :=
    fun i => (visible owner ok mem i).trans (DeployExecutor.returned .cold init _ i)
  obtain ⟨w,header,legal⟩ := DeployHandoff.valid value
    ((DeployResult.preserved slot inner).2.2.mpr defined)
  refine ⟨w,DeployCold.copyResult old p,?_,?_,DeployCold.synchronized old actual value seen⟩
  · have bytes : (fun i : Fin 8 => p i.val) = fun i : Fin 8 => value i.val := by
      funext i
      exact seen ⟨i.val,by omega⟩
    rw [bytes,header]
  · intro data vt
    simp only [DeployCold.finish,DeployCold.legal _ legal]

/-- One successful setter followed by the initial successful lock. -/
theorem immediate (slot : Image) (latch : Nat) (r : Release) :
    ∃ xs g, Serialized (.signal slot) latch r.raw xs ∧
      (waitReset latch r (samples latch false xs)).exit = .normal g := by
  let g : Guard := ⟨latch,true⟩
  let x : Interval := ⟨(DeployLock.set latch (.ok g false) false false r).events,true⟩
  refine ⟨[x],g,?_,?_⟩
  · intro y mem
    have eq := List.mem_singleton.mp mem
    subst y
    exact .inr ⟨slot,.ok g false,false,false,r,g,rfl,rfl,rfl,rfl,rfl⟩
  · apply (DeployLock.normal _ _ _ _).mpr
    refine ⟨[],[],?_⟩
    simp [samples,x,DeployLock.layout,g,DeployLock.setter,DeployLock.evolve,
      DeployLock.poisonCheck,DeployLock.misses]

#print axioms unlocked
#print axioms acquired
#print axioms cleanup
#print axioms visible
#print axioms result
#print axioms immediate
end Fastpq.Security.DeployLockPublication
