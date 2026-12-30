import FastpqDeployDalekBranch
import FastpqDeployDalekPages
import FastpqDeployDalekGraph
import FastpqDeployDalekLoop
import FastpqDeployDalekOperands
import FastpqDeployDalekProjection

/-! Bind the diagnostic model to the same signed bytes as the strict
validator. Check the linked destinations, frame reservations, loop and
field operands separately from the observation of the returned code. -/
namespace Fastpq.Security.DeployDalekValidator
open DeployDalekGraph
open DeployDalekOperands (Prepared inputs outputs chosen valueY)
open DeployDalekMachine (State half)
open DeployDalekCalls (decompressed diagnostic)
open DeployDalekDecode (tables sites localSites)
open StrictField (Loose Limbs value)
open DeployDiagnosticFrame (Layout Loaded)
open DeployValidatorStatus (Returned)
open AuthenticatedExecution (Evidence)
open GuardControl (invokes target)
open NoritoProof (Bytes)
open WideStack (Stack)
set_option maxHeartbeats 1600000
set_option maxRecDepth 25000

def siteTrace (f : Fn) (i n : Nat) :=
  (code f)[i-1]? = some (0x52800001+32*n) ∧
  ∀ (s t : State) (m : Nat), s.g.size = 32 → s.x 1%half = n →
    (DeployDalekLoop.Trace s m t ↔ m = n ∧ t = DeployDalekCalls.repeatBody n s)

theorem atSite {f : Fn} {i n : Nat} (site : (f,i,n) ∈ counts) : siteTrace f i n := by
  have h := List.all_eq_true.mp countSites.1 (f,i,n) site
  simp only [Bool.and_eq_true,decide_eq_true_eq] at h
  exact ⟨(loop site).1,fun _ _ _ width count =>
    DeployDalekLoop.exactTrace width count h.1.2⟩

def reserveAt (f : Fn) (i : Nat) :=
  ((((allocations (code f)).filter (fun t => t.1 < i)).map Prod.snd).sum).toNat

/-- Measure a stack by following the linked targets and summing the SP
changes read from the words up to each active call. -/
inductive Active (slide : Nat) : Fn → Nat → Prop where
  | pc (f : Fn) (i : Nat) (pos : i < (code f).length) : Active slide f (reserveAt f i)
  | call {f g : Fn} {i n : Nat}
      (site : (i,slide+entry g) ∈ invokes (slide+entry f) (code f))
      (below : Active slide g n) : Active slide f (reserveAt f i+n)
  | jump {g : Fn} {n : Nat}
      (dst : target (slide+entry .ctEq+4*213) (code .ctEq)[213]! = slide+entry g)
      (below : Active slide g n) : Active slide .ctEq (reserveAt .ctEq 213+n)

theorem active_iff (slide : Nat) (f : Fn) (n : Nat) : Active slide f n ↔ Usage f n := by
  constructor
  · intro stack
    induction stack with
    | pc f i pos =>
      rw [reserveAt,atWord]
      exact .atPc f i pos
    | call site _ ih =>
      rw [reserveAt,atWord]
      exact .call ((closed slide _ _ _).mp site) ih
    | @jump g n dst _ ih =>
      rw [reserveAt,atWord]
      have e := unique (Nat.add_left_cancel (dst.symm.trans (tail slide).1))
      subst g
      exact .tail ih
  · intro h
    induction h with
    | atPc f i pos =>
      simpa only [reserveAt,atWord] using Active.pc (slide:=slide) f i pos
    | call site _ ih =>
      simpa only [reserveAt,atWord] using Active.call ((closed slide _ _ _).mpr site) ih
    | tail _ ih =>
      simpa only [reserveAt,atWord] using Active.jump (tail slide).1 ih

theorem space {slide sp n : Nat} {f : Fn} (h : Active slide f n) (room : 2176 ≤ sp) :
    n ≤ 1840 ∧ 336 ≤ sp-n ∧ sp-2176 ≤ sp-n ∧ (sp-n)%16 = sp%16 :=
  reserved ((active_iff slide f n).mp h) room

