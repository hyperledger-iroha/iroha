import FastpqDeployVerifyImage

/-! The normalized fetches and the linked arithmetic model agree on
both function bodies. Run the projection only after checking the entry
and the normalized streams. The model still owns the imported routines. -/
namespace Fastpq.Security.DeployVerify
open DeployMach (fileSize)
open IteratorMapping (Completion Process)
open WideStack (Stack)
open GuardSave (CPU)
open DeployConsumer (Image)
set_option maxRecDepth 32000
set_option maxHeartbeats 1200000

variable {disk m : Stack} {sp slide : Nat}

def linked (proc : Process) (slide : Nat) : Option (List Nat × List Nat) := do
  let code ← ContextLink.words proc (slide+ScalarLink.entry) 5822
  let update ← ContextLink.words proc (slide+ChallengeLink.update) 93
  return (code,update)

def connect (proc : Process) (slide : Nat) (b : CPU) : Bool :=
  b.pc == slide+DeployReloc.entry &&
  (recover b.mem slide b.pc).any fun ws => linked proc slide == some ws

structure Connection (proc : Process) (slide : Nat) (b : CPU) : Prop where
  valid : ScalarLink.Valid slide
  resolved : DeployReloc.Resolved slide
  count : (literals.map (·.2.length)).sum = 864
  matchCode : recover b.mem slide b.pc = some (GroupLink.body,ContextUpdate.text)
  reference : linked proc slide = some (GroupLink.body,ContextUpdate.text)
  checked : connect proc slide b = true

theorem connected {b : CPU} (h : Image disk b.mem sp slide) (ok : check fileSize disk = true)
    (pc : b.pc = slide+DeployConsumer.verifier)
    (other : Completion) (initial : Process) :
    let proc := GroupLink.load other initial slide
    GroupLink.Mapped proc slide ∧ Connection proc slide b := by
  let proc := GroupLink.load other initial slide
  have valid : ScalarLink.Valid slide := by
    refine ⟨h.layout.page,?_⟩
    have := h.layout.fits
    unfold ScalarLink.base ScalarLink.span;omega
  have mapped := GroupLink.mapped other initial valid
  obtain ⟨read,reloc,count⟩ := recovered h ok
  change b.pc = slide+DeployReloc.entry at pc
  rw [← pc] at read
  have eq : linked proc slide = some (GroupLink.body,ContextUpdate.text) := by
    have p : GroupLink.Mapped proc slide := mapped
    simp only [linked,GroupLink.complete p valid,
      ContextLink.update_code (ImportLink.context p.1) valid,bind,Option.bind_some]
    rfl
  refine ⟨mapped,valid,reloc,count,read,eq,?_⟩
  rw [connect,read,Option.any_some,eq,pc,beq_self_eq_true,beq_self_eq_true]
  rfl

#print axioms connected
end Fastpq.Security.DeployVerify
