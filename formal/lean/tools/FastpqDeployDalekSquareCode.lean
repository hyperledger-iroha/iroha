import FastpqDeployDalekLoop
import FastpqDeployDalekStepALU

/-! Scalar dataflow of the squaring loop. The register and carry view is
a projection of DeployDalekMachine.State. No bound is imposed on incoming
scratch registers. The last SUBS changes W1 and flags only. -/
namespace Fastpq.Security.DeployDalekSquare
open DeployDalekMachine (State size op)
open DeployDalekDecode (decode reg Op)
open DeployDalekLoop (quiet plain rows)
open DeployDalekCalls (noneLeft next body)
open StrictField (Limbs B)
open DeployDalekStep (ALU column)
open GuardRound (product Rows propagate arm)
set_option maxRecDepth 36000
set_option maxHeartbeats 1800000

structure View where
  r : Nat → Nat
  c : Nat

def view (s : State) : View := ⟨s.x,s.c.toNat⟩

def View.put (v : View) (d val : Nat) := {v with r := fun i => if i = d then val else v.r i}

def input (v : View) : Limbs := ⟨v.r 13,v.r 12,v.r 10,v.r 11,v.r 14⟩

def limbs (s : State) := input (view s)

/-- Carry uses the actual condition code predicate. UMULH writes a
64-bit register even for inputs outside the mathematical field bounds. -/
def raw : ALU :=
  let sum := fun (x y : Nat) =>
    let n := x + y%size
    (n%size,(decide (size ≤ n)).toNat)
  {DeployDalekStep.a64 with high := fun x y => (x*y/size)%size, adds := sum}

def valid (w : Nat) : Bool :=
  let sh := (w >>> 10)%64
  quiet w && match decode w with
  | .adds => sh == 0 || sh == 1
  | .add => w.testBit 22 && sh == 51
  | .extract => sh == 63 || sh == 51
  | _ => true

theorem encoding : rows.all (fun wi => valid wi.1) = true := by decide +kernel

def step (u : ALU) (v : View) (w : Nat) :=
  let d := reg w 0
  let a := v.r (reg w 5)
  let b := v.r (reg w 16)
  let k := reg w 10
  let sh := (w >>> 10)%64
  match decode w with
  | .timesAdd => v.put d (if k = 31 then u.mul a b else u.madd a b (v.r k))
  | .timesHi => v.put d (u.high a b)
  | .extract => v.put d (if sh = 63 then u.ext63 a b else u.extr a b)
  | .adds =>
    let z := u.adds a (if sh = 0 then b else u.twice b)
    {v.put d z.1 with c := z.2}
  | .adc => v.put d (u.adc a b v.c)
  | .inc => v.put d (u.adc a 0 v.c)
  | .mask51 => v.put d (u.mask a)
  | .add => v.put d (u.shifted a b)
  | _ => v

private theorem put (s : State) (d x : Nat) (wd : s.g.size = 32) (hd : d < 21) :
    view (s.put d x) = (view s).put d (x%size) := by
  have ne : d ≠ 31 := by omega
  simp only [view,State.put,ne,↓reduceIte,State.base,View.put,View.mk.injEq,and_true]
  funext i
  by_cases h : i = d
  · subst i
    simp only [State.x,ne,↓reduceIte,State.raw,Array.getElem?_setIfInBounds_self,
      show d < s.g.size by omega, Option.getD_some]
  · simp only [State.x,h,↓reduceIte,State.raw,Array.getElem?_setIfInBounds_ne (Ne.symm h)]

private theorem flagsPut (s : State) (d x : Nat) (wd : s.g.size = 32) (hd : d < 21) :
    view {(s.put d x) with c := decide (size ≤ x), z := x%size == 0} =
      {(view s).put d (x%size) with c := (decide (size ≤ x)).toNat} := by
  exact congrArg (fun t : View => {t with c := (decide (size ≤ x)).toNat}) (put s d x wd hd)

private theorem extract (x y k : Nat) :
    ((x*size+y) >>> k)%size = ((y+size*x)/2^k)%size := by
  rw [Nat.shiftRight_eq_div_pow,Nat.add_comm,Nat.mul_comm x]

