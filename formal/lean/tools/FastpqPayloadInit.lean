import FastpqPayloadInitMemory

/-! Execute all 23 linked entry words. Address formation uses the
page of the running instruction after relocation. No vector value or
initialized writer slot is required at entry. -/
namespace Fastpq.Security.PayloadNative.Init
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open DeployConsumer (Image)
set_option maxRecDepth 26000
set_option maxHeartbeats 1450000

def active (r : Bank) (f : Nat) :=
  set (set (set r 29 (f+544).toUInt64) 19 (r 8)) 20 f.toUInt64

private theorem enter (pc f : Nat) (r : Bank) (m : Stack) :
    (prologue.foldl step ⟨⟨f+560,pc,r,m⟩,fun _ => []⟩).cpu =
      ⟨f,pc+28,active r f,save m f r⟩ := by
  simp only [prologue,List.foldl_cons,List.foldl_nil,step,GuardSave.step,
    show f+560-48 = f+512 by omega,show f+512-512 = f by omega, Nat.add_assoc,
    Nat.add_zero,show (29 = 31) = False by decide,show (20 = 31) = False by decide,
    ↓reduceIte]
  rfl

variable {s f : Nat} {m : Stack} {r : Bank}

private theorem page {pc a off k : Nat} (align : s%16384 = 0)
    (fit : s+0x118d08000 ≤ 2^64) (d : pc/4096*4096 + k*4096 + off = a)
    (bound : a < 0x118d08000) :
    (((s+pc)/4096+k)*4096).toUInt64.toNat+off = s+a := by
  have h : s%4096 = 0 := by omega
  have e : ((s+pc)/4096+k)*4096+off = s+a := by omega
  rw [GuardPowerBytes.repr (by omega),e]

private theorem loadLow (v : Nat → NoritoProof.Bytes) (data : Loaded m s)
    (align : s%16384 = 0) (fit : s+0x118d08000 ≤ 2^64) :
    (low.foldl step ⟨⟨f,s+0x105169b54,r,m⟩,v⟩).cpu =
    ⟨f,s+0x105169b68,set (set r 8 (((s+0x105169b54)/4096+0xe4e8)*4096).toUInt64)
      8 (((s+0x105169b5c)/4096+0xe4c4)*4096).toUInt64,part m f⟩ := by
  have a := page (pc:=0x105169b54) (k:=0xe4e8) (off:=176) (a:=0x1136510b0)
    align fit (by decide) (by decide)
  have b := page (pc:=0x105169b5c) (k:=0xe4c4) (off:=3744) (a:=0x11362dea0)
    align fit (by decide) (by decide)
  simp only [low,List.foldl_cons,List.foldl_nil,step,GuardSave.set,
    show (0 = 1) = False by decide,↓reduceIte,Nat.add_zero,Nat.add_assoc]
  rw [show 0x105169b54+(4+4) = 0x105169b5c by decide,a,b,data.one,data.two]
  rfl

private theorem loadHigh (v : Nat → NoritoProof.Bytes) (data : Loaded (part m f) s)
    (align : s%16384 = 0) (fit : s+0x118d08000 ≤ 2^64) :
    (high.foldl step ⟨⟨f,s+0x105169b68,r,part m f⟩,v⟩).cpu =
    ⟨f,s+0x105169b7c,set (set r 8 (((s+0x105169b68)/4096+0xe4c4)*4096).toUInt64)
      8 (((s+0x105169b70)/4096+0xe4c4)*4096).toUInt64,body m f⟩ := by
  have a := page (pc:=0x105169b68) (k:=0xe4c4) (off:=3760) (a:=0x11362deb0)
    align fit (by decide) (by decide)
  have b := page (pc:=0x105169b70) (k:=0xe4c4) (off:=3776) (a:=0x11362dec0)
    align fit (by decide) (by decide)
  simp only [high,List.foldl_cons,List.foldl_nil,step,GuardSave.set,
    show (0 = 1) = False by decide,↓reduceIte,Nat.add_assoc]
  rw [show 0x105169b68+(4+4) = 0x105169b70 by decide,a,b,data.three,data.four]
  rfl

private theorem branch (v : Nat → NoritoProof.Bytes) :
    (call.foldl step ⟨⟨f,s+0x105169b7c,r,m⟩,v⟩).cpu =
    ⟨f,s+encoder,set (set (set (set r 8 (f+208).toUInt64) 1 f.toUInt64) 2 2)
      30 (s+0x105169b94).toUInt64,reset m f⟩ := by
  simp only [call,List.foldl_cons,List.foldl_nil,step,GuardSave.step,
    show (8 = 31) = False by decide,show (1 = 31) = False by decide,↓reduceIte,Nat.add_assoc]
  rfl

structure Called (s f : Nat) (a b : CPU) : Prop where
  pc : b.pc = s+0x106aefd38
  sp : b.sp = f
  x0 : b.reg 0 = a.reg 0
  x1 : b.reg 1 = f.toUInt64
  x2 : b.reg 2 = 2
  x8 : b.reg 8 = (f+208).toUInt64
  x19 : b.reg 19 = a.reg 8
  x20 : b.reg 20 = f.toUInt64
  x21 : b.reg 21 = a.reg 21
  x22 : b.reg 22 = a.reg 22
  x23 : b.reg 23 = a.reg 23
  x24 : b.reg 24 = a.reg 24
  fp : b.reg 29 = (f+544).toUInt64
  lr : b.reg 30 = (s+0x105169b94).toUInt64
  start : Started b.mem f
  saved : Saved b.mem f a.reg
  outside : ∀ i, i < f ∨ (f+72 ≤ i ∧ i < f+200) ∨
    (f+201 ≤ i ∧ i < f+512) ∨ f+560 ≤ i → b.mem i = a.mem i

private theorem next {t : Local} {c : CPU} (h : t.cpu = c) :
    t = ⟨c,t.simd⟩ := by rw [← h]

theorem invoked {disk : Stack} {h : Nat} {a : CPU} (ok : check disk = true)
    (img : Image disk a.mem h s) (pc : a.pc = s+entry) (stack : a.sp = f+560)
    (sep : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f) :
    ∃ b, run s a = some b ∧ Called s f a b := by
  obtain ⟨words,data⟩ := fetched ok img
  obtain ⟨lo,hi⟩ := loaded_save (r:=a.reg) data sep
  cases a with | mk sp p regs mem =>
    change p = _ at pc
    change sp = _ at stack
    subst p sp
    unfold run
    simp only [words,Option.bind_eq_bind,Option.bind_some,decoded,Option.pure_def,
      List.foldl_append]
    have start := enter (s+entry) f regs mem
    rw [Nat.add_assoc,show entry+28 = 0x105169b54 by decide] at start
    rw [next start,next (loadLow _ lo img.layout.page img.layout.fits),
      next (loadHigh _ hi img.layout.page img.layout.fits),branch]
    exact ⟨_,rfl,⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,
      started _ _ _,saved _ _ _,outside⟩⟩

#print axioms invoked
end Fastpq.Security.PayloadNative.Init
