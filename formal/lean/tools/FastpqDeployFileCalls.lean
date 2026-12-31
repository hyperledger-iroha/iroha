import FastpqDeployFileEntry

/-! Run both diagnostic call trees with instruction fetches and
literal reads from the same mapping. As in DeployDalekCalls the
three local control transfers use the normalized loop and branch
conditions. Every straight-line region, including the one-instruction
refusal branch, reads its words from memory. -/
namespace Fastpq.Security.DeployFileCalls
open DeployDalekGraph (Fn entry code)
open DeployDalekMachine (State half)
open DeployDalekCalls (Calls noneLeft block)
open DeployFile (Identical execute)
open WideStack (Stack)
set_option maxRecDepth 25000
set_option maxHeartbeats 900000

def part (m : Stack) (slide : Nat) (call : Calls) (f : Fn) (first count : Nat) (s : State) :=
  match execute m slide call (entry f+4*first) count s with
  | none => s.check false
  | some t => t

def repeatBody (m : Stack) (slide : Nat) : Nat → State → State
  | 0,s => s
  | n+1,s =>
    let t := part m slide noneLeft .powLast 5 79 s
    repeatBody m slide n (t.check (t.z == (n == 0)))

def squares (m : Stack) (slide : Nat) (s : State) :=
  let n := s.x 1%half
  let t := repeatBody m slide n ((part m slide noneLeft .powLast 0 5 s).check (n != 0 && n ≤ 100))
  part m slide noneLeft .powLast 85 5 t

def dispatch (m : Stack) (slide : Nat) (f : Fn) (count : Nat) (call other : Calls) : Calls :=
  fun pc s => if pc = entry f then part m slide call f 0 count s else other pc s

def leaves (m : Stack) (slide : Nat) : Calls :=
  dispatch m slide .blackBox 5 noneLeft (
  dispatch m slide .times 128 noneLeft (
  dispatch m slide .pack 94 noneLeft (
  dispatch m slide .twice 445 noneLeft (
    fun pc s => if pc = entry .powLast then squares m slide s else noneLeft pc s))))

def fields (m : Stack) (slide : Nat) : Calls :=
  dispatch m slide .ctEq 214 (leaves m slide) (
  dispatch m slide .pow 421 (leaves m slide) (leaves m slide))

def ratio (m : Stack) (slide : Nat) : Calls :=
  dispatch m slide .sqrtRatio 445 (fields m slide) (fields m slide)

def curve (m : Stack) (slide : Nat) : Calls :=
  dispatch m slide .step1 165 (ratio m slide) (ratio m slide)

def finish (m : Stack) (slide : Nat) (s : State) :=
  let t := if s.x 8%half = 0 then part m slide (curve m slide) .decompress 76 1 s
           else part m slide (curve m slide) .decompress 12 63 s
  part m slide (curve m slide) .decompress 77 6 t

def unpack (m : Stack) (slide : Nat) (s : State) :=
  finish m slide (part m slide (curve m slide) .decompress 0 11 s)

def inspect (m : Stack) (slide : Nat) (s : State) :=
  let t := part m slide (fields m slide) .smallOrder 0 150 s
  part m slide (fields m slide) .smallOrder 150 9 t

variable {m : Stack} {slide : Nat}

theorem denied {call : Calls} {f : Fn} {first count : Nat} {s : State}
    (bad : DeployFile.instructions m slide (slide+(entry f+4*first)) count = none) :
    part m slide call f first count s = s.check false := by
  rw [part,execute,bad]; rfl

theorem part_eq (h : Identical m slide) (f : Fn) (first n : Nat)
    (cap : first+n ≤ (code f).length) (call : Calls) :
    part m slide call f first n =
      block call (entry f+4*first) (((code f).drop first).take n) := by
  funext s
  rw [part,h f first n cap call s]

private theorem liftTwo {α β γ : Type} (f : α → β → γ) {x x' : α} {y y' : β}
    (h : x = x') (g : y = y') : f x y = f x' y' := by rw [h,g]

private def roundStep (n : Nat) (op next : State → State) (s : State) :=
  let t := op s
  next (t.check (t.z == (n == 0)))