private theorem one (s : State) (p w : Nat) (wd : s.g.size = 32)
    (ok : valid w = true) :
    (next noneLeft p w s).g.size = 32 ∧
    view (next noneLeft p w s) = step raw (view s) w := by
  simp only [valid,quiet,Bool.and_eq_true,decide_eq_true_eq] at ok
  obtain ⟨⟨⟨⟨⟨kind,_⟩,_⟩,_⟩,d⟩,sh⟩ := ok
  unfold next step
  generalize decode w = c at kind sh ⊢
  cases c <;> try cases kind
  all_goals
    simp only [op]
    constructor
    · simp only [State.put,show reg w 0 ≠ 31 by omega,↓reduceIte,State.base,
        Array.size_setIfInBounds,wd]
    simp only [put s _ _ wd d,flagsPut s _ _ wd d]
  case timesAdd =>
    split
    next h => simp only [h,State.x,↓reduceIte,Nat.add_zero,view];rfl
    next => rfl
  case timesHi => rfl
  case extract =>
    simp only [Bool.or_eq_true,beq_iff_eq] at sh
    rcases sh with sh|sh <;> simp only [sh,Nat.reduceEqDiff,↓reduceIte,extract] <;> rfl
  case add =>
    simp only [Bool.and_eq_true,beq_iff_eq] at sh
    simp only [sh.1,sh.2,↓reduceIte]
    rw [Nat.shiftRight_eq_div_pow];rfl
  case adds =>
    simp only [Bool.or_eq_true,beq_iff_eq] at sh
    rcases sh with sh|sh
    · simp only [sh,Nat.shiftLeft_zero,↓reduceIte];rfl
    · have double (a b : Nat) : raw.adds a (raw.twice b) = raw.adds a (b*2) := by
        change raw.adds a ((b*2)%size) = _
        simp only [raw,Nat.mod_mod]
      simp only [sh,Nat.shiftLeft_eq,Nat.pow_one,Nat.reduceEqDiff,↓reduceIte,double];rfl
  case adc => rfl
  case inc => rfl
  case mask51 =>
    rw [Nat.mod_eq_of_lt (show s.x (reg w 5)%2^51 < size from
      Nat.lt_trans (Nat.mod_lt _ (by decide : 0 < 2^51)) (by decide))]
    rfl

private theorem block (p : Nat) (s : State) (xs : List (Nat × Nat))
    (wd : s.g.size = 32) (ok : xs.all (fun wi => valid wi.1) = true) :
    view (xs.foldl (fun q (w,i) => next noneLeft (p+4*i) w q) s) =
    xs.foldl (fun q (w,_) => step raw q w) (view s) := by
  induction xs generalizing s with
  | nil => rfl
  | cons wi xs ih =>
    obtain ⟨w,i⟩ := wi
    simp only [List.all_cons,Bool.and_eq_true] at ok
    obtain ⟨a,b⟩ := one s (p+4*i) w wd ok.1
    simp only [List.foldl_cons,ih _ a ok.2,b]

def arithmetic (u : ALU) (v : View) := rows.foldl (fun q (w,_) => step u q w) v

theorem projected (s : State) (wd : s.g.size = 32) :
    view (DeployDalekLoop.prefixState s) = arithmetic raw (view s) :=
  block (DeployDalekLoop.pc 5) s rows wd encoding

/-- The five columns from words 5–61. Every doubled high half is
the first ADC operand. For the last 21 words CINC carries into the
next high word, and ADD LSR leaves the second limb unmasked. -/
def columns (u : ALU) (x : Limbs) (k : Nat) : Rows :=
  let d := u.mul x.d k
  let e := u.mul x.e k
  let p := product u.toALU
  ⟨column u false (p x.a x.a) (p x.b e) (p x.c d),
   column u false (p d x.d) (p x.a x.b) (p x.c e),
   column u false (p x.b x.b) (p x.a x.c) (p d x.e),
   column u false (p e x.e) (p x.a x.d) (p x.b x.c),
   column u false (p x.c x.c) (p x.a x.e) (p x.b x.d)⟩

def finish (u : ALU) (r : Rows) (k : Nat) : Limbs :=
  let a := u.madd (u.extr r.e.2 r.e.1) k (u.mask r.a.1)
  ⟨u.mask a,u.shifted (u.mask r.b.1) a,u.mask r.c.1,u.mask r.d.1,u.mask r.e.1⟩

def round (u : ALU) (x : Limbs) (k : Nat) := finish u (propagate u.toALU (columns u x k)) k

theorem schedule (u : ALU) (v : View) :
    input (arithmetic u v) = round u (input v) (v.r 9) := by rfl

private theorem counter (s : State) : limbs (DeployDalekLoop.subs s) = limbs s := by
  simp only [DeployDalekLoop.subs,limbs,input,view,State.put,State.base,
    State.x,State.raw,Nat.reduceEqDiff,↓reduceIte,
    Array.getElem?_setIfInBounds_ne (by decide : 1 ≠ 13),
    Array.getElem?_setIfInBounds_ne (by decide : 1 ≠ 12),
    Array.getElem?_setIfInBounds_ne (by decide : 1 ≠ 10),
    Array.getElem?_setIfInBounds_ne (by decide : 1 ≠ 11),
    Array.getElem?_setIfInBounds_ne (by decide : 1 ≠ 14)]

theorem executed (s : State) (width : s.g.size = 32) :
    limbs (body s) = round raw (limbs s) (s.x 9) := by
  rw [DeployDalekLoop.countdown,counter,limbs,projected _ width,schedule]
  rfl

#print axioms encoding
#print axioms projected
#print axioms schedule
#print axioms executed
end Fastpq.Security.DeployDalekSquare
