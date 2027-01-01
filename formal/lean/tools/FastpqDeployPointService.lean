import FastpqDeployPointFrame

/-! Follow the pending caller through the same padding return and
reduction. The affine setup fixes the inputs of the group calculation.
The returned image supplies the comparison and its source address. -/
namespace Fastpq.Security.DeployPoint
open WideStack (Stack get sp)
open PlatformProcess (bytes)
open DeployConsumer (Image Args AtVerifier adapterRegs toVerifier)
open ScalarMachine (Caller)
open IteratorMapping (Process)
open DeployService (Locations Space)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput
open DecoderRefinement (little writeLE)
open GuardSave (CPU)
open DeployCaller (Outcome Pending)
open DeployNegate (state)
set_option maxRecDepth 30000
set_option maxHeartbeats 1900000

def Reached (s : Nat) (a : Caller) (pending : Pending) (p : Point)
    (sig k : Bytes) (msg : Hash) : Prop :=
  ∃ frame, Consumed s a frame sig (challenge k msg (sig.take 32)) p ∧
    ∀ lr, DeployGroup.calculate s a lr pending.mem pending.cpu = DeployGroup.consumeAt s a lr frame

theorem challenge_eq {k r : Bytes} (msg : Hash) (key : k.length = 32) (width : r.length = 32) :
    DeployWide.digest (state (Sha.pad (r ++ k ++ msg.toList))) = challenge k msg r := by
  have h := (DeployDigest.reached width key msg).symm.trans (DeployDigest.result width key msg)
  have digest : WideStack.lanes (state (Sha.pad (r ++ k ++ msg.toList))) =
      Sha.digest (r ++ k ++ msg.toList) := Option.some.inj h
  rw [DeployWide.digest,digest]
  rfl

theorem supplied {a : Caller} {s : Nat} {x frame : Process} {p : Point} {k sig : Bytes}
    {c : Nat} (point : decodePoint k = some p) (hc : c < order)
    (stored : DeployNegate.Stored s a x frame p)
    (digest : get (bytes frame) (AffineFrame.ptr a).challenge 32 = writeLE 32 c)
    (tail : get (bytes frame) (AffineFrame.ptr a).scalar 32 = sig.drop 32) :
    AffineFrame.args a (bytes frame) = (c,opposite p,little (sig.drop 32)) := by
  have negBound : neg p.x < prime := Nat.mod_lt _ (by decide)
  rw [AffineFrame.args,digest,stored.low,stored.high,tail,
    CompactFields.little_write 32 c (Nat.lt_trans hc (by decide)),
    AffineArgs.read _ negBound,AffineArgs.read _ (AffineArgs.decoded point).2.1,
    AffineArgs.point point]

