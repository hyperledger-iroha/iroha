import FastpqDeployAdmissionEntry
import FastpqDeployNativeRoute
import FastpqDeployAdmissionResult

/-! Follow the BL through the projected verifier into the caller's
two-way result test. The test is independent of X27. Output stores
refer to the X27 actually delivered by the register projection. -/
namespace Fastpq.Security.DeployAdmission
open GuardSave (CPU)
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployNative (Frame Returned)
open DeployConsumer (Image encoding)
open DeployService (Locations)
open SignatureInput (Point decodePoint verifyEd)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open DeployVerify (Work)
open IteratorMapping (Process)
set_option maxHeartbeats 1600000
set_option maxRecDepth 32000
noncomputable section

def Ready (disk m : Stack) (s cache : Nat) : Prop :=
  DeployBind.Ready disk m s (ImportLoader.binder cache)
    (ImportLoader.entry cache .zero) (ImportLoader.entry cache .copy)

def Output (s : Nat) (p : UInt64) : Prop :=
  p.toNat+32 ≤ 2^64 ∧ (p.toNat+32 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ p.toNat)

/-- One execution, including the stack, call site, return state and
conditional stores. Register X8 is the indirect result pointer. -/
structure Run (disk : Stack) (s cache : Nat) (u : Work) (reg : Nat → ImportBinder.Bank)
    (prior : Process) (k sig : Bytes) (msg : Hash) (q : Point) (a t out b : CPU) : Prop where
  call : DeployConsumer.send s a = some t
  address : t.pc = s+DeployReloc.entry
  saved : t.reg 27 = a.reg 27
  inputs : Inputs t k sig msg q
  loaded : ∃ al deep fit, Loaded disk s t (DeployRelink.mapped s cache t al deep fit prior)
  mir : ∀ owner, Mir t k sig msg q owner
  run : DeployCaller.project s t u cache reg prior = some out
  returned : Returned k sig msg t u out
  back : out.pc = pc s 868
  resume : decideReturn s out = some b
  branch : b.pc = pc s (if verifyEd k msg sig then 877 else 872)
  pointer : b.reg 8 = u.volatile 27
  write : Output s (u.volatile 27) →
    ∃ z, result s (verifyEd k msg sig) b = some z ∧ Written s (verifyEd k msg sig) b z

variable {disk : Stack} {s cache : Nat} {a : CPU} {k sig : Bytes} {msg : Hash} {q : Point}

theorem run (ok : check fileSize disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-1216) s) (ready : Ready disk a.mem s cache)
    (frame : Frame a.sp s cache (target s a).reg) (pos : a.pc = pc s 863)
    (key : get a.mem (a.sp+16) 96 = encoding q ++ k)
    (signature : get a.mem (a.reg 22).toNat 64 = sig)
    (message : get a.mem (a.reg 25).toNat 32 = msg.toList)
    (length : (a.reg 24).toNat = 32) (point : decodePoint k = some q)
    (nz : sig.take 32 ≠ DecoderRefinement.writeLE 32 1)
    (u : Work) (reg : Nat → ImportBinder.Bank) (prior : Process) :
    ∃ out b, Run disk s cache u reg prior k sig msg q a (target s a) out b := by
  let t := target s a
  have ptr : (t.reg 0).toNat = a.sp+16 := by
    have := frame.room
    change (a.sp+16).toUInt64.toNat = _
    rw [Nat.toUInt64,UInt64.toNat_ofNat']
    exact Nat.mod_eq_of_lt (by omega)
  have args : Inputs t k sig msg q :=
    ⟨ptr,by rw [ptr];exact key,signature,message,length,point⟩
  have img' : Image disk t.mem (t.sp-1216) s := img
  have called := loaded ok l img' frame args rfl (back img) prior
  obtain ⟨out,exe,ret⟩ := DeployNative.projected (base ok) l img' ready frame
    args.key args.signature args.message args.length args.point args.base nz u reg prior
  have pos' := ret.link.trans (back img)
  have next : Image disk out.mem (t.sp-1216) s := by
    apply img'.kept
    intro i sep
    have : 2576 ≤ t.sp := frame.deep
    exact ret.intact i (by omega)
  let b := decided s out
  have branch : b.pc = pc s (if verifyEd k msg sig then 877 else 872) := by
    simp only [b,decided,ret.verdict]
  have loc : b.reg 8 = u.volatile 27 := ret.x27
  refine ⟨out,b,sent img ok pos,rfl,rfl,args,called,interpreted frame args nz,
    exe,ret,pos',decided_eq next ok pos',branch,loc,?_⟩
  intro good
  rw [← loc] at good
  exact result_eq (a:=b) next ok (verifyEd k msg sig) branch good.1 good.2

#print axioms run
end
end Fastpq.Security.DeployAdmission
