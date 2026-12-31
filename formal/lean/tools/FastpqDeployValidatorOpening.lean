import FastpqDeployOpeningTrace

/-! Bind the actual prologues, encoding, field computation and two
returned roots to the signed wire entry. Only the continuation from
187 to 448 is supplied at the strict caller interface. -/
namespace Fastpq.Security.DeployValidatorOpening
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open DeployOpeningImage (Layout Loaded)
open DeployOpeningTrace (run expected Recovered)
open DeployValidatorFrames (frame)
open DeployValidatorRoots (Factors delta sum lift)
open DeployStrictPrepare (Before)
open DeployRootPair (Outer)
set_option maxRecDepth 16384
set_option maxHeartbeats 260000

def Joined (key : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) : Prop :=
  ∃ w : key.length = 32, ∃ u z,
    let x := GuardRead.run key w
    let p := lift (DeployRootSegment.left (delta x)) (GuardCarry.sub GuardConstants.unit x) z
    run m sp slide r = some u ∧ Recovered sp slide x z u ∧
    Outer sp (frame m sp slide r) u ∧ get u.mem (r 0).toNat 32 = key ∧
    (∃ t, Before u t sp slide p.1 p.2) ∧
    ∀ t, Before u t sp slide p.1 p.2 →
      ∃ v, DeployValidatorFactors.run slide t = some v ∧
        DeployValidatorReturn.Success m sp r v ∧ get v.mem (r 0).toNat 32 = key

variable {sp slide : Nat} {m : Stack} {r : Bank} {key : Bytes}

theorem predicted {x y z p} (inputs : Factors key x y z p)
    (pair : DeployRootPair.pair (DeployRootSegment.left x) y = some z) :
    ∃ w : key.length = 32, expected key (GuardRead.run key w) = some z ∧
      lift (DeployRootSegment.left (delta (GuardRead.run key w)))
        (GuardCarry.sub GuardConstants.unit (GuardRead.run key w)) z = p := by
  obtain ⟨w,c,rfl,rfl,a,b,h⟩ := inputs
  refine ⟨w,?_,h⟩
  have yes : DeployOpening.accepted key (GuardRead.run key w) = true := by
    simp only [DeployOpening.accepted,c,a,b,↓reduceIte];rfl
  rw [expected,DeployStrictExit.selected yes,pair]

theorem joined (l : Layout sp slide) (loaded : Loaded key m sp slide r)
    (g : DeployValidatorFactors.Sites sp slide) (h : DeployValidatorFactors.Segment key m r g) :
    Joined key m sp slide r := by
  obtain ⟨a,p,start,_,got,_,finish⟩ := h
  rw [DeployValidatorFrames.entered,Option.some.injEq] at start
  subst a
  obtain ⟨x,y,z,i,eq⟩ := DeployValidatorRoots.fromKey l.toSegment g key p got
  obtain ⟨w,pair,hp⟩ := predicted i eq
  subst p
  obtain ⟨u,ran,out⟩ := DeployOpeningTrace.executed l w loaded
  rw [pair,DeployOpeningTrace.Output] at out
  obtain ⟨ready,outer⟩ := out
  have bytes : get u.mem (r 0).toNat 32 = key := by
    apply DeployValidatorKey.kept loaded.keyAt
    intro i hi
    exact (outer i (by omega)).trans (DeployValidatorFrames.untouched m sp slide r i (by omega))
  exact ⟨w,u,z,ran,ready,outer,bytes,DeployStrictPrepare.possible ..,
    fun t at448 => finish t (DeployValidatorRoots.retained outer at448)⟩

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    (∀ m b, SignatureRoute.verify m b e.key (SignatureRoute.message d) e.signature = true) ∧
    ∀ m sp slide r, Layout sp slide →
      (Loaded e.key m sp slide r → Joined e.key m sp slide r) ∧
      Joined e.key (DeployOpeningImage.install m sp slide e.key) sp slide (DeployValidatorInputs.regs r sp)

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨e,w,p,sig,k,a,ok,calls⟩ := DeployValidatorFactors.verified h
  obtain ⟨b,dec,_,_,_,_,_,_,_,point,_⟩ := h.signed
  have same := Option.some.inj (w.symm.trans dec)
  subst b
  refine ⟨e,w,p,sig,k,a,ok,?_⟩
  intro m sp slide r l
  have go (n : Stack) (b : Bank) (input : Loaded e.key n sp slide b) : Joined e.key n sp slide b :=
    joined l input (DeployValidatorFactors.place n b sp slide)
      (calls n sp slide b l.toLayout input.unit input.keyAt _)
  exact ⟨go m r,go _ _ (DeployOpeningImage.loaded m sp slide r e.key (SignatureInput.strict point).1)⟩

#print axioms predicted
#print axioms joined
#print axioms verified
end Fastpq.Security.DeployValidatorOpening
