import FastpqDeployAdmissionCode

/-! The Ed25519 arm clears the destination at SP+192 and spills
two register pairs. The 488-word projection exposes status and
coordinates with arbitrary scratch. The two reloads, branch past the
arithmetic helpers and CBZ use the restored frame and the current image. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open ReturnSave (store load scratch)
open DeployConsumer (Image encoding)
open DeployMach (fileSize)
open DeployFile (instructions fetch)
open SignatureInput (Point decodePoint)
open NoritoProof (Bytes)
open DeployStrictExit (selected)
open KeySchedule (Slots)
set_option maxRecDepth 24000
set_option maxHeartbeats 1000000

namespace Key

def setup (s : Nat) (a : CPU) : Option CPU :=
  (instructions a.mem s a.pc 9).bind fun ws =>
    if ws.take 3 = [0x6f00e400,0xad0703e0,0xad0603e0] then
      -- MOVI V0.2D,#0 and STP Q0,Q0 at SP+224, then SP+192.
      let c := {a with pc := a.pc+12, mem := DeployConsumerStart.cleared a.mem (a.sp+192)}
      ((ws.drop 3).mapM DeployConsumerStart.decode).bind fun xs =>
        (xs.foldlM DeployConsumerStart.step (c,true)).map Prod.fst
    else none

def regs (a : CPU) :=
  let out := (a.sp+192).toUInt64
  set (set (set a.reg 0 out) 1 (a.reg 23)) 19 out

def frame (a : CPU) :=
  store (store (DeployConsumerStart.cleared a.mem (a.sp+192))
    (a.sp-16) (a.reg 19,a.reg 20)) (a.sp-32) (a.reg 21,a.reg 30)

def ready (s : Nat) (a : CPU) : CPU := ⟨a.sp-224,pc s 324,regs a,frame a⟩

theorem prologue :
    ((words.drop 315).take 9).take 3 = [0x6f00e400,0xad0703e0,0xad0603e0] ∧
    (((words.drop 315).take 9).drop 3).mapM DeployConsumerStart.decode =
      some [.addSP 0 192,.mov 1 23,.push 19 20,.push 21 30,.subSP 192,.mov 19 0] :=
  ⟨rfl,rfl⟩

theorem core : (words.drop 324).take 488 = DeployConsumer.region := by
  rw [← DeployConsumer.identical]
  decide +kernel

variable {s : Nat} {a b c : CPU} {disk : Stack} {k : Bytes} {q : Point}

theorem prepared (h : Image disk a.mem (a.sp-1216) s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 315) : setup s a = some (ready s a) := by
  rw [setup,pos,block h ok 315 9 (by decide),Option.bind_some,selected prologue.1,
    prologue.2,Option.bind_some]
  let t := DeployConsumerStart.cleared a.mem (a.sp+192)
  change some (CPU.mk (a.sp-16-16-192) (pc s 315+36) (regs a)
    (store (store t (a.sp-16) (a.reg 19,a.reg 20)) (a.sp-16-16) (a.reg 21,a.reg 30))) = _
  rw [Nat.sub_sub,Nat.sub_sub]
  rfl

private theorem away (a : CPU) (i : Nat) (hi : i < a.sp-32 ∨ a.sp+256 ≤ i) :
    frame a i = a.mem i := by
  simp (disch := simp only [CompactFields.width,List.length_replicate];omega) only
    [frame,DeployConsumerStart.cleared,store,ChallengeStack.pair,WideStack.outside]

theorem projected (h : Image disk a.mem (a.sp-1216) s) (ok : check fileSize disk = true)
    (depth : 2576 ≤ a.sp) (key : get a.mem (a.reg 23).toNat 32 = k)
    (valid : decodePoint k = some q)
    (apart : (a.reg 23).toNat+32 ≤ a.sp-2576 ∨ a.sp+528 ≤ (a.reg 23).toNat)
    (slots : Slots) : DeployConsumer.project s (ready s a) slots = some (0,q.x,q.y) := by
  have img : Image disk (frame a) (a.sp-1216) s :=
    h.kept fun i hi => away _ _ (by omega)
  have read : get (frame a) (a.reg 23).toNat 32 = k := by
    rw [← key]
    apply List.map_congr_left
    intro i hi
    exact away a _ (by have := List.mem_range.mp hi;omega)
  change (instructions (frame a) s (pc s 324) 488).bind
    (fun ws => if ws = DeployConsumer.region then
      some (KeyChain.decode KeyChain.ops slots (get (frame a) (a.reg 23).toNat 32)) else none) = _
  rw [block img ok 324 488 (by decide),core,Option.bind_some,selected (Eq.refl _),read,
    KeyChain.checked.key slots k q valid]

