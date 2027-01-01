import FastpqDeployNormalCopyBytes

/-! Each general-register store uses the value of the preceding
register definition. The second and third Q0 loads observe the earlier
writes at SP+128 and SP+96. The branch fallthrough stops before the
encoding-error handler. -/
namespace Fastpq.Security.DeployFlow.Normal.Copy
open GuardSave (CPU set)
open WideStack (Stack put get)
open DecoderRefinement (writeLE)
open DeployConsumer (Image)
open DeployFile (instructions)
set_option maxHeartbeats 1200000
set_option maxRecDepth 24000

structure Bases (a : CPU) : Prop where
  x22 : (a.reg 22).toNat = a.sp+128
  x24 : (a.reg 24).toNat = a.sp+360
  fp : (a.reg 29).toNat = a.sp+480
  fit : a.sp+496 < 2^64
  align : a.sp%16 = 0

def passed (a : CPU) : CPU := {a with pc := a.pc+168,reg := set a.reg 8 255}

def failed (a : CPU) : CPU :=
  {a with pc := a.pc+12,reg := set a.reg 8 (a.mem (a.sp+160)).toUInt64}

def partialLow (a : CPU) : Local :=
  let r := set a.reg 8 (read a.mem (a.sp+161) 4)
  let r := set r 8 (read a.mem (a.sp+164) 4)
  let r := set r 8 (read a.mem (a.sp+168) 2)
  ⟨⟨a.sp,a.pc+20,r,low a.mem a.sp⟩,[],false⟩

def partialHigh (a : CPU) : Local :=
  let r := set (partialLow a).cpu.reg 9 (read a.mem (a.sp+185) 8)
  ⟨⟨a.sp,a.pc+52,r,scratch a.mem a.sp⟩,get a.mem (a.sp+170) 16,false⟩

def output (a : CPU) : CPU :=
  ⟨a.sp,a.pc+232,(partialHigh (passed a)).cpu.reg,changed a.mem a.sp⟩

variable {a : CPU} {s h : Nat} {disk : Stack}

theorem addresses (b : Bases a) :
    (a.reg 22).toNat+33 = a.sp+161 ∧ (a.reg 22).toNat+42 = a.sp+170 ∧
    (a.reg 22).toNat+57+8 = a.sp+193 ∧
    (a.reg 29).toNat-120 = a.sp+360 ∧ (a.reg 29).toNat-96 = a.sp+384 ∧
    (a.reg 24).toNat+9+16 = a.sp+385 ∧ a.sp+392 < 2^64 ∧
    120 ≤ (a.reg 29).toNat ∧ a.sp%16 = 0 := by
  have := b.fit
  rw [b.x22,b.x24,b.fp]
  exact ⟨rfl,rfl,rfl,by omega,by omega,rfl,by omega,by omega,b.align⟩

