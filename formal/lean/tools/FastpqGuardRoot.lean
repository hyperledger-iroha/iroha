import FastpqGuardRootOps

/-! Symbolically execute the two equality branches of strict_point::sqrt.
The return tag, payload and correction factor come from stores and loads,
including the ADRP/ADD pair on the corrected path. The symbolic field
expressions are evaluated on the supplied field element. -/
namespace Fastpq.Security.GuardRoot
open GuardRootOps
open StrictField (Fp)
set_option maxRecDepth 24576
set_option maxHeartbeats 3000000

inductive Tree where
  | failure
  | success (value : Field)
  | test (left right : Field) (yes no : Tree)
  deriving BEq, Repr

/-- The return instruction requires a restored stack pointer and all
saved pairs. A zero discriminant leaves the payload unwritten. -/
def finish (s : State) : Option Tree := do
  guard (s.reg 31 == some (.ptr 224) && s.reg 19 == some (.saved 19) &&
    s.reg 20 == some (.saved 20) && s.reg 29 == some (.saved 29) &&
    s.reg 30 == some (.saved 30))
  let .imm tag ← s.mem output | none
  if tag = 0 then
    guard ((List.range 5).all fun j => (s.mem (output+8+8*j)).isNone)
    return .failure
  guard (tag == 1)
  return .success (← readField s (output+8))

/-- Only forward branches occur. CMP and three CCMPs build the
condition. The taken and fall-through states start with the same
live registers and memory. -/
def visit (ws : List Nat) : Nat → Nat → State → Option Tree
  | 0,_,_ => none
  | fuel+1,i,s => do
    let w ← ws[i]?
    if w == 0xd65f03c0 then return ← finish s
    if w/2^23 == 0x54000000/2^23 && w%32 == 0 then
      let c ← s.flags
      guard (c.count == 4)
      let yes ← visit ws fuel (i+w/32%2^18) s
      let no ← visit ws fuel (i+1) s
      return .test c.left c.right yes no
    if w/2^25 == 0x14000000/2^25 then
      return ← visit ws fuel (i+w%2^25) s
    if w == 0x928004a8 then
      let ops := GuardInlineOps.negation
      guard ((ws.drop i).take ops.length == ops.map GuardInlineOps.encode)
      return ← visit ws fuel (i+ops.length) (← negated s)
    return ← visit ws fuel (i+1) (← step s i w)

def decode (ws : List Nat) : Option Tree := do
  guard (ws.length == 108)
  visit ws 108 0 initial

def expected : Tree :=
  let candidate := Field.product (.power .input) .input
  let square := Field.square candidate 1
  .test square .input (.success candidate)
    (.test square (.neg .input) (.success (.product candidate .correction)) .failure)

theorem decoded : decode GuardText.root = some expected := by rfl

open GuardInlineOps (negation load atPair addr) in
/-- Arbitrary live limb memory and registers around the negation.
Its five stores change only the temporary at SP+80. -/
theorem negEffect (s : GuardInlineOps.State) :
    let t := GuardInlineOps.run s negation
    load t 80 = GuardCarry.negRaw (load s (s.r 20)) ∧
    (∀ i, i < 80 ∨ 120 ≤ i → t.mem i = s.mem i) ∧
    (∀ r, r < 8 ∨ 14 < r → t.r r = s.r r) := by
  refine ⟨GuardWiring.negated s,?_,?_⟩
  · intro i away
    have a : i ≠ 80 := by omega
    have b : i ≠ 88 := by omega
    have c : i ≠ 96 := by omega
    have d : i ≠ 104 := by omega
    have e : i ≠ 112 := by omega
    simp only [GuardInlineOps.run,negation,List.foldl_cons,List.foldl_nil,GuardInlineOps.step,
      GuardInlineOps.put,GuardInlineOps.store,
      atPair,addr,Nat.reduceAdd,Nat.reduceMul,Nat.reduceLT,a,b,c,d,e,↓reduceIte]
  · intro r away
    have a : r ≠ 8 := by omega
    have b : r ≠ 9 := by omega
    have c : r ≠ 10 := by omega
    have d : r ≠ 11 := by omega
    have e : r ≠ 12 := by omega
    have f : r ≠ 13 := by omega
    have g : r ≠ 14 := by omega
    simp only [GuardInlineOps.run,negation,List.foldl_cons,List.foldl_nil,GuardInlineOps.step,
      GuardInlineOps.put,GuardInlineOps.store,
      a,b,c,d,e,f,g,↓reduceIte]

/-- Fill the negation slice's five input words and point X20 at them. -/
def seed (x : Fp) : GuardInlineOps.State :=
  ⟨fun i => if i = 20 then input else 0,
   fun p => if p = input then x.raw.a else if p = input+8 then x.raw.b
     else if p = input+16 then x.raw.c else if p = input+24 then x.raw.d
     else if p = input+32 then x.raw.e else 0⟩

def negWords (x : Fp) :=
  GuardInlineOps.load (GuardInlineOps.run (seed x) GuardInlineOps.negation) 80

theorem negWords_eq (x : Fp) : negWords x = (GuardCarry.neg x).raw := by
  rw [negWords,(negEffect _).1]
  rfl

def negate (x : Fp) : Fp :=
  ⟨negWords x,by rw [negWords_eq]; exact (GuardCarry.neg x).tight⟩

theorem negate_eq (x : Fp) : negate x = GuardCarry.neg x := by
  have same (a b : Fp) (h : a.raw = b.raw) : a = b := by
    cases a
    cases b
    simp only [Fp.mk.injEq]
    exact h
  exact same (negate x) (GuardCarry.neg x) (negWords_eq x)

def eval (z : Fp) : Field → Fp
  | .input => z
  | .correction => GuardConstants.correction
  | .power x => GuardPower.run (eval z x)
  | .product x y => GuardProduct.run (eval z x) (eval z y)
  | .square x n => GuardSquare.run (eval z x) n
  | .neg x => negate (eval z x)

def execute (z : Fp) : Tree → Option Fp
  | .failure => none
  | .success x => some (eval z x)
  | .test x y yes no =>
    if GuardCompare.run (eval z x) (eval z y) then execute z yes else execute z no

def run (z : Fp) : Option Fp :=
  (decode GuardText.root).bind (execute z)

theorem exact_run (z : Fp) : run z = GuardField.probe z := by
  rw [run,decoded,Option.bind_some]
  simp only [expected,execute,eval,negate_eq,GuardField.probe,GuardField.once]
  rfl

end Fastpq.Security.GuardRoot
