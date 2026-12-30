import FastpqDeployDiagnosticBody
import FastpqDeployDiagnosticFrame
import FastpqDeployDiagnosticZero

/-! Run the validator from its entry to RET under the normal-return
contracts of the two diagnostic calls. The success bit is independent of
all responses, comparison words, scratch bytes and incoming registers. -/
namespace Fastpq.Security.DeployValidatorStatus
open GuardSave (Bank CPU set saved reload)
open WideStack (Stack get)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open GuardBuffer (Effects)
open DeployDiagnosticFrame (Layout Loaded)
open DeployDiagnosticBody (pc tagOf)
open DeployWords (oneEntry weightsEntry)
open DeployOpeningReject (Diagnostic)
open DeployStrictExit (selected)
set_option maxRecDepth 16384
set_option maxHeartbeats 380000

def diagnostic (e : Effects) (slide : Nat) (s : CPU) :=
  ((DeployDiagnosticZero.run slide s).bind (DeployDiagnosticBody.run e slide)).bind
    (DeployValidate.leave slide)

def continueAt (e : Effects) (slide : Nat) (s : CPU) :=
  if s.reg 0 = 0 then diagnostic e slide s else some s

def run (e : Effects) (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployValidatorDecision.run m sp slide r).bind (continueAt e slide)

def accepts (e : Effects) (m : Stack) (sp slide : Nat) (r : Bank) :=
  (run e m sp slide r).map fun t => GuardDecision.proceeds (t.reg 0)

structure Returned (m : Stack) (sp : Nat) (r : Bank) (v : CPU) (x : UInt64) : Prop where
  stack : v.sp = sp+1216
  ret : v.pc = (r 30).toNat
  value : v.reg 0 = x
  restored : ∀ i, 19 ≤ i → i ≤ 30 → v.reg i = r i
  outside : ∀ i, i < sp+816-2176 ∨ sp+1216 ≤ i → v.mem i = m i

def status (e : Effects) (sp : Nat) (key : Bytes) (b : Bool) :=
  GuardDecision.status b (key.all (· == 0)) (tagOf e (sp+816) key)
    (GuardCanonical.run key) (GuardStatus.small e key)

variable {sp slide : Nat} {r : Bank} {key : Bytes} {m : Stack} {s t u : CPU}

theorem restore (a : Bank) (p : ∀ i, 19 ≤ i → i ≤ 29 →
    a i = DeployValidatorFrames.bank r sp slide i) :
    ∀ i, 19 ≤ i → i ≤ 30 → reload a (saved r) i = r i := by
  intro i lo hi
  by_cases h : i = 30
  · subst i; rfl
  by_cases k : i = 29
  · subst i; rfl
  by_cases j : i = 20
  · subst i; rfl
  by_cases x : i = 19
  · subst i; rfl
  simp only [reload,GuardSave.set,h,k,j,x,↓reduceIte,p i lo (by omega),
    DeployValidatorFrames.bank,DeployValidate.active]

theorem exit {x : UInt64} (d : Diagnostic m sp slide r s) (a : t.sp = s.sp)
    (b : t.mem = s.mem) (c : ∀ i, 19 ≤ i → i ≤ 30 → t.reg i = s.reg i)
    (o : DeployDiagnosticBody.Exit slide t u x) :
    ∃ v, DeployValidate.leave slide u = some v ∧ Returned m sp r v x := by
  have stk := o.stack.trans (a.trans d.stack)
  have same := o.mem
  rw [b,a,d.stack] at same
  have intact : DeployValidate.Intact m u.sp r u.mem := by
    rw [stk]
    exact fun i lo hi => (same i (.inr lo)).trans (d.intact i lo hi)
  refine ⟨_,DeployValidate.left m r slide u o.at64 intact,?_,rfl,o.value,
    restore _ (sp:=sp) (slide:=slide) ?_,?_⟩
  · change u.sp+400 = _
    rw [stk]
  · exact fun i lo hi => (o.regs i lo hi).trans
      ((c i lo (by omega)).trans (d.restored i lo (by omega)))
  · exact fun i hi => (same i (by omega)).trans (d.outside i (by omega))

