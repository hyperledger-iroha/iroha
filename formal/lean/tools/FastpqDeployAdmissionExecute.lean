import FastpqDeployAdmissionAdvance
import FastpqDeployAdmissionPlacement

/-! The dispatcher decides where to stop from its fetched branches.
A malformed key stops at 164 and an identity R at 872. The linked
verifier also returns to the failure arm for invalid scalar or equation.
The successful arm starts at 877. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU)
open WideStack (Stack)
open DeployMach (fileSize)
open DeployConsumer (Image Allowed)
open DeployService (Locations Space)
open SignatureInput (Point verifyEd decodePoint)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
set_option maxHeartbeats 1800000
set_option maxRecDepth 32000
noncomputable section

def execute (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (a : CPU) : Option CPU := do
  let b ← screen s u a
  if b.pc = pc s 315 then
    let c ← construct s b u.slots u.scratch u.regs
    let d ← pack s c
    let t ← DeployConsumer.send s d
    let out ← DeployCaller.project s t u cache reg prior
    decideReturn s out
  else pure b

structure Evaluation (disk : Stack) (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (k sig : Bytes) (msg : Hash) (a z : CPU) : Prop where
  execution : execute s cache u reg prior a = some z
  verdict : z.pc = pc s 877 ↔ verifyEd k msg sig = true
  refusal : ¬Allowed k sig → z.pc = pc s 164 ∨ z.pc = pc s 872
  proceed : Allowed k sig → ∃ b q t out, screen s u a = some b ∧
    Screened disk s cache a b k sig msg ∧ decodePoint k = some q ∧
    Path disk s cache u reg prior k sig msg q b t out z

variable {disk : Stack} {s cache p : Nat} {a : CPU} {kp sigp : UInt64}
  {k sig : Bytes} {msg : Hash}

theorem evaluated (ok : check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = pc s 0) (args : Incoming s cache a kp sigp k sig msg)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ z, Evaluation disk s cache u reg prior k sig msg a z := by
  obtain ⟨b,screenedOK,r⟩ := screened ok l img ready pos args u
  by_cases allo : Allowed k sig
  · obtain ⟨q,pt⟩ := allo.1
    have yes := (enters r).mpr allo
    obtain ⟨t,out,z,c,d,make,built,copy,packed,ran⟩ :=
      path ok l r.image r.ready r.buffers yes pt allo.2 u reg prior
    refine ⟨z,?_,?_,fun no => (no allo).elim,
      fun _ => ⟨b,q,t,out,screenedOK,r,pt,c,d,make,built,copy,packed,ran⟩⟩
    · simp only [execute,screenedOK,Option.bind_eq_bind,Option.bind_some,yes,
        ↓reduceIte,make,copy,ran.call,ran.run,ran.resume]
    · rw [ran.branch]
      cases verifyEd k msg sig <;> simp [pc]
  · have stop : b.pc = pc s 164 ∨ b.pc = pc s 872 := by
      have ne := mt (enters r).mp allo
      rw [r.position] at ne ⊢
      split
      · split
        · exact Or.inr rfl
        · rename_i present nonid
          exact (ne (by rw [DeployStrictExit.selected present,DeployPhysical.otherwise nonid])).elim
      · exact Or.inl rfl
    have ne := mt (enters r).mp allo
    refine ⟨b,?_,?_,fun _ => stop,fun go => (allo go).elim⟩
    · simp only [execute,screenedOK,Option.bind_eq_bind,Option.bind_some,ne,↓reduceIte]
      rfl
    · constructor
      · intro eq
        unfold pc at stop eq
        omega
      · intro yes
        obtain ⟨q,pt,_,nz,_⟩ := SignatureInput.terms.mp yes
        exact (allo ⟨⟨q,pt⟩,nz⟩).elim

/-- A loaded memory and compatible descriptors exist for every
well-sized triple. This construction witnesses the entry conditions
without attributing the allocation to Rust. -/
def Realizable (k sig : Bytes) (msg : Hash) : Prop :=
  ∀ disk, check fileSize disk = true → ∀ s cache, Locations s cache →
    ∀ p, Space p s cache → ∀ initial fallback, ∃ (m : Stack) (a : CPU) (kp sp : UInt64),
      DeployVerify.load fileSize disk s initial (DeployService.resolver s cache fallback) = some m ∧
      (∀ i, i < p ∨ p+256 ≤ i → a.mem i = m i) ∧ Image disk a.mem (a.sp-528-1216) s ∧
      Ready disk a.mem s cache ∧ a.pc = pc s 0 ∧ Incoming s cache a kp sp k sig msg ∧
      ∀ u reg prior, ∃ z, Evaluation disk s cache u reg prior k sig msg a z

theorem realizable (kw : k.length = 32) (sw : sig.length = 64) (msg : Hash) :
    Realizable k sig msg := by
  intro disk ok s cache l p gap initial fallback
  obtain ⟨m,a,kp,sp,load,kept,img,ready,pos,args⟩ := placed ok l gap initial fallback kw sw msg
  exact ⟨m,a,kp,sp,load,kept,img,ready,pos,args,evaluated ok l img ready pos args⟩

#print axioms evaluated
#print axioms realizable
end
end Fastpq.Security.DeployAdmission
