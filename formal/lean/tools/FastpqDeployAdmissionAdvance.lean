import FastpqDeployAdmissionInput
import FastpqDeployAdmissionValidator
import FastpqDeployAdmissionIdentity

/-! The linked validator precedes the check on the first half of
the signature. Track each buffer across the prologue, the nested
validator frame and the unaligned stores of the identity constant. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployNative (Frame)
open DeployConsumer (Image Allowed)
open DeployService (Locations)
open SignatureInput (Point decodePoint)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open DeployVerify (Work)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1800000
set_option maxRecDepth 26000
noncomputable section

/-- Express the frame conditions in the register names used after
the dispatcher saves X2 and X3. The actual moves run in validator. -/
def savedArgs (a : CPU) : CPU :=
  {a with reg := set (set a.reg 24 (a.reg 3)) 25 (a.reg 2)}

variable {disk : Stack} {s cache : Nat} {a b : CPU} {kp sigp : UInt64}
  {k sig : Bytes} {msg : Hash} {q : Point}

theorem opened (ok : check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = pc s 0) (args : Incoming s cache a kp sigp k sig msg) :
    ∃ b, describe s a = some b ∧ Described s a b kp sigp ∧
      Image disk b.mem (b.sp-1216) s ∧ Ready disk b.mem s cache ∧
      Buffers s cache (savedArgs b) k sig msg := by
  have deep := args.frame.deep
  have room := args.frame.room
  have dis : a.sp-528-2576+3104 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp-528-2576 :=
    args.frame.stack.1
  obtain ⟨b,exe,r⟩ := described img ok pos (by omega) (by omega) (by omega) args.desc
  have eq : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → b.mem i = a.mem i :=
    fun i lo hi => r.outside i (by omega)
  have read (p n : Nat) (sep : p+n ≤ a.sp-96 ∨ a.sp ≤ p) : get b.mem p n = get a.mem p n := by
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact r.outside _ (by omega)
  have sf : sigp.toNat+64 ≤ a.sp-528-2576 ∨ a.sp ≤ sigp.toNat := by
    have h : sigp.toNat+64 ≤ a.sp-528-2576 ∨ a.sp-528+528 ≤ sigp.toNat := args.frame.sigApart
    omega
  have mf : (a.reg 2).toNat+32 ≤ a.sp-528-2576 ∨ a.sp-528+528 ≤ (a.reg 2).toNat :=
    args.frame.msgApart
  have kf := args.keyFits
  have ks := args.keyApart
  have ptr : (b.reg 23).toNat = kp.toNat+1 := by rw [r.x23]; exact GuardPowerBytes.repr (by omega)
  refine ⟨b,exe,r,?_,DeployBind.moved (base ok) l.page l.fit ready eq,?_,r.x26,?_,?_,?_,?_,?_,?_⟩
  · rw [r.stack]
    exact ⟨img.accepted,img.layout,img.text.afterReturn eq⟩
  · change Frame b.sp s cache _
    rw [r.stack]
    exact reframe args.frame r.x22 r.x2
  · change (b.reg 23).toNat+32 ≤ _
    omega
  · change (b.reg 23).toNat+32 ≤ b.sp-2576 ∨ b.sp+528 ≤ (b.reg 23).toNat
    have := r.stack
    omega
  · change get b.mem (b.reg 23).toNat 32 = _
    rw [ptr,read _ _ (by omega),args.key]
  · change get b.mem (b.reg 22).toNat 64 = _
    rw [r.x22,read _ _ (by omega),args.signature]
  · change get b.mem (b.reg 2).toNat 32 = _
    rw [r.x2,read _ _ (by omega),args.message]
  · change (b.reg 3).toNat = _
    rw [r.x3,args.length]

def screen (s : Nat) (u : Work) (a : CPU) : Option CPU :=
  (describe s a).bind fun b =>
    (validator s b u.first u.second).bind fun c =>
      if c.pc = pc s 297 then identity s c else some c

structure Screened (disk : Stack) (s cache : Nat) (a b : CPU)
    (k sig : Bytes) (msg : Hash) : Prop where
  image : Image disk b.mem (b.sp-1216) s
  ready : Ready disk b.mem s cache
  buffers : Buffers s cache b k sig msg
  stack : b.sp = a.sp-528
  pointer : b.reg 27 = a.reg 8
  position : b.pc = pc s (if (decodePoint k).isSome then
    (if sig.take 32 = writeLE 32 1 then 872 else 315) else 164)

