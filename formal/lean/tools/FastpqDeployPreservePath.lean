import FastpqDeployPreserveExit

/-! The 96 bytes saved on entry are above every write by the constructor,
the 39 vector operations and the verifier's projected stack. -/
namespace Fastpq.Security.DeployPreserve
open DeployAdmission
open GuardSave (CPU)
open WideStack (Stack)
open DeployMach (fileSize)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployConsumerFrame (Intact)
open SignatureInput (Point verifyEd)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
set_option maxHeartbeats 1700000
set_option maxRecDepth 29000
noncomputable section
variable {disk : Stack} {s cache : Nat} {a b t out z : CPU}
  {k sig : Bytes} {msg : Hash} {q : Point}
  {u : Work} {reg : Nat → ImportBinder.Bank} {prior : Process}

theorem vector_above (img : Image disk a.mem (a.sp-1216) s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 824) (buf : Buffers s cache a k sig msg) (move : pack s a = some b)
    (i : Nat) (hi : a.sp+390 ≤ i) : b.mem i = a.mem i := by
  have room := img.layout.room
  have temp : (a.reg 26).toNat = a.sp+123 := by
    rw [buf.x26]
    exact Nat.mod_eq_of_lt (by omega : a.sp+123 < 2^64)
  have good : a.sp+288 ≤ 2^64 ∧ (a.reg 23).toNat+32 ≤ 2^64 ∧ a.sp+123+267 ≤ 2^64 :=
    ⟨by omega,buf.keyFits,by omega⟩
  unfold pack at move
  dsimp only at move
  rw [temp,DeployStrictExit.selected good,pos,block img ok 824 39 (by decide),Option.bind_some,
    vector_sites,Option.map_some] at move
  rw [← Option.some.inj move]
  exact vector_frame _ _ _ _ i (Or.inr hi)

structure PathEffect (disk : Stack) (s : Nat) (a t out z : CPU) : Prop where
  image : Image disk z.mem (a.sp-1216) s
  stack : z.sp = a.sp
  kept : ∀ i, a.sp+390 ≤ i → z.mem i = a.mem i
  before : t.reg 27 = a.reg 27
  after : z.reg 8 = out.reg 27

theorem effect (ok : check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-1216) s) (ready : Ready disk a.mem s cache)
    (buf : Buffers s cache a k sig msg)
    (path : Path disk s cache u reg prior k sig msg q a t out z) :
    PathEffect disk s a t out z := by
  obtain ⟨b,c,_,built,move,copy,ran⟩ := path
  have ab : Preserved a b := fun i hi => built.outside i (by omega)
  have bb := kept buf built.stack (fun i lo hi => built.regs i (by omega) (by omega)) ab
  have ib : Image disk b.mem (b.sp-1216) s := by
    rw [built.stack]
    exact (preserved ok l ready buf.frame ab).2 img
  have eq := Option.some.inj (ran.call.symm.trans (sent copy.image ok copy.position))
  have tm : t.mem = c.mem := by rw [eq]; rfl
  have ts : t.sp = c.sp := by rw [eq]; rfl
  have stk := ts.trans (copy.stack.trans built.stack)
  have it : Image disk t.mem (t.sp-1216) s := by rw [ts,tm,copy.stack]; exact copy.image
  have io : Image disk out.mem (t.sp-1216) s := by
    apply it.kept
    intro i sep
    have := buf.frame.deep
    exact ran.returned.intact i (by omega)
  have d := Option.some.inj (ran.resume.symm.trans (decided_eq io ok ran.back))
  have mz : z.mem = out.mem := by rw [d]; rfl
  have sz : z.sp = out.sp := by rw [d]; rfl
  refine ⟨?_,sz.trans (ran.returned.stack.trans stk),?_,ran.saved.trans
    ((congrFun copy.regs 27).trans (built.regs 27 (by decide) (by decide))),
    ran.pointer.trans ran.returned.x27.symm⟩
  · rw [mz,← stk]; exact io
  · intro i hi
    have bs := built.stack
    rw [mz,ran.returned.intact i (by omega),tm,vector_above ib ok built.position bb move i
      (by omega),built.outside i (by omega)]

#print axioms vector_above
#print axioms effect
end
end Fastpq.Security.DeployPreserve
