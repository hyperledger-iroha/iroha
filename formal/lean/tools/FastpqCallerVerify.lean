import FastpqCallerDecision
import FastpqCallerMapped
import FastpqStrictSource

/-! Substitute the process execution into the payment admission function.
The signature equality covers every input, including rejected signatures.
An accepted transaction also supplies a witness to the completed calls. -/
namespace Fastpq.Security.CallerVerify
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open IteratorMapping (Process Completion)
open CallerInput (Loaded)
open PlatformProcess (bytes)
open GuardBuffer (Effects)
open SignatureInput (decodePoint verifyEd order)
open DecoderRefinement (little writeLE)
open ImportBinder (Bank)
open ImportSchedule (Registers)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 16384
set_option maxHeartbeats 480000
noncomputable section

structure Setup where
  stack : WideStack.Stack
  prior : Process
  rest : Completion
  effects : Effects
  regs : Nat → Bank
  buf : Bytes
  registers : Registers

def start (q : Setup) (key : Bytes) (msg : Hash) (sig : Bytes) :=
  CallerInput.initial q.stack q.prior q.rest sig key msg.toList

def check (q : Setup) (m : Process) :=
  (CallerMapped.run m q.effects q.rest q.regs q.buf q.registers).any fun result =>
    CallerDecision.check result.2 (bytes result.1)

def verify (q : Setup) (key : Bytes) (msg : Hash) (sig : Bytes) : Bool :=
  if key.length = 32 ∧ sig.length = 64 then check q (start q key msg sig) else false

variable {m w final : Process} {key sig : Bytes} {msg : Hash} {p : SignatureInput.Point}

theorem denied (q : Setup) (bad : CallerMemory.available m = false) : check q m = false := by
  simp only [check,CallerMapped.run,CallerMapped.adapter,CallerEntry.denied _ _ bad,
    Option.bind_none,Option.any_none]

theorem finished (q : Setup) (point : decodePoint key = some p)
    (trace : CallerMapped.Receipt m q.effects sig key msg.toList p q.rest q.regs w final) :
    check q m = verifyEd key msg sig ∧
    CallerDecision.check final (bytes w) = verifyEd key msg sig := by
  obtain ⟨_,_,copy⟩ := trace.transfer
  have lib := trace.library
  rw [copy.data] at lib
  have result := CallerDecision.decision point copy.entry.inputs lib copy.data
  rw [check,trace.executed,Option.any_some]
  exact ⟨result,result⟩

theorem mapped (q : Setup) (h : Loaded m sig key msg.toList) :
    check q m = verifyEd key msg sig := by
  cases point : decodePoint key with
  | none =>
    simp only [check,CallerMapped.run,CallerMapped.adapter,CallerEntry.rejected h _ point,
      Option.bind_none,Option.any_none,verifyEd,point]
  | some p =>
    by_cases same : sig.take 32 = writeLE 32 1
    · simp only [check,CallerMapped.run,CallerMapped.adapter,CallerEntry.identity h _ same,
        Option.bind_none,Option.any_none,verifyEd,point,Option.any_some,same,ne_eq,
        not_true_eq_false,decide_false,Bool.and_false,Bool.false_and]
    by_cases small : little (sig.drop 32) < order
    · obtain ⟨_,_,trace⟩ := CallerMapped.reached h q.effects q.rest q.regs point same small
      exact (finished q point trace).1
    obtain ⟨_,_,entry⟩ := CallerEntry.completed h q.effects point same
    obtain ⟨_,copy⟩ := CallerMapped.transferred entry
    have no : verifyEd key msg sig = false := by
      rw [Bool.eq_false_iff]
      exact fun ok => small (SignatureInput.terms.mp ok).choose_spec.2.2.2.1
    rw [check,CallerMapped.routed copy,no]
    simp only [small,↓reduceIte,Option.any_none]

theorem exact_call (q : Setup) : verify q = verifyEd := by
  funext key msg sig
  unfold verify
  split
  · rename_i fit
    exact mapped q (CallerInput.loaded _ _ _ _ _ _ fit.2 fit.1 (by simp))
  · rename_i bad
    apply Eq.symm
    rw [Bool.eq_false_iff]
    intro good
    obtain ⟨_,point,len,_⟩ := SignatureInput.terms.mp good
    exact bad ⟨(SignatureInput.strict point).1,len⟩

def install (q : Setup) (d : Evidence) :=
  {d with env := {d.env with decodeEd := StrictSource.decodeEd,verifyEd := verify q}}

def recover (q : Setup) (c : PaymentInput.Context) (raw : Bytes) : Option Evidence := do
  let tx ← PaymentInput.extract raw
  let a ← PaymentInput.action tx
  return PaymentDigest.install (install q
    ⟨c.env,tx,a,c.block,c.capture,c.archive,c.codec,c.selection,c.index,c.ordinal⟩)

def admit (q : Setup) (c : PaymentInput.Context) (raw : Bytes) (s : StatementBinding.Source) :=
  (recover q c raw).bind fun d => if PaymentInput.checks c raw d s then some d else none

theorem admit_eq (q : Setup) (c : PaymentInput.Context) (raw : Bytes) (s : StatementBinding.Source) :
    admit q c raw s = PaymentInput.admit c raw s := by
  have eq : install q = StrictSource.install := by
    funext d
    rw [install,StrictSource.install,exact_call,StrictSource.verifyEd_eq,FiatPoint.verifyEd_eq]
  rw [← StrictSource.admit_eq,admit,recover,eq]
  rfl

def Completed (q : Setup) (key : Bytes) (msg : Hash) (sig : Bytes) : Prop :=
  ∃ p w final, decodePoint key = some p ∧
    CallerMapped.Receipt (start q key msg sig) q.effects sig key msg.toList p q.rest q.regs w final ∧
    CallerDecision.check final (bytes w) = true ∧ check q (start q key msg sig) = true

theorem completed (q : Setup) (ok : verifyEd key msg sig = true) : Completed q key msg sig := by
  obtain ⟨p,point,len,nontrivial,small,_⟩ := SignatureInput.terms.mp ok
  have loaded : Loaded (start q key msg sig) sig key msg.toList :=
    CallerInput.loaded _ _ _ _ _ _ len (SignatureInput.strict point).1 (by simp)
  obtain ⟨w,final,trace⟩ :=
    CallerMapped.reached loaded q.effects q.rest q.regs point nontrivial small
  have result := finished q point trace
  exact ⟨p,w,final,point,trace,result.2.trans ok,result.1.trans ok⟩

end
end Fastpq.Security.CallerVerify
