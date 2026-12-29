import FastpqGroupPoint
import FastpqGroupVariable
import FastpqGroupDouble
import FastpqGroupCurve

/-! The variable-base table in Graviola's edwards25519_scalarmuldouble.
Row zero is the extended input. Each of the seven calls writes a fresh
128-byte row. Even multiples double a previous row. Odd multiples add
the input to the preceding row. Indices below count from zero. -/
namespace Fastpq.Security.GroupBuild
open GroupPointBase (Extended Bounded view signed)
open GroupLookup (Stack)
open GroupVariable (row Table)
open GroupDouble (epdouble stretch Relations)
open GroupPoint (epadd)
open SignatureInput (Point add mul prime)
set_option maxRecDepth 16384
set_option maxHeartbeats 1600000

def address (i : Nat) := 416 + 128*i

/-- ADD Xr,SP,#offset. The caller sets X22 to the destination, X23
to the first input and, for epadd, X24 to the second input. -/
def pointer (r i : Nat) := 0x910003e0 + 1024*address i + r

def pc (i : Nat) := 169 + 7*(i/2) + 3*(i%2)

/-- Word displacements for the two forward BL targets. -/
def call (i : Nat) : List Nat :=
  if i%2 = 0 then
    [pointer 22 (i+1),pointer 23 (i/2),0x94000000 + (2338-(pc i+2))]
  else
    [pointer 22 (i+1),pointer 23 0,pointer 24 i,0x94000000 + (3766-(pc i+3))]

def program := (List.range 7).flatMap call

def matchesCode (ws : List Nat) : Prop :=
  (ws.drop 169).take program.length = program
  deriving Decidable

theorem sites : matchesCode GroupText.text ∧ program.length = 24 ∧ pc 7 = 193 :=
  ⟨rfl,rfl,rfl⟩

/-- Every source row is ready on entry to the call. -/
theorem limits (i : Nat) (hi : i < 7) :
    address (i+1) + 128 ≤ 1440 ∧ address (i+1)%16 = 0 ∧
    address (i/2) + 128 ≤ address (i+1) ∧ address i + 128 = address (i+1) ∧
    pc i + (call i).length = pc (i+1) := by
  unfold address call pc
  split <;> simp only [List.length_cons,List.length_nil] <;> omega

private def cell (p : Extended) : Nat → Nat
  | 0 => p.x.1.1
  | 8 => p.x.1.2
  | 16 => p.x.2.1
  | 24 => p.x.2.2
  | 32 => p.y.1.1
  | 40 => p.y.1.2
  | 48 => p.y.2.1
  | 56 => p.y.2.2
  | 64 => p.z.1.1
  | 72 => p.z.1.2
  | 80 => p.z.2.1
  | 88 => p.z.2.2
  | 96 => p.w.1.1
  | 104 => p.w.1.2
  | 112 => p.w.2.1
  | _ => p.w.2.2

/-- As in GroupVariable, the stack maps byte offsets to 64-bit cells.
Only the sixteen addressed cells change. -/
def write (s : Stack) (i : Nat) (p : Extended) : Stack := fun j =>
  if address i ≤ j ∧ j < address i + 128 ∧ j%8 = 0 then cell p (j-address i) else s j

theorem written (s : Stack) (i : Nat) (p : Extended) :
    row (write s i p) i = p := by
  have get (j : Nat) (hj : j < 128) (align : j%8 = 0) :
      write s i p (address i+j) = cell p j := by
    unfold write address
    split
    · rw [Nat.add_sub_cancel_left]
    · omega
  change GroupVariable.load (write s i p) (address i) = p
  simp (disch := decide) only [GroupVariable.load,GroupVariable.field,GroupVariable.pair,
    Nat.add_assoc,get]
  rw [← Nat.add_zero (address i),get 0 (by decide) (by decide)]
  rfl

theorem framed (s : Stack) (i : Nat) (p : Extended) (j : Nat)
    (h : j < address i ∨ address i + 128 ≤ j ∨ j%8 ≠ 0) :
    write s i p j = s j := by
  unfold write
  split
  · omega
  · rfl

theorem preserved (s : Stack) (i : Nat) (p : Extended) (j : Nat) (ne : j ≠ i) :
    row (write s i p) j = row s j := by
  have other (k : Nat) (lo : 416+128*j ≤ k) (hi : k < 416+128*j+128) :
      write s i p k = s k := framed s i p k (by unfold address; omega)
  simp (disch := omega) only [row,GroupVariable.load,GroupVariable.field,GroupVariable.pair,other]