/-- Discard the reference adapter's PC and use the matching epilogue
at word 622. The scratch and register interface is shared. -/
def expose (s : Nat) (b : CPU) (tmp : Stack) (r : Bank) (x : Nat × Nat × Nat) : CPU :=
  {DeployConsumer.expose s b tmp r x with pc := pc s 622}

def zeroBranch (s : Nat) (a : CPU) : Option CPU := do
  let w ← fetch a.mem s a.pc
  guard (w/2^24 = 0xb4 ∧ w%32 = 0)
  let imm := w/32%2^19
  let dst := if imm < 2^18 then a.pc+4*imm else a.pc+4*imm-2^21
  return {a with pc := if a.reg 0 = 0 then dst else a.pc+4}

def pop (s : Nat) (a : CPU) : Option CPU :=
  (instructions a.mem s a.pc 4).bind fun ws =>
    (ws.mapM DeployConsumerPop.decode).bind fun xs =>
      zeroBranch s (xs.foldl DeployConsumerPop.step a)

theorem epilogue : ((words.drop 622).take 4).mapM DeployConsumerPop.decode =
    some [.release 192,.pair 21 30 16,.pair 19 20 16,.jump 187] := by rfl

theorem popped {p : Nat} {r : Bank}
    (img : Image disk c.mem (p-1216) s) (ok : check fileSize disk = true)
    (pos : c.pc = pc s 622) (stk : c.sp = p-224) (depth : 224 ≤ p)
    (lo : load c.mem (p-32) = (r 21,r 30)) (hi : load c.mem (p-16) = (r 19,r 20))
    (zero : c.reg 0 = 0) :
    pop s c = some ⟨p,pc s 824,DeployConsumerPop.restored c.reg r,c.mem⟩ := by
  rw [pop,pos,block img ok 622 4 (by decide),Option.bind_some,epilogue,Option.bind_some]
  have eq : ([DeployConsumerPop.Op.release 192,.pair 21 30 16,.pair 19 20 16,.jump 187]).foldl
      DeployConsumerPop.step c = ⟨p,pc s 812,DeployConsumerPop.restored c.reg r,c.mem⟩ := by
    simp only [List.foldl_cons,List.foldl_nil,DeployConsumerPop.step,stk,pos,
      show p-224+192 = p-32 by omega,show p-32+16 = p-16 by omega,
      show p-16+16 = p by omega,lo,hi]
    rfl
  have f : fetch c.mem s (pc s 812) = some 0xb4000180 := word img ok 812 (by decide)
  rw [eq,zeroBranch]
  simp only [f,Option.bind_eq_bind,Option.bind_some]
  change some (CPU.mk p (if c.reg 0 = 0 then pc s 824 else pc s 813)
    (DeployConsumerPop.restored c.reg r) c.mem) = _
  rw [zero,selected rfl]

end Key

def construct (s : Nat) (a : CPU) (slots : Slots) (tmp : Stack) (regs : Bank) : Option CPU :=
  (Key.setup s a).bind fun b =>
    (DeployConsumer.project s b slots).bind fun result =>
      Key.pop s (Key.expose s b tmp regs result)

structure Built (s : Nat) (a b : CPU) (q : Point) : Prop where
  position : b.pc = pc s 824
  stack : b.sp = a.sp
  regs : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i
  memory : get b.mem (b.sp+192) 64 = encoding q
  outside : ∀ i, i < a.sp-224 ∨ a.sp+256 ≤ i → b.mem i = a.mem i

