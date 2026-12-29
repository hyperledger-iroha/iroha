import FastpqGroupOps

/-! The arithmetic blocks of edwards25519_scalarmuldouble. The same Op
lists drive instruction encoding and symbolic execution. Each equality
below quantifies over the incoming registers, carry and prior output. -/
namespace Fastpq.Security.GroupBlocks
open GroupOps (Op State run step read ALU arm stepWith)
open GroupScan (Field unpack)
set_option maxRecDepth 32000
set_option maxHeartbeats 3200000

def normalize : List Op := [
  .load 10 11 false false, .load 12 13 false true, .addsI 14 10 0x26, .adcs 15 11 31,
  .adcs 16 12 31, .adcs 17 13 31, .hs 10 14 10, .hs 11 15 11,
  .hs 12 16 12, .hs 13 17 13, .store 10 11 false, .store 12 13 true]

def plus : List Op := [
  .load 3 4 false false, .load 7 8 true false, .adds 3 3 7, .adcs 4 4 8,
  .load 5 6 false true, .load 7 8 true true, .adcs 5 5 7, .adcs 6 6 8,
  .mov 9 0x26, .hs 9 9 31, .adds 3 3 9, .adcs 4 4 31,
  .adcs 5 5 31, .adc 6 6 31, .store 3 4 false, .store 5 6 true]

def minus : List Op := [
  .load 5 6 false false, .load 4 3 true false, .subs 5 5 4, .sbcs 6 6 3,
  .load 7 8 false true, .load 4 3 true true, .sbcs 7 7 4, .sbcs 8 8 3,
  .mov 4 0x26, .lo 3 4 31, .subs 5 5 3, .sbcs 6 6 31,
  .sbcs 7 7 31, .sbc 8 8 31, .store 5 6 false, .store 7 8 true]

def twice : List Op := [
  .load 3 4 false false, .adds 3 3 3, .adcs 4 4 4, .load 5 6 false true,
  .adcs 5 5 5, .adcs 6 6 6, .mov 9 0x26, .hs 9 9 31,
  .adds 3 3 9, .adcs 4 4 31, .adcs 5 5 31, .adc 6 6 31,
  .store 3 4 false, .store 5 6 true]

def squareRows : List Op := [
  .load 2 3 false false, .mul 9 2 3, .umulh 10 2 3, .load 4 5 false true,
  .mul 11 2 5, .umulh 12 2 5, .mul 7 2 4, .umulh 6 2 4,
  .adds 10 10 7, .adcs 11 11 6, .mul 7 3 4, .umulh 6 3 4,
  .adc 6 6 31, .adds 11 11 7, .mul 13 4 5, .umulh 14 4 5,
  .adcs 12 12 6, .mul 7 3 5, .umulh 6 3 5, .adc 6 6 31,
  .adds 12 12 7, .adcs 13 13 6, .adc 14 14 31, .adds 9 9 9,
  .adcs 10 10 10, .adcs 11 11 11, .adcs 12 12 12, .adcs 13 13 13,
  .adcs 14 14 14, .cset 6, .umulh 7 2 2, .mul 8 2 2,
  .adds 9 9 7, .mul 7 3 3, .adcs 10 10 7, .umulh 7 3 3,
  .adcs 11 11 7, .mul 7 4 4, .adcs 12 12 7, .umulh 7 4 4,
  .adcs 13 13 7, .mul 7 5 5, .adcs 14 14 7, .umulh 7 5 5,
  .adc 6 6 7]

def squareTail : List Op := [
  .mov 3 0x26, .mul 7 3 12, .umulh 4 3 12, .adds 8 8 7,
  .mul 7 3 13, .umulh 13 3 13, .adcs 9 9 7, .mul 7 3 14,
  .umulh 14 3 14, .adcs 10 10 7, .mul 7 3 6, .umulh 6 3 6,
  .adcs 11 11 7, .cset 12, .adds 11 11 14, .adc 12 12 6,
  .cmn 11 11, .mask 11 11, .adc 2 12 12, .mov 3 0x13,
  .mul 7 3 2, .adds 8 8 7, .adcs 9 9 4, .adcs 10 10 13,
  .adc 11 11 31, .store 8 9 false, .store 10 11 true]

