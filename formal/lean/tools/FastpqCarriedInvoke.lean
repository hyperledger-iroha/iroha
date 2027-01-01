import FastpqCarriedValidator
import FastpqCarriedRestore
import FastpqCarriedDecision

/-! Reach the account calculation from binding entry. Preserve the
transaction, signature and borrowed key, including the caller's saved
registers in the outer 304-byte frame. -/
namespace Fastpq.Security.CarriedNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open AuthorityNative (Initial)
open AuthorityNative.Prefix (Called Borrow)
open DeployFlow.Digest (load)
set_option maxHeartbeats 960000
set_option maxRecDepth 18000

structure Checked (disk : Stack) : Prop where
  old : AuthorityNative.Checked disk
  dispatch : DeployFlow.Normal.Step.check disk = true
  entry : Entry.check disk = true
  validator : Validator.Checked disk
  digest : Digest.check disk = true
  compare : Compare.check disk = true
  finish : Finish.check disk = true

structure Preserved (s f : Nat) (sigp tx wp : UInt64) (b c : CPU) : Prop where
  sp : c.sp = b.sp
  regs : ∀ i, 19 ≤ i → i ≤ 29 → c.reg i = b.reg i
  save : ∀ i, f+464 ≤ i → i < f+560 → c.mem i = b.mem i
  borrow : Borrow s f sigp tx b.mem c.mem
  stable : Stable tx wp b.mem c.mem

/-- Only a frame condition and control return. No result is specified. -/
structure Answer (s f : Nat) (sigp tx wp : UInt64) (b c : CPU) : Prop
    extends Preserved s f sigp tx wp b c where
  pc : c.pc = (b.reg 30).toNat

structure Arguments (s f : Nat) (tx wp : UInt64) (k : Bytes) (c : CPU) : Prop where
  pc : c.pc = s+0x1098f3cec
  sp : c.sp = f+256
  alg : c.reg 0 = 0
  ptr : c.reg 1 = wp
  len : c.reg 2 = 32
  dst : c.reg 8 = (f+360).toUInt64
  lr : c.reg 30 = (s+0x109e23f80).toUInt64
  transaction : c.reg 27 = tx
  layout : Layout f c.mem tx wp k

def Invoke (s f : Nat) (sigp tx wp : UInt64) (a c : CPU) : Prop :=
  ∃ b t, Entry.run s a = some b ∧ Entry.Called s (f+256) a b ∧
    Validator.Path s b t ∧ Validator.Returned f b t ∧ Digest.run s t = some c ∧
    Digest.Called s t c ∧ Preserved s f sigp tx wp b c

variable {disk : Stack} {s cache f : Nat} {sigp tx wp : UInt64} {k sig : Bytes}
  {z a b c d : CPU}

theorem Preserved.trans (one : Preserved s f sigp tx wp a b)
    (two : Preserved s f sigp tx wp b c) : Preserved s f sigp tx wp a c :=
  ⟨two.sp.trans one.sp,fun i lo hi => (two.regs i lo hi).trans (one.regs i lo hi),
    fun i lo hi => (two.save i lo hi).trans (one.save i lo hi),one.borrow.trans two.borrow,
    ⟨fun i lo hi => (two.stable.record i lo hi).trans (one.stable.record i lo hi),
     fun i lo hi => (two.stable.key i lo hi).trans (one.stable.key i lo hi)⟩⟩

theorem Preserved.unchanged (sp : b.sp = a.sp) (mem : b.mem = a.mem)
    (regs : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i) : Preserved s f sigp tx wp a b := by
  refine ⟨sp,regs,?_,?_,?_⟩
  · rw [mem];exact fun _ _ _ => rfl
  · rw [mem];exact ⟨fun _ _ _ => rfl,fun _ _ _ => rfl,fun _ _ _ => rfl⟩
  · rw [mem];exact ⟨fun _ _ _ => rfl,fun _ _ _ => rfl⟩

