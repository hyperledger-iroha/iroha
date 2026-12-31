import FastpqDeployLift

/-! Decide the strict key check from the validator's entry state. On
failure we stop at the diagnostic branch. On success we return through
the saved link register. No intermediate register file is an input. -/
namespace Fastpq.Security.DeployValidatorDecision
open GuardSave (CPU Bank)
open WideStack (Stack get)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open DeployOpeningImage (Layout)
open DeployLiftFrame (Loaded)
open DeployLiftDecision (Result eval finish)
open DeployValidatorReturn (Success)
set_option maxRecDepth 16384
set_option maxHeartbeats 260000

def resume (slide : Nat) (t : CPU) :=
  if t.pc = slide+DeployWords.strictEntry+4*187 then
    (DeployLift.run slide t).bind (finish slide)
  else some t

def run (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployOpeningTrace.run m sp slide r).bind (resume slide)

def check (m : Stack) (sp slide : Nat) (r : Bank) :=
  (run m sp slide r).map fun v => v.reg 0 == 0xffffffffffffffff

variable {key : Bytes} {m : Stack} {sp slide : Nat} {r : Bank} {u v : CPU} {b : Bool}

theorem resumed {x : StrictField.Fp} {z : DeployRootPair.Roots}
    (l : Layout sp slide) (h : Loaded key m sp slide r)
    (out : DeployOpeningTrace.Output m sp slide r x u z) :
    ∃ v, resume slide u = some v ∧ Result m sp slide r v (eval x z) := by
  cases z with
  | none =>
    obtain ⟨d,_⟩ := out
    have ne : u.pc ≠ slide+DeployWords.strictEntry+4*187 := by
      rw [d.pc]; unfold DeployWords.strictEntry DeployWords.validateEntry; omega
    exact ⟨u,by simp only [resume,ne,↓reduceIte],.refused d⟩
  | some z =>
    obtain ⟨a,eq⟩ := out
    obtain ⟨t,ht,before⟩ := DeployLift.executed l (h.img.entered l eq) a
    obtain ⟨v,hv,res⟩ := DeployLiftDecision.finished (x:=x) (z:=z) l.toLayout h.input.unit eq before
    exact ⟨v,by rw [resume,DeployStrictExit.selected a.pc,ht,Option.bind_some,hv],res⟩

theorem kept (h : Loaded key m sp slide r) (res : Result m sp slide r v b) :
    get v.mem (r 0).toNat 32 = key := by
  apply DeployValidatorKey.kept h.input.keyAt
  cases res with
  | passed g => exact g.outside
  | refused g => exact g.outside

theorem tag (res : Result m sp slide r v b) : (v.reg 0 == 0xffffffffffffffff) = b := by
  cases res with
  | passed g => rw [g.tag]; rfl
  | refused g => rw [g.tag]; rfl

theorem executed (l : Layout sp slide) (w : key.length = 32) (h : Loaded key m sp slide r) :
    ∃ v, run m sp slide r = some v ∧ Result m sp slide r v (GuardDecision.strict key) ∧
      get v.mem (r 0).toNat 32 = key := by
  obtain ⟨u,hu,out⟩ := DeployOpeningTrace.executed l w h.input
  obtain ⟨v,hv,res⟩ := resumed l h out
  rw [DeployLiftDecision.decideKey key w] at res
  exact ⟨v,by rw [run,hu,Option.bind_some,hv],res,kept h res⟩

theorem correct (l : Layout sp slide) (w : key.length = 32) (h : Loaded key m sp slide r) :
    check m sp slide r = some (StrictSource.strict key) := by
  obtain ⟨v,hv,res,_⟩ := executed l w h
  rw [check,hv,Option.map_some,tag res,GuardDecision.strict_eq]

theorem point (l : Layout sp slide) (w : key.length = 32) (h : Loaded key m sp slide r) :
    check m sp slide r = some true ↔ ∃ p, SignatureInput.decodePoint key = some p := by
  rw [correct l w h,Option.some.injEq,← GuardDecision.strict_eq,GuardDecision.point]

def Accepted (key : Bytes) (m : Stack) (sp slide : Nat) (r : Bank) : Prop :=
  check m sp slide r = some true ∧ ∃ v, run m sp slide r = some v ∧
    Success m sp r v ∧ get v.mem (r 0).toNat 32 = key

theorem accepted (l : Layout sp slide) (w : key.length = 32) (h : Loaded key m sp slide r)
    (ok : ∃ p, SignatureInput.decodePoint key = some p) : Accepted key m sp slide r := by
  obtain ⟨v,hv,res,bytes⟩ := executed l w h
  rw [(GuardDecision.point key).mpr ok] at res
  cases res with
  | passed g => exact ⟨(point l w h).mpr ok,v,hv,g,bytes⟩

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    (∀ m b, SignatureRoute.verify m b e.key (SignatureRoute.message d) e.signature = true) ∧
    ∀ m sp slide r, Layout sp slide →
      (Loaded e.key m sp slide r → Accepted e.key m sp slide r) ∧
      Accepted e.key (DeployLiftFrame.install m sp slide e.key) sp slide (DeployValidatorInputs.regs r sp)

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨e,w,p,sig,k,a,ok,_,q,got,_⟩ := h.signed
  refine ⟨e,w,p,sig,k,a,by rw [← sig]; exact ok,?_⟩
  intro m sp slide r l
  have width := (SignatureInput.strict got).1
  exact ⟨fun input => accepted l width input ⟨q,got⟩,
    accepted l width (DeployLiftFrame.loaded m sp slide r e.key width) ⟨q,got⟩⟩

#print axioms resumed
#print axioms executed
#print axioms correct
#print axioms point
#print axioms accepted
#print axioms verified
end Fastpq.Security.DeployValidatorDecision
