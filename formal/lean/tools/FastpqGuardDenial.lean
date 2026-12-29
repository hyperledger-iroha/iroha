import FastpqGuardOpening

/-! Stack state at each early exit of is_strict_encoding. Word 10
returns before any of the opening's local writes. Words 102 and 118
branch out after the first and second comparisons respectively. The
second comparison overwrites the first pair of 32-byte buffers. -/
namespace Fastpq.Security.GuardDenial
open NoritoProof (Bytes)
open WideStack (Stack get put)
open StrictField (Fp)
open GuardPre (bytes write)
open GuardText (strict curveEntry zeroEntry)
open GuardOpening (Op Machine Reg execute decode decoded body both accepted delta denom)
set_option maxRecDepth 32768
set_option maxHeartbeats 1800000

abbrev Result := Stack × Option Reg

/-- Only a failed canonicality test or a taken comparison branch is a
defined refusal. An invalid operand or missing literal remains an error. -/
def stop (s : Stack) : Op → Option Result
  | .canonical | .compare .. => some (s,none)
  | _ => none

def eval (key : Bytes) : List Op → Machine → Option Result
  | [],(s,r) => some (s,some r)
  | op::ops,(s,r) =>
    match execute key s r op with
    | none => stop s op
    | some m => eval key ops m

def run (s : Stack) (key : Bytes) (_h : key.length = 32) : Option Result :=
  (decode strict).bind fun ops => eval key ops (s,fun _ => 0)

def erase (out : Option Result) : Option Machine :=
  out.bind fun (s,r) => r.map fun reg => (s,reg)

theorem erased (key : Bytes) (ops : List Op) (m : Machine) :
    erase (eval key ops m) = GuardOpening.eval key ops m := by
  induction ops generalizing m with
  | nil => cases m; rfl
  | cons op ops ih =>
    obtain ⟨s,r⟩ := m
    simp only [eval,GuardOpening.eval]
    cases execute key s r op with
    | none => cases op <;> rfl
    | some t => exact ih t

theorem projected (s : Stack) (key : Bytes) (h : key.length = 32) :
    erase (run s key h) = GuardOpening.enter s key h := by
  rw [run,GuardOpening.enter,decoded,Option.bind_some,Option.bind_some,erased]

private theorem next {key : Bytes} {op : Op} {s t : Stack} {r u : Reg}
    (h : execute key s r op = some (t,u)) (ops : List Op) :
    eval key (op :: ops) (s,r) = eval key ops (t,u) := by
  simp only [eval,h]

private theorem tested (key : Bytes) (s : Stack) (r : Reg) (ops : List Op) :
    eval key (.compare 704 608 :: ops) (s,r) =
      if GuardPre.compareAt s 704 608 then some (s,none) else eval key ops (s,r) := by
  simp only [eval,execute]
  cases GuardPre.compareAt s 704 608 <;> rfl

private theorem compare (key : Bytes) (s : Stack) (r : Reg) (p : Nat) (x : Fp)
    (k : p ≠ zeroEntry) (a : get s p 40 = bytes x) (ops : List Op) :
    eval key (.pack 704 p :: .pack 608 zeroEntry :: .compare 704 608 :: ops) (s,r) =
      if GuardCompare.run x GuardConstants.zero then some (both s x,none)
      else eval key ops (both s x,r) := by
  have z : execute key (put s 704 (GuardPack.run x)) r (.pack 608 zeroEntry) =
      some (both s x,r) := by rfl
  refine (next (GuardOpening.packed key s r p x k a) _).trans ((next z _).trans ?_)
  refine (tested key (both s x) r ops).trans ?_
  exact congrArg (fun b : Bool => if b then some (both s x,none) else eval key ops (both s x,r))
    (GuardOpening.compared s x)

/-- The byte contents just before the pair of to_bytes calls at 89 and
93. At this point the former square temporary holds the curve product. -/
def before (s : Stack) (key : Bytes) (y : Fp) :=
  let z := GuardField.once y
  let s := write (put s 608 key) 360 y
  let s := write (write (write s 608 y) 608 z) 400 z
  let s := write s 440 (delta y)
  let s := write s 608 (GuardProduct.run GuardConstants.curve z)
  write s 480 (denom y)

