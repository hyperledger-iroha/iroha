import FastpqDeployDalekWords
import FastpqGuardProduct

/-! Dalek multiplication at 0x1000d7bd0 in the pinned arm64 image.
The machine consumes two five-word views. All six loads precede the
first result store. X0 and X1 are last used as addresses immediately
before their first arithmetic writes. The caller supplies readable
views and a separate 16-byte save area. This projection models the
saved words, the ALU's carry flag, and the five-word output buffer. -/
namespace Fastpq.Security.DeployDalekProduct
open StrictField (Limbs B Loose)
open GuardRound (ALU Rows arm product pair propagate)
open GuardMulOps (CPU Op output step encode five)
open DeployDalekWords (timesEntry times)
set_option maxRecDepth 32768
set_option maxHeartbeats 2100000

/-- Recognize the formats in this product. Re-encode all fields,
including shifts, conditions, the fixed X8 destination base and SP
writeback. Restrict memory operands to the two input views. -/
private def proposed (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let a := w/1024%32
  let m := w/65536%32
  if w = 0xa9bf4ff4 then some Op.save
  else if w = 0xa8c14ff4 then some .restore
  else if w = 0xd65f03c0 then some .ret
  else if w/2^22 = 0xa9400000/2^22 ∧ n ≤ 1 ∧ w/32768%128 ≤ 3 then
    some (.ldp d a n (8*(w/32768%128)))
  else if w/2^22 = 0xf9400000/2^22 ∧ n ≤ 1 ∧ w/1024%4096 ≤ 4 then
    some (.ldr d n (8*(w/1024%4096)))
  else if w/2^22 = 0xa9000000/2^22 ∧ w/32768%128 ≤ 3 then
    some (.stp d a (8*(w/32768%128)))
  else if w/2^22 = 0xf9000000/2^22 ∧ w/1024%4096 ≤ 4 then
    some (.str d (8*(w/1024%4096)))
  else if w/2^21 = 0x52800000/2^21 then some (.mov d (w/32%65536))
  else if w/2^21 = 0x9b000000/2^21 then
    some (.alu (if a = 31 then .mul d n m else .madd d n m a))
  else if w/2^21 = 0x9bc00000/2^21 then some (.alu (.umulh d n m))
  else if w/2^21 = 0xab000000/2^21 then some (.alu (.adds d n m))
  else if w/2^21 = 0x9a000000/2^21 then some (.alu (.adc d n m))
  else if w/2^21 = 0x9a800000/2^21 then some (.alu (.cinc d n))
  else if w/2^21 = 0x93c00000/2^21 then some (.alu (.extr d n m))
  else if w/2^21 = 0x92400000/2^21 then some (.alu (.mask d n))
  else if w/2^21 = 0x8b400000/2^21 then some (.alu (.shifted d n m))
  else none

def decode (w : Nat) : Option Op :=
  (proposed w).bind fun op => if encode op = w then some op else none

theorem exactWord {w : Nat} {op : Op} (h : decode w = some op) : encode op = w := by
  unfold decode at h
  rw [Option.bind_eq_some_iff] at h
  obtain ⟨o,_,g⟩ := h
  split at g
  · have : o = op := Option.some.inj g
    subst op;assumption
  · contradiction

def code : List Op := [
  .save,.mov 9 19,.ldp 16 10 1 0,.alu (.mul 17 10 9),
  .ldp 12 11 1 16,.alu (.mul 5 12 9),.alu (.mul 4 11 9),.ldr 13 1 32,
  .alu (.mul 1 13 9),.ldp 14 15 0 0,.alu (.umulh 2 16 14),.alu (.mul 6 16 14),
  .ldr 3 0 32,.alu (.umulh 7 3 17),.alu (.mul 17 3 17),.alu (.adds 6 17 6),
  .alu (.adc 7 7 2),.ldp 17 2 0 16,.alu (.umulh 0 2 5),.alu (.mul 19 2 5),
  .alu (.adds 6 6 19),.alu (.adc 0 7 0),.alu (.umulh 7 17 4),.alu (.mul 19 17 4),
  .alu (.adds 6 6 19),.alu (.adc 7 0 7),.alu (.umulh 19 15 1),.alu (.mul 0 15 1),
  .alu (.adds 0 6 0),.alu (.adc 6 7 19),.alu (.mul 7 14 10),.alu (.mul 19 3 5),
  .alu (.adds 7 19 7),.alu (.umulh 19 14 10),.alu (.umulh 5 3 5),.alu (.adc 5 5 19),
  .alu (.mul 19 2 4),.alu (.adds 7 7 19),.alu (.umulh 19 2 4),.alu (.adc 5 5 19),
  .alu (.mul 19 17 1),.alu (.adds 7 7 19),.alu (.umulh 19 17 1),.alu (.adc 5 5 19),
  .alu (.mul 19 15 16),.alu (.adds 7 7 19),.alu (.umulh 19 15 16),.alu (.adc 19 5 19),
  .alu (.mul 20 14 12),.alu (.extr 5 6 0),.alu (.adds 5 7 5),.alu (.mul 6 3 4),
  .alu (.cinc 7 19),.alu (.adds 6 6 20),.alu (.umulh 19 14 12),.alu (.umulh 4 3 4),
  .alu (.adc 4 4 19),.alu (.mul 19 2 1),.alu (.adds 6 6 19),.alu (.umulh 19 2 1),
  .alu (.adc 4 4 19),.alu (.mul 19 17 16),.alu (.adds 6 6 19),.alu (.umulh 19 17 16),
  .alu (.adc 4 4 19),.alu (.mul 19 15 10),.alu (.adds 6 6 19),.alu (.umulh 19 15 10),
  .alu (.adc 4 4 19),.alu (.mul 19 14 11),.alu (.extr 7 7 5),.alu (.adds 6 6 7),
  .alu (.mul 7 3 1),.alu (.cinc 4 4),.alu (.adds 7 7 19),.alu (.umulh 19 14 11),
  .alu (.umulh 1 3 1),.alu (.adc 1 1 19),.alu (.mul 19 2 16),.alu (.adds 7 7 19),
  .alu (.umulh 19 3 16),.alu (.mul 3 3 16),.alu (.umulh 16 2 16),.alu (.adc 16 1 16),
  .alu (.mul 1 17 10),.alu (.adds 1 7 1),.alu (.umulh 7 17 10),.alu (.adc 16 16 7),
  .alu (.mul 7 15 12),.alu (.adds 1 1 7),.alu (.umulh 7 15 12),.alu (.adc 16 16 7),
  .alu (.extr 4 4 6),.alu (.adds 1 1 4),.alu (.umulh 4 14 13),.alu (.mul 13 14 13),
  .alu (.cinc 14 16),.alu (.adds 13 3 13),.alu (.adc 16 19 4),.alu (.mul 3 2 10),
  .alu (.adds 13 13 3),.alu (.umulh 10 2 10),.alu (.adc 10 16 10),.alu (.mul 16 17 12),
  .alu (.adds 13 13 16),.alu (.umulh 12 17 12),.alu (.adc 10 10 12),.alu (.mul 12 15 11),
  .alu (.adds 12 13 12),.alu (.umulh 11 15 11),.alu (.extr 13 14 1),.alu (.adc 10 10 11),
  .alu (.adds 11 12 13),.alu (.mask 12 0),.alu (.cinc 10 10),.alu (.extr 10 10 11),
  .alu (.madd 9 10 9 12),.alu (.mask 10 5),.alu (.shifted 10 10 9),.alu (.mask 9 9),
  .stp 9 10 0,.alu (.mask 9 6),.alu (.mask 10 1),.stp 9 10 16,
  .alu (.mask 9 11),.str 9 32,.restore,.ret]

theorem linked : timesEntry = 0x1000d7bd0 ∧ times.length = 128 ∧
    times = code.map encode ∧ times.mapM decode = some code :=
  ⟨rfl,rfl,rfl,rfl⟩

/-- The fixed program reads word values even if its mathematical inputs
are larger than a machine word. -/
def words (x : Limbs) : Limbs :=
  ⟨x.a%2^64,x.b%2^64,x.c%2^64,x.d%2^64,x.e%2^64⟩

def rows (u : ALU) (x y : Limbs) : Rows :=
  let b := u.mul y.b 19
  let c := u.mul y.c 19
  let d := u.mul y.d 19
  let e := u.mul y.e 19
  let p := product u
  ⟨five u (p x.e b) (p y.a x.a) (p x.d c) (p x.c d) (p x.b e),
   five u (p x.e c) (p x.a y.b) (p x.d d) (p x.c e) (p x.b y.a),
   five u (p x.e d) (p x.a y.c) (p x.d e) (p x.c y.a) (p x.b y.b),
   five u (p x.e e) (p x.a y.d) (p x.d y.a) (p x.c y.b) (p x.b y.c),
   five u (p x.e y.a) (p x.a y.e) (p x.d y.b) (p x.c y.c) (p x.b y.d)⟩

/-- The last ADD LSR at word 118 leaves limb 1 unmasked. -/
def finish (u : ALU) (r : Rows) : Limbs :=
  let z := u.madd (u.extr r.e.2 r.e.1) 19 (u.mask r.a.1)
  ⟨u.mask z,u.shifted (u.mask r.b.1) z,u.mask r.c.1,u.mask r.d.1,u.mask r.e.1⟩

def multiply (u : ALU) (x y : Limbs) := finish u (propagate u (rows u x y))
def mul (x y : Limbs) := multiply arm (words x) (words y)

def execute (u : ALU) (x y : Limbs) (s : CPU) := code.foldl (step u x y) s

theorem schedule (u : ALU) (x y : Limbs) (s : CPU) :
    output (execute u x y s) = multiply u x y := by rfl

theorem preserved (u : ALU) (x y : Limbs) (s : CPU) :
    let t := execute u x y s
    t.saved = (s.cpu.r 20,s.cpu.r 19) ∧
    ∀ i, i = 8 ∨ (18 ≤ i ∧ i ≤ 30) → t.cpu.r i = s.cpu.r i := by
  refine ⟨rfl,?_⟩
  intro i h
  have hi : i = 8 ∨ i = 18 ∨ i = 19 ∨ i = 20 ∨ i = 21 ∨ i = 22 ∨ i = 23 ∨
      i = 24 ∨ i = 25 ∨ i = 26 ∨ i = 27 ∨ i = 28 ∨ i = 29 ∨ i = 30 := by omega
  rcases hi with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl <;> rfl

def runFrom (x y : Limbs) (s : CPU) : Option CPU :=
  (times.mapM decode).map fun ops => ops.foldl (step arm (words x) (words y)) s

def run (a b : Limbs) : Option Limbs := (runFrom a b GuardProduct.initial).map output

theorem arbitrary (a b : Limbs) (s : CPU) :
    (runFrom a b s).map output = some (mul a b) := by
  rw [runFrom,linked.2.2.2,Option.map_some,Option.map_some]
  exact congrArg some (schedule arm (words a) (words b) s)

theorem executed (a b : Limbs) : run a b = some (mul a b) :=
  arbitrary a b GuardProduct.initial

def accesses (o : Op) : Bool :=
  match o with
  | .alu _ | .mov .. => false
  | _ => true

theorem traffic : (code.zipIdx.filter fun p => accesses p.1) =
    [(.save,0),(.ldp 16 10 1 0,2),(.ldp 12 11 1 16,4),(.ldr 13 1 32,7),
     (.ldp 14 15 0 0,9),(.ldr 3 0 32,12),(.ldp 17 2 0 16,17),
     (.stp 9 10 0,120),(.stp 9 10 16,123),(.str 9 32,125),(.restore,126),(.ret,127)] :=
  rfl

def before (u : ALU) (a b : Limbs) (s : CPU) (i : Nat) :=
  (code.take i).foldl (step u a b) s

/-- The input and output bases still have their entry values at each
load or store which uses them. -/
theorem bases (u : ALU) (a b : Limbs) (s : CPU) :
    let atReg := fun i => (before u a b s i).cpu.r
    atReg 2 1 = s.cpu.r 1 ∧ atReg 4 1 = s.cpu.r 1 ∧ atReg 7 1 = s.cpu.r 1 ∧
    atReg 9 0 = s.cpu.r 0 ∧ atReg 12 0 = s.cpu.r 0 ∧ atReg 17 0 = s.cpu.r 0 ∧
    atReg 120 8 = s.cpu.r 8 ∧ atReg 123 8 = s.cpu.r 8 ∧ atReg 125 8 = s.cpu.r 8 :=
  ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩

/-- No input bounds are needed here. MADD wraps at 64 bits, so its
shifted contribution to the next limb is at most 8191. -/
def Bounded (z : Limbs) := z.a < B ∧ z.b < B+8191 ∧ z.c < B ∧ z.d < B ∧ z.e < B

theorem bounded (a b : Limbs) : Bounded (mul a b) := by
  have aux (r : Rows) : Bounded (finish arm r) := by
    have mask (v : Nat) : arm.mask v < B := Nat.mod_lt _ (by decide)
    have shifted (v x y z : Nat) : arm.shifted (arm.mask v) (arm.madd x y z) < B+8191 := by
      simp only [arm,B]
      apply Nat.lt_of_le_of_lt (Nat.mod_le _ _)
      have h : (x*y+z)%2^64 < 2^64 := Nat.mod_lt _ (by decide)
      generalize (x*y+z)%2^64 = t at *
      omega
    exact ⟨mask _,shifted _ _ _ _,mask _,mask _,mask _⟩
  exact aux _

theorem loose (a b : Limbs) : Loose (mul a b) := by
  have h := bounded a b
  simp only [Loose,StrictField.Bound,Bounded,B] at *
  omega

theorem words_eq {x : Limbs} (h : Loose x) : words x = x := by
  obtain ⟨a,b,c,d,e⟩ := x
  simp only [Loose,StrictField.Bound,B,words,Limbs.mk.injEq] at *
  omega

def sums (x y : Limbs) : Limbs :=
  ⟨x.e*(y.b*19) + y.a*x.a + x.d*(y.c*19) + x.c*(y.d*19) + x.b*(y.e*19),
   x.e*(y.c*19) + x.a*y.b + x.d*(y.d*19) + x.c*(y.e*19) + x.b*y.a,
   x.e*(y.d*19) + x.a*y.c + x.d*(y.e*19) + x.c*y.a + x.b*y.b,
   x.e*(y.e*19) + x.a*y.d + x.d*y.a + x.c*y.b + x.b*y.c,
   x.e*y.a + x.a*y.e + x.d*y.b + x.c*y.c + x.b*y.d⟩

theorem sums_eq (x y : Limbs) : sums x y = StrictField.products x y := by
  simp only [sums,StrictField.products,Limbs.mk.injEq]
  grind

theorem rows_eq (x y : Limbs) (h : Loose y) (w : StrictField.Wide (StrictField.products x y)) :
    rows arm x y = GuardRound.split (StrictField.products x y) := by
  have factor {v : Nat} (b : v ≤ 3*B) : arm.mul v 19 = v*19 :=
    Nat.mod_eq_of_lt (by unfold B at b; omega)
  have p (a b : Nat) : product arm a b = pair (a*b) := rfl
  obtain ⟨_,b,c,d,e⟩ := h
  rw [← sums_eq] at w ⊢
  obtain ⟨f,g,i,j,k⟩ := w.1
  simp only [rows,factor b,factor c,factor d,factor e,p]
  simp only [sums] at f g i j k
  rw [GuardProduct.five_eq f,GuardProduct.five_eq g,GuardProduct.five_eq i,
    GuardProduct.five_eq j,GuardProduct.five_eq k]
  rfl

def foldBack (x : Limbs) : Limbs :=
  let p := StrictField.chain x
  ⟨StrictField.wrap p%B,StrictField.tail p,p.c%B,p.d%B,p.e%B⟩

theorem folded (x : Limbs) (h : StrictField.Fits 128 x) :
    finish arm (GuardRound.split (StrictField.chain x)) = foldBack x := by
  let p := StrictField.chain x
  obtain ⟨_,⟨_,_,_,_,n⟩,_,w,t,_,_⟩ := h
  have s : p.e/B < 2^64 := Nat.lt_of_le_of_lt n (by decide)
  have z : arm.madd (p.e/B) 19 (p.a%B) = StrictField.wrap p := by
    change (p.e/B*19 + p.a%B)%2^64 = _
    rw [Nat.add_comm]; exact Nat.mod_eq_of_lt w
  have y : arm.shifted (p.b%B) (StrictField.wrap p) = StrictField.tail p := by
    change (p.b%B + StrictField.wrap p/B)%2^64 = _
    rw [Nat.add_comm]; exact Nat.mod_eq_of_lt t
  change finish arm (GuardRound.split p) = _
  simp only [finish,GuardRound.split,GuardRound.mask_eq,GuardRound.extr_eq _ s,z,y]
  rfl

theorem exactLimbs {a b : Limbs} (ha : Loose a) (hb : Loose b) :
    mul a b = foldBack (StrictField.products a b) := by
  have w := StrictField.product_bounds ha hb
  have fit := StrictField.carry_wide w
  rw [mul,words_eq ha,words_eq hb,multiply,rows_eq a b hb w,GuardRound.propagated _ fit,folded _ fit]

theorem sameValue (x : Limbs) : StrictField.eval (foldBack x) = StrictField.eval (StrictField.carry x) := by
  simp only [foldBack,StrictField.carry,StrictField.eval]
  generalize StrictField.chain x = p
  unfold B
  omega

theorem projected {a b : Limbs} (ha : Loose a) (hb : Loose b) :
    Loose (mul a b) ∧ StrictField.value (mul a b) =
      SignatureInput.mul (StrictField.value a) (StrictField.value b) := by
  refine ⟨loose a b,?_⟩
  rw [exactLimbs ha hb,← (StrictField.times_eq ha hb).2,StrictField.value,sameValue]
  rfl

#print axioms exactWord
#print axioms linked
#print axioms schedule
#print axioms preserved
#print axioms arbitrary
#print axioms executed
#print axioms traffic
#print axioms bases
#print axioms bounded
#print axioms loose
#print axioms words_eq
#print axioms sums_eq
#print axioms rows_eq
#print axioms folded
#print axioms exactLimbs
#print axioms sameValue
#print axioms projected
end Fastpq.Security.DeployDalekProduct