theorem screened (ok : check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = pc s 0) (args : Incoming s cache a kp sigp k sig msg) (u : Work) :
    ∃ z, screen s u a = some z ∧ Screened disk s cache a z k sig msg := by
  obtain ⟨b,desc,d,ib,rb,buf⟩ := opened ok l img ready pos args
  have ka : (b.reg 23).toNat+32 ≤ b.sp-2576 ∨ b.sp+528 ≤ (b.reg 23).toNat := buf.keyApart
  obtain ⟨c,exe,v,next⟩ := validator_decision ib ok d.position buf.frame.deep d.x19 buf.keyFits
    (by omega) buf.key u.first u.second
  have bc : Preserved (savedArgs b) c := by
    intro i hi
    change i < b.sp-2576 ∨ b.sp+528 ≤ i at hi
    exact v.outside i (by omega)
  have cb := kept buf (b:=c) v.stack (by
    intro i lo hi
    have : i = 22 ∨ i = 23 ∨ i = 24 ∨ i = 25 ∨ i = 26 := by omega
    rcases this with rfl|rfl|rfl|rfl|rfl
    · exact v.kept _ (by decide) (by decide) (by decide) (by decide) (by decide)
    · exact v.kept _ (by decide) (by decide) (by decide) (by decide) (by decide)
    · exact v.x24
    · exact v.x25
    · exact v.kept _ (by decide) (by decide) (by decide) (by decide) (by decide)) bc
  obtain ⟨rc,keep⟩ := preserved (a:=savedArgs b) ok l rb buf.frame bc
  have ic : Image disk c.mem (c.sp-1216) s := by rw [v.stack]; exact keep ib
  have stk := v.stack.trans d.stack
  have ptr := v.x27.trans d.x8
  rw [screen,desc,Option.bind_some,exe,Option.bind_some]
  by_cases valid : (decodePoint k).isSome = true
  · rw [DeployStrictExit.selected valid] at next
    rw [DeployStrictExit.selected next]
    have fits : (c.reg 22).toNat+64 < 2^64 := cb.frame.sigFits
    have apart : (c.reg 22).toNat+64 ≤ c.sp-2576 ∨ c.sp+528 ≤ (c.reg 22).toNat := cb.frame.sigApart
    have len := (v.kept 20 (by decide) (by decide) (by decide) (by decide) (by decide)).trans d.x20
    have fp : c.reg 29 = (c.sp+512).toUInt64 := by
      rw [v.kept 29 (by decide) (by decide) (by decide) (by decide) (by decide),d.x29,v.stack]
    obtain ⟨z,cmp,e⟩ := compared ic ok next len fp cb.x26 cb.frame.room (by omega) (by omega)
      (widths args).2 cb.signature
    have cz : Preserved c z := fun i hi => e.outside i (by omega)
    obtain ⟨rz,iz⟩ := preserved ok l rc cb.frame cz
    refine ⟨z,cmp,?_,rz,kept cb e.stack (fun i lo hi => e.regs i (by omega) (by omega)) cz,
      e.stack.trans stk,(e.regs 27 (by decide) (by decide)).trans ptr,?_⟩
    · rw [e.stack]; exact iz ic
    · rw [DeployStrictExit.selected valid]; exact e.position
  · rw [DeployPhysical.otherwise valid] at next
    have ne : c.pc ≠ pc s 297 := by rw [next]; unfold pc; omega
    rw [DeployPhysical.otherwise ne]
    exact ⟨c,rfl,ic,rc,cb,stk,ptr,by rw [DeployPhysical.otherwise valid]; exact next⟩

theorem enters (r : Screened disk s cache a b k sig msg) :
    b.pc = pc s 315 ↔ Allowed k sig := by
  rw [r.position,Allowed]
  cases h : decodePoint k <;> by_cases eq : sig.take 32 = writeLE 32 1 <;>
    simp [eq,pc]

#print axioms opened
#print axioms screened
#print axioms enters
end
end Fastpq.Security.DeployAdmission