theorem reached {reg : Nat → ImportBinder.Bank} {pending : Pending} {t : DeployCaller.State}
    {a : Caller} {s cache height : Nat} {disk b d : Stack} {m proc : Process}
    {sig k : Bytes} {msg : Hash} {p : Point}
    (img : Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (room : DeployPadReturn.Space a s cache)
    (h : Outcome a s cache b d sig k msg.toList reg m pending t)
    (point : decodePoint k = some p) (coords : SignatureExit.coordinates a b = p)
    (borrow : ChallengeInputs.Borrow a b sig k msg.toList)
    (deep : 2560 ≤ a.sp)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat)
    (ref : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (small : little (sig.drop 32) < order) : Reached s a pending p sig k msg := by
  obtain ⟨pad,red,out,drive,_,reduce,stored,_,_,digest,tail,last⟩ :=
    DeployNegate.reached img ok room h point coords
  obtain ⟨u,_,live,acc,_,_,_,keep,go⟩ := DeployPadReturn.delivered img ok h.live room
    h.acc pending.cpu h.cpu h.seed h.block
  have same := Option.some.inj (drive.symm.trans (go _))
  subst u
  obtain ⟨keyLive,sc,head⟩ := keep h.key
  let st := state (Sha.pad (sig.take 32 ++ k ++ msg.toList))
  obtain ⟨v,r⟩ := DeployWide.reduced img ok room acc live st
  have eq : red = v := congrArg DeployWide.Result.proc (Option.some.inj (reduce.symm.trans r.run))
  subst v
  have key' := DeploySig.reduced r keyLive
  obtain ⟨frame,_,ready⟩ := DeploySig.affine_ready img ok r.acc r.live key'.rd key'.eq
    (by have := key'.apart;omega) (r.keep.trans (sc.trans h.scalar)) r.scalar
  have aligned := Option.some.inj (stored.run.symm.trans ready.run)
  subst frame
  obtain ⟨_,resident⟩ := ready.live room
  have away := sep
  unfold ReturnFrame.groupSP at away
  have kept := (ready.keep32 (a.reg 1).toNat (by omega)).trans
    ((r.keep32 (a.reg 1).toNat (by omega)).trans ((head _ (by omega)).trans h.head))
  have width : (sig.take 32).length = 32 := by rw [← borrow.signature]; simp [WideStack.get]
  rw [challenge_eq msg (strict point).1 width] at digest
  have hk : challenge k msg (sig.take 32) < order := Nat.mod_lt _ (by decide)
  have args := supplied (sig:=sig) point hk stored digest (tail.trans h.scalar)
  exact ⟨out,consumed img ok resident room (r.acc.same ready.perm) deep sep ref valid
    borrow kept point args hk small,last⟩

noncomputable section
def AtEntry (s cache : Nat) (t : CPU) (prior : Process) (k sig : Bytes) (msg : Hash)
    (q : Point) : Prop :=
  (∀ size lib, DeployObject.certify size lib = true →
    ∃ ws rows, DeployObject.extract size lib = some (ws,rows) ∧
      (ws.drop 245).take 5546 = DeployDouble.object.flatten ∧ rows.take 4 = DeployDouble.rows) ∧
  ∃ al deep fit mid,
    let a := DeployVerify.caller t al deep fit
    let m := DeployRelink.mapped s cache t al deep fit prior
    DeploySig.stage s a m = some mid ∧
    (little (sig.drop 32) < order →
      DeploySig.gate mid (sp a) (s+DeployReloc.entry+4*13) = some (52,1,0,4) ∧
      ∀ reg, ∃ pending,
        DeployCaller.execute s a mid reg (DeployCaller.scratch a t.mem sig reg) = some pending ∧
        Reached s a pending q sig k msg)

theorem atEntry {disk m : Stack} {p s cache : Nat} {k sig : Bytes} {msg : Hash}
    {u : DeployVerify.Work} {q : Point} {t : CPU}
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (l : Locations s cache) (gap : Space p s cache)
    (img : Image disk m (p+4096) s)
    (args : Args k sig msg.toList m (p+4096) s (adapterRegs p))
    (ready : DeployBind.Ready disk m s (ImportLoader.binder cache)
      (ImportLoader.entry cache .zero) (ImportLoader.entry cache .copy))
    (point : decodePoint k = some q)
    (go : toVerifier m (p+4096) s (adapterRegs p) u.first u.second u.slots u.scratch u.regs = some t)
    (entry : AtVerifier k sig msg.toList (p+4096) s (adapterRegs p) q t) (prior : Process) :
    AtEntry s cache t prior k sig msg q := by
  obtain ⟨al,deep,fit,mid,_,stage,gate,_⟩ := DeployScalar.atEntry ok l gap img args point go entry prior
  refine ⟨fun _ _ h => DeployDouble.archived h,al,deep,fit,mid,stage,?_⟩
  intro small
  constructor
  · rw [← gate.gate,gate.completed,decide_eq_true small]
    rfl
  intro reg
  obtain ⟨_,_,calls⟩ := DeployConsumer.delivered img args (DeployConsumer.passed img args go)
  obtain ⟨t',other,_,inputs,here⟩ := calls u.first u.second u.slots u.scratch u.regs
  have same := Option.some.inj (other.symm.trans go)
  subst t'
  have ptr := DeployVerify.pointers img args go
  obtain ⟨_,_,_,borrow,coords,_⟩ := DeployVerify.borrowed here inputs entry point ptr
  let a := DeployVerify.caller t al deep fit
  have clear := DeployService.clear gap entry.stack entry.buffer ptr.1 ptr.2 al deep fit
  have resident := DeployService.placed l clear t.mem
    (DeployPadReturn.extra a t.mem (DeploySig.extra a t.mem prior))
  have room : DeployPadReturn.Space a s cache := DeployPadReturn.space gap entry.stack
  have space := DeploySig.space gap entry.stack entry.buffer ptr.1 ptr.2 al deep fit
  obtain ⟨rd,data,keyRead,keyBytes⟩ := DeploySig.mapped space t.mem prior
  have access := DeployPadReturn.access room t.mem (DeploySig.extra a t.mem prior)
  have moved := DeployBind.moved ok l.page l.fit ready (DeployBind.frame img args go)
  have src : DeployService.Source disk t.mem a s cache := ⟨ok,l,clear,moved⟩
  have valid : ScalarLink.Valid s := by
    have bound : s+0x118d08000 ≤ 2^64 := here.layout.fits
    refine ⟨here.layout.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  obtain ⟨mid',pending,_,_,started,_,_,_,h⟩ := DeployCaller.executed src here borrow resident room
    access (space.coordinates keyRead keyBytes) rd data (GroupLink.mapped u.other u.prior valid)
    valid reg (DeployCaller.scratch a t.mem sig reg)
  have eq := Option.some.inj (started.symm.trans stage)
  subst mid'
  have sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat := by
    have wide : (a.reg 1).toNat+64 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat :=
      DeployPadReturn.signatureHelperOutside space borrow
    omega
  exact ⟨pending,h.run,reached here ok room h point coords borrow deep sep
    (GroupLink.mapped u.other u.prior valid) valid small⟩

#print axioms challenge_eq
#print axioms supplied
#print axioms reached
#print axioms atEntry
end
end Fastpq.Security.DeployPoint
