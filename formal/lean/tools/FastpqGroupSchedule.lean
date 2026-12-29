import FastpqGroupSites
import FastpqGroupPoint
import FastpqGroupDouble

/-! Dataflow of the four local helpers. Slots are 32-byte fields, addressed
by base register and byte offset. The scratch area is disjoint from both
inputs and the result. X22 may designate the same point as X23 or X24.
All source reads precede the first output write. The in-place three-field
double preserves the fourth slot. -/
namespace Fastpq.Security.GroupSchedule
open GroupScan (Field Registers unpack)
open GroupPointBase (Extended Bounded Signed view)
open GroupOps (State Address)
open GroupSites (Call Kind code)
set_option maxRecDepth 20000
set_option maxHeartbeats 2000000

abbrev Memory := Nat → Nat → Field
abbrev Incoming := Memory → Call → State
abbrev Kernel := Memory → Call → Field

def execute (s : Incoming) : Kernel := fun m c =>
  let a := c.args.left
  let b := c.args.right
  GroupOps.run (code c.kind) (s m c) (m a.base a.offset) (m b.base b.offset)

structure Ops where
  plus : Field → Field → Field
  minus : Field → Field → Field
  twice : Field → Field
  square : Field → Field
  product : Field → Field → Field
  canonical : Field → Field → Field
  norm : Field → Field
  k : Field

def eval (u : Ops) : Kernel := fun m c =>
  let x := m c.args.left.base c.args.left.offset
  let y := m c.args.right.base c.args.right.offset
  match c.kind with
  | .plus => u.plus x y
  | .minus => u.minus x y
  | .twice => u.twice x
  | .square => u.square x
  | .product => u.product x y
  | .canonical => u.canonical x y
  | .normalize => u.norm x
  | .constant => u.k

def field : Ops :=
  ⟨GroupLinear.add,GroupLinear.sub,GroupLinear.twice,GroupDouble.sqr,GroupPointBase.times,
    fun a b => GroupReduce.reduce true (GroupProduct.product a b),GroupLinear.normalize,GroupPoint.k⟩

theorem registers (s : Incoming) : execute s = eval field := by
  funext m c
  obtain ⟨k,args⟩ := c
  cases k
  · exact GroupBlocks.normalize_eq (s m ⟨.normalize,args⟩)
      (m args.left.base args.left.offset) (m args.right.base args.right.offset)
  · exact GroupBlocks.plus_eq (s m ⟨.plus,args⟩)
      (m args.left.base args.left.offset) (m args.right.base args.right.offset)
  · exact GroupBlocks.minus_eq (s m ⟨.minus,args⟩)
      (m args.left.base args.left.offset) (m args.right.base args.right.offset)
  · exact GroupBlocks.twice_eq (s m ⟨.twice,args⟩)
      (m args.left.base args.left.offset) (m args.right.base args.right.offset)
  · exact GroupBlocks.square_eq (s m ⟨.square,args⟩)
      (m args.left.base args.left.offset) (m args.right.base args.right.offset)
  · exact GroupBlocks.product_eq (s m ⟨.product,args⟩)
      (m args.left.base args.left.offset) (m args.right.base args.right.offset)
  · exact GroupBlocks.canonical_eq (s m ⟨.canonical,args⟩)
      (m args.left.base args.left.offset) (m args.right.base args.right.offset)
  · exact GroupBlocks.constant_eq (s m ⟨.constant,args⟩)
      (m args.left.base args.left.offset) (m args.right.base args.right.offset)

def coords (p : Extended) : Nat → Field
  | 0 => p.x
  | 32 => p.y
  | 64 => p.z
  | _ => p.w

def frame (p q : Extended) (scratch : Nat → Field) : Memory
  | 22 => coords p
  | 23 => coords p
  | 24 => coords q
  | _ => scratch

def write (left right : Bool) (m : Memory) (d : Address) (v : Field) : Memory := fun b o =>
  if o == d.offset && (b == d.base || (d.base == 22 && ((b == 23 && left) || (b == 24 && right))))
  then v else m b o

