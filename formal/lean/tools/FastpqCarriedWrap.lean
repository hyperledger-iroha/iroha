import FastpqCarriedWrapCode

/-! The 176-byte validator frame saves four register pairs before the
inner BL. On a zero return the status store ends just above this frame.
The RET reads the incoming link from memory after that store. -/
namespace Fastpq.Security.CarriedNative.Wrap
open GuardSave (CPU Bank set)
open WideStack (Stack get put)
open DecoderRefinement (writeLE)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployFlow.Digest (load)
open ReturnSave (store)
set_option maxRecDepth 23000
set_option maxHeartbeats 1100000

def Saved (p : Nat) (a : CPU) (m : Stack) : Prop :=
  ReturnSave.load m (p+112) = (a.reg 24,a.reg 23) ∧
  ReturnSave.load m (p+128) = (a.reg 22,a.reg 21) ∧
  ReturnSave.load m (p+144) = (a.reg 20,a.reg 19) ∧
  ReturnSave.load m (p+160) = (a.reg 29,a.reg 30)

structure Called (s p : Nat) (a b : CPU) : Prop where
  sp : b.sp = p
  pc : b.pc = s+0x107d7e580
  x0 : b.reg 0 = a.reg 0
  x1 : b.reg 1 = a.reg 1
  x2 : b.reg 2 = a.reg 2
  x19 : b.reg 19 = a.reg 8
  x20 : b.reg 20 = a.reg 0
  fp : b.reg 29 = (p+160).toUInt64
  lr : b.reg 30 = (s+0x109e31254).toUInt64
  regs : ∀ i, 21 ≤ i → i ≤ 28 → b.reg i = a.reg i
  outside : ∀ i, i < p+112 ∨ p+176 ≤ i → b.mem i = a.mem i
  saved : Saved p a b.mem
  dst : (b.reg 19).toNat = a.sp
  dest : a.reg 8 = a.sp.toUInt64
  stack : a.sp = p+176
  code : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → b.mem i = a.mem i

structure Returned (a c d : CPU) : Prop where
  pc : d.pc = (a.reg 30).toNat
  sp : d.sp = a.sp
  regs : ∀ i, 19 ≤ i → i ≤ 30 → d.reg i = a.reg i
  outside : ∀ i, i < a.sp ∨ a.sp+8 ≤ i → d.mem i = c.mem i
  status : load d.mem a.sp = 0xfffffffffffffffe

def save (a : CPU) (p : Nat) : Stack :=
  let r := a.reg
  let m := store a.mem (p+112) (r 24,r 23)
  let m := store m (p+128) (r 22,r 21)
  let m := store m (p+144) (r 20,r 19)
  store m (p+160) (r 29,r 30)

private def active (a : CPU) (p : Nat) : CPU :=
  let r := set a.reg 29 (p+160).toUInt64
  let r := set (set r 20 (a.reg 0)) 19 (a.reg 8)
  ⟨p,a.pc+32-0x20b2cd0,set r 30 (a.pc+36).toUInt64,save a p⟩

private theorem saved (a : CPU) (p : Nat) : Saved p a (save a p) := by
  simp (disch := omega) only [Saved,save,ReturnSave.disjoint,ReturnSave.stored,and_self]

private theorem unchanged (a : CPU) (p i : Nat) (apart : i < p+112 ∨ p+176 ≤ i) :
    save a p i = a.mem i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [save,store,ChallengeStack.pair,WideStack.outside]

variable {disk : Stack} {s h p : Nat} {a b c : CPU}