theorem Layout.single (l : Layout f a.mem tx wp k) (arg : a.reg 0 = tx) : Entry.Single a := by
  have front := DeployWire.byteAt (m:=a.mem) (p:=tx.toNat+308) (n:=50) (i:=0) (by decide)
  rw [l.account,Nat.add_zero] at front
  have first : a.mem (tx.toNat+308) = 4 := Option.some.inj front.symm
  constructor <;> rw [arg]
  · exact l.tag
  · exact l.alg
  · rw [first];decide
  · exact l.bundle

theorem invoked (ok : Checked disk) (x : Initial disk s cache f z sigp tx sig)
    (arg : Called s f sigp tx z a) (l : Layout f a.mem tx wp k)
    (nz : ∃ v ∈ k, v ≠ 0) : ∃ c, Invoke s f sigp tx wp a c ∧ Arguments s f tx wp k c ∧
      Borrow s f sigp tx a.mem c.mem := by
  have away := x.away
  have fits := x.fits
  have ta := l.apart
  have wa := l.outside
  have width : tx.toNat+472 ≤ 2^64 := x.sigFits
  have img := arg.keep.image x.image
  obtain ⟨b,go,call⟩ := Entry.invoked (p:=f+256) ok.entry img arg.pc arg.sp fits (by omega)
    (by rw [arg.x0];exact width) (by rw [arg.x0];omega) (l.single arg.x0)
  have quiet (i : Nat) (h : i < f ∨ f+1056 ≤ i) : b.mem i = a.mem i :=
    call.outside i (by omega)
  have borrow := x.borrow quiet
  have lb := l.beyond quiet
  have ptr : b.reg 1 = wp := by rw [call.x1,arg.x0,l.ptr]
  have len : b.reg 2 = 32 := by rw [call.x2,arg.x0,l.len]
  have valid : Validator.Valid b := by unfold Validator.Valid;rw [ptr,len,lb.bytes];exact ⟨rfl,nz⟩
  obtain ⟨t,walk,⟨_,test⟩|bad⟩ := Validator.executed ok.validator (borrow.image img)
    call.pc call.sp fits away call.x0 (by rw [call.x8,call.sp])
    (fun _ => by rw [ptr];exact l.fit) (by rw [ptr];exact wa)
  case inr => exact (bad.1 valid).elim
  have outside (i : Nat) (h : i < f ∨ f+1056 ≤ i) : t.mem i = b.mem i :=
    test.outside i (by omega)
  have saved : Preserved s f sigp tx wp b t :=
    ⟨test.sp,fun i lo hi => test.regs i lo (by omega),fun i lo hi => test.outside i (by omega),
     x.borrow outside,⟨fun i lo hi => outside i (by omega),fun i lo hi => outside i (by omega)⟩⟩
  have pc : t.pc = s+0x109e23f60 := by
    have := img.layout.fits
    rw [test.pc,call.lr,GuardPowerBytes.repr (by omega)]
  have sp := saved.sp.trans call.sp
  obtain ⟨c,send,args⟩ := Digest.invoked ok.digest ((borrow.trans saved.borrow).image img)
    pc (by omega) (by rw [test.sp];exact test.status)
  have all := saved.trans (Preserved.unchanged args.sp args.mem args.regs)
  refine ⟨c,⟨b,t,go,call,walk,test,send,args,all⟩,
    ⟨args.pc,args.sp.trans sp,?_,?_,?_,?_,args.lr,?_,lb.moved all.stable⟩,borrow.trans all.borrow⟩
  · rw [args.x0,saved.regs 19 (by decide) (by decide),call.x19]
  · rw [args.x1,saved.regs 21 (by decide) (by decide),call.x21,ptr]
  · rw [args.x2,saved.regs 22 (by decide) (by decide),call.x22,len]
  · rw [args.x8,sp]
  · rw [all.regs 27 (by decide) (by decide),call.x27,arg.x0]

#print axioms Preserved.trans
#print axioms Preserved.unchanged
#print axioms Layout.single
#print axioms invoked
end Fastpq.Security.CarriedNative
