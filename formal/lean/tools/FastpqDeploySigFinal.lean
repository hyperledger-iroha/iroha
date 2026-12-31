import FastpqDeployUpdateAgreement

/-! The last two imports and the caller's context publication retain
the saved scalar and both key coordinates, even when the input stack
and the scratch stack disagree. -/
namespace Fastpq.Security.DeploySig
open IteratorMapping (Process)
open WideStack (Stack get sp)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open ImportBinder (Bank)
open DeployService (Source Resident)
open DeployBind (Schedule imports)
open DeployCaller (Call posted after publish store localStore localPublish postedAt readBytes)
open PlatformProcess (bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 750000

variable {s cache : Nat} {a : Caller} {disk b d stack : Stack} {sig k msg : Bytes}
    {m out : Process}

private theorem splitSig (d : Stack) (p n l : Nat) :
    get d p (n+l) = get d p n ++ get d (p+n) l := by
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

theorem suffix (borrow : ChallengeInputs.Borrow a b sig k msg) :
    get b ((a.reg 1).toNat+32) 32 = sig.drop 32 := by
  have eq := splitSig b (a.reg 1).toNat 32 32
  have width : (get b (a.reg 1).toNat 32).length = 32 := by simp [WideStack.get]
  rw [← borrow.signature,eq,List.drop_left' width]

private theorem retained (a : Caller) (t : Call) (d : Stack) :
    get (after a t d) (sp a) 32 = get d (sp a) 32 := by
  have same : get (after a t d) (sp a) 32 = get (publish a t d) (sp a) 32 := by
    unfold after PlatformSequence.finish ImportMemory.copy ImportMemory.zero
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    rw [ImportMemory.outside _ _ _ _ _ (.inl (by omega)),
        ImportMemory.outside _ _ _ _ _ (.inl (by omega))]
    have sep : sp a+i ≠ sp a+368+96 := by omega
    simp only [PlatformSequence.tag,sep,↓reduceIte]
  rw [same]
  unfold publish store
  repeat rw [AffineFrame.apart _ _ _ _ _ (.inl (by omega))]

theorem finished (src : Source disk b a s cache) (borrow : ChallengeInputs.Borrow a b sig k msg)
    (sched : Schedule stack (sig.take 32) k msg s) (reg : Nat → Bank)
    (frame : DeployUpdate.Frame a s cache b m d (sig.take 32 ++ k ++ msg)) (t : Call)
    (live : Resident a s cache b out (after a t d))
    (calls : DeployCaller.batch s (posted a m t 128)
      ((imports.zip (PlatformTrace.jobs a reg)).drop 5) = some out) :
    Key a b out ∧ get (bytes out) (sp a) 32 = sig.drop 32 := by
  have keep := (frame.key.changed (localPublish a t)).changed (localStore a 464 [128] (by decide))
  have key := DeploySpill.batchKey src (postedAt src.clear frame.live t) sched
    (PlatformBorrow.regions borrow) (reg:=reg) (fun _ hx => List.mem_of_mem_drop hx) calls keep
  have eq := readBytes live 0 32 (by decide)
  rw [Nat.add_zero,retained,frame.scalar] at eq
  exact ⟨key,eq.trans (suffix borrow)⟩

#print axioms suffix
#print axioms finished
end Fastpq.Security.DeploySig
