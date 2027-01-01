import FastpqPayloadFrameMemory

/-! The callee saves three register pairs and moves the still-live
208 bytes from the caller into the newly allocated frame. The proof
ends at entry to the first byte read of the copied state. -/
namespace Fastpq.Security.PayloadNative.Frame
open WideStack (Stack get put)
open GuardSave (CPU Bank set)
open NoritoProof (Bytes)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
open DeployFile (instructions)
set_option maxRecDepth 25000
set_option maxHeartbeats 1300000

private def initial (f : Nat) (r : Bank) := set (set r 29 (f+496).toUInt64) 19 (r 0)
private def active (f : Nat) (r : Bank) := set (initial f r) 20 f.toUInt64

private theorem enter (f pc : Nat) (r : Bank) (m : Stack) :
    (start.foldl step ⟨⟨f+512,pc,r,m⟩,fun _ => []⟩).cpu =
      ⟨f,pc+24,initial f r,save m f r⟩ := by
  simp only [start,List.foldl_cons,List.foldl_nil,step,Init.step,GuardSave.step,
    show f+512-48 = f+464 by omega,show f+464-464 = f by omega,Nat.add_assoc,
    show (29 = 31) = False by decide,↓reduceIte]
  rfl

private theorem joined (m : Stack) (p : Nat) :
    get m p 16 ++ get m (p+16) 16 = get m p 32 := by
  change _ = get m p (16+16)
  unfold WideStack.get
  rw [List.range_add,List.map_append,List.map_map]
  simp only [Function.comp_def,Nat.add_assoc]

private theorem first (f pc : Nat) (r : Bank) (m : Stack) (q : Nat → Bytes)
    (addr : (r 1).toNat = f+816) :
    (high.foldl step ⟨⟨f,pc,r,m⟩,q⟩).cpu =
      ⟨f,pc+28,set r 20 f.toUInt64,top m f⟩ := by
  let p := (r 1).toNat
  let u := put m (f+128) (get m (p+128) 16 ++ get m (p+144) 16)
  let v := put u (f+160) (get u (p+160) 16)
  let w := put v (f+176) (get u (p+176) 16 ++ get m (p+192) 16)
  change CPU.mk f (pc+28) (set r 20 f.toUInt64) w = _
  have pos : p = f+816 := addr
  have eu : u = piece m f 128 32 := by
    unfold u piece
    rw [pos,joined m (f+816+128)]
  have ev : v = piece u f 160 16 := by
    unfold v piece
    rw [pos]
  have last : get u (p+176) 16 ++ get m (p+192) 16 = get v (f+816+176) 32 := by
    rw [pos,ev,read _ _ _ _ _ _ (by decide),eu,read _ _ _ _ _ _ (by decide),
      read _ _ _ _ _ _ (by decide)]
    exact joined m (f+816+176)
  unfold w
  rw [last,ev,eu]
  rfl

private theorem paired (f pc : Nat) (r : Bank) (m : Stack) (q : Nat → Bytes) (k : Nat)
    (addr : (r 1).toNat = f+816) :
    ((pair k).foldl step ⟨⟨f,pc,r,m⟩,q⟩).cpu =
      ⟨f,pc+8,r,piece m f k 32⟩ := by
  let p := (r 1).toNat+k
  let t := put m (f+k) (get m p 16 ++ get m (p+16) 16)
  change CPU.mk f (pc+8) r t = _
  unfold t p
  rw [joined,addr]
  rfl

private theorem next {t : Init.Local} {c : CPU} (h : t.cpu = c) : t = ⟨c,t.simd⟩ := by
  rw [← h]

private theorem effect (f pc : Nat) (r : Bank) (m : Stack)
    (addr : (r 1).toNat = f+816) :
    ((start ++ high ++ pair 64 ++ pair 96 ++ pair 0 ++ pair 32).foldl step
      ⟨⟨f+512,pc,r,m⟩,fun _ => []⟩).cpu = ⟨f,pc+84,active f r,after m f r⟩ := by
  have h : (initial f r 1).toNat = f+816 := addr
  have j : (active f r 1).toNat = f+816 := addr
  unfold active at j
  simp only [List.foldl_append]
  rw [next (enter f pc r m),next (first _ _ _ _ _ h)]
  rw [next (paired _ _ _ _ _ 64 j),next (paired _ _ _ _ _ 96 j),
    next (paired _ _ _ _ _ 0 j),paired _ _ _ _ _ 32 j]
  rfl

structure Entered (s f : Nat) (a b : CPU) : Prop where
  sp : b.sp = f
  pc : b.pc = s+0x107d9dad0
  x19 : b.reg 19 = a.reg 0
  x20 : b.reg 20 = f.toUInt64
  fp : b.reg 29 = (f+496).toUInt64
  regs : ∀ i, 21 ≤ i → i ≤ 26 → b.reg i = a.reg i
  copied : get b.mem f 208 = get a.mem (a.sp+304) 208
  saved28 : load b.mem (f+464) = a.reg 28
  saved27 : load b.mem (f+472) = a.reg 27
  saved20 : load b.mem (f+480) = a.reg 20
  saved19 : load b.mem (f+488) = a.reg 19
  saved29 : load b.mem (f+496) = a.reg 29
  saved30 : load b.mem (f+504) = a.reg 30
  outside : ∀ i, i < f ∨ (f+208 ≤ i ∧ i < f+464) ∨ f+512 ≤ i → b.mem i = a.mem i
  destination : (b.reg 19).toNat = f+720
  base : (b.reg 20).toNat = f

theorem invoked {disk : Stack} {s h f : Nat} {a : CPU} (ok : check disk = true)
    (img : Image disk a.mem h s) (pc : a.pc = s+0x107d9da7c)
    (stack : a.sp = f+512) (fits : f+1568 < 2^64)
    (x0 : (a.reg 0).toNat = a.sp+208) (x1 : (a.reg 1).toNat = a.sp+304) :
    ∃ b, run s a = some b ∧ Entered s f a b := by
  have rd : instructions a.mem s a.pc 21 = some code := by rw [pc];exact fetched ok img
  have e := saved a.mem f a.reg
  have eq := copied a.mem f a.reg
  rw [stack] at x0 x1
  let b : CPU := ⟨f,a.pc+84,active f a.reg,after a.mem f a.reg⟩
  refine ⟨b,?_,rfl,?_,rfl,rfl,rfl,?_,?_,e.x28,e.x27,e.x20,e.x19,e.x29,e.x30,
    outside _ _ _,x0,GuardPowerBytes.repr (by omega)⟩
  · simp only [run,rd,decoded,Option.bind_eq_bind,Option.bind_some,Option.pure_def]
    have cpu : a = ⟨f+512,a.pc,a.reg,a.mem⟩ := by rw [← stack]
    rw [cpu]
    exact congrArg some (effect f a.pc a.reg a.mem x1)
  · change a.pc+84 = _
    omega
  · intro i lo hi
    simp only [b,active,initial,GuardSave.set,show i ≠ 20 by omega,show i ≠ 19 by omega,
      show i ≠ 29 by omega,↓reduceIte]
  · rw [stack]
    exact eq

#print axioms invoked
end Fastpq.Security.PayloadNative.Frame