theorem invoked (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x109e31230) (stack : a.sp = p+176) (fits : p+184 < 2^64)
    (away : p+184 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ p) (dest : a.reg 8 = a.sp.toUInt64) :
    ∃ b, run s a = some b ∧ Called s p a b := by
  have rd : instructions a.mem s a.pc 9 = some first := by
    rw [pc]
    exact (fetched ok img).prologue
  have fold : opening.foldl step a = active a (a.sp-176) := rfl
  have dst : (a.reg 8).toNat = a.sp := by rw [dest,GuardPowerBytes.repr (by omega)]
  refine ⟨active a p,?_,rfl,?_,rfl,rfl,rfl,rfl,rfl,rfl,?_,?_,unchanged a p,saved a p,
    dst,dest,stack,fun i lo hi => unchanged a p i (by omega)⟩
  · rw [run,folded rd decoded.1,fold,stack,Nat.add_sub_cancel]
  · change a.pc+32-0x20b2cd0 = _
    omega
  · change (a.pc+36).toUInt64 = _
    rw [pc]
  · intro i lo hi
    simp only [active,GuardSave.set,show i ≠ 30 by omega,show i ≠ 29 by omega,
      show i ≠ 19 by omega,show i ≠ 20 by omega,↓reduceIte]

def written (c : CPU) (p : Nat) := put c.mem (p+176) (writeLE 8 0xfffffffffffffffe)

private def posted (s p : Nat) (c : CPU) : CPU :=
  ⟨p,s+0x109e3134c,set c.reg 8 0xfffffffffffffffe,written c p⟩

private theorem published (s p : Nat) (c : CPU) (sp : c.sp = p) (dst : (c.reg 19).toNat = p+176) :
    success.foldl step {c with pc := s+0x109e3126c} = posted s p c := by
  change CPU.mk c.sp (s+0x109e3126c+8+216) (set c.reg 8 0xfffffffffffffffe)
    (put c.mem (c.reg 19).toNat (writeLE 8 0xfffffffffffffffe)) = _
  rw [sp,dst]
  rfl

private theorem intact (call : Called s p a b) (mem : ∀ i, p ≤ i → c.mem i = b.mem i) :
    Saved p a (written c p) := by
  have word (i : Nat) (lo : p ≤ i) (hi : i+8 ≤ p+176) :
      ChallengeStack.word (written c p) i = ChallengeStack.word b.mem i := by
    unfold ChallengeStack.word
    rw [written,AffineFrame.apart _ _ _ _ _ (.inl hi),
      PayloadNative.read (m:=b.mem) (t:=c.mem) (p:=i) (n:=8)
        (fun j l _ => mem j (by omega))]
  unfold Saved
  simp (disch := omega) only [ReturnSave.load,word]
  exact call.saved

private def restore (r : Bank) (top pair20 pair22 pair24 : ReturnSave.Row) : Bank :=
  let r := set (set r 29 top.1) 30 top.2
  let r := set (set r 20 pair20.1) 19 pair20.2
  let r := set (set r 22 pair22.1) 21 pair22.2
  set (set r 24 pair24.1) 23 pair24.2

private def finished (p : Nat) (a c : CPU) : CPU :=
  let r := restore (set c.reg 8 0xfffffffffffffffe)
    (a.reg 29,a.reg 30) (a.reg 20,a.reg 19) (a.reg 22,a.reg 21) (a.reg 24,a.reg 23)
  ⟨p+176,(a.reg 30).toNat,r,written c p⟩

private theorem closing_eq (s : Nat) (c : CPU) (pres : Saved p a (written c p)) :
    closing.foldl step (posted s p c) = finished p a c := by
  let m := written c p
  let r := restore (set c.reg 8 0xfffffffffffffffe) (ReturnSave.load m (p+160))
    (ReturnSave.load m (p+144)) (ReturnSave.load m (p+128)) (ReturnSave.load m (p+112))
  have e : closing.foldl step (posted s p c) =
      ⟨p+176,(ReturnSave.load m (p+160)).2.toNat,r,m⟩ := rfl
  obtain ⟨row24,row22,row20,top⟩ := pres
  rw [e]
  unfold r m
  rw [row24,row22,row20,top]
  rfl

