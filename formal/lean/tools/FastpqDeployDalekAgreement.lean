import FastpqDeployDalekCaller

/-! Compare the live execution with the status projection. Both paths
agree on the return address, stack, status, preserved registers and
every byte outside the allowed scratch interval. -/
namespace Fastpq.Security.DeployDalekAgreement
open DeployDalekMachine (State)
open DeployDalekCaller (Decoded Arguments Volatile)
open DeployDalekCopy (link tagged)
open DeployDalekCalls (payload tag decompressed)
open DeployDiagnosticFrame (Layout Loaded)
open DeployValidatorStatus (Returned)
open AuthenticatedExecution (Evidence)
open GuardSave (CPU Bank)
open NoritoProof (Bytes)
open WideStack (Stack)
set_option maxRecDepth 24000
set_option maxHeartbeats 600000

variable {s t : State} {a b : CPU} {k : Bytes} {sp slide : Nat} {m : Stack} {r : Bank}

theorem issued (d : Decoded k s t) (nz : tag t ≠ 0) :
    Arguments (s.x 19) (payload (decompressed k))
      (link 51 (DeployDalekCopy.run (tagged t))) := by
  have eq : link 51 (DeployDalekCopy.run (tagged t)) = DeployDalekCaller.copied t :=
    DeployDalekCopy.issue (tagged t)
  rw [eq]
  exact d.present nz

structure Same (sp : Nat) (a b : CPU) : Prop where
  stack : a.sp = b.sp
  address : a.pc = b.pc
  status : a.reg 0 = b.reg 0
  regs : ∀ i, 19 ≤ i → i ≤ 30 → a.reg i = b.reg i
  memory : ∀ i, i < sp+816-2176 ∨ sp+1216 ≤ i → a.mem i = b.mem i

theorem same {x : UInt64} (l : Returned m sp r a x) (h : Returned m sp r b x) : Same sp a b :=
  ⟨l.stack.trans h.stack.symm,l.ret.trans h.ret.symm,l.value.trans h.value.symm,
   fun i lo hi => (l.restored i lo hi).trans (h.restored i lo hi).symm,
   fun i hi => (l.outside i hi).trans (h.outside i hi).symm⟩

def Agrees (k : Bytes) :=
  ∀ x y scratch q m sp slide r, Layout sp slide → Loaded k m sp slide r →
    ∃ a b, DeployDalekCaller.run x y m sp slide r = some a ∧
      DeployDalekProjection.run scratch q m sp slide r = some b ∧ Same sp a b

theorem agrees (w : k.length = 32) : Agrees k := by
  intro x y scratch q m sp slide r l h
  obtain ⟨a,ha,live,_⟩ := DeployDalekCaller.validator x y l w h
  obtain ⟨b,hb,projected,_⟩ := DeployDalekTotal.returned scratch q l w h
  exact ⟨a,b,ha,hb,same live projected⟩

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  live : DeployDalekCaller.Verified raw d
  sites : ∀ slide, DeployDiagnosticBody.Linked slide
  argument : ∀ {k s t}, Decoded k s t → tag t ≠ 0 →
    Arguments (s.x 19) (payload (decompressed k)) (link 51 (DeployDalekCopy.run (tagged t)))
  signed : ∃ a, SignedWire.decode raw = some a ∧ d.tx.witness = .ed25519 a.key ∧ Agrees a.key

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Verified raw d := by
  have live := DeployDalekCaller.verified h
  refine ⟨live,DeployDiagnosticBody.sites,issued,?_⟩
  obtain ⟨_,a,w,_,_,key,_,exec,_⟩ := live.1
  exact ⟨a,w,key,agrees ((DeployDalekExecution.iff_width _).mp exec)⟩

#print axioms issued
#print axioms same
#print axioms agrees
#print axioms verified
end Fastpq.Security.DeployDalekAgreement
