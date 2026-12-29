import FastpqGuardSchedule
import FastpqGuardLive
import FastpqGuardRead
import FastpqGuardCanonical
import FastpqGuardRoot
import FastpqGuardPre
import FastpqGuardDecision

/-! Run the field program obtained from the linked strict key check.
The evaluator reads the submitted bytes. A failed canonicality test,
zero comparison or root tag stops execution at that point. No result
from the unsuccessful path is supplied to a later instruction. -/
namespace Fastpq.Security.GuardStrict
open GuardOrigins (Action)
open GuardText (curveEntry differenceEntry negativeEntry zeroEntry coefficientEntry)
open StrictField (Fp)
open NoritoProof (Bytes)
set_option maxRecDepth 24576
set_option maxHeartbeats 200000

abbrev Env := Nat → Fp

def set (f : Env) (id : Nat) (v : Fp) : Env :=
  fun i => if i = id then v else f i

def literals (f : Env) :=
  set (set (set (set (set f curveEntry GuardConstants.curve) zeroEntry GuardConstants.zero)
    differenceEntry GuardConstants.difference) negativeEntry GuardConstants.negative)
    coefficientEntry GuardConstants.coefficient

/-- Inline blocks and the three subordinate calls have independent
implementations. Substitute their proven specifications before unfolding
the decoded control flow. -/
structure Ops where
  square : Fp → Fp
  mul : Fp → Fp → Fp
  compare : Fp → Fp → Bool
  delta : Fp → Fp
  incr : Fp → Fp
  offset : Fp → Fp
  twiceU : Fp → Fp
  plusU : Fp → Fp → Fp
  quad : Fp → Fp
  minusU : Fp → Fp → Fp
  twiceRoot : Fp → Fp
  root : Fp → Option Fp
  finish : Fp → Fp → Fp → Bool

def actual : Ops :=
  ⟨GuardField.once,GuardProduct.run,GuardCompare.run,
    GuardLive.delta,GuardLive.incr,GuardLive.offset,GuardLive.twiceU,GuardLive.plusU,
    GuardLive.quad,GuardLive.minusU,GuardLive.twiceRoot,GuardRoot.run,GuardPre.run⟩

def expected : Ops :=
  ⟨GuardField.once,GuardProduct.run,GuardCompare.run,
    GuardCarry.sub GuardConstants.unit,GuardCarry.add GuardConstants.unit,
    GuardCarry.sub GuardConstants.unit,GuardCarry.double,GuardCarry.add,
    fun x => GuardCarry.double (GuardCarry.double x),GuardCarry.sub,
    GuardCarry.double,GuardField.probe,GuardField.finalTest⟩

theorem implementation : actual = expected := by
  unfold actual expected
  rw [funext GuardLive.delta_eq,funext GuardLive.incr_eq,funext GuardLive.offset_eq,
    funext GuardLive.twiceU_eq,funext (fun x => funext (GuardLive.plusU_eq x)),
    funext GuardLive.quad_eq,funext (fun x => funext (GuardLive.minusU_eq x)),
    funext GuardLive.twiceRoot_eq,funext GuardRoot.exact_run,
    funext (fun x => funext (fun y => funext (GuardPre.exact_run x y)))]

def eval (ops : Ops) (key : Bytes) (width : key.length = 32) : List Action → Env → Bool
  | [], _ => false
  | .canonical :: rest,f => GuardCanonical.run key && eval ops key width rest f
  | .read r :: rest,f => eval ops key width rest (set f r (GuardRead.run key width))
  | .square r x :: rest,f => eval ops key width rest (set f r (ops.square (f x)))
  | .delta r x :: rest,f => eval ops key width rest (set f r (ops.delta (f x)))
  | .incr r x :: rest,f => eval ops key width rest (set f r (ops.incr (f x)))
  | .offset r x :: rest,f => eval ops key width rest (set f r (ops.offset (f x)))
  | .mul r x y :: rest,f => eval ops key width rest (set f r (ops.mul (f x) (f y)))
  | .requireNe x y :: rest,f =>
    if ops.compare (f x) (f y) then false else eval ops key width rest f
  | .probe r x :: rest,f =>
    match ops.root (f x) with
    | none => false
    | some z => eval ops key width rest (set f r z)
  | .twiceU r x :: rest,f => eval ops key width rest (set f r (ops.twiceU (f x)))
  | .plusU r x y :: rest,f => eval ops key width rest (set f r (ops.plusU (f x) (f y)))
  | .quad r x :: rest,f => eval ops key width rest (set f r (ops.quad (f x)))
  | .minusU r x y :: rest,f => eval ops key width rest (set f r (ops.minusU (f x) (f y)))
  | .twiceRoot r x :: rest,f => eval ops key width rest (set f r (ops.twiceRoot (f x)))
  | [.finish up wp e],f => ops.finish (f up) (f wp) (f e)
  | .finish .. :: _ :: _,_ => false