private def lastWrite (a b : Bool) (s : Stack) (t : Unit → Stack) (y : Fp) :=
  if a then
    let first := both (t ()) (delta y)
    if b then first else both first y
  else s

def refusal (s : Stack) (key : Bytes) (y : Fp) :=
  lastWrite (GuardCanonical.run key) (GuardCompare.run (delta y) GuardConstants.zero)
    s (fun _ => before s key y) y

private theorem lastSafe (a b : Bool) (s : Stack) (t : Unit → Stack) (y : Fp)
    (i : Nat) (hi : 800 ≤ i) (early : t () i = s i) :
    lastWrite a b s t y i = s i := by
  cases a <;> cases b <;> simp [lastWrite,GuardOpening.safeBoth _ _ _ hi,early]

theorem safe (s : Stack) (key : Bytes) (h : key.length = 32) (y : Fp)
    (i : Nat) (hi : 800 ≤ i) : refusal s key y i = s i := by
  have early : before s key y i = s i := by
    simp (disch := first | exact hi | decide) only [before,GuardOpening.safeWrite]
    exact WideStack.outside _ _ _ _ (by rw [h];omega)
  unfold refusal
  exact lastSafe (GuardCanonical.run key) (GuardCompare.run (delta y) GuardConstants.zero)
    s (fun _ => before s key y) y i hi early

private theorem canonical (s : Stack) (key : Bytes) (r : Reg) (ops : List Op) :
    eval key (.canonical :: ops) (s,r) =
      if GuardCanonical.run key then eval key ops (s,r) else some (s,none) := by
  simp only [eval,execute]
  cases GuardCanonical.run key <;> rfl

private theorem entered (s : Stack) (key : Bytes) (h : key.length = 32) :
    run s key h =
      if GuardCanonical.run key then eval key (body.drop 1) (s,fun _ => 0)
      else some (s,none) := by
  rewrite [run,decoded,Option.bind_some]
  exact canonical s key (fun _ => 0) (body.drop 1)

/-- Execute the straight-line portion preceding the first zero check.
Every fallible load comes from a field written earlier in the same frame. -/
private theorem reached (s : Stack) (key : Bytes) (h : key.length = 32) :
    let y := GuardRead.run key h
    let t := before s key y
    ∃ r, eval key (body.drop 1) (s,fun _ => 0) = eval key (body.drop 9) (t,r) ∧
      get t 440 40 = bytes (delta y) ∧ get (both t (delta y)) 360 40 = bytes y := by
  let y := GuardRead.run key h
  let z := GuardField.once y
  let init : Reg := fun _ => 0
  let r := (GuardOpening.start s init 880 560).r
  have a : execute key s init (.frame 880 560) = some (s,r) := rfl
  let s1 := put s 608 key
  have b : execute key s r (.key 608) = some (s1,r) := by
    rw [execute,GuardOpening.presented _ _ h]
  let s2 := write s1 360 y
  have c : execute key s1 r (.read 360 608) = some (s2,r) := by
    rw [execute,GuardOpening.loaded s1 608 key h (AffineFrame.read _ _ _ _ h)]
  let s3 := write s2 608 y
  have d : execute key s2 r (.copy 608 360) = some (s3,r) := by
    rw [execute,GuardPre.transferred _ _ _ (by decide),GuardOpening.field]
    rfl
  let s4 := write (write s3 608 z) 400 z
  have f : execute key s3 r (.square 400 608 1) = some (s4,r) :=
    GuardOpening.square key s3 r 400 608 y (GuardOpening.field ..)
  let s5 := write s4 440 (delta y)
  let r5 := (GuardOpening.afterDelta s4 r).r
  obtain ⟨g,bias,imm⟩ :=
    GuardOpening.difference key s4 r y (GuardOpening.started ..) (GuardOpening.field ..)
  let s6 := write s5 608 (GuardProduct.run GuardConstants.curve z)
  have j : execute key s5 r5 (.mul 608 curveEntry 400) = some (s6,r5) :=
    GuardOpening.product key s5 r5 608 curveEntry 400 GuardConstants.curve z rfl
      (by simp (disch := decide) only [s5,s4,GuardOpening.skipped,GuardOpening.field])
  have k := (GuardOpening.increment key s6 r5 y bias imm (GuardOpening.field ..)).1
  refine ⟨(GuardOpening.afterIncr s6 r5).r,?_,?_,?_⟩
  · exact (next a (body.drop 2)).trans <| (next b (body.drop 3)).trans <|
      (next c (body.drop 4)).trans <| (next d (body.drop 5)).trans <|
      (next f (body.drop 6)).trans <| (next g (body.drop 7)).trans <|
      (next j (body.drop 8)).trans (next k (body.drop 9))
  · simp (disch := decide) only [before,GuardOpening.skipped,GuardOpening.field]
  · simp (disch := decide) only
      [before,GuardOpening.apartBoth,GuardOpening.skipped,GuardOpening.field]

