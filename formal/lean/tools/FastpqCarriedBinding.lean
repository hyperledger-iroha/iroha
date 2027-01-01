import FastpqCarriedInvoke

/-! The account routine remains an open call. For every response that
returns to the caller and preserves its borrowed and saved ranges,
classify the reply and derive the bound key and signature pointers
on precisely the successful branch. -/
namespace Fastpq.Security.CarriedNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open AuthorityNative (Initial Witness)
open AuthorityNative.Prefix (Called Borrow)
open DeployFlow.Digest (load)
set_option maxHeartbeats 1050000
set_option maxRecDepth 18000

def Correct (f : Nat) (k : Bytes) (u : CPU) :=
  (u.mem (f+360)).toNat%2 = 0 ∧ get u.mem (f+361) 50 = PaymentDigest.identity k

def Bound (s f : Nat) (sigp tx wp : UInt64) (k : Bytes) (a d : CPU) :=
  Witness s f sigp tx a d wp k ∧ load d.mem (f+848) = tx+456 ∧ load d.mem (f+856) = 0

def Outcome (s f : Nat) (sigp tx wp : UInt64) (k : Bytes) (a u : CPU)
    (post : CPU → Prop) : Prop :=
  ∃ v, Decision.Path s u v ∧
    (v.pc = s+0x109e24194 ↔ Correct f k u) ∧
    (v.pc = s+0x109e2402c ↔ ¬Correct f k u) ∧
    (Correct f k u → ∃ d, Finish.run s v = some d ∧ Bound s f sigp tx wp k a d ∧ post d)

variable {disk : Stack} {s cache f : Nat} {sigp tx wp : UInt64} {sig k : Bytes}
  {z a b c d u v : CPU} {post : CPU → Prop}

theorem compared (args : Arguments s f tx wp k c) (reply : Answer s f sigp tx wp c u) :
    Decision.Matches u ↔ Correct f k u := by
  have l := args.layout.moved reply.stable
  have sp := reply.sp.trans args.sp
  have x27 := (reply.regs 27 (by decide) (by decide)).trans args.transaction
  unfold Decision.Matches Correct
  rw [sp,x27,l.account]

private theorem finished (ok : Checked disk) (x : Initial disk s cache f z sigp tx sig)
    (arg : Called s f sigp tx z a) (l : Layout f a.mem tx wp k)
    (path : Invoke s f sigp tx wp a c) (args : Arguments s f tx wp k c)
    (borrow : Borrow s f sigp tx a.mem c.mem) (reply : Answer s f sigp tx wp c u)
    (res : Decision.Returned s u v) (pc : v.pc = s+0x109e24194) :
    ∃ d, Finish.run s v = some d ∧ Bound s f sigp tx wp k a d := by
  obtain ⟨b,t,_,call,_,_,_,_,mid⟩ := path
  have after : Preserved s f sigp tx wp u v := Preserved.unchanged res.sp res.mem res.regs
  have last := reply.toPreserved.trans after
  have full := mid.trans last
  have image := (((arg.keep.trans borrow).trans last.borrow).image x.image)
  have sp := full.sp.trans call.sp
  have x27 := (last.regs 27 (by decide) (by decide)).trans args.transaction
  have dest : v.reg 24 = (v.sp+560).toUInt64 := by
    rw [full.regs 24 (by decide) (by decide),call.x24,arg.x8,sp]
  have bundle : load v.mem ((v.reg 27).toNat+392) = 0xffffffffffffffff := by
    rw [x27];exact (args.layout.moved last.stable).bundle
  have away := x.away
  obtain ⟨d,back,r⟩ := Finish.returned ok.finish image pc (by rw [sp];exact x.fits)
    (by omega) (by rw [x27];exact x.sigFits) dest
    ((full.regs 19 (by decide) (by decide)).trans call.x19)
    ((full.regs 25 (by decide) (by decide)).trans call.x25) bundle
  exact ⟨d,back,Restore.witnessed x.fits x.away x.descApart x.sigApart arg.sp arg.x0 arg.x8
    l call full.sp full.regs full.save full.borrow full.stable.key r⟩

theorem binding (ok : Checked disk) (x : Initial disk s cache f z sigp tx sig)
    (arg : Called s f sigp tx z a) (l : Layout f a.mem tx wp k)
    (nz : ∃ v ∈ k, v ≠ 0)
    (next : ∀ d, Witness s f sigp tx a d wp k → post d) :
    ∃ c, Invoke s f sigp tx wp a c ∧ Arguments s f tx wp k c ∧
      ∀ u, Answer s f sigp tx wp c u → Outcome s f sigp tx wp k a u post := by
  obtain ⟨c,path,args,keep⟩ := invoked ok x arg l nz
  refine ⟨c,path,args,?_⟩
  intro u reply
  have img := ((arg.keep.trans keep).trans reply.borrow).image x.image
  have pos : u.pc = s+0x109e23f80 := by
    have := img.layout.fits
    rw [reply.pc,args.lr,GuardPowerBytes.repr (by omega)]
  have sp := reply.sp.trans args.sp
  have reg := (reply.regs 27 (by decide) (by decide)).trans args.transaction
  obtain ⟨v,trace,r⟩ := Decision.decided ok.digest ok.compare img pos
    (by rw [sp];exact x.fits) (by rw [reg];exact x.sigFits)
  have hit := r.accepted.trans (compared args reply)
  refine ⟨v,trace,hit,r.rejected.trans (not_congr (compared args reply)),?_⟩
  intro success
  obtain ⟨d,go,proof⟩ := finished ok x arg l path args keep reply r (hit.mpr success)
  exact ⟨d,go,proof,next d proof.1⟩

#print axioms compared
#print axioms binding
end Fastpq.Security.CarriedNative
