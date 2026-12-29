import FastpqGuardOps
import FastpqInvCode

/-! The 130 instructions of the arm64 Fiat product. The X0 and X1
inputs are five limbs each. All loads precede the first store through
X8. Each ADD-with-carry consumes the last flag-setting low addition. -/
namespace Fastpq.Security.GuardMulOps
open StrictField (Limbs)
open GuardRound (ALU Pair Rows product plus propagate finish)
set_option maxRecDepth 32768
set_option maxHeartbeats 2400000

inductive Op where
  | save
  | ldp (a b src off : Nat)
  | ldr (d src off : Nat)
  | mov (d k : Nat)
  | alu (op : GuardOps.Op)
  | stp (a b off : Nat)
  | str (a off : Nat)
  | restore
  | ret

def encode : Op → Nat
  | .save => 0xa9bf4ff4
  | .ldp a b src off => InvCode.ldp a b src off
  | .ldr d src off => InvCode.imm 0xf9400000 d src (off/8)
  | .mov d k => 0x52800000+32*k+d
  | .alu op => GuardOps.encode op
  | .stp a b off => InvCode.stp a b 8 off
  | .str a off => InvCode.imm 0xf9000000 a 8 (off/8)
  | .restore => 0xa8c14ff4
  | .ret => 0xd65f03c0

def code : List Op := [
  .save,.ldp 12 10 1 24,.mov 9 19,.alu (.mul 15 10 9),
  .ldp 17 13 1 8,.alu (.mul 3 12 9),.ldp 11 14 0 0,.alu (.mul 5 13 9),
  .ldr 2 1 0,.alu (.mul 4 17 9),.ldp 16 1 0 16,.ldr 0 0 32,
  .alu (.umulh 6 4 0),.alu (.mul 4 4 0),.alu (.umulh 7 5 1),.alu (.mul 19 5 1),
  .alu (.mul 20 2 11),.alu (.adds 4 4 20),.alu (.umulh 20 2 11),.alu (.adc 6 6 20),
  .alu (.umulh 20 3 16),.alu (.adds 4 4 19),.alu (.mul 19 3 16),.alu (.adc 6 6 7),
  .alu (.umulh 7 15 14),.alu (.adds 4 4 19),.alu (.mul 19 15 14),.alu (.adc 6 6 20),
  .alu (.umulh 20 2 14),.alu (.adds 4 4 19),.alu (.mul 19 2 14),.alu (.adc 6 6 7),
  .alu (.mul 7 17 11),.alu (.adds 7 7 19),.alu (.umulh 19 17 11),.alu (.adc 19 19 20),
  .alu (.umulh 20 5 0),.alu (.mul 5 5 0),.alu (.adds 5 7 5),.alu (.umulh 7 3 1),
  .alu (.adc 19 19 20),.alu (.mul 20 3 1),.alu (.adds 5 5 20),.alu (.umulh 20 15 16),
  .alu (.adc 7 19 7),.alu (.mul 19 15 16),.alu (.adds 5 5 19),.alu (.umulh 19 2 16),
  .alu (.extr 6 6 4),.alu (.adc 7 7 20),.alu (.mul 20 2 16),.alu (.adds 5 5 6),
  .alu (.mul 6 17 14),.alu (.cinc 7 7),.alu (.adds 6 6 20),.alu (.umulh 20 17 14),
  .alu (.adc 19 20 19),.alu (.mul 20 13 11),.alu (.adds 6 6 20),.alu (.umulh 20 13 11),
  .alu (.adc 19 19 20),.alu (.umulh 20 3 0),.alu (.mul 3 3 0),.alu (.adds 3 6 3),
  .alu (.umulh 6 15 1),.alu (.adc 19 19 20),.alu (.mul 20 15 1),.alu (.adds 3 3 20),
  .alu (.umulh 20 2 1),.alu (.adc 6 19 6),.alu (.mul 19 2 1),.alu (.extr 7 7 5),
  .alu (.adds 3 3 7),.alu (.mul 7 17 16),.alu (.cinc 6 6),.alu (.adds 7 7 19),
  .alu (.umulh 19 17 16),.alu (.adc 19 19 20),.alu (.mul 20 13 14),.alu (.adds 7 7 20),
  .alu (.umulh 20 13 14),.alu (.adc 19 19 20),.alu (.mul 20 12 11),.alu (.adds 7 7 20),
  .alu (.umulh 20 12 11),.alu (.adc 19 19 20),.alu (.mul 20 15 0),.alu (.adds 7 7 20),
  .alu (.umulh 15 15 0),.alu (.adc 15 19 15),.alu (.umulh 19 2 0),.alu (.mul 0 2 0),
  .alu (.extr 2 6 3),.alu (.adds 2 7 2),.alu (.cinc 15 15),.alu (.mul 6 17 1),
  .alu (.adds 0 6 0),.alu (.umulh 17 17 1),.alu (.adc 17 17 19),.alu (.mul 1 13 16),
  .alu (.adds 0 0 1),.alu (.umulh 13 13 16),.alu (.adc 13 17 13),.alu (.mul 16 12 14),
  .alu (.adds 16 0 16),.alu (.umulh 12 12 14),.alu (.adc 12 13 12),.alu (.mul 13 10 11),
  .alu (.adds 13 16 13),.alu (.umulh 10 10 11),.alu (.adc 10 12 10),.alu (.extr 11 15 2),
  .alu (.adds 11 13 11),.alu (.mask 12 4),.alu (.cinc 10 10),.alu (.extr 10 10 11),
  .alu (.madd 9 10 9 12),.alu (.mask 10 5),.alu (.mask 12 3),.alu (.shifted 10 10 9),
  .alu (.mask 9 9),.alu (.shifted 12 12 10),.alu (.mask 10 10),.stp 9 10 0,
  .alu (.mask 9 2),.stp 12 9 16,.alu (.mask 9 11),.str 9 32,
  .restore,.ret]