private theorem branch (a b c : Bool) (s : Stack) (t : Unit → Stack) (y : Fp)
    {start first second rest : Option Result}
    (input : start = if a then first else some (s,none))
    (check : first = if b then some (both (t ()) (delta y),none) else second)
    (zero : second = if c then some (both (both (t ()) (delta y)) y,none) else rest)
    (bad : (a && !b && !c) = false) :
    start = some (lastWrite a b s t y,none) := by
  rw [input,check,zero]
  cases a <;> cases b <;> cases c <;> first | rfl | contradiction

theorem refused (s : Stack) (key : Bytes) (h : key.length = 32)
    (bad : accepted key (GuardRead.run key h) = false) :
    run s key h = some (refusal s key (GuardRead.run key h),none) := by
  let y := GuardRead.run key h
  let t := before s key y
  obtain ⟨r,beginning,dp,yp⟩ := reached s key h
  have first := compare key t r 440 (delta y) (by decide) dp (body.drop 12)
  have second := compare key (both t (delta y)) r 360 y (by decide) yp (body.drop 15)
  unfold refusal
  exact branch (GuardCanonical.run key) (GuardCompare.run (delta y) GuardConstants.zero)
    (GuardCompare.run y GuardConstants.zero) s (fun _ => t) y
    (entered s key h) (beginning.trans first) second bad

private theorem passed (out : Option Result) (t : Stack) (r : Reg)
    (ok : erase out = some (t,r)) : out = some (t,some r) := by
  rcases out with _|⟨s,_|reg⟩
  · contradiction
  · contradiction
  · change some (s,reg) = some (t,r) at ok
    cases ok
    rfl

private theorem total (s : Stack) (key : Bytes) (y : Fp) (out : Option Result)
    (original : Option Machine) (eq : erase out = original)
    (result : GuardOpening.Outcome s key y original)
    (failed : accepted key y = false → out = some (refusal s key y,none))
    (kept : ∀ i, 800 ≤ i → refusal s key y i = s i) :
    ∃ (t : Stack) (r : Option Reg), out = some (t,r) ∧
      (r.map fun reg => (t,reg)) = original ∧ ∀ i, 800 ≤ i → t i = s i := by
  cases result with
  | rejected bad => exact ⟨_,none,failed bad,rfl,kept⟩
  | @passed t r _ _ saves => exact ⟨t,some r,passed out t r eq,rfl,saves⟩

/-- Every 32-byte input reaches either an early return with its actual
local writes, or the first root call with the original live registers.
The six saved register pairs survive all three refusal edges. -/
theorem executed (s : Stack) (key : Bytes) (h : key.length = 32) :
    ∃ (t : Stack) (r : Option Reg), run s key h = some (t,r) ∧
      (r.map fun reg => (t,reg)) = GuardOpening.enter s key h ∧
      ∀ i, 800 ≤ i → t i = s i :=
  total s key (GuardRead.run key h) (run s key h) (GuardOpening.enter s key h)
    (projected s key h) (GuardOpening.executed s key h) (refused s key h)
    (safe s key h (GuardRead.run key h))

structure Checked : Prop where
  projection : ∀ key ops m, erase (eval key ops m) = GuardOpening.eval key ops m
  refusalBytes : ∀ s key (h : key.length = 32), accepted key (GuardRead.run key h) = false →
    run s key h = some (refusal s key (GuardRead.run key h),none)
  returns : ∀ s key (h : key.length = 32), ∃ (t : Stack) (r : Option Reg),
    run s key h = some (t,r) ∧ (r.map fun reg => (t,reg)) = GuardOpening.enter s key h ∧
    ∀ i, 800 ≤ i → t i = s i

theorem checked : Checked := ⟨erased,refused,executed⟩

end Fastpq.Security.GuardDenial