def square := squareRows ++ squareTail

def productRows : List Op := [
  .load 3 4 false false, .load 7 8 true false, .mul 12 3 7, .umulh 13 3 7,
  .mul 11 3 8, .umulh 14 3 8, .adds 13 13 11, .load 9 10 true true,
  .mul 11 3 9, .umulh 15 3 9, .adcs 14 14 11, .mul 11 3 10,
  .umulh 16 3 10, .adcs 15 15 11, .adc 16 16 31, .load 5 6 false true,
  .mul 11 4 7, .adds 13 13 11, .mul 11 4 8, .adcs 14 14 11,
  .mul 11 4 9, .adcs 15 15 11, .mul 11 4 10, .adcs 16 16 11,
  .umulh 3 4 10, .adc 3 3 31, .umulh 11 4 7, .adds 14 14 11,
  .umulh 11 4 8, .adcs 15 15 11, .umulh 11 4 9, .adcs 16 16 11,
  .adc 3 3 31, .mul 11 5 7, .adds 14 14 11, .mul 11 5 8,
  .adcs 15 15 11, .mul 11 5 9, .adcs 16 16 11, .mul 11 5 10,
  .adcs 3 3 11, .umulh 4 5 10, .adc 4 4 31, .umulh 11 5 7,
  .adds 15 15 11, .umulh 11 5 8, .adcs 16 16 11, .umulh 11 5 9,
  .adcs 3 3 11, .adc 4 4 31, .mul 11 6 7, .adds 15 15 11,
  .mul 11 6 8, .adcs 16 16 11, .mul 11 6 9, .adcs 3 3 11,
  .mul 11 6 10, .adcs 4 4 11, .umulh 5 6 10, .adc 5 5 31,
  .umulh 11 6 7, .adds 16 16 11, .umulh 11 6 8, .adcs 3 3 11,
  .umulh 11 6 9, .adcs 4 4 11, .adc 5 5 31]

def productTail : List Op := [
  .mov 7 0x26, .mul 11 7 16, .umulh 9 7 16, .adds 12 12 11,
  .mul 11 7 3, .umulh 3 7 3, .adcs 13 13 11, .mul 11 7 4,
  .umulh 4 7 4, .adcs 14 14 11, .mul 11 7 5, .umulh 5 7 5,
  .adcs 15 15 11, .cset 16, .adds 15 15 4, .adc 16 16 5,
  .cmn 15 15, .mask 15 15, .adc 8 16 16, .mov 7 0x13,
  .mul 11 7 8, .adds 12 12 11, .adcs 13 13 9, .adcs 14 14 3,
  .adc 15 15 31, .store 12 13 false, .store 14 15 true]

def product := productRows ++ productTail

def canonicalTail : List Op := [
  .mov 7 0x26, .mul 11 7 16, .umulh 9 7 16, .adds 12 12 11,
  .mul 11 7 3, .umulh 3 7 3, .adcs 13 13 11, .mul 11 7 4,
  .umulh 4 7 4, .adcs 14 14 11, .mul 11 7 5, .umulh 5 7 5,
  .adcs 15 15 11, .cset 16, .adds 15 15 4, .adc 16 16 5,
  .cmn 15 15, .top 15 15, .adc 8 16 16, .mov 7 0x13,
  .madd 11 7 8 7, .adds 12 12 11, .adcs 13 13 9, .adcs 14 14 3,
  .adcs 15 15 31, .lo 7 7 31, .subs 12 12 7, .sbcs 13 13 31,
  .sbcs 14 14 31, .sbc 15 15 31, .mask 15 15, .store 12 13 false,
  .store 14 15 true]

def canonical := productRows ++ canonicalTail