/-- The same branch selects the source row, routine and code length. -/
def step (s : Stack) (i : Nat) : Stack :=
  let out := if i%2 = 0 then epdouble (row s (i/2)) else epadd (row s 0) (row s i)
  write s (i+1) out

def stage (s : Stack) (p : Extended) : Nat → Stack
  | 0 => write s 0 p
  | i+1 => step (stage s p i) i

def build (s : Stack) (p : Extended) := stage s p 7

/-- Recurrence for coordinate formulas, independent of stack layout. -/
def sequence {α : Type} (dbl : α → α) (plus : α → α → α) (p : α) : Nat → α
  | 0 => p
  | i+1 => if i%2 = 0 then dbl (sequence dbl plus p (i/2))
    else plus p (sequence dbl plus p i)
termination_by i => i
decreasing_by all_goals omega

def actual := sequence epdouble epadd
def formula := sequence GroupDouble.formula add

theorem stageRows (s : Stack) (p : Extended) (n : Nat) :
    ∀ i, i ≤ n → row (stage s p n) i = actual p i := by
  unfold actual
  induction n with
  | zero =>
    intro i hi
    obtain rfl : i = 0 := by omega
    rw [stage,written,sequence]
  | succ n ih =>
    intro i hi
    rw [stage,step]
    by_cases eq : i = n+1
    · subst i
      rw [written,sequence,ih _ (by omega),ih _ (by omega),ih n (by omega)]
      rw [sequence.eq_1]
    · rw [preserved _ _ _ _ eq,ih _ (by omega)]

theorem stageFrame (s : Stack) (p : Extended) (n j : Nat)
    (h : j < 416 ∨ address n + 128 ≤ j ∨ j%8 ≠ 0) : stage s p n j = s j := by
  unfold address at h
  induction n with
  | zero => exact framed s 0 p j h
  | succ n ih =>
    rw [stage,step,framed _ _ _ _ (by unfold address; omega),ih (by omega)]

theorem evaluated (p : Extended) (hp : Bounded p) (i : Nat) :
    Bounded (actual p i) ∧ view (actual p i) = formula (view p) i := by
  induction i using Nat.strongRecOn with
  | ind i ih =>
    unfold actual formula at *
    cases i with
    | zero => rw [sequence,sequence]; exact ⟨hp,rfl⟩
    | succ i =>
      rw [sequence.eq_2,sequence.eq_2 GroupDouble.formula]
      split
      · obtain ⟨ok,eq⟩ := ih (i/2) (by omega)
        obtain ⟨bound,e⟩ := GroupDouble.extended _ ok
        exact ⟨bound,e.trans (congrArg GroupDouble.formula eq)⟩
      · obtain ⟨ok,eq⟩ := ih i (by omega)
        obtain ⟨bound,e⟩ := GroupPoint.correct _ _ (signed hp) (signed ok)
        exact ⟨bound,e.trans (congrArg (add (view p)) eq)⟩

theorem rows (s : Stack) (p : Extended) (hp : Bounded p) :
    Table (build s p) ∧ (∀ i, i < 8 → view (row (build s p) i) = formula (view p) i) ∧
    (∀ j, j < 416 ∨ 1440 ≤ j → build s p j = s j) := by
  refine ⟨?_,?_,fun j h => stageFrame s p 7 j (by unfold address;omega)⟩
  · intro i hi
    rw [build,stageRows _ _ _ i (by omega)]
    exact (evaluated p hp i).1
  · intro i hi
    rw [build,stageRows _ _ _ i (by omega)]
    exact (evaluated p hp i).2

open GroupPointBase (Tight times val)
open GroupWords (Fits)
open GroupScan (Field one)

/-- Words 45..168 create row zero. The initial normalization of X and Y
precedes the store of Z = 1 and the multiplication producing W. -/
def seed (x y : Field) : Extended :=
  let a := GroupLinear.normalize x
  let b := GroupLinear.normalize y
  ⟨a,b,one,times a b⟩

theorem seed_eq (x y : Field) (hx : Fits x) (hy : Fits y) :
    Bounded (seed x y) ∧ view (seed x y) = SignatureInput.affine (val x) (val y) := by
  obtain ⟨a,la,ea⟩ := GroupLinear.normalize_mod x hx
  obtain ⟨b,lb,eb⟩ := GroupLinear.normalize_mod y hy
  obtain ⟨w,ew⟩ := GroupPointBase.times_eq _ _ a b
  have unit : Tight one := by unfold Tight Fits; decide
  change val (GroupLinear.normalize x) = val x at ea
  change val (GroupLinear.normalize y) = val y at eb
  refine ⟨⟨⟨a,la⟩,⟨b,lb⟩,unit,w⟩,?_⟩
  simp only [seed,view,ew,ea,eb,SignatureInput.affine]
  rfl

