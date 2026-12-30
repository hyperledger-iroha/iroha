import FastpqDeployOpeningArgs

/-! From strict word 11 to word 28. The key can overlap either scratch
area. The loader reads its copied argument. The square runs on a second
copy, so its writeback preserves the original five limbs at SP+88. -/
namespace Fastpq.Security.DeployOpeningRead
open NoritoProof (Bytes)
open StrictField (Fp)
open GuardSave (CPU Bank)
open WideStack (Stack get put)
open GuardPre (read write)
open DeployOpeningArgs (readArgs sqArgs readSite squareSite)
open DeployWords (strictEntry productEntry fromBytesEntry squareNEntry)
open GuardPowerSteps (Kept)
set_option maxRecDepth 16384
set_option maxHeartbeats 340000

def first (slide : Nat) (s : CPU) := (readSite slide s).bind (DeployFromBytes.run slide)

def second (slide : Nat) (s : CPU) := (squareSite slide s).bind (DeployCalls.square slide)

def run (slide : Nat) (s : CPU) := (first slide s).bind (second slide)

def Outside (sp : Nat) (s t : Stack) :=
  ∀ i, i < sp-736 ∨ sp+720 ≤ i → t i = s i

theorem loaded (slide : Nat) (s : CPU) (key : Bytes) (w : key.length = 32)
    (pos : s.pc = slide+strictEntry+4*11) (room : s.sp+1216 < 2^64)
    (valid : slide+productEntry+520 < 2^64)
    (fit : (s.reg 19).toNat+32 ≤ 2^64) (arg : get s.mem (s.reg 19).toNat 32 = key) :
    ∃ t, first slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*19 ∧
      t.reg 20 = (s.sp+288).toUInt64 ∧ t.reg 21 = (2^52-38 : Nat).toUInt64 ∧
      t.reg 29 = s.reg 29 ∧ read t.mem (s.sp+88) = some (GuardRead.run key w) ∧
      Outside s.sp s.mem t.mem := by
  let u : CPU := ⟨s.sp,slide+fromBytesEntry,readArgs s.reg s.sp slide,put s.mem (s.sp+336) key⟩
  have src : (u.reg 0).toNat = s.sp+336 := GuardPowerBytes.repr (by omega)
  have dst : (u.reg 8).toNat = s.sp+88 := GuardPowerBytes.repr (by omega)
  have ret : (u.reg 30).toNat = slide+strictEntry+4*19 := by
    have fits : slide+strictEntry+4*19 < 2^64 := by
      unfold strictEntry;unfold productEntry at valid;omega
    exact GuardPowerBytes.repr fits
  have input : get u.mem (u.reg 0).toNat 32 = key := by
    rw [src]; exact AffineFrame.read s.mem (s.sp+336) _ _ w
  have done := DeployFromBytes.executed slide u key w rfl (by rw [src];omega)
    (by rw [dst];omega) input
  rw [ret,dst] at done
  rw [first,DeployOpeningArgs.issued slide s key pos room fit arg,Option.bind_some]
  refine ⟨_,done,rfl,rfl,
    DeployFromBytes.preserved key u 20 (.inr (by decide)),
    DeployFromBytes.preserved key u 21 (.inr (by decide)),
    DeployFromBytes.preserved key u 29 (.inr (by decide)),GuardPre.stored ..,?_⟩
  intro i hi
  change write (put s.mem (s.sp+336) key) (s.sp+88) (GuardRead.run key w) i = _
  rw [GuardPowerLeaves.outside _ _ _ _ (by omega),WideStack.outside _ _ _ _ (by omega)]

/-- The square helper uses a 16-byte nested spill. It also writes the
temporary at SP+336 and the result at SP+128. -/
def result (s : CPU) (slide : Nat) (x : Fp) : Stack :=
  let u := GuardLeafFrame.save (write s.mem (s.sp+336) x) s.sp (sqArgs s slide)
  write (write u (s.sp+336) (GuardField.once x)) (s.sp+128) (GuardField.once x)