def program (f : Kernel) (calls : List Call) (left right : Bool)
    (p q : Extended) (scratch : Nat → Field) : Extended :=
  let m := calls.foldl (fun m c => write left right m c.args.dst (f m c)) (frame p q scratch)
  ⟨m 22 0,m 22 32,m 22 64,m 22 96⟩

private def doubleFlow (u : Ops) (p : Extended) (extended : Bool) : Extended :=
  let t0 := u.plus p.x p.y
  let t1 := u.square p.z
  let t2 := u.square p.x
  let t3 := u.square p.y
  let t1 := u.twice t1
  let t0 := u.square t0
  let t4 := u.plus t2 t3
  let t2 := u.minus t2 t3
  let t3 := u.plus t1 t2
  let t1 := u.minus t4 t0
  ⟨u.product t1 t3,u.product t2 t4,u.product t3 t2,if extended then u.product t1 t4 else p.w⟩

private def addFlow (u : Ops) (p q : Extended) : Extended :=
  let a := u.product (u.minus p.y p.x) (u.minus q.y q.x)
  let b := u.product (u.plus p.y p.x) (u.plus q.y q.x)
  let c := u.product u.k (u.product p.w q.w)
  let d := u.product p.z (u.twice q.z)
  let e := u.minus b a
  let f := u.minus d c
  let g := u.plus d c
  let h := u.plus b a
  ⟨u.product e f,u.product g h,u.product f g,u.product e h⟩

private def mixedFlow (u : Ops) (p : Extended) (r : Registers) : Extended :=
  let a := u.product (u.minus p.y p.x) r.1
  let b := u.product (u.plus p.y p.x) r.2.1
  let c := u.product p.w r.2.2
  let d := u.twice p.z
  let e := u.minus b a
  let f := u.minus d c
  let g := u.plus d c
  let h := u.plus b a
  ⟨u.product e f,u.product g h,u.product f g,u.product e h⟩

def triple (r : Registers) (extra : Field) : Extended := ⟨r.1,r.2.1,r.2.2,extra⟩

private theorem doubles (u : Ops) (p q : Extended) (m : Nat → Field) (l r : Bool) :
    program (eval u) GroupSites.epdouble l r p q m = doubleFlow u p true ∧
    program (eval u) GroupSites.pdouble true r p q m = doubleFlow u p false := by
  constructor <;> rfl

private theorem adds (u : Ops) (p q : Extended) (m : Nat → Field) (l r : Bool) :
    program (eval u) GroupSites.epadd l r p q m = addFlow u p q := by rfl

private theorem mixedAdd (u : Ops) (p : Extended) (t : Registers) (e : Field)
    (m : Nat → Field) (l r : Bool) :
    program (eval u) GroupSites.pepadd l r p (triple t e) m = mixedFlow u p t := by rfl

theorem doubling (s : Incoming) (p q : Extended) (m : Nat → Field) (l r : Bool) :
    program (execute s) GroupSites.epdouble l r p q m = GroupDouble.epdouble p ∧
    program (execute s) GroupSites.pdouble true r p q m = GroupDouble.pdouble p := by
  rw [registers]
  exact doubles field p q m l r

theorem addition (s : Incoming) (p q : Extended) (m : Nat → Field) (l r : Bool) :
    program (execute s) GroupSites.epadd l r p q m = GroupPoint.epadd p q := by
  rw [registers]
  rw [adds]
  simp only [addFlow,field,GroupPoint.epadd]

theorem mixed (s : Incoming) (p : Extended) (t : Registers) (e : Field)
    (m : Nat → Field) (l r : Bool) :
    program (execute s) GroupSites.pepadd l r p (triple t e) m = GroupPoint.pepadd p t := by
  rw [registers]
  rw [mixedAdd]
  simp only [mixedFlow,field,GroupPoint.pepadd]

end Fastpq.Security.GroupSchedule