/-- Reference coordinates for the same addition chain, with each doubling
expressed by the signing equation's self-addition. -/
def reference := sequence GroupDouble.signing add

def factor := sequence GroupDouble.scaleStep (fun a b => mul (mul a a) (mul b b)) 1

def exponent := sequence (fun a => 4*a+1) (fun a b => 2*(a+b)) (0 : Nat)

theorem factors (i : Nat) (hi : i < 8) :
    factor i = (prime-4)^exponent i%prime ∧ mul (((prime-1)/4)^exponent i) (factor i) = 1 := by
  have all : ∀ j : Fin 8, factor j.val = (prime-4)^exponent j.val%prime ∧
      mul (((prime-1)/4)^exponent j.val) (factor j.val) = 1 := by decide +kernel
  exact all ⟨i,hi⟩

theorem exponents : (List.range 8).map exponent = [0,1,2,5,10,9,18,21] := by decide +kernel

open IteratorMapping (Process)

/-- The seven calls use only two destinations in the text. Both BLs branch
forward. Decode their targets relative to the branch instruction itself. -/
inductive Action where
  | double (dest src : Nat)
  | plus (dest left right : Nat)
  deriving DecidableEq

def action (i : Nat) :=
  if i%2 = 0 then Action.double (i+1) (i/2) else Action.plus (i+1) 0 i

def readPointer (r w : Nat) : Option Nat := do
  let i := (w/1024%4096-416)/128
  guard (i < 8 ∧ pointer r i = w)
  return i

def branches (atWord target w : Nat) : Bool :=
  w/2^25 == 0x94000000/2^25 && atWord + w%2^25 == target

def decode : Nat → List Nat → Option (List Action)
  | _, [] => some []
  | j, a::b::c::rest => do
    let dest ← readPointer 22 a
    let src ← readPointer 23 b
    if branches (j+2) 2338 c then
      return .double dest src :: (← decode (j+3) rest)
    else
      let right ← readPointer 24 c
      let br::tail := rest | none
      guard (branches (j+3) 3766 br)
      return .plus dest src right :: (← decode (j+4) tail)
  | _, _ => none

def schedule (ws : List Nat) := decode 169 ((ws.drop 169).take 24)

theorem decoded : schedule GroupText.text = some ((List.range 7).map action) := by
  decide +kernel

/-- Keep the result of a helper call in a frame. Returning a bare function
can run the helper again for every limb read by the next call. -/
structure Frame where
  cells : Stack

@[noinline] def applyCall (s : Frame) : Action → Frame
  | .double dest src => ⟨write s.cells dest (epdouble (row s.cells src))⟩
  | .plus dest left right => ⟨write s.cells dest (epadd (row s.cells left) (row s.cells right))⟩

theorem executes (s : Stack) (p : Extended) (n : Nat) :
    ((List.range n).map action).foldl applyCall ⟨write s 0 p⟩ = ⟨stage s p n⟩ := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [List.range_succ,List.map_append,List.foldl_append,ih,stage,step]
    simp only [List.map_cons,List.map_nil,List.foldl_cons,List.foldl_nil,action]
    split <;> rfl

def execute (m : Process) (slide : Nat) (s : Stack) (p : Extended) : Option Stack := do
  let ws ← ContextLink.words m (slide+GroupText.entry) 5546
  let calls ← schedule ws
  return (calls.foldl applyCall ⟨write s 0 p⟩).cells