private theorem folded {n : Nat} {code : List Nat} {ops : List Op}
    (rd : instructions a.mem s a.pc n = some code) (dec : List.mapM decode code = some ops) :
    block s n a = some (ops.foldl step ⟨a,[],false⟩).cpu := by
  simp only [block,rd,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

private theorem byte (m : Stack) (p : Nat) : read m p 1 = (m p).toUInt64 := by
  change (DecoderRefinement.little [m p]).toUInt64 = _
  simp [DecoderRefinement.little]

theorem tested (rd : instructions a.mem s a.pc 3 = some gate) :
    block s 3 a = some (if a.mem (a.sp+160) = 255 then passed a else failed a) := by
  rw [folded rd decoded.1]
  change some {a with pc := a.pc+8+(if decide ((read a.mem (a.sp+160) 1).toUInt32.toNat = 255) then 160 else 4),reg := set a.reg 8 (read a.mem (a.sp+160) 1)} = _
  rw [byte]
  by_cases t : a.mem (a.sp+160) = 255
  · rw [DeployStrictExit.selected t,t]
    rfl
  · have h : (a.mem (a.sp+160)).toUInt64.toUInt32.toNat ≠ 255 := by
      intro e
      apply t
      apply UInt8.toNat_inj.mp
      simpa using e
    simp only [t,h,decide_false,Bool.false_eq_true,↓reduceIte]
    rfl

private theorem lower (b : Bases a) :
    first.foldl step ⟨a,[],false⟩ = partialLow a := by
  let u := read a.mem ((a.reg 22).toNat+33) 4
  let m := put a.mem ((a.reg 29).toNat-120) (writeLE 4 u.toNat)
  let v := read m (a.sp+164) 4
  let t := put m ((a.reg 24).toNat+3) (writeLE 4 v.toNat)
  let w := read t (a.sp+168) 2
  change Local.mk ⟨a.sp,a.pc+20,set (set (set a.reg 8 u) 8 v) 8 w,t⟩ [] false = _
  have loc := (addresses b).2.2.2.1
  have eu : u = read a.mem (a.sp+161) 4 := by unfold u; rw [b.x22]
  have em : m = put a.mem (a.sp+360) (get a.mem (a.sp+161) 4) := by
    unfold m
    rw [loc,eu,stored _ _ _ (by decide)]
  have ev : v = read a.mem (a.sp+164) 4 := by
    unfold v read
    rw [em,unaltered (by omega)]
  have et : t = low a.mem a.sp := by
    unfold t low
    rw [em,ev,b.x24,stored _ _ _ (by decide)]
  have ew : w = read a.mem (a.sp+168) 2 := by
    unfold w read
    rw [et,low,unaltered (by omega),unaltered (by omega)]
  rw [eu,ev,ew,et]
  rfl

private theorem upper (b : Bases a) :
    second.foldl step (partialLow a) = partialHigh a := by
  let m := low a.mem a.sp
  let q := get m ((a.reg 22).toNat+42) 16
  let u := put m (a.sp+128) q
  let x := read u ((a.reg 22).toNat+57) 8
  let t := put u ((a.reg 22).toNat+15) (writeLE 8 x.toNat)
  let v := put t (a.sp+96) (get t (a.sp+128) 16)
  let z := put v (a.sp+111) (writeLE 8 x.toNat)
  change Local.mk ⟨a.sp,a.pc+52,set (partialLow a).cpu.reg 9 x,z⟩ (get z (a.sp+96) 16) false = _
  have eq : q = get a.mem (a.sp+170) 16 := by
    unfold q m low
    rw [b.x22,unaltered (by omega),unaltered (by omega)]
  have ex : x = read a.mem (a.sp+185) 8 := by
    unfold x u read
    rw [b.x22,eq,unaltered (by omega)]
    unfold m low
    rw [unaltered (by omega),unaltered (by omega)]
  have et : t = pair m a.mem a.sp (a.sp+128) := by
    unfold t u pair
    rw [eq,b.x22,ex,stored _ _ _ (by decide)]
  have ez : z = scratch a.mem a.sp := by
    unfold z v
    rw [et,overlap _ _ _ _ (by decide),ex,stored _ _ _ (by decide)]
    rfl
  rw [ez,ex]
  have e : get (scratch a.mem a.sp) (a.sp+96) 16 = get a.mem (a.sp+170) 16 :=
    overlap _ _ _ _ (by decide)
  rw [e]
  rfl

private theorem finalStores (b : Bases a) :
    (third.foldl step (partialHigh a)).cpu =
      ⟨a.sp,a.pc+64,(partialHigh a).cpu.reg,changed a.mem a.sp⟩ := by
  let v := put (scratch a.mem a.sp) ((a.reg 29).toNat-96)
    (writeLE 8 (read a.mem (a.sp+185) 8).toNat)
  let w := put v ((a.reg 24).toNat+9) (get a.mem (a.sp+170) 16)
  let u := put w ((a.reg 24).toNat+7) (writeLE 2 (read a.mem (a.sp+168) 2).toNat)
  change CPU.mk a.sp (a.pc+64) (partialHigh a).cpu.reg u = _
  unfold u w v changed
  rw [b.x24,(addresses b).2.2.2.2.1,stored _ _ _ (by decide),stored _ _ _ (by decide)]

private theorem stitch {x y z : List Op} {u v w : Local} {out : CPU}
    (hx : x.foldl step u = v) (hy : y.foldl step v = w) (hz : (z.foldl step w).cpu = out) :
    ((x ++ y ++ z).foldl step u).cpu = out := by
  rw [List.foldl_append,List.foldl_append,hx,hy,hz]

theorem assembled (rd : instructions a.mem s a.pc 16 = some words) (b : Bases a) :
    block s 16 a = some ⟨a.sp,a.pc+64,(partialHigh a).cpu.reg,changed a.mem a.sp⟩ := by
  exact (folded rd decoded.2).trans (congrArg some (stitch (lower b) (upper b) (finalStores b)))

private theorem hitPC (pos : a.pc = s+entry) : (passed a).pc = s+body := by
  change a.pc+168 = _
  rw [pos,Nat.add_assoc]
  exact congrArg (s+·) (show entry+168 = body by decide)

private theorem missPC (pos : a.pc = s+entry) : (failed a).pc ≠ s+body := by
  change a.pc+12 ≠ _
  rw [pos,Nat.add_assoc]
  exact fun h => (show entry+12 ≠ body by decide) (Nat.add_left_cancel h)

private theorem stepTaken (hit : (passed a).pc = s+body)
    (rd : instructions a.mem s (s+body) 16 = some words) (b : Bases a) :
    block s 16 (passed a) = some (output a) := by
  have readBody : instructions (passed a).mem s (passed a).pc 16 = some words := by
    rw [hit]
    exact rd
  have bp : Bases (passed a) := ⟨b.x22,b.x24,b.fp,b.fit,b.align⟩
  exact assembled readBody bp

private theorem combine (x y z : CPU) (test : Option CPU)
    (t : Prop) [Decidable t] (e : test = some (if t then x else y))
    (hit : x.pc = s+body) (miss : y.pc ≠ s+body) (ok : block s 16 x = some z) :
    test.bind (fun v => if v.pc = s+body then block s 16 v else some v) =
      some (if t then z else y) := by
  by_cases h : t
  · rw [e,DeployStrictExit.selected h,Option.bind_some,DeployStrictExit.selected hit,
      ok,DeployStrictExit.selected h]
  · simp only [e,h,Option.bind_some,miss,↓reduceIte]

theorem run_eq (ok : check disk = true) (img : Image disk a.mem h s)
    (pos : a.pc = s+entry) (b : Bases a) :
    run s a = some (if a.mem (a.sp+160) = 255 then output a else failed a) := by
  obtain ⟨start,bodyCode⟩ := fetched ok img
  rw [← pos] at start
  exact combine (passed a) (failed a) (output a) (block s 3 a)
    (a.mem (a.sp+160) = 255) (tested start) (hitPC pos) (missPC pos)
      (stepTaken (hitPC pos) bodyCode b)

theorem regs (a : CPU) (i : Nat) (h8 : i ≠ 8) (h9 : i ≠ 9) :
    (output a).reg i = a.reg i := by
  simp only [output,partialHigh,partialLow,passed,GuardSave.set,h8,h9,↓reduceIte]

#print axioms addresses
#print axioms tested
#print axioms assembled
#print axioms run_eq
#print axioms regs
end Fastpq.Security.DeployFlow.Normal.Copy
