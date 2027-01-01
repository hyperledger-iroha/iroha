import FastpqCarriedSwitchCode

/-! Prove the live table address under the image slide and the branch
target under the loaded unsigned halfword. Read the table after both
stack stores, using separation from the image. -/
namespace Fastpq.Security.CarriedNative.Switch
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployFlow.Digest (load)
open DecoderRefinement (little)
open ReturnSave (store)
set_option maxHeartbeats 930000
set_option maxRecDepth 15000

def save (m : Stack) (p : Nat) (r : Bank) : Stack :=
  store (store m (p+32) (r 20,r 19)) (p+48) (r 29,r 30)

def pushed (a : CPU) (p : Nat) : CPU :=
  let r := set (set a.reg 8 0) 29 (p+48).toUInt64
  ⟨p,a.pc+24,set r 19 (a.reg 1),save a.mem p a.reg⟩

def located (a : CPU) (s : Nat) : CPU :=
  let r := set (set a.reg 9 (s+0x1142ab000).toUInt64) 9 (s+table).toUInt64
  {a with pc := a.pc+12,reg := set r 10 (s+0x107d7e5b0).toUInt64}

def jumped (a : CPU) (s : Nat) : CPU :=
  {a with pc := s+0x107d7ea70,reg := set (set a.reg 11 304) 10 (s+0x107d7ea70).toUInt64}

structure Called (s p : Nat) (a b : CPU) : Prop where
  sp : b.sp = p
  pc : b.pc = s+0x107d7ea70
  x19 : b.reg 19 = a.reg 1
  x2 : b.reg 2 = a.reg 2
  saved20 : load b.mem (p+32) = a.reg 20
  saved19 : load b.mem (p+40) = a.reg 19
  saved29 : load b.mem (p+48) = a.reg 29
  saved30 : load b.mem (p+56) = a.reg 30
  stack : a.sp = p+64
  regs : ∀ i, 21 ≤ i → i ≤ 28 → b.reg i = a.reg i
  outside : ∀ i, i < p+32 ∨ p+64 ≤ i → b.mem i = a.mem i
  fp : (b.reg 29).toNat = p+48

theorem outside (m : Stack) (p : Nat) (r : Bank) (i : Nat) (sep : i < p+32 ∨ p+64 ≤ i) :
    save m p r i = m i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [save,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

variable {a : CPU} {s p : Nat}

private theorem opened (stack : a.sp = p+64) (alg : a.reg 0 = 0) :
    opening.foldl step a = pushed a p := by
  simp only [opening,List.foldl_cons,List.foldl_nil,step,GuardSave.step,alg,stack,
    Nat.add_sub_cancel,GuardSave.set,Nat.reduceEqDiff,↓reduceIte,pushed]
  rfl

theorem location (pc : a.pc = s+0x107d7e598) (page : s%16384 = 0)
    (fits : s+0x118d08000 ≤ 2^64) : locate.foldl step a = located a s := by
  have adr : (a.pc/4096+0xc52d)*4096 = s+0x1142ab000 := by omega
  have lo : a.pc+8+16 = s+0x107d7e5b0 := by omega
  have add : (s+0x1142ab000).toUInt64.toNat+0xbd0 = s+table := by
    rw [GuardPowerBytes.repr (by omega),Nat.add_assoc]
    rfl
  simp only [locate,List.foldl_cons,List.foldl_nil,step,GuardSave.set,↓reduceIte,adr,lo,add,located]

theorem target (fits : s+0x118d08000 ≤ 2^64)
    (x8 : a.reg 8 = 0) (x9 : a.reg 9 = (s+table).toUInt64)
    (x10 : a.reg 10 = (s+0x107d7e5b0).toUInt64) (data : get a.mem (s+table) 2 = row) :
    jump.foldl step a = jumped a s := by
  have ptr : ((a.reg 9).toNat+2*(a.reg 8).toNat)%2^64 = s+table := by
    have fit : s+table < 2^64 := by unfold table;omega
    rw [x9,x8,GuardPowerBytes.repr fit]
    change (s+table)%2^64 = _
    exact Nat.mod_eq_of_lt fit
  have value : (little row).toUInt64 = 304 := rfl
  have dest : (a.reg 10).toNat+(304 : UInt64).toNat*2^2 = s+0x107d7ea70 := by
    rw [x10,GuardPowerBytes.repr (by omega)]
    change s+0x107d7e5b0+1216 = _
    omega
  have cap : s+0x107d7ea70 < 2^64 := by omega
  simp only [jump,List.foldl_cons,List.foldl_nil,step,GuardSave.set,Nat.reduceEqDiff,
    ↓reduceIte,ptr,data,value,dest,GuardPowerBytes.repr cap,jumped]

private theorem effect (s : Nat) (stack : a.sp = p+64) (fits : p+64 < 2^64) :
    Called s p a (jumped (located (pushed a p) s) s) := by
  have rows :
      ReturnSave.load (save a.mem p a.reg) (p+32) = (a.reg 20,a.reg 19) ∧
      ReturnSave.load (save a.mem p a.reg) (p+48) = (a.reg 29,a.reg 30) := by
    simp (disch := omega) only [save,ReturnSave.disjoint,ReturnSave.stored,and_self]
  have low := AuthorityNative.Decode.read_pair rows.1
  have high := AuthorityNative.Decode.read_pair rows.2
  refine ⟨rfl,rfl,rfl,rfl,low.1,low.2,high.1,high.2,stack,?_,outside _ _ _,
    GuardPowerBytes.repr (show p+48 < 2^64 by omega)⟩
  intro i lo hi
  simp only [jumped,located,pushed,GuardSave.set,show i ≠ 8 by omega,show i ≠ 9 by omega,
    show i ≠ 10 by omega,show i ≠ 11 by omega,show i ≠ 19 by omega,show i ≠ 29 by omega,
    ↓reduceIte]

theorem invoked {disk : Stack} {s h p : Nat} {a : CPU} (ok : check disk = true)
    (img : Image disk a.mem h s) (pc : a.pc = s+0x107d7e580) (stack : a.sp = p+64)
    (fits : p+64 < 2^64) (away : p+64 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ p)
    (alg : a.reg 0 = 0) : ∃ b, run s a = some b ∧ Called s p a b := by
  obtain ⟨start,_,raw⟩ := fetched ok img
  have data : get (located (pushed a p) s).mem (s+table) 2 = row := by
    have lo : s+0x100000000 ≤ s+table := by unfold table;omega
    have hi : s+table+2 ≤ s+0x118d08000 := by unfold table;omega
    exact (PayloadNative.read (fun i l h => outside a.mem p a.reg i (by omega))).trans raw
  have pos : (pushed a p).pc = s+0x107d7e598 := by change a.pc+24 = _;omega
  have rd : DeployFile.instructions a.mem s a.pc 12 = some prologue := by rw [pc];exact start
  refine ⟨_,?_,effect s stack fits⟩
  rw [run,folded rd decoded.1,List.foldl_append,List.foldl_append,opened stack alg,
    location pos img.layout.page img.layout.fits,target (a:=located (pushed a p) s) img.layout.fits rfl rfl rfl data]

#print axioms outside
#print axioms location
#print axioms target
#print axioms invoked
end Fastpq.Security.CarriedNative.Switch