theorem fetch {m : Process} {slide : Nat} (h : GroupLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (s : Stack) (p : Extended) :
    execute m slide s p = some (build s p) := by
  simp only [execute,GroupLink.group h v,bind,Option.bind_some,decoded,executes,pure,build]

private theorem unit (p : Extended) : stretch 1 (view p) = view p := by
  simp only [stretch,view,val,SignatureInput.mul,Nat.one_mul,Nat.mod_mod]

/-- Self-addition has factor −4 relative to the specialized doubling.
Ordinary addition is homogeneous of degree two in each input. -/
theorem scaled (p : Extended) (hp : Bounded p) (curve : Relations (view p)) (i : Nat) :
    Relations (view (actual p i)) ∧
    reference (view p) i = stretch (factor i) (view (actual p i)) := by
  induction i using Nat.strongRecOn with
  | ind i ih =>
    cases i with
    | zero =>
      simp only [actual,reference,factor,sequence.eq_1,unit]
      exact ⟨curve,trivial⟩
    | succ i =>
      have stepA : actual p (i+1) = if i%2 = 0 then epdouble (actual p (i/2))
          else epadd p (actual p i) := sequence.eq_2 _ _ _ i
      have stepR : reference (view p) (i+1) = if i%2 = 0
          then GroupDouble.signing (reference (view p) (i/2))
          else add (view p) (reference (view p) i) := sequence.eq_2 _ _ _ i
      have stepF : factor (i+1) = if i%2 = 0 then GroupDouble.scaleStep (factor (i/2))
          else mul (mul 1 1) (mul (factor i) (factor i)) := sequence.eq_2 _ _ _ i
      rw [stepA,stepR,stepF]
      split
      · obtain ⟨rel,eq⟩ := ih (i/2) (by omega)
        have ok := (evaluated p hp (i/2)).1
        exact ⟨GroupDouble.preserve _ ok rel,
          (congrArg GroupDouble.signing eq).trans (GroupDouble.scaled _ _ ok rel.1)⟩
      · obtain ⟨rel,eq⟩ := ih i (by omega)
        have ok := (evaluated p hp i).1
        rw [(GroupPoint.correct p _ (signed hp) (signed ok)).2]
        refine ⟨GroupCurve.view_add _ _ curve rel,?_⟩
        rw [eq,← GroupCurve.view_stretch,unit]

/-- The table leaves both scalar streams intact, including their signed
radix-16 reconstruction at the top digit. -/
theorem stream (s : Stack) (p : Extended) (base : Bool) (k : Nat)
    (h : GroupRecode.Stream s base k) : GroupRecode.Stream (build s p) base k := by
  have same := GroupRecode.stable s (build s p)
    (fun j hj => stageFrame _ _ 7 j (.inl (by omega))) base
  have eq (i : Nat) : GroupRecode.rebuild (GroupRecode.digit (build s p) base) i =
      GroupRecode.rebuild (GroupRecode.digit s base) i := by
    induction i with
    | zero => rw [GroupRecode.rebuild,GroupRecode.rebuild,same 63 (by decide)]
    | succ i ih =>
      rw [GroupRecode.rebuild,GroupRecode.rebuild,ih,same (62-i) (by omega)]
  refine ⟨(eq 63).trans h.1,?_⟩
  intro i hi
  rw [same i hi]
  exact h.2 i hi

/-- For every row, the unscaled formula holds without any curve premise.
For an extended curve point we also give an invertible change of scale
to the coordinates obtained by using self-addition at each doubling. -/
def Constructed (s t : Stack) (p : Extended) : Prop :=
  Table t ∧
  (∀ j, j < 416 ∨ 1440 ≤ j ∨ j%8 ≠ 0 → t j = s j) ∧
  (∀ base k, GroupRecode.Stream s base k → GroupRecode.Stream t base k) ∧
  ∀ i, i < 8 →
    row t i = actual p i ∧ view (row t i) = formula (view p) i ∧
    factor i = (prime-4)^exponent i%prime ∧ mul (((prime-1)/4)^exponent i) (factor i) = 1 ∧
    (Relations (view p) → Relations (view (row t i)) ∧
      reference (view p) i = stretch (factor i) (view (row t i)))

theorem constructed (s : Stack) (p : Extended) (hp : Bounded p) :
    Constructed s (build s p) p := by
  obtain ⟨table,results,_⟩ := rows s p hp
  refine ⟨table,stageFrame s p 7,stream s p,?_⟩
  intro i hi
  have eq : row (build s p) i = actual p i := stageRows s p 7 i (by omega)
  refine ⟨eq,results i hi,(factors i hi).1,(factors i hi).2,?_⟩
  rw [eq]
  exact fun h => scaled p hp h i

def Checked : Prop :=
  matchesCode GroupText.text ∧ schedule GroupText.text = some ((List.range 7).map action) ∧
  (∀ x y, Fits x → Fits y →
    Bounded (seed x y) ∧ view (seed x y) = SignatureInput.affine (val x) (val y)) ∧
  (∀ s p n i, i ≤ n → row (stage s p n) i = actual p i) ∧
  ∀ m slide, GroupLink.Mapped m slide → ScalarLink.Valid slide →
  ∀ s p, Bounded p → execute m slide s p = some (build s p) ∧
    Constructed s (build s p) p ∧
    ∀ k, GroupRecode.Stream s false k → ∀ i, i < 64 →
      GroupVariable.Window m slide (build s p) i

theorem checked : Checked := by
  refine ⟨sites.1,decoded,seed_eq,stageRows,?_⟩
  intro m slide h v s p hp
  have ready := constructed s p hp
  exact ⟨fetch h v s p,ready,fun k hs =>
    GroupVariable.fromStream h v (stream s p false k hs) ready.1⟩

end Fastpq.Security.GroupBuild
