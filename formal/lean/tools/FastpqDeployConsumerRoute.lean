import FastpqDeployConsumerCompare
import FastpqDeployConsumerHandoff
import FastpqDeployConsumerReturn

/-! Follow the PCs produced by the two tests. A rejection returns to the
caller. The third outcome stops at the first constructor instruction. -/
namespace Fastpq.Security.DeployConsumer
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DeployFile (fetch instructions)
open DeployDalekCaller (Volatile)
open DeployStrictExit (selected)
open DeployPhysical (otherwise)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 500000
variable {m t disk : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig msg : Bytes}

open DeployDalekTotal (status)

def resume (slide : Nat) (b : CPU) :=
  if b.pc = pc slide 16 then reject slide b
  else (DeployConsumerIdentity.run slide b).bind fun c =>
    if c.pc = pc slide 574 then reject slide c else DeployConsumerStart.run slide c

def run (m : Stack) (sp slide : Nat) (r : Bank) (v w : Volatile) :=
  (beginCall m sp slide r v w).bind (resume slide)

def Outcome (k sig msg : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) (b : CPU) : Prop :=
  if GuardDecision.proceeds (status k) then
    if sig.take 32 = writeLE 32 1 then Rejected m sp r b 10 (status k)
    else Handoff k sig msg m sp slide r b
  else Rejected m sp r b 5 (status k)

theorem executed (h : Image disk m sp slide) (input : Args k sig msg m sp slide r)
    (v w : Volatile) :
    ∃ b, run m sp slide r v w = some b ∧ Outcome k sig msg m sp slide r b ∧
      Args k sig msg b.mem sp slide r ∧ Image disk b.mem sp slide := by
  obtain ⟨a,e,saved,code,pos⟩ := checked h input v w
  rw [run,e,Option.bind_some,resume]
  cases dec : GuardDecision.proceeds (status k) with
  | false =>
    have at16 : a.pc = pc slide 16 := by rw [dec] at pos;exact pos
    rw [selected at16]
    obtain ⟨b,t,u,rest⟩ := rejected (short:=true) h input saved at16
    rw [code] at u
    exact ⟨b,t,by rw [Outcome,dec];exact u,rest⟩
  | true =>
    have at18 : a.pc = pc slide 18 := by rw [dec] at pos;exact pos
    have skip : a.pc ≠ pc slide 16 := by rw [at18];unfold pc;omega
    obtain ⟨c,f,s,x,p⟩ := compared h input saved at18
    rw [otherwise skip,f,Option.bind_some]
    by_cases eq : sig.take 32 = writeLE 32 1
    · rw [selected eq] at p
      rw [selected p]
      obtain ⟨b,t,u,rest⟩ := rejected (short:=false) h input s p
      rw [x,code] at u
      exact ⟨b,t,by simp only [Outcome,dec,eq,↓reduceIte];exact u,rest⟩
    · rw [otherwise eq] at p
      have enter : c.pc ≠ pc slide 574 := by rw [p];unfold pc;omega
      rw [otherwise enter]
      obtain ⟨b,t,u,rest⟩ := handed h input s p (x.trans code)
      exact ⟨b,t,by simp only [Outcome,dec,eq,↓reduceIte];exact u,rest⟩

#print axioms executed
end Fastpq.Security.DeployConsumer