theorem constructed {s : Nat} {a : CPU} {disk : Stack} {k : Bytes} {q : Point}
    (h : Image disk a.mem (a.sp-1216) s) (ok : check fileSize disk = true)
    (pos : a.pc = pc s 315) (depth : 2576 ≤ a.sp) (fit : a.sp+528 < 2^64)
    (key : get a.mem (a.reg 23).toNat 32 = k) (valid : decodePoint k = some q)
    (apart : (a.reg 23).toNat+32 ≤ a.sp-2576 ∨ a.sp+528 ≤ (a.reg 23).toNat)
    (slots : Slots) (tmp : Stack) (regs : Bank) :
    ∃ b, construct s a slots tmp regs = some b ∧ Built s a b q := by
  let c := Key.expose s (Key.ready s a) tmp regs (0,q.x,q.y)
  let t := scratch (Key.frame a) tmp (a.sp-224) (a.sp-32)
  have target : (a.sp+192).toUInt64.toNat = a.sp+192 := GuardPowerBytes.repr (by omega)
  have mem : c.mem = put t (a.sp+192) (encoding q) := by
    change put (scratch (Key.frame a) tmp (a.sp-224) (a.sp-224+192))
      (a.sp+192).toUInt64.toNat (encoding q) = _
    rw [target,show a.sp-224+192 = a.sp-32 by omega]
  have outside (i : Nat) (hi : i < a.sp-224 ∨ a.sp+256 ≤ i) : c.mem i = a.mem i := by
    rw [mem,WideStack.outside _ _ _ _ (by rw [DeployConsumer.size];omega)]
    exact (DeployPhysical.otherwise (show ¬(a.sp-224 ≤ i ∧ i < a.sp-32) by omega)).trans
      (Key.away _ _ (by omega))
  have saves (p : Nat) (lo : a.sp-32 ≤ p) (hi : p+16 ≤ a.sp) :
      load c.mem p = load (Key.frame a) p := by
    rw [mem,← ReturnSave.safe (Key.frame a) tmp (a.sp-224) (a.sp-32) p (.inr lo)]
    simp (disch := omega) only [load,ChallengeStack.word,AffineFrame.apart,t]
  have img : Image disk c.mem (a.sp-1216) s := h.kept fun i hi => outside i (by omega)
  have popped := Key.popped (r := a.reg) img ok (by rfl) (by rfl) (by omega)
    (by rw [saves _ (by omega) (by omega)]; exact ReturnSave.stored _ _ _)
    (by rw [saves _ (by omega) (by omega)]; simp (disch := omega) only
      [Key.frame,ReturnSave.disjoint,ReturnSave.stored]) (by rfl)
  refine ⟨⟨a.sp,pc s 824,DeployConsumerPop.restored c.reg a.reg,c.mem⟩,?_,?_⟩
  · rw [construct,Key.prepared h ok pos,Option.bind_some,
      Key.projected h ok depth key valid apart slots,Option.bind_some]
    exact popped
  refine ⟨rfl,rfl,?_,?_,outside⟩
  · intro i lo hi
    by_cases i19 : i = 19
    · subst i; rfl
    by_cases i20 : i = 20
    · subst i; rfl
    by_cases i21 : i = 21
    · subst i; rfl
    have ok22 : 22 ≤ i := by omega
    change DeployConsumerPop.restored c.reg a.reg i = _
    simp only [DeployConsumerPop.restored,c,Key.expose,DeployConsumer.expose,Key.ready,Key.regs,
      GuardSave.set,i19,i20,i21,show i ≠ 30 by omega,show i ≠ 0 by omega,show i ≠ 1 by omega,
      ok22,hi,and_self,↓reduceIte]
  · change get c.mem (a.sp+192) 64 = _
    rw [mem]
    exact AffineFrame.read _ _ _ _ (DeployConsumer.size q)

#print axioms Key.prologue
#print axioms Key.core
#print axioms Key.prepared
#print axioms Key.projected
#print axioms Key.epilogue
#print axioms Key.popped
#print axioms constructed

end Fastpq.Security.DeployAdmission