theorem refused (e : Effects) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) (d : Diagnostic m sp slide r s) :
    ∃ v, diagnostic e slide s = some v ∧ Returned m sp r v (status e sp key false) := by
  have eq (i : Nat) (hi : i < sp+816-2176 ∨ sp+1216 ≤ i) := d.outside i (by omega)
  obtain ⟨bytes,weights⟩ := h.kept l eq
  have ptr : s.reg 19 = r 0 := d.restored 19 (by decide) (by decide)
  obtain ⟨t,ht,pos,a,b,c⟩ := DeployDiagnosticZero.executed l.pages d.pc w
    (by rw [ptr];exact bytes) weights
  have stk := a.trans d.stack
  have arg := (c 19 (by decide) (by decide)).trans ptr
  have input : DeployDiagnosticBody.Input slide t key := by
    have top := l.safeWeights
    have sep := l.oneSep
    refine ⟨?_,by rw [stk];exact l.deep,l.pages,?_,?_,?_,?_,?_,?_⟩
    · rw [stk,c 29 (by decide) (by decide),d.restored 29 (by decide) (by decide)]
      have := l.room
      exact GuardPowerBytes.repr (n:=sp+816+384) (by omega)
    · unfold pc DeployWords.validateEntry;unfold weightsEntry at top;omega
    · rw [arg];exact h.input.input.keyAt.fits
    · rw [arg,stk];have := h.ptr;omega
    · rw [stk];omega
    · rw [b]
      refine Eq.trans ?_ h.input.input.img.one
      apply List.map_congr_left
      intro i hi
      have := List.mem_range.mp hi
      exact eq _ (by omega)
    · rw [arg,b];exact bytes
  obtain ⟨u,hu,out⟩ := DeployDiagnosticBody.executed e input w pos
  rw [stk] at out
  obtain ⟨v,hv,res⟩ := exit d a b c out
  exact ⟨v,by rw [diagnostic,ht,Option.bind_some,hu,Option.bind_some,hv],res⟩


theorem continued (e : Effects) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) {b : Bool} (o : DeployLiftDecision.Result m sp slide r s b) :
    ∃ v, continueAt e slide s = some v ∧ Returned m sp r v (status e sp key b) := by
  cases o with
  | refused d =>
    rw [continueAt,selected d.tag]
    exact refused e l w h d
  | passed a =>
    exact ⟨s,by rw [continueAt,a.tag];rfl,a.sp_eq,a.pc,a.tag,a.restored,
      fun i hi => a.outside i (by omega)⟩

theorem executed (e : Effects) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) :
    ∃ v, run e m sp slide r = some v ∧
      Returned m sp r v (GuardStatus.expected e (sp+816) key).status ∧
      get v.mem (r 0).toNat 32 = key ∧ get v.mem (slide+weightsEntry) 16 = DeployWords.weights := by
  obtain ⟨s,hs,o,_⟩ := DeployValidatorDecision.executed l.toOpening w h.input
  obtain ⟨v,hv,res⟩ := continued e l w h o
  refine ⟨v,by rw [run,hs,Option.bind_some,hv],?_,h.kept l res.outside⟩
  simp only [GuardStatus.expected,← GuardDecision.classification,GuardDecision.result,w,
    ↓reduceIte,GuardZero.correct key w]
  exact res

theorem correct (e : Effects) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) :
    accepts e m sp slide r = some (GuardDecision.strict key) := by
  obtain ⟨v,hv,out,_⟩ := executed e l w h
  rw [accepts,hv,Option.map_some,out.value]
  simp only [GuardStatus.expected,← GuardDecision.classification,GuardDecision.observed]

theorem point (e : Effects) (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key m sp slide r) :
    accepts e m sp slide r = some true ↔ ∃ p, SignatureInput.decodePoint key = some p := by
  rw [correct e l w h,Option.some.injEq,GuardDecision.point]

def Verified (raw : Bytes) (d : Evidence) : Prop :=
  ∃ a, SignedWire.decode raw = some a ∧ d.tx.payloadBytes = a.payload ∧
    d.tx.signature = a.signature ∧ d.tx.witness = .ed25519 a.key ∧
    PaymentDigest.identity a.key = d.tx.payload.authority.toList ∧
    ∀ e m sp slide r, Layout sp slide →
      (Loaded a.key m sp slide r → accepts e m sp slide r = some true) ∧
      accepts e (DeployDiagnosticFrame.install m sp slide a.key) sp slide
        (DeployValidatorInputs.regs r sp) = some true

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨a,w,p,sig,k,b,_,_,q,got,_⟩ := h.signed
  refine ⟨a,w,p,sig,k,b,?_⟩
  intro e m sp slide r l
  have width := (SignatureInput.strict got).1
  exact ⟨fun input => (point e l width input).mpr ⟨q,got⟩,
    (point e l width (DeployDiagnosticFrame.loaded m sp slide r a.key width)).mpr ⟨q,got⟩⟩

#print axioms restore
#print axioms exit
#print axioms refused
#print axioms continued
#print axioms executed
#print axioms correct
#print axioms point
#print axioms verified
end Fastpq.Security.DeployValidatorStatus