theorem repeat_eq (h : Identical m slide) (n : Nat) :
    repeatBody m slide n = DeployDalekCalls.repeatBody n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    exact liftTwo (roundStep n) (part_eq h .powLast 5 79 (by decide) noneLeft) ih

private def loop (pre post : State → State) (body : Nat → State → State) (s : State) :=
  let n := s.x 1%half
  post (body n ((pre s).check (n != 0 && n ≤ 100)))

theorem squares_eq (h : Identical m slide) : squares m slide = DeployDalekCalls.squares := by
  have eq := liftTwo (fun a b => loop a b (repeatBody m slide))
    (part_eq h .powLast 0 5 (by decide) noneLeft) (part_eq h .powLast 85 5 (by decide) noneLeft)
  exact eq.trans (congrArg (loop _ _) (funext (repeat_eq h)))

private def select (p : Nat) (yes : State → State) (other : Calls) : Calls :=
  fun pc s => if pc = p then yes s else other pc s

private def branch (f : Fn) (call other : Calls) : Calls :=
  fun pc s => if pc = entry f then block call pc (code f) s else other pc s

private theorem full (h : Identical m slide) (f : Fn) (n : Nat) (len : (code f).length = n)
    (call : Calls) : part m slide call f 0 n = block call (entry f) (code f) := by
  have eq := part_eq h f 0 n (by omega) call
  simp only [Nat.mul_zero,Nat.add_zero,List.drop_zero,← len,List.take_length] at eq
  rw [← len]; exact eq

theorem dispatch_eq (h : Identical m slide) (f : Fn) (n : Nat) (len : (code f).length = n)
    (call other : Calls) :
    dispatch m slide f n call other = branch f call other := by
  refine (congrArg (fun g => select (entry f) g other) (full h f n len call)).trans ?_
  funext pc s
  unfold select branch
  split
  · subst pc; rfl
  · rfl

theorem leaves_eq (h : Identical m slide) : leaves m slide = DeployDalekCalls.leaves := by
  rw [leaves,dispatch_eq h .blackBox 5 rfl,dispatch_eq h .times 128 rfl,
    dispatch_eq h .pack 94 rfl,dispatch_eq h .twice 445 rfl,squares_eq h]
  rfl

theorem fields_eq (h : Identical m slide) : fields m slide = DeployDalekCalls.fields := by
  rw [fields,leaves_eq h,dispatch_eq h .ctEq 214 rfl,dispatch_eq h .pow 421 rfl]
  rfl

theorem ratio_eq (h : Identical m slide) : ratio m slide = DeployDalekCalls.ratio := by
  rw [ratio,fields_eq h,dispatch_eq h .sqrtRatio 445 rfl]
  rfl

theorem curve_eq (h : Identical m slide) : curve m slide = DeployDalekCalls.curve := by
  rw [curve,ratio_eq h,dispatch_eq h .step1 165 rfl]
  rfl

theorem finish_eq (h : Identical m slide) : finish m slide = DeployDalekCalls.finish := by
  funext s
  rw [finish,curve_eq h,part_eq h .decompress 76 1 (by decide),
    part_eq h .decompress 12 63 (by decide),part_eq h .decompress 77 6 (by decide)]
  rfl

theorem unpack_eq (h : Identical m slide) : unpack m slide = DeployDalekCaller.unpack := by
  funext s
  rw [unpack,finish_eq h,curve_eq h,part_eq h .decompress 0 11 (by decide)]
  rfl

theorem inspect_eq (h : Identical m slide) : inspect m slide = DeployDalekCaller.inspect := by
  funext s
  rw [inspect,fields_eq h,part_eq h .smallOrder 0 150 (by decide),
      part_eq h .smallOrder 150 9 (by decide)]
  rfl

#print axioms denied
#print axioms part_eq
#print axioms repeat_eq
#print axioms squares_eq
#print axioms dispatch_eq
#print axioms leaves_eq
#print axioms fields_eq
#print axioms ratio_eq
#print axioms curve_eq
#print axioms finish_eq
#print axioms unpack_eq
#print axioms inspect_eq
end Fastpq.Security.DeployFileCalls
