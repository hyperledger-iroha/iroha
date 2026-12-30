import FastpqDeployValidatorFactors
import FastpqDeployRootImage

/-! The same signed key, two actual returned roots and validator success.
Both intervening states are explicit. At word 448 the caller must retain
the bytes left by word 186 outside the strict arithmetic workspace. -/
namespace Fastpq.Security.DeployValidatorRoots
open WideStack (Stack get)
open GuardSave (Bank CPU)
open NoritoProof (Bytes)
open StrictField (Fp)
open AuthenticatedExecution (Evidence)
open GuardCarry (add sub double)
open GuardConstants (unit curve)
open DeployRootSegment (Layout Start left)
open DeployRootPair (pair Outer observe)
open DeployRootImage (Loaded)
open DeployValidatorFactors (Sites plan factors choose)
open DeployValidatorFrames (enter)
open DeployStrictPrepare (Before)
set_option maxRecDepth 16384
set_option maxHeartbeats 230000

def delta (y : Fp) := sub unit (GuardField.once y)
def sum (y : Fp) := add unit (GuardProduct.run curve (GuardField.once y))
def lift (u e : Fp) (roots : Fp × Fp) :=
  factors (GuardPowerMember.liftX u e roots.2) (double roots.1) e

theorem picked (u e : Fp) (a b : Option Fp) (p : Fp × Fp)
    (eq : choose u e (some a) (fun _ => some b) = some (some p)) :
    ∃ z, (a.bind fun i => b.map fun j => (i,j)) = some z ∧ lift u e z = p := by
  cases a with
  | none => cases eq
  | some i =>
    cases b with
    | none => cases eq
    | some j =>
      refine ⟨(i,j),rfl,?_⟩
      exact Option.some.inj (Option.some.inj eq)

variable {sp slide : Nat}

theorem found (l : Layout sp slide) (g : Sites sp slide) (y : Fp) (p : Fp × Fp)
    (ok : DeployValidatorFactors.field g y = some (some p)) :
    GuardCompare.run (delta y) GuardConstants.zero = false ∧
    GuardCompare.run y GuardConstants.zero = false ∧
    ∃ z, pair (left (delta y)) (sum y) = some z ∧ lift (left (delta y)) (sub unit y) z = p := by
  simp only [DeployValidatorFactors.field,DeployValidatorFactors.result l.toLayout] at ok
  split at ok
  · cases ok
  split at ok
  · cases ok
  rename_i d0 y0
  exact ⟨Bool.eq_false_iff.mpr d0,Bool.eq_false_iff.mpr y0,picked _ _ _ _ _ ok⟩

def Factors (key : Bytes) (x y : Fp) (z p : Fp × Fp) : Prop :=
  ∃ w : key.length = 32, GuardCanonical.run key = true ∧
    x = delta (GuardRead.run key w) ∧ y = sum (GuardRead.run key w) ∧
    GuardCompare.run x GuardConstants.zero = false ∧
    GuardCompare.run (GuardRead.run key w) GuardConstants.zero = false ∧
    lift (left x) (sub unit (GuardRead.run key w)) z = p

theorem fromKey (l : Layout sp slide) (g : Sites sp slide) (key : Bytes) (p : Fp × Fp)
    (h : plan g key = some (some p)) :
    ∃ x y z, Factors key x y z p ∧ pair (left x) y = some z := by
  unfold plan at h
  split at h
  · rename_i w
    split at h
    · rename_i c
      obtain ⟨d0,y0,z,v,a⟩ := found l g _ _ h
      exact ⟨_,_,z,⟨w,c,rfl,rfl,d0,y0,a⟩,v⟩
    · cases h
  · cases h

theorem retained {a u t : CPU} {i j : Fp} (eq : Outer sp a u) (v : Before u t sp slide i j) :
    Before a t sp slide i j :=
  ⟨v.start,v.left,v.right,fun n hn => (v.kept n hn).trans (eq n hn)⟩

theorem reached {u : CPU} {z} (obs : observe slide u = some (some z)) :
    u.pc = slide+DeployWords.strictEntry+4*187 := by
  unfold observe at obs
  split at obs
  · cases obs
  split at obs
  · rename_i hit;exact hit
  · cases obs

/-- Quantify over both cut points. The field model connects the two
observed root values to the operands consumed at word 448. -/
def Joined (key : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) :=
  ∃ a x y z p, enter m sp slide r = some a ∧ get a.mem (a.reg 0).toNat 32 = key ∧
    Factors key x y z p ∧ (∃ s, Start sp slide s x y ∧ Outer sp a s) ∧
    ∀ s, Start sp slide s x y → Outer sp a s →
      ∃ u, DeployRootSegment.run slide s = some u ∧
        u.pc = slide+DeployWords.strictEntry+4*187 ∧ observe slide u = some (some z) ∧
        DeployRootPair.Preserved sp s u ∧ Outer sp a u ∧ (∃ t, Before u t sp slide p.1 p.2) ∧
        ∀ t, Before u t sp slide p.1 p.2 →
          ∃ v, DeployValidatorFactors.run slide t = some v ∧
            DeployValidatorReturn.Success m sp r v ∧ get v.mem (r 0).toNat 32 = key

theorem joined {key : Bytes} {m r} (l : Layout sp slide) (loaded : Loaded key m sp slide r)
    (g : Sites sp slide) (h : DeployValidatorFactors.Segment key m r g) : Joined key m sp slide r := by
  obtain ⟨a,p,start,read,got,_,finish⟩ := h
  obtain ⟨x,y,z,inputs,eq⟩ := fromKey l g key p got
  have img := DeployRootImage.entered l loaded.img start
  refine ⟨a,x,y,z,p,start,read,inputs,DeployRootImage.possible l a img x y,?_⟩
  intro s at153 kept
  obtain ⟨u,halt,obs,_,safe⟩ := DeployRootSegment.executed l at153
  rw [eq] at obs
  have outer := kept.trans safe.outer
  exact ⟨u,halt,reached obs,obs,safe,outer,DeployStrictPrepare.possible ..,
    fun t at448 => finish t (retained outer at448)⟩

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    (∀ m b, SignatureRoute.verify m b e.key (SignatureRoute.message d) e.signature = true) ∧
    ∀ m sp slide r, Layout sp slide →
      (Loaded e.key m sp slide r → Joined e.key m sp slide r) ∧
      Joined e.key (DeployRootImage.install m sp slide e.key) sp slide (DeployValidatorInputs.regs r sp)

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨e,w,p,sig,k,a,ok,calls⟩ := DeployValidatorFactors.verified h
  obtain ⟨b,dec,_,_,_,_,_,_,q,point,_⟩ := h.signed
  have same := Option.some.inj (w.symm.trans dec)
  subst b
  refine ⟨e,w,p,sig,k,a,ok,?_⟩
  intro m sp slide r l
  have go (n : Stack) (b : Bank) (input : Loaded e.key n sp slide b) : Joined e.key n sp slide b :=
    joined l input (DeployValidatorFactors.place n b sp slide)
      (calls n sp slide b l.toLayout input.unit input.keyAt _)
  exact ⟨go m r,go _ _ (DeployRootImage.loaded m sp slide r e.key (SignatureInput.strict point).1)⟩

#print axioms picked
#print axioms found
#print axioms fromKey
#print axioms joined
#print axioms verified
end Fastpq.Security.DeployValidatorRoots