theorem original (s : CPU) (slide : Nat) (x : Fp) (low : 736 ≤ s.sp) :
    read (result s slide x) (s.sp+88) = read s.mem (s.sp+88) := by
  simp (disch := omega) only [result,GuardPre.other]
  rw [GuardPre.read,GuardLeafFrame.outside _ _ _ _ _ (by omega) (by omega)]
  exact GuardPre.other _ _ _ _ (by omega)

theorem outside (s : CPU) (slide : Nat) (x : Fp) (low : 736 ≤ s.sp) :
    Outside s.sp s.mem (result s slide x) := by
  intro i hi
  simp (disch := omega) only [result,GuardPowerLeaves.outside,GuardLeafFrame.outside_byte]

theorem squared (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*19) (low : 736 ≤ s.sp)
    (room : s.sp+1216 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (x20 : s.reg 20 = (s.sp+288).toUInt64) (src : read s.mem (s.sp+88) = some x) :
    ∃ t, second slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*28 ∧
      Kept s.reg t.reg ∧ t.mem = result s slide x := by
  let u : CPU := ⟨s.sp,slide+squareNEntry,sqArgs s slide,write s.mem (s.sp+336) x⟩
  have hp : (u.reg 1).toNat = s.sp+336 := GuardPowerBytes.repr (by omega)
  have hd : (u.reg 0).toNat = s.sp+128 := GuardPowerBytes.repr (by omega)
  have link : (u.reg 30).toNat = slide+strictEntry+4*28 := by
    have fits : slide+strictEntry+4*28 < 2^64 := by
      unfold strictEntry;unfold productEntry at valid;omega
    exact GuardPowerBytes.repr fits
  obtain ⟨r,done,k,_⟩ := DeployCalls.once u slide _ _ _ x rfl
    (by change 16 ≤ s.sp;omega) hp hd rfl link (Nat.le_add_right _ _) (Nat.le_add_right _ _)
    (GuardPre.stored s.mem (s.sp+336) x)
  rw [second,DeployOpeningArgs.prepared slide s x pos room x20 src,Option.bind_some]
  exact ⟨_,done,rfl,rfl,DeployCalls.kept (DeployOpeningArgs.retained s slide) k,rfl⟩

theorem executed (slide : Nat) (s : CPU) (key : Bytes) (w : key.length = 32)
    (pos : s.pc = slide+strictEntry+4*11) (low : 736 ≤ s.sp)
    (room : s.sp+1216 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (fit : (s.reg 19).toNat+32 ≤ 2^64) (arg : get s.mem (s.reg 19).toNat 32 = key) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*28 ∧
      t.reg 20 = (s.sp+288).toUInt64 ∧ t.reg 21 = (2^52-38 : Nat).toUInt64 ∧
      t.reg 29 = s.reg 29 ∧ read t.mem (s.sp+88) = some (GuardRead.run key w) ∧
      read t.mem (s.sp+128) = some (GuardField.once (GuardRead.run key w)) ∧
      ∀ i, i < s.sp-736 ∨ s.sp+720 ≤ i → t.mem i = s.mem i := by
  obtain ⟨u,a,stk,pc,x20,x21,x29,field,fixed⟩ := loaded slide s key w pos room valid fit arg
  have low' : 736 ≤ u.sp := by omega
  obtain ⟨v,b,stack,finish,k,mem⟩ := squared slide u (GuardRead.run key w) pc low'
    (by omega) valid (by rw [stk];exact x20) (by rw [stk];exact field)
  refine ⟨v,by rw [run,a,Option.bind_some,b],stack.trans stk,finish,
    (k 20 (by decide) (by decide)).trans x20,(k 21 (by decide) (by decide)).trans x21,
    (k 29 (by decide) (by decide)).trans x29,?_,?_,?_⟩
  · rw [mem,← stk,original u slide _ low',stk,field]
  · rw [mem,← stk,result,GuardPre.stored]
  · intro i hi
    rw [mem,outside u slide _ low' i (by omega),fixed i hi]

#print axioms loaded
#print axioms original
#print axioms outside
#print axioms squared
#print axioms executed
end Fastpq.Security.DeployOpeningRead