structure Control (slide : Nat) : Prop where
  words : tables.map (fun row => localSites row.2) = sites ∧
    (tables.map (fun row => row.2.length)).sum = 2249
  branches : ∀ f, ((code f).zipIdx.filterMap fun (w,i) => GuardControl.localJump i w) = jumps f
  ends : ∀ f, depth f ((code f).length-1) = 0 ∧
    (code f).getLast? = some (if f = .ctEq then 0x140018d3 else 0xd65f03c0)
  validatorCalls :
    target (slide+DeployWords.validateEntry+4*31) DeployWords.validate[31]! =
      slide+entry .decompress ∧
    target (slide+DeployWords.validateEntry+4*54) DeployWords.validate[54]! =
      slide+entry .smallOrder
  directCalls : ∀ f g i, (i,slide+entry g) ∈ invokes (slide+entry f) (code f) ↔ (i,g) ∈ calls f
  callees : ∀ f i dst, (i,dst) ∈ invokes (slide+entry f) (code f) →
    ∃ g, (i,g) ∈ calls f ∧ dst = slide+entry g
  finalBranch : target (slide+entry .ctEq+4*213) (code .ctEq)[213]! =
    slide+entry .blackBox ∧ depth .ctEq 213 = 0
  literals : ∀ f i k a, (f,i,k,a) ∈ literalSites →
    GuardControl.address slide (entry f) (code f) i k = slide+a
  space : ∀ f n sp, Active slide f n → 2176 ≤ sp →
    n ≤ 1840 ∧ 336 ≤ sp-n ∧ sp-2176 ≤ sp-n ∧ (sp-n)%16 = sp%16
  peaks : Active slide .decompress 1840 ∧ Active slide .smallOrder 928
  interFunction : DeployDalekBranch.Certificate slide
  literalPairs : ∀ f i k dst, (f,i,k,dst) ∈ literalSites →
    ∃ s ∈ DeployDalekPages.pairs, s.row = (f,i,k,dst) ∧ DeployDalekPages.Linked slide s
  countsUsed : ∀ f, callers f = (counts.filter fun c => c.1 = f).map fun c => c.2.1
  trace : ∀ f i n, (f,i,n) ∈ counts → siteTrace f i n

theorem linked (slide : Nat) (pages : slide%4096 = 0) : Control slide :=
  ⟨DeployDalekDecode.covered,branches,balanced,validator slide, closed slide, noExternal slide,
   tail slide,relocated pages,fun _ _ _ => space,
   ⟨(active_iff _ _ _).mpr peaks.1,(active_iff _ _ _).mpr peaks.2⟩,
   DeployDalekBranch.certified slide pages,fun _ _ _ _ => DeployDalekPages.complete slide pages,
   loops,fun _ _ _ => atSite⟩

structure Checked (key : Bytes) : Prop where
  link : ∀ slide, slide%4096 = 0 → Control slide
  inputWords : DeployDalekStep.code = some DeployDalekStep.ops ∧
    DeployDalekStep.words = DeployDalekStep.ops.map DeployDalekStep.encode ∧ DeployDalekStep.ops.length = 118
  operands : ∃ y u v, Prepared key y u v
  coordinates : ∃ last, key.drop 31 = [last] ∧ ∀ x : Limbs, Loose x →
    ∃ a t, outputs key x last = some (a,t) ∧ Loose a ∧ Loose t ∧
      value a = chosen key x ∧ value t = SignatureInput.mul (chosen key x) (valueY key)
  decision : GuardDecision.proceeds (DeployDalekProjection.code key (decompressed key)) = true ↔
    ∃ p, SignatureInput.decodePoint key = some p
  status : ∀ scratch q m sp slide r, Layout sp slide → Loaded key m sp slide r →
    ∃ v, DeployDalekProjection.run scratch q m sp slide r = some v ∧
      Returned m sp r v (DeployDalekProjection.code key (decompressed key)) ∧
      WideStack.get v.mem (r 0).toNat 32 = key
  trace : ∀ scratch q m sp slide r a b, Layout sp slide → Loaded key m sp slide r →
    diagnostic key = some (a,b) →
    ∃ v, DeployDalekProjection.run scratch q m sp slide r = some v ∧
      Returned m sp r v (GuardDecision.result key a b) ∧
      WideStack.get v.mem (r 0).toNat 32 = key

theorem checked (key : Bytes) (w : key.length = 32) : Checked key :=
  ⟨linked,⟨DeployDalekStep.decoded,DeployDalekStep.linked⟩,⟨_,_,_,DeployDalekOperands.ready key w⟩,DeployDalekOperands.coordinates key w,
   DeployDalekProjection.point key,
   fun s q _ _ _ _ l h => DeployDalekProjection.executed s q l w h,
   fun s q _ _ _ _ _ _ l h => DeployDalekProjection.returned s q l w h⟩

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∃ a, SignedWire.decode raw = some a ∧ d.tx.payloadBytes = a.payload ∧
    d.tx.signature = a.signature ∧ d.tx.witness = .ed25519 a.key ∧
    PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧
    Checked a.key ∧ GuardDecision.proceeds (DeployDalekProjection.code a.key
      (decompressed a.key)) = true

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨a,w,p,sig,k,b,_,_,q,got,_⟩ := h.signed
  have valid := checked a.key (SignatureInput.strict got).1
  exact ⟨a,w,p,sig,k,b,valid,valid.decision.mpr ⟨q,got⟩⟩

#print axioms active_iff
#print axioms space
#print axioms atSite
#print axioms linked
#print axioms checked
#print axioms verified
end Fastpq.Security.DeployDalekValidator