def constant : List Op := [
  .mov 0 0xf159, .mov 1 0xb156, .mov 2 0xd130, .mov 3 0xfce7,
  .movk 0 0x26b2 16, .movk 1 0x8283 16, .movk 2 0xeef3 16, .movk 3 0x56df 16,
  .movk 0 0x9b94 32, .movk 1 0x149a 32, .movk 2 0x80f2 32, .movk 3 0xd9dc 32,
  .movk 0 0xebd6 48, .movk 1 0xe0 48, .movk 2 0x198e 48, .movk 3 0x2406 48,
  .store 0 1 false, .store 2 3 true]

def k : Field := ((0xebd69b9426b2f159,0x00e0149a8283b156),
                   (0x198e80f2eef3d130,0x2406d9dc56dffce7))

theorem constant_eq (s : State) (a b : Field) : run constant s a b = k := by
  let z : State := ⟨fun _ => 0,0,k⟩
  have same : run constant s a b = run constant z k k := by rfl
  rw [same]
  decide +kernel

theorem k_eq : unpack k = (2*SignatureInput.d)%SignatureInput.prime := by decide +kernel

theorem plus_eq (s : State) (a b : Field) : run plus s a b = GroupLinear.add a b := by rfl

private def chain (f : Nat → Nat → Nat → Nat × Nat) (carry : Nat) (a b : Field) : Field × Nat :=
  let r0 := f a.1.1 b.1.1 carry
  let r1 := f a.1.2 b.1.2 r0.2
  let r2 := f a.2.1 b.2.1 r1.2
  let r3 := f a.2.2 b.2.2 r2.2
  (((r0.1,r1.1),(r2.1,r3.1)),r3.2)

private theorem minus_regs (u : ALU) (s : State) (a b : Field) :
    (minus.foldl (stepWith u a b) s).out =
      let t := chain u.sub 1 a b
      (chain u.sub 1 t.1 (GroupLinear.low (if t.2 = 0 then 38 else 0))).1 := by rfl

theorem minus_eq (s : State) (a b : Field) : run minus s a b = GroupLinear.sub a b :=
  minus_regs arm s a b

theorem twice_eq (s : State) (a b : Field) : run twice s a b = GroupLinear.twice a := by rfl

theorem normalize_eq (s : State) (a b : Field) :
    run normalize s a b = GroupLinear.normalize a := by
  let t := GroupLinear.sum a (GroupLinear.low 38)
  let pick := fun x y : Nat => if t.2 = 0 then x else y
  change ((pick a.1.1 t.1.1.1,pick a.1.2 t.1.1.2),
    (pick a.2.1 t.1.2.1,pick a.2.2 t.1.2.2)) = if t.2 = 0 then a else t.1
  unfold pick
  split <;> rfl

def wideProduct (s : State) : Field × Field :=
  (((read s 12,read s 13),(read s 14,read s 15)),
   ((read s 16,read s 3),(read s 4,read s 5)))

def wideSquare (s : State) : Field × Field :=
  (((read s 8,read s 9),(read s 10,read s 11)),
   ((read s 12,read s 13),(read s 14,read s 6)))

/- Compare the live registers at the two reduction boundaries. Specializing
the limb operations to arm below is by definitional equality. -/
open GroupSquare (Middle)
open GroupFold (Pending)

private def carry (alu : ALU) (q : Field) (x y z : Nat) : Field × Nat :=
  let l := alu.add q.1.1 x 0
  let m := alu.add q.1.2 y l.2
  let h := alu.add q.2.1 z m.2
  let t := alu.add q.2.2 0 h.2
  (((l.1,m.1),(h.1,t.1)),t.2)

private def initial (alu : ALU) (a : Nat) (b : Field) : Nat × Field :=
  let x12 := alu.mul a b.1.1
  let q := ((alu.high a b.1.1,alu.high a b.1.2),(alu.high a b.2.1,alu.high a b.2.2))
  (x12,(carry alu q (alu.mul a b.1.2) (alu.mul a b.2.1) (alu.mul a b.2.2)).1)

