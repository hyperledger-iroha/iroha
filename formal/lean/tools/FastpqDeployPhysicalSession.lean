import FastpqDeployPhysicalValidator

/-! Extend both registered experiments to the fetched validator caller
and its physical stack. The existing file checker and placement contract
are unchanged. -/
namespace Fastpq.Security.DeployPhysical
open WideStack (Stack get put)
open GuardSave (Bank CPU set)
open GuardBuffer (Keeps)
open NoritoProof (Bytes)
open DeployMapped (Placement Argument)
open DeployFile (Ready fetch)
open DeployDalekMachine (State)
open DeployDalekCaller (Volatile overlay)
open DeployDalekCalls (top tag payload)
open DeployDiagnosticBody (pc Exit imm done)
open DeployWords (validate validateEntry)
set_option maxRecDepth 18000
set_option maxHeartbeats 450000

variable {disk m : Stack} {sp slide : Nat} {a b c : CPU} {s : State} {k : Bytes}

open DeployFile (Source load check)
open DeployMach (fileSize)
open DeployValidatorStatus (Returned)
open AuthenticatedExecution (Evidence)
variable {r : Bank}

def Decision (k : Bytes) (disk m : Stack) (sp slide : Nat) (r : Bank) (x : UInt64) :=
  ∀ v w : Volatile, ∃ u, run v w m sp slide r = some u ∧
    Returned m sp r u x ∧ Argument k u.mem sp r ∧ Ready disk slide u.mem ∧
    (∀ i, slide+0x100000000 ≤ i → i < slide+0x118d08000 → u.mem i = m i) ∧
    (GuardDecision.proceeds (u.reg 0) = true ↔ ∃ point, SignatureInput.decodePoint k = some point)

theorem decision (h : Image disk sp slide m) (arg : Argument k m sp r) :
    Decision k disk m sp slide r (DeployDalekTotal.status k) := by
  intro v w
  obtain ⟨u,e,ret⟩ := validator h arg v w
  have key := ((DeployMapped.loaded h.loaded.literals arg).kept h.layout.layout ret.outside).1
  have same (i : Nat) (lo : slide+0x100000000 ≤ i) (hi : i < slide+0x118d08000) :=
    ret.outside i (by have := h.layout.apart;omega)
  refine ⟨u,e,ret,⟨arg.fits,arg.apart,key⟩,
    (h.loaded.imageBytes.afterReturn same).ready h.file h.layout,same,?_⟩
  rw [ret.value]
  exact DeployDalekTotal.decision k arg.width

def VerifiedKey (k : Bytes) (x : UInt64) (disk : Stack) :=
  ∀ sp slide, Placement sp slide → ∀ m resolve,
    ∃ t, load fileSize disk slide m resolve = some t ∧
      (∀ r, Argument k t sp r → Decision k disk t sp slide r x) ∧
      ∀ r, Source sp slide r → Decision k disk (put t (r 0).toNat k) sp slide r x

theorem verifiedKey (ok : check fileSize disk = true) (width : k.length = 32) :
    VerifiedKey k (DeployDalekTotal.status k) disk := by
  intro sp slide p m resolve
  have fileOk := (DeployFile.observed ok).2.1
  obtain ⟨t,e,txt⟩ := DeployFile.mapped fileOk slide m resolve
  refine ⟨t,by simp only [load,ok,↓reduceIte,e],
    fun _ a => decision ⟨fileOk,p,txt.ready fileOk p⟩ a,fun _ source => ?_⟩
  obtain ⟨text,arg⟩ := DeployFile.stage txt source width
  exact decision ⟨fileOk,p,text.ready fileOk p⟩ arg

structure Session (raw : Bytes) (d : Evidence) : Prop where
  control : DeployFlowBound.Session raw d
  arbitrary : ∀ disk (key : Bytes), check fileSize disk = true → key.length = 32 →
    VerifiedKey key (DeployDalekTotal.status key) disk
  transfer : ∃ a, SignedWire.decode raw = some a ∧ d.tx.payloadBytes = a.payload ∧
    d.tx.signature = a.signature ∧ d.tx.witness = .ed25519 a.key ∧
    PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧
    ∀ disk, check fileSize disk = true → VerifiedKey a.key 0xffffffffffffffff disk

theorem session {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Session raw d := by
  obtain ⟨_,a,wire,b,sig,key,authority,exec,code,_⟩ := DeployDalekWorkspace.verified h
  refine ⟨DeployFlowBound.session h,fun _ _ ok len => verifiedKey ok len,
    a,wire,b,sig,key,authority,fun _ ok => ?_⟩
  rw [← code]
  exact verifiedKey ok ((DeployDalekExecution.iff_width _).mp exec)

#print axioms decision
#print axioms verifiedKey
#print axioms session
end Fastpq.Security.DeployPhysical