def Linked : Prop :=
  GuardText.product = code.map encode ∧ code.length = 130

theorem sites : Linked := by constructor <;> decide +kernel

abbrev Bank := Nat → Nat
structure CPU where
  cpu : GuardOps.CPU
  out : Bank
  saved : Pair

def source (x y : Limbs) (src off : Nat) :=
  let t := if src = 0 then x else y
  match off with
  | 0 => t.a
  | 8 => t.b
  | 16 => t.c
  | 24 => t.d
  | _ => t.e

def write (dst : Bank) (off v : Nat) := fun i => if i = off then v else dst i

def step (u : ALU) (x y : Limbs) (s : CPU) : Op → CPU
  | .save => {s with saved := (s.cpu.r 20,s.cpu.r 19)}
  | .ldp a b src off =>
    {s with cpu := GuardOps.put (GuardOps.put s.cpu a (source x y src off)) b (source x y src (off+8))}
  | .ldr d src off => {s with cpu := GuardOps.put s.cpu d (source x y src off)}
  | .mov d k => {s with cpu := GuardOps.put s.cpu d k}
  | .alu op => {s with cpu := GuardOps.step u s.cpu op}
  | .stp a b off => {s with out := write (write s.out off (s.cpu.r a)) (off+8) (s.cpu.r b)}
  | .str a off => {s with out := write s.out off (s.cpu.r a)}
  | .restore => {s with cpu := GuardOps.put (GuardOps.put s.cpu 20 s.saved.1) 19 s.saved.2}
  | .ret => s

def execute (u : ALU) (x y : Limbs) (s : CPU) := code.foldl (step u x y) s

def output (s : CPU) : Limbs := ⟨s.out 0,s.out 8,s.out 16,s.out 24,s.out 32⟩

def five (u : ALU) (a b c d e : Pair) := plus u (plus u (plus u (plus u a b) c) d) e

def rows (u : ALU) (x y : Limbs) : Rows :=
  let b := u.mul y.b 19
  let c := u.mul y.c 19
  let d := u.mul y.d 19
  let e := u.mul y.e 19
  let p := product u
  ⟨five u (p b x.e) (p y.a x.a) (p c x.d) (p d x.c) (p e x.b),
   five u (p y.b x.a) (p y.a x.b) (p c x.e) (p d x.d) (p e x.c),
   five u (p y.b x.b) (p y.a x.c) (p y.c x.a) (p d x.e) (p e x.d),
   five u (p y.b x.c) (p y.a x.d) (p y.c x.b) (p y.d x.a) (p e x.e),
   five u (p y.b x.d) (p y.a x.e) (p y.c x.c) (p y.d x.b) (p y.e x.a)⟩

def multiply (u : ALU) (x y : Limbs) := finish u (propagate u (rows u x y)) 19

theorem executed (u : ALU) (x y : Limbs) (s : CPU) :
    output (execute u x y s) = multiply u x y := by
  rfl

theorem preserved (u : ALU) (x y : Limbs) (s : CPU) :
    let t := execute u x y s
    t.cpu.r 8 = s.cpu.r 8 ∧ t.cpu.r 19 = s.cpu.r 19 ∧ t.cpu.r 20 = s.cpu.r 20 := by
  exact ⟨rfl,rfl,rfl⟩

end Fastpq.Security.GuardMulOps