private def lower (alu : ALU) (q : Field) (a : Nat) (b : Field) : Nat × Field :=
  let l := alu.add q.1.1 (alu.mul a b.1.1) 0
  let m := alu.add q.1.2 (alu.mul a b.1.2) l.2
  let h := alu.add q.2.1 (alu.mul a b.2.1) m.2
  let t := alu.add q.2.2 (alu.mul a b.2.2) h.2
  let u := alu.add (alu.high a b.2.2) 0 t.2
  (l.1,((m.1,h.1),(t.1,u.1)))

private def row (alu : ALU) (q : Field) (a : Nat) (b : Field) : Nat × Field :=
  let s := lower alu q a b
  (s.1,(carry alu s.2 (alu.high a b.1.1) (alu.high a b.1.2) (alu.high a b.2.1)).1)

private def rows (alu : ALU) (a b : Field) : Field × Field :=
  let row0 := initial alu a.1.1 b
  let row1 := row alu row0.2 a.1.2 b
  let row2 := row alu row1.2 a.2.1 b
  let row3 := row alu row2.2 a.2.2 b
  (((row0.1,row1.1),(row2.1,row3.1)),row3.2)

private def crossTerms (alu : ALU) (a b c d : Nat) : Middle :=
  let x9 := alu.mul a b
  let x10 := alu.high a b
  let x11 := alu.mul a d
  let x12 := alu.high a d
  let x10 := alu.add x10 (alu.mul a c) 0
  let x11 := alu.add x11 (alu.high a c) x10.2
  let x6 := (alu.add (alu.high b c) 0 x11.2).1
  let x11 := alu.add x11.1 (alu.mul b c) 0
  let x13 := alu.mul c d
  let x14 := alu.high c d
  let x12 := alu.add x12 x6 x11.2
  let x6 := (alu.add (alu.high b d) 0 x12.2).1
  let x12 := alu.add x12.1 (alu.mul b d) 0
  let x13 := alu.add x13 x6 x12.2
  let x14 := (alu.add x14 0 x13.2).1
  ⟨x9,x10.1,x11.1,x12.1,x13.1,x14⟩

private def doubled (alu : ALU) (u : Middle) : Middle × Nat :=
  let x9 := alu.add u.x9 u.x9 0
  let x10 := alu.add u.x10 u.x10 x9.2
  let x11 := alu.add u.x11 u.x11 x10.2
  let x12 := alu.add u.x12 u.x12 x11.2
  let x13 := alu.add u.x13 u.x13 x12.2
  let x14 := alu.add u.x14 u.x14 x13.2
  (⟨x9.1,x10.1,x11.1,x12.1,x13.1,x14.1⟩,x14.2)

private def diagonal (alu : ALU) (a b c d : Nat) (u : Middle × Nat) : (Field × Field) × Nat :=
  let x8 := alu.mul a a
  let x9 := alu.add u.1.x9 (alu.high a a) 0
  let x10 := alu.add u.1.x10 (alu.mul b b) x9.2
  let x11 := alu.add u.1.x11 (alu.high b b) x10.2
  let x12 := alu.add u.1.x12 (alu.mul c c) x11.2
  let x13 := alu.add u.1.x13 (alu.high c c) x12.2
  let x14 := alu.add u.1.x14 (alu.mul d d) x13.2
  let x6 := alu.add u.2 (alu.high d d) x14.2
  ((((x8,x9.1),(x10.1,x11.1)),((x12.1,x13.1),(x14.1,x6.1))),x6.2)

private def squared (alu : ALU) (x : Field) : Field × Field :=
  let a := x.1.1
  let b := x.1.2
  let c := x.2.1
  let d := x.2.2
  (diagonal alu a b c d (doubled alu (crossTerms alu a b c d))).1

private def fold (alu : ALU) (lo hi : Field) : Pending :=
  let a := alu.add lo.1.1 (alu.mul 38 hi.1.1) 0
  let b := alu.add lo.1.2 (alu.mul 38 hi.1.2) a.2
  let c := alu.add lo.2.1 (alu.mul 38 hi.2.1) b.2
  let d := alu.add lo.2.2 (alu.mul 38 hi.2.2) c.2
  let e := alu.add d.1 (alu.high 38 hi.2.1) 0
  let h := (alu.add d.2 (alu.high 38 hi.2.2) e.2).1
  let flag := (alu.add e.1 e.1 0).2
  ⟨((a.1,b.1),(c.1,alu.mask e.1)),alu.high 38 hi.1.1,alu.high 38 hi.1.2,(alu.add h h flag).1⟩