def execute (f : Env) (key : Bytes) (width : key.length = 32) :=
  (GuardSchedule.decode GuardText.strict).any fun ops => eval actual key width ops (literals f)

def run (key : Bytes) (width : key.length = 32) := execute (fun _ => GuardConstants.zero) key width

/-- Keep the second probe lazy. The first failure exits before the second call. -/
def after (ops : Ops) (u e : Fp) (left : Option Fp) (right : Unit → Option Fp) :=
  match left with
  | none => false
  | some ru =>
    match right () with
    | none => false
    | some z =>
      let c := ops.mul GuardConstants.coefficient (ops.square e)
      let p := ops.mul (ops.quad e) z
      ops.finish (ops.minusU (ops.plusU (ops.twiceU u) c) p) (ops.twiceRoot ru) e

theorem after_eq : after expected = GuardField.continueAt := by
  funext u e left right
  cases left with
  | none => rfl
  | some a =>
    unfold after GuardField.continueAt
    cases right () <;> (unfold expected; with_reducible rfl)

def member (ops : Ops) (y : Fp) :=
  let y2 := ops.square y
  let d := ops.delta y2
  let b := ops.incr (ops.mul GuardConstants.curve y2)
  if ops.compare d GuardConstants.zero then false else
  if ops.compare y GuardConstants.zero then false else
  let e := ops.offset y
  let u := ops.mul GuardConstants.difference d
  after ops u e (ops.root u) (fun _ => ops.root (ops.mul GuardConstants.negative b))

/-- Decode the register dependencies independently of the field arithmetic.
Keeping the operations abstract makes this an equality of control flow. -/
theorem path (ops : Ops) (f : Env) (key : Bytes) (width : key.length = 32) :
    eval ops key width GuardSchedule.body (literals f) =
      (GuardCanonical.run key && member ops (GuardRead.run key width)) := by rfl

/-- No dependency on previous field values remains. In particular the two
probes can use the same output address while retaining different results. -/
theorem fromBytes (f : Env) (key : Bytes) (width : key.length = 32) :
    execute f key width =
      (GuardCanonical.run key && GuardField.member (GuardRead.run key width)) := by
  rw [execute,GuardSchedule.decoded,Option.any_some,implementation,path]
  rw [member,after_eq]
  unfold GuardField.member expected
  with_reducible rfl

theorem exact_run (key : Bytes) (width : key.length = 32) :
    run key width = (GuardCanonical.run key && GuardField.member (GuardRead.run key width)) :=
  fromBytes _ _ _

def test (key : Bytes) :=
  if width : key.length = 32 then run key width else false

theorem agrees (key : Bytes) : test key = GuardDecision.strict key := by
  unfold test GuardDecision.strict
  split
  · exact exact_run ..
  · rfl

open GuardOrigins GuardSchedule in
structure Checked : Prop where
  live : GuardLive.Checked
  preimage : GuardPre.Checked
  root : ∀ z, GuardRoot.run z = GuardField.probe z
  decode : GuardSchedule.decode GuardText.strict = some GuardSchedule.body
  preserve : ∀ (s : State) r, 19 ≤ r → r ≤ 29 → (clear s).x r = s.x r
  outside : ∀ (s : State) p id q, q < p ∨ p+40 ≤ q → (field s p id).mem q = s.mem q
  ordered : ∀ (s : State) p id, let m := (field s p id).mem
    five (m p) (m (p+8)) (m (p+16)) (m (p+24)) (m (p+32)) = some id
  copied : ∀ (s : State) r p q, let t := qStore (qLoad s r p) r q
    t.mem q = s.mem p ∧ t.mem (q+8) = s.mem (p+8)
  spillPair : ∀ (s : State) src, between (spill s src) = some src
  argument : ∀ (s : State) id, temp (setTemp s id) = some id
  tag : ∀ (s : State) id src, s.pending = some (id,src) →
    let t := some (emit {s with pending := none} (.probe id src))
    (s.x 8 = .flag id → jump s 0xb4000008 361 = t) ∧
    (s.x 8 = .low id → jump s 0x36000008 361 = t)
  independent : ∀ f key width, execute f key width =
    (GuardCanonical.run key && GuardField.member (GuardRead.run key width))
  decision : ∀ key, test key = GuardDecision.strict key

theorem checked : Checked :=
  ⟨GuardLive.checked,GuardPre.checked,GuardRoot.exact_run,GuardSchedule.decoded,
    GuardOrigins.survives,GuardOrigins.outside,GuardOrigins.ordered,GuardOrigins.copied,
    GuardSchedule.savedDouble,GuardSchedule.argument,GuardSchedule.tag,fromBytes,agrees⟩

end Fastpq.Security.GuardStrict
