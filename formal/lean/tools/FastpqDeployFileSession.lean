import FastpqDeployFileDriver
import FastpqDeployFileCalls

/-! Execute both diagnostic paths by fetching the nested routines in
the loaded image. Keep the starting image as the instruction source
throughout the call. The caller's stack writes use its own byte memory. -/
namespace Fastpq.Security.DeployFile
open WideStack (Stack put)
open DeployDalekCaller (Volatile)
open DeployValidatorStatus (Returned)
open DeployMapped (Placement Argument)
open DeployMach (fileSize)
open GuardSave (Bank)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 16000
set_option maxHeartbeats 600000

def runLoaded (m : Stack) (slide : Nat) :=
  DeployFileDriver.run (DeployFileCalls.unpack m slide) (DeployFileCalls.inspect m slide)

variable {disk m : Stack} {slide sp : Nat} {k : Bytes} {x : UInt64} {r : Bank}

theorem Ready.driver (h : Ready disk slide m) : runLoaded m slide = DeployDalekCaller.run :=
  DeployFileDriver.same (DeployFileCalls.unpack_eq h.blocks) (DeployFileCalls.inspect_eq h.blocks)

def Decision (k : Bytes) (disk m : Stack) (sp slide : Nat) (r : Bank) (x : UInt64) :=
  ∀ v z : Volatile, ∃ u, runLoaded m slide v z m sp slide r = some u ∧
    Returned m sp r u x ∧ Argument k u.mem sp r ∧ Ready disk slide u.mem ∧
    (∀ i, slide+0x100000000 ≤ i → i < slide+0x118d08000 → u.mem i = m i) ∧
    (GuardDecision.proceeds (u.reg 0) = true ↔ ∃ point, SignatureInput.decodePoint k = some point)

theorem Ready.decision (h : Ready disk slide m) (q : Outcome k disk m sp slide r x) :
    Decision k disk m sp slide r x := by
  unfold Decision
  rw [h.driver]
  exact q

def CheckKey (k : Bytes) (x : UInt64) (disk : Stack) :=
  ∀ sp slide, Placement sp slide → ∀ m resolve,
    ∃ t, load fileSize disk slide m resolve = some t ∧
      (∀ r, Argument k t sp r → Decision k disk t sp slide r x) ∧
      ∀ r, Source sp slide r → Decision k disk (put t (r 0).toNat k) sp slide r x

theorem AtKey.checkKey (h : AtKey k x disk) : CheckKey k x disk := by
  intro sp slide p m resolve
  obtain ⟨t,ok,img,original,copied⟩ := h sp slide p m resolve
  refine ⟨t,ok,fun r a => img.decision (original r a),?_⟩
  intro r s
  exact (copied r s).1.decision (copied r s).2

structure Session (raw : Bytes) (d : Evidence) : Prop extends Entry raw d where
  allKeys : ∀ disk (key : Bytes), check fileSize disk = true → key.length = 32 →
    CheckKey key (DeployDalekTotal.status key) disk
  exactKey : ∃ a, SignedWire.decode raw = some a ∧ d.tx.payloadBytes = a.payload ∧
    d.tx.signature = a.signature ∧ d.tx.witness = .ed25519 a.key ∧
    PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧
    ∀ disk, check fileSize disk = true → CheckKey a.key 0xffffffffffffffff disk

theorem session {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Session raw d := by
  have e := entry h
  obtain ⟨a,w,b,sig,key,authority,ok⟩ := e.signed
  exact ⟨e,fun _ _ good len => (e.every _ _ good len).checkKey,
    a,w,b,sig,key,authority,fun disk test => (ok disk test).checkKey⟩

#print axioms Ready.driver
#print axioms Ready.decision
#print axioms AtKey.checkKey
#print axioms session
end Fastpq.Security.DeployFile
