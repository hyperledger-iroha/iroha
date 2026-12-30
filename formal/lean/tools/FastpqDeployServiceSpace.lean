import FastpqDeployServiceMap

/-! Place a 5,792-byte adapter workspace outside the daemon and the
selected shared libraries. At verifier entry the three argument pointers
and the challenge frame refer to this same region. -/
namespace Fastpq.Security.DeployService
open DeployMach (image endVM fileSize)
open DeployConsumer (adapterRegs stageAdapter Image Args)
open DeployBind (Ready)
open PlatformSlices (Live Public)
open ImportLoader (platform dyld)
open GuardSave (CPU)
open NoritoProof (Bytes)
open WideStack (Stack)
open SourceAdmission (Hash)
set_option maxRecDepth 24000
set_option maxHeartbeats 950000
noncomputable section

structure Space (p s cache : Nat) : Prop where
  align : p%16 = 0
  room : p+5792 < 2^64
  exe : s+endVM ≤ p ∨ p+5792 ≤ s
  lib : platform cache+0x9554 ≤ p ∨ p+5792 ≤ dyld cache

theorem space (s cache : Nat) : ∃ p, Space p s cache := by
  have pick : ∃ p, p%16 = 0 ∧ p+5792 < 2^64 ∧
      (s+0x118d08000 ≤ p ∨ p+5792 ≤ s) ∧
      (cache+0x1855e7000+0x9554 ≤ p ∨ p+5792 ≤ cache+0x18045f000) := by
    by_cases high : s+0x118d08000 ≤ 0x800000000
    · by_cases top : cache+0x1855e7000+0x9554 ≤ 0xc00000000
      · exact ⟨0xc00000000,by decide,by decide,.inl (by omega),.inl top⟩
      · exact ⟨0x800000000,by decide,by decide,.inl high,.inr (by omega)⟩
    · by_cases low : cache+0x1855e7000+0x9554 ≤ 0x400000000
      · exact ⟨0x400000000,by decide,by decide,.inr (by omega),.inl low⟩
      · exact ⟨0x200000000,by decide,by decide,.inr (by omega),.inr (by omega)⟩
  obtain ⟨p,al,room,e,l⟩ := pick
  exact ⟨p,al,room,e,l⟩

variable {s cache p : Nat} {disk t : Stack} {v : UInt64} {z c : Nat} {k sig : Bytes}

theorem staged (ok : DeployBind.check fileSize disk = true) (l : Locations s cache)
    (gap : Space p s cache) (h : Ready disk t s v z c)
    (key : k.length = 32) (signature : sig.length = 64) (msg : Hash) :
    let u := stageAdapter t p k sig msg.toList
    Image disk u (p+4096) s ∧ Args k sig msg.toList u (p+4096) s (adapterRegs p) ∧
      Ready disk u s v z c := by
  obtain ⟨align,room,exe,_⟩ := gap
  have away : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := exe
  have layout : DeployConsumer.Layout (p+4096) s := by
    refine ⟨⟨l.page,l.fit,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  have size : msg.toList.length = 32 := by simp
  have next : Ready disk (stageAdapter t p k sig msg.toList) s v z c := by
    apply DeployBind.moved ok l.page l.fit h
    intro i lo hi
    simp (disch := omega) only [stageAdapter,WideStack.outside]
  exact ⟨⟨(DeployBind.accepted ok).2.1,layout,next.1.text⟩,
    DeployConsumer.inputsAt _ align room exe key signature size,next⟩

private theorem insideAt {a : ScalarMachine.Caller} (stk : a.sp = p+4096+1216)
    (key : (a.reg 0).toNat = a.sp+112) (sigAt : (a.reg 1).toNat = p+32)
    (msgAt : (a.reg 2).toNat = p+96) (i : Nat) (hi : Live a i) :
    p ≤ i ∧ i < p+5792 := by
  unfold Live Public WideStack.sp PlatformBorrow.sigPtr PlatformBorrow.keyPtr PlatformBorrow.msgPtr at hi
  rw [key,sigAt,msgAt] at hi
  omega

theorem clear {b : CPU} (gap : Space p s cache)
    (stk : b.sp = p+4096+1216) (key : (b.reg 0).toNat = b.sp+112)
    (sigPtr : b.reg 1 = adapterRegs p 1) (msgPtr : b.reg 2 = adapterRegs p 2)
    (al : b.sp % 16 = 0) (deep : 2560 ≤ b.sp) (fit : b.sp < 2^64) :
    Clear (DeployVerify.caller b al deep fit) s cache := by
  have room := gap.room
  have sigAt : (b.reg 1).toNat = p+32 := by
    rw [sigPtr]
    change (p+32).toUInt64.toNat = _
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  have msgAt : (b.reg 2).toNat = p+96 := by
    rw [msgPtr]
    change (p+96).toUInt64.toNat = _
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt (by omega)]
  have bounds := insideAt (a:=DeployVerify.caller b al deep fit) (p:=p) stk key sigAt msgAt
  constructor
  · intro i hi
    have := bounds i hi
    have e := gap.exe
    unfold Inside
    omega
  · intro i hi
    have := bounds i hi
    have e := gap.lib
    have lo : dyld cache ≤ platform cache := by
      change cache+0x18045f000 ≤ cache+0x1855e7000
      omega
    omega

#print axioms space
#print axioms staged
#print axioms clear
end
end Fastpq.Security.DeployService