private def acc (alu : ALU) (canonical : Bool) (f : Pending) : Field × Nat :=
  let z := if canonical then (19*f.q+19)%2^64 else alu.mul 19 f.q
  let top := if canonical then f.body.2.2 ||| 2^63 else f.body.2.2
  let a := alu.add f.body.1.1 z 0
  let b := alu.add f.body.1.2 f.mid a.2
  let c := alu.add f.body.2.1 f.upper b.2
  let d := alu.add top 0 c.2
  (((a.1,b.1),(c.1,d.1)),d.2)

private def correct (alu : ALU) (x : Field) (carry : Nat) : Field :=
  let fix := if carry = 0 then 19 else 0
  let a := alu.sub x.1.1 fix 1
  let b := alu.sub x.1.2 0 a.2
  let c := alu.sub x.2.1 0 b.2
  let d := alu.sub x.2.2 0 c.2
  ((a.1,b.1),(c.1,alu.mask d.1))

private def red (alu : ALU) (canonical : Bool) (w : Field × Field) :=
  let f := fold alu w.1 w.2
  let a := acc alu canonical f
  if canonical then correct alu a.1 a.2 else a.1

private theorem rows_regs (u : ALU) (s : State) (a b : Field) :
    wideProduct (productRows.foldl (stepWith u a b) s) = rows u a b := by rfl

theorem rows_eq (s : State) (a b : Field) :
    wideProduct (productRows.foldl (step a b) s) = GroupProduct.product a b :=
  rows_regs arm s a b

private theorem diagonal_regs (u : ALU) (s : State) (a b : Field) :
    wideSquare (squareRows.foldl (stepWith u a b) s) = squared u a := by rfl

theorem diagonal_eq (s : State) (a b : Field) :
    wideSquare (squareRows.foldl (step a b) s) = GroupSquare.square a :=
  diagonal_regs arm s a b

private theorem product_regs (u : ALU) (s : State) (a b : Field) :
    (productTail.foldl (stepWith u a b) s).out = red u false (wideProduct s) := by rfl

theorem product_tail (s : State) (a b : Field) :
    run productTail s a b = GroupReduce.reduce false (wideProduct s) :=
  product_regs arm s a b

theorem product_eq (s : State) (a b : Field) :
    run product s a b = GroupReduce.reduce false (GroupProduct.product a b) := by
  unfold product run
  rw [List.foldl_append,← rows_eq s a b]
  exact product_tail _ _ _

private theorem canonical_regs (u : ALU) (s : State) (a b : Field) :
    (canonicalTail.foldl (stepWith u a b) s).out = red u true (wideProduct s) := by rfl

theorem canonical_tail (s : State) (a b : Field) :
    run canonicalTail s a b = GroupReduce.reduce true (wideProduct s) :=
  canonical_regs arm s a b

theorem canonical_eq (s : State) (a b : Field) :
    run canonical s a b = GroupReduce.reduce true (GroupProduct.product a b) := by
  unfold canonical run
  rw [List.foldl_append,← rows_eq s a b]
  exact canonical_tail _ _ _

private theorem square_regs (u : ALU) (s : State) (a b : Field) :
    (squareTail.foldl (stepWith u a b) s).out = red u false (wideSquare s) := by rfl

theorem square_tail (s : State) (a b : Field) :
    run squareTail s a b = GroupReduce.reduce false (wideSquare s) :=
  square_regs arm s a b

theorem square_eq (s : State) (a b : Field) :
    run square s a b = GroupReduce.reduce false (GroupSquare.square a) := by
  unfold square run
  rw [List.foldl_append,← diagonal_eq s a b]
  exact square_tail _ _ _

end Fastpq.Security.GroupBlocks