private theorem restored (call : Called s p a b)
    (regs : ∀ i, 19 ≤ i → i ≤ 30 → c.reg i = b.reg i) :
    Returned a c (finished p a c) := by
  refine ⟨rfl,call.stack.symm,?_,?_,?_⟩
  · intro i lo hi
    have cases : i = 19 ∨ i = 20 ∨ i = 21 ∨ i = 22 ∨ i = 23 ∨ i = 24 ∨
        i = 29 ∨ i = 30 ∨ (25 ≤ i ∧ i ≤ 28) := by omega
    rcases cases with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|mid <;> try rfl
    simp only [finished,restore,GuardSave.set,show i ≠ 23 by omega,show i ≠ 24 by omega,
      show i ≠ 21 by omega,show i ≠ 22 by omega,show i ≠ 19 by omega,show i ≠ 20 by omega,
      show i ≠ 30 by omega,show i ≠ 29 by omega,show i ≠ 8 by omega,↓reduceIte]
    exact (regs i lo hi).trans (call.regs i (by omega) mid.2)
  · intro i gap
    rw [call.stack] at gap
    exact WideStack.outside c.mem (p+176) (writeLE 8 0xfffffffffffffffe) i
      (by rw [CompactFields.width];exact gap)
  · change load (written c p) a.sp = _
    rw [call.stack,written,load,AffineFrame.read _ _ _ _ (CompactFields.width ..)]
    rfl

private theorem tested (ok : check disk = true) (img : Image disk c.mem h s)
    (pc : c.pc = s+0x109e31254) :
    block s 1 c = some {c with pc := if c.reg 0 = 0 then s+0x109e3126c else s+0x109e31258} := by
  have rd : instructions c.mem s c.pc 1 = some gate := by rw [pc];exact (fetched ok img).test
  rw [folded rd decoded.2.1]
  change some {c with pc := c.pc + (if c.reg 0 = 0 then 24 else 4)} = _
  rw [pc]
  split <;> rfl

private theorem stop {d : CPU} (go : block s 1 c = some d)
    (miss : d.pc ≠ s+0x109e3126c) : leave s c = some d := by
  simp only [leave,go,Option.bind_eq_bind,Option.bind_some,miss,↓reduceIte]

private theorem proceed {u v d : CPU} (go : block s 1 c = some u)
    (hit : u.pc = s+0x109e3126c) (write : block s 3 u = some v)
    (finish : block s 6 v = some d) : leave s c = some d := by
  simp only [leave,go,Option.bind_eq_bind,Option.bind_some,hit,↓reduceIte,write,finish]

theorem refused (ok : check disk = true) (img : Image disk c.mem h s)
    (pc : c.pc = s+0x109e31254) (nonzero : c.reg 0 ≠ 0) :
    leave s c = some {c with pc := s+0x109e31258} := by
  have ne : s+0x109e31258 ≠ s+0x109e3126c := by omega
  have rd := tested ok img pc
  rw [DeployFlow.Normal.Step.otherwiseBranch nonzero] at rd
  exact stop rd ne

theorem returned (ok : check disk = true) (img : Image disk c.mem h s)
    (call : Called s p a b) (pc : c.pc = s+0x109e31254)
    (mem : ∀ i, p ≤ i → c.mem i = b.mem i) (stack : c.sp = b.sp)
    (regs : ∀ i, 19 ≤ i → i ≤ 30 → c.reg i = b.reg i) (fits : p+184 < 2^64)
    (away : p+184 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ p) (good : c.reg 0 = 0) :
    ∃ d, leave s c = some d ∧ Returned a c d := by
  have dst : (c.reg 19).toNat = p+176 := by
    rw [regs 19 (by decide) (by decide),call.x19,call.dest,call.stack,
      GuardPowerBytes.repr (by omega)]
  have first := tested ok img pc
  rw [DeployStrictExit.selected good] at first
  have write := folded (a:={c with pc := s+0x109e3126c}) (fetched ok img).store decoded.2.2.1
  rw [published s p c (stack.trans call.sp) dst] at write
  have after : Image disk (written c p) h s :=
    PayloadNative.image img fun i lo hi =>
      WideStack.outside c.mem (p+176) (writeLE 8 0xfffffffffffffffe) i
        (by rw [CompactFields.width];omega)
  have endp := folded (a:=posted s p c) (fetched ok after).epilogue decoded.2.2.2
  rw [closing_eq s c (intact call mem)] at endp
  exact ⟨_,proceed first rfl write endp,restored call regs⟩

#print axioms invoked
#print axioms refused
#print axioms returned
end Fastpq.Security.CarriedNative.Wrap
