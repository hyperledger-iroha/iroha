import FastpqDeployPointEval
import FastpqDeployDoubleLink

/-! Read the group body, both generator uses and all four arguments
in the mapped frame. Follow its two affine products to the instructions
that overwrite the first coordinate with the comparison bytes. -/
namespace Fastpq.Security.DeployPoint
open SignatureInput
open NoritoProof (Bytes)
open DeployGroup (Products Output runAt consumeAt)
open WideStack (Stack get sp)
open PlatformProcess (allow bytes)
open ScalarMachine (Caller)
open IteratorMapping (Process)
open DeployPadReturn (Access Space)
open DeployService (Resident)
open DeployDouble (linked generator)
open DecoderRefinement (little)
set_option maxRecDepth 30000
set_option maxHeartbeats 1700000

def services := withCode linked generator

theorem implemented {v : DeployMir.Slice} {m : Stack} (h : DeployMir.Halves m v)
    {key : Bytes} (msg : SourceAdmission.Hash) {p : Point} (ok : decodePoint key = some p) :
    DeployMir.Machine.evaluate services m ⟨v,key,msg,p⟩ =
      some (.ok (DeployMir.verdict (v.bytes m) key msg p)) := by
  rw [services,DeployDouble.assembled,DeployDouble.constants]
  exact evaluated h msg ok

structure Fetched (s : Nat) (m : Process) : Prop where
  code : ContextLink.words m (s+DeployReloc.entry+4*245) 5546 =
    linked.map (fun ws => DeployReloc.relocate ws DeployGroup.fixes)
  tables : ∀ i, i = 196 ∨ i = 625 →
    GroupLink.limbs m (GuardControl.address s DeployGroup.entry DeployGroup.text i 1) =
      some generator

variable {a : Caller} {disk b d : Stack} {height s cache : Nat}
    {m proc : Process} {sig key msg : Bytes} {p : Point} {k t : Nat}

theorem fetched (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (live : Resident a s cache b m d) : Fetched s m := by
  refine ⟨(DeployGroup.group img ok live).trans DeployDouble.deployed.symm,?_⟩
  intro i hi
  obtain ⟨lo,hi'⟩ := DeployGroup.addresses (s:=s) img.layout.page
  rw [DeployDouble.constants]
  rcases hi with rfl|rfl
  · rw [lo,DeployGroup.generator img ok live]
  · rw [hi',DeployGroup.generator img ok live]

def Consumed (s : Nat) (a : Caller) (frame : Process) (sig : Bytes) (k : Nat) (p : Point) : Prop :=
  let t := little (sig.drop 32)
  Fetched s frame ∧
  AffineFrame.args a (bytes frame) = (k,opposite p,t) ∧
  ∀ lr, ∃ q, consumeAt s a lr frame = some q ∧
    services.group k (opposite p) t = some q.point ∧
    services.compress q.point = some (compress (add (scale k (opposite p)) (scale t basePoint))) ∧
    Written s a sig q

private theorem bindPoint (x : Option Products) :
    x.map Products.point = x.bind (fun p => some p.point) := by cases x <;> rfl

private theorem allowed {v : Bool} (h : v = true) :
    (guard v : Option Unit) = some () := by simp only [guard,h,↓reduceIte,Option.pure_def]

private theorem byWords (ws table : List Nat) (k : Nat) (p : Point) (t : Nat) :
    (DeployGroup.evaluate ws table table (fun _ => 0) SignatureExit.scratch p k t).map
      Products.point = compute (some ws) table k p t := by
  rw [compute,Option.bind_eq_bind,Option.bind_some,bindPoint]
  rfl

theorem projected (ref : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (k : Nat) (p : Point) (t : Nat) :
    SignatureExit.group proc s (k,p,t) = services.group k p t := by
  change GroupPath.projected proc s (fun _ => 0) SignatureExit.scratch p k t =
    compute linked generator k p t
  rw [DeployDouble.assembled,DeployDouble.constants,← DeployGroup.evaluate_eq ref valid]
  exact byWords _ _ _ _ _

theorem mapped (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (live : Resident a s cache b m d) (room : Space a s cache) (acc : Access a m)
    (deep : 2560 ≤ a.sp)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat)
    (ref : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (lr : UInt64) (k t : Nat) (p : Point)
    (args : AffineFrame.args a (bytes m) = (k,p,t)) :
    (consumeAt s a lr m).map Output.point = services.group k p t ∧
    ∀ q, consumeAt s a lr m = some q → q.products.Valid ∧ DeployGroup.Delivered a s cache b m lr q := by
  have wr := acc true (sp a+512) 64 (by omega) (by omega)
  have rd := acc false (sp a+32) 32 (by omega) (by omega)
  have pt := acc false (sp a+304) 64 (by omega) (by omega)
  have sc := acc false (sp a) 32 (by omega) (by omega)
  have call : consumeAt s a lr m = runAt a m s lr (k,p,t) := by
    unfold consumeAt DeployGroup.argumentsAt
    refine DeployWide.bindAt (allowed wr) ?_
    refine DeployWide.bindAt (allowed rd) ?_
    refine DeployWide.bindAt (allowed pt) ?_
    exact DeployWide.bindAt (allowed sc) (congrArg (runAt a m s lr) args)
  have rt := DeployGroup.runAt_eq img ok room acc live sep deep lr (k,p,t)
  rw [call]
  constructor
  · have eq := DeployGroup.run_eq img ok live ref valid (k,p,t)
    rw [← rt.result,Option.map_map] at eq
    exact eq.trans (projected ref valid k p t)
  · intro q h
    refine ⟨DeployGroup.run_valid (args:=(k,p,t)) (m:=m) (s:=s) ?_,rt.effects q h⟩
    rw [← rt.result,h,Option.map_some]

theorem consumed (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (live : Resident a s cache b m d) (room : Space a s cache) (acc : Access a m)
    (deep : 2560 ≤ a.sp)
    (sep : (a.reg 1).toNat+32 ≤ ReturnFrame.groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat)
    (ref : GroupLink.Mapped proc s) (valid : ScalarLink.Valid s)
    (borrow : ChallengeInputs.Borrow a b sig key msg)
    (head : get (bytes m) (a.reg 1).toNat 32 = sig.take 32)
    (point : decodePoint key = some p)
    (args : AffineFrame.args a (bytes m) = (k,opposite p,little (sig.drop 32)))
    (hk : k < order) (small : little (sig.drop 32) < order) :
    Consumed s a m sig k p := by
  refine ⟨fetched img ok live,args,?_⟩
  intro lr
  obtain ⟨run,kept⟩ := mapped img ok live room acc deep sep ref valid lr _ _ _ args
  obtain ⟨x,hx,pack⟩ := computed point hk small
  rw [← DeployDouble.assembled,← DeployDouble.constants] at hx
  obtain ⟨out,hout,same⟩ := Option.map_eq_some_iff.mp (run.trans hx)
  subst x
  obtain ⟨v,frame⟩ := kept out hout
  have good : DeployGroup.ValidOutput a s cache b sig lr out :=
    ⟨v,frame.live,frame.acc,frame.head.trans head,frame.restored,frame.xy⟩
  exact ⟨out,hout,hx,pack,written img ok borrow sep good⟩

#print axioms implemented
#print axioms fetched
#print axioms projected
#print axioms mapped
#print axioms consumed
end Fastpq.Security.DeployPoint
