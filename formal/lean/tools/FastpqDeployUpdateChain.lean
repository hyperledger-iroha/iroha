import FastpqDeployUpdateInvoke

/-! Chain the callee returns through the deployed verifier. The second
and third calls use the SP and X19–X22 restored by the preceding RET.
The final link identifies the context move at verifier word 82. -/
namespace Fastpq.Security.DeployUpdate
open IteratorMapping (Process)
open ContextUpdate (Saved)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open WideStack (Stack sp)
open ImportBinder (Bank)
open DeployArgs (Args Op saves blocks expected)
open DeployBind (Schedule imports)
open DeployService (Source)
open DeployPadReturn (Space)
set_option maxRecDepth 28000
set_option maxHeartbeats 1200000
noncomputable section

def chain (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank) (v : Bank)
    (code : Code) : Option State := do
  let r ← bank a s (DeploySpill.bank v) code.before
  let x ← invoke a s reg 0 ⟨m,sp a,r⟩ code.calls
  let y ← invoke a s reg 1 x (code.calls.drop 4)
  invoke a s reg 3 y (code.calls.drop 8)

variable {a : Caller} {s cache height : Nat} {m : Process} {disk b d stack : Stack}
    {sig k msg : Bytes}

private theorem combine (reg : Nat → Bank) (v : Bank) {t u last : Process}
    (first : invoke a s reg 0 ⟨m,sp a,startBank a s (DeploySpill.bank v)⟩ blocks =
      some ⟨t,sp a,{startBank a s (DeploySpill.bank v) with x30 := (expected a s).first.link}⟩)
    (second : invoke a s reg 1 ⟨t,sp a,{startBank a s (DeploySpill.bank v) with x30 := (expected a s).first.link}⟩
      (blocks.drop 4) = some ⟨u,sp a,{startBank a s (DeploySpill.bank v) with x30 := (expected a s).second.link}⟩)
    (third : invoke a s reg 3 ⟨u,sp a,{startBank a s (DeploySpill.bank v) with x30 := (expected a s).second.link}⟩
      (blocks.drop 8) = some ⟨last,sp a,{startBank a s (DeploySpill.bank v) with x30 := (expected a s).third.link}⟩) :
    chain s a m reg v ⟨saves,blocks⟩ =
      some ⟨last,sp a,{startBank a s (DeploySpill.bank v) with x30 := s+DeployReloc.entry+4*82}⟩ := by
  unfold chain
  refine bindSome (bank_eq a s (DeploySpill.bank v)) ?_
  refine bindSome first ?_
  refine bindSome second ?_
  exact third

theorem through (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (space : Space a s cache) (borrow : ChallengeInputs.Borrow a b sig k msg)
    (h : Frame a s cache b m d []) (sched : Schedule stack (sig.take 32) k msg s)
    (reg : Nat → Bank) (v : Bank)
    (plan : DeployArgs.run a s saves blocks = some (expected a s)) :
    ∃ last final, chain s a m reg v ⟨saves,blocks⟩ =
      some ⟨last,sp a,{startBank a s (DeploySpill.bank v) with x30 := s+DeployReloc.entry+4*82}⟩ ∧
      Frame a s cache b last final (sig.take 32 ++ k ++ msg) := by
  have fit := img.layout.fits
  have exactWord (lr : Nat) (bound : lr < 2^64) :
      DeploySpill.normalize {startBank a s (DeploySpill.bank v) with x30 := lr} =
        {startBank a s (DeploySpill.bank v) with x30 := lr} := by
    rw [DeploySpill.restored a s _ bound,DeploySpill.bank_idem]
  have firstLink : (expected a s).first.link < 2^64 := by
    change s+0x118d08000 ≤ 2^64 at fit
    change s+DeployReloc.entry+4*74 < 2^64
    unfold DeployReloc.entry
    omega
  have secondLink : (expected a s).second.link < 2^64 := by
    change s+0x118d08000 ≤ 2^64 at fit
    change s+DeployReloc.entry+4*78 < 2^64
    unfold DeployReloc.entry
    omega
  have thirdLink : (expected a s).third.link < 2^64 := by
    change s+0x118d08000 ≤ 2^64 at fit
    change s+DeployReloc.entry+4*82 < 2^64
    unfold DeployReloc.entry
    omega
  have hr : (sig.take 32).length = 32 := by rw [← borrow.signature]; simp [WideStack.get]
  have hk : k.length = 32 := by rw [← borrow.encoded]; simp [WideStack.get]
  have both : (sig.take 32 ++ k).length = 64 := by simp [hr,hk]
  have eq := issued (DeploySpill.bank v) plan
  have req := groups a reg s borrow.length
  have args := inputs borrow
  obtain ⟨t,d1,first,live1⟩ := invoked src img space h sched borrow eq.1 rfl rfl rfl
    args.1 (.inl rfl) req.1 (fun _ hx => List.mem_of_mem_take hx) (effect a reg d).1
  rw [List.nil_append] at live1
  have q2 : requests a reg (expected a s).second 1 (emitted (sig.take 32).length) =
      some (((imports.zip (PlatformTrace.jobs a reg)).drop 1).take 2) := by
    rw [hr]; exact req.2.1
  have e2 := (effect a reg d1).2.1
  obtain ⟨u,d2,second,live2⟩ := invoked src img space live1 sched borrow eq.2.1 rfl rfl rfl
    args.2.1 (.inr (.inl hr)) q2 (fun _ hx => List.mem_of_mem_drop (List.mem_of_mem_take hx))
      (by rw [hr]; exact e2)
  have q3 : requests a reg (expected a s).third 3 (emitted (sig.take 32 ++ k).length) =
      some (((imports.zip (PlatformTrace.jobs a reg)).drop 3).take 2) := by
    rw [both]; exact req.2.2
  have e3 := (effect a reg d2).2.2
  obtain ⟨last,final,third,live3⟩ := invoked src img space live2 sched borrow eq.2.2 rfl rfl
    borrow.length args.2.2 (.inr (.inr both)) q3
    (fun _ hx => List.mem_of_mem_drop (List.mem_of_mem_take hx)) (by rw [both]; exact e3)
  rw [exactWord _ firstLink] at first
  have later (old lr : Nat) (bound : lr < 2^64) :
      DeploySpill.normalize {{startBank a s (DeploySpill.bank v) with x30 := old} with x30 := lr} =
        {startBank a s (DeploySpill.bank v) with x30 := lr} := exactWord lr bound
  rw [later _ _ secondLink] at second
  rw [later _ _ thirdLink] at third
  exact ⟨last,final,combine reg v first second third,live3⟩

#print axioms through
end
end Fastpq.Security.DeployUpdate
