import FastpqDeployConsumerWords
import FastpqDeployPhysicalLinked

/-! The signature adapter clears a 64-byte output at FP−176, then
enters the inlined Graviola decoder. Two pre-indexed stores take the
first 32 bytes of its frame. SUB reserves the remaining 192 bytes. -/
namespace Fastpq.Security.DeployConsumerStart
open DeployConsumer (pc entry words)
open WideStack (Stack put get)
open ReturnSave (load store)
open GuardSave (CPU Bank set)
set_option maxHeartbeats 400000
set_option maxRecDepth 18000

inductive Op where
  | mov (d src : Nat)
  | addSP (d off : Nat)
  | zeroQ0
  | storeQ0 (base off : Nat)
  | sub (d src k : Nat)
  | push (x y : Nat)
  | subSP (k : Nat)
  deriving DecidableEq, Repr

/-- The only vector register used is Q0. The pair stores here use
a positive scaled displacement. The pre-indexed integer stores have
signed immediate −2 in units of 8 bytes. -/
def decode (w : Nat) : Option Op :=
  let d := w%32
  let n := w/32%32
  let y := w/1024%32
  let k := w/32768%128
  let imm := w/1024%4096
  let src := w/65536%32
  if w/2^21 = 0xaa000000/2^21 ∧ w/32%2048 = 31 ∧ d < 31 ∧ src < 31 then
    some (.mov d src)
  else if w/2^22 = 0x91000000/2^22 ∧ n = 31 ∧ d < 31 then some (.addSP d imm)
  else if w = 0x6f00e400 then some .zeroQ0
  else if w/2^22 = 0xad000000/2^22 ∧ n < 31 ∧ k < 64 ∧ d = 0 ∧ y = 0 then
    some (.storeQ0 n (16*k))
  else if w/2^22 = 0xd1000000/2^22 ∧ n < 31 ∧ d < 31 then some (.sub d n imm)
  else if w/2^22 = 0xa9800000/2^22 ∧ n = 31 ∧ k = 126 ∧ d < 31 ∧ y < 31 then
    some (.push d y)
  else if w/2^22 = 0xd1000000/2^22 ∧ n = 31 ∧ d = 31 then some (.subSP imm)
  else none

def ops : List Op := [.mov 26 0,.addSP 27 112,.zeroQ0,.storeQ0 27 208,
  .storeQ0 27 176,.sub 0 29 176,.mov 1 25,.push 19 20,.push 21 30,.subSP 192,.mov 19 0]

theorem sites : ((words.drop 34).take 11).mapM decode = some ops := by rfl

/-- The bit records whether MOVI has established Q0 = 0. No other
instruction in the supported set writes a vector register. -/
def step (s : CPU × Bool) (op : Op) : Option (CPU × Bool) :=
  let a := s.1
  let b := {a with pc := a.pc+4}
  match op with
  | .mov d src => some ({b with reg := set a.reg d (a.reg src)},s.2)
  | .addSP d off => some ({b with reg := set a.reg d (a.sp+off).toUInt64},s.2)
  | .zeroQ0 => some (b,true)
  | .storeQ0 n off =>
    if s.2 then
      some ({b with mem := put a.mem ((a.reg n).toNat+off) (List.replicate 32 0)},true)
    else none
  | .sub d src k => some ({b with reg := set a.reg d (a.reg src-k.toUInt64)},s.2)
  | .push x y => some ({b with sp := a.sp-16, mem := store a.mem (a.sp-16) (a.reg x,a.reg y)},s.2)
  | .subSP k => some ({b with sp := a.sp-k},s.2)

def run (slide : Nat) (a : CPU) : Option CPU :=
  (((DeployFile.instructions a.mem slide a.pc 11).bind
    (List.mapM decode)).bind fun xs => xs.foldlM step (a,false)).map Prod.fst

def cleared (m : Stack) (p : Nat) :=
  put (put m (p+32) (List.replicate 32 0)) p (List.replicate 32 0)

def frame (a : CPU) :=
  store (store (cleared a.mem (a.sp+288)) (a.sp-16) (a.reg 19,a.reg 20))
    (a.sp-32) (a.reg 21,a.reg 30)

def registers (a : CPU) (output : UInt64) :=
  let r := set (set a.reg 26 (a.reg 0)) 27 (a.sp+112).toUInt64
  set (set (set r 0 output) 1 (a.reg 25)) 19 output

theorem zeroBytes (m : Stack) (p : Nat) : get (cleared m p) p 64 = List.replicate 64 0 := by
  unfold cleared WideStack.get
  rw [show 64 = 32+32 from rfl,List.range_add,List.map_append,List.map_map]
  change get _ p 32 ++ _ = _
  rw [AffineFrame.read _ _ _ _ (by rfl)]
  unfold Function.comp
  simp only [← Nat.add_assoc]
  change _ ++ get _ (p+32) 32 = _
  rw [AffineFrame.apart _ _ _ _ _ (by simp only [List.length_replicate];omega),
    AffineFrame.read _ _ _ _ (by rfl)]
  rfl

structure Started (slide : Nat) (a b : CPU) : Prop where
  pc_eq : b.pc = pc slide 45
  stack : b.sp = a.sp-224
  x0 : b.reg 0 = (a.sp+288).toUInt64
  x1 : b.reg 1 = a.reg 25
  x19 : b.reg 19 = (a.sp+288).toUInt64
  x26 : b.reg 26 = a.reg 0
  x27 : b.reg 27 = (a.sp+112).toUInt64
  kept : ∀ i, i ≠ 0 → i ≠ 1 → i ≠ 19 → i ≠ 26 → i ≠ 27 → b.reg i = a.reg i
  low : load b.mem (a.sp-32) = (a.reg 21,a.reg 30)
  high : load b.mem (a.sp-16) = (a.reg 19,a.reg 20)
  cleared : get b.mem (a.sp+288) 64 = List.replicate 64 0
  outside : ∀ i, i < a.sp-32 ∨ a.sp ≤ i ∧ i < a.sp+288 ∨ a.sp+352 ≤ i → b.mem i = a.mem i

variable {a : CPU} {slide : Nat}

theorem expanded (pos : a.pc = pc slide 34)
    (fetched : DeployFile.instructions a.mem slide a.pc 11 = some ((words.drop 34).take 11))
    (fp : a.reg 29 = (a.sp+464).toUInt64) (hi : a.sp+480 < 2^64) :
    run slide a = some ⟨a.sp-224,pc slide 45,registers a (a.sp+288).toUInt64,frame a⟩ := by
  rw [run,fetched,Option.bind_some,sites,Option.bind_some]
  let p := (a.sp+112).toUInt64.toNat
  let m := put (put a.mem (p+208) (List.replicate 32 0)) (p+176) (List.replicate 32 0)
  change some (CPU.mk (a.sp-16-16-192) (a.pc+44) (registers a (a.reg 29-(176 : Nat).toUInt64))
    (store (store m (a.sp-16) (a.reg 19,a.reg 20)) (a.sp-16-16) (a.reg 21,a.reg 30))) = _
  have hp : p = a.sp+112 := GuardPowerBytes.repr (by omega)
  have sub : (a.sp+464).toUInt64 - (176 : Nat).toUInt64 = (a.sp+288).toUInt64 := by
    change UInt64.ofNat ((a.sp+288)+176) - UInt64.ofNat 176 = _
    rw [UInt64.ofNat_add,UInt64.add_sub_cancel]
  unfold m
  rw [pos,fp,sub,hp,Nat.sub_sub,Nat.sub_sub]
  rfl

theorem executed (pos : a.pc = pc slide 34)
    (fetched : DeployFile.instructions a.mem slide a.pc 11 = some ((words.drop 34).take 11))
    (fp : a.reg 29 = (a.sp+464).toUInt64) (lo : 224 ≤ a.sp) (hi : a.sp+480 < 2^64) :
    ∃ b, run slide a = some b ∧ Started slide a b := by
  refine ⟨_,expanded pos fetched fp hi,rfl,rfl,rfl,rfl,rfl,rfl,rfl,?_,?_,?_,?_,?_⟩
  · intro i h0 h1 h19 h26 h27
    simp only [registers,GuardSave.set,h0,h1,h19,h26,h27,↓reduceIte]
  · exact ReturnSave.stored _ _ _
  · simp (disch := omega) only [frame,ReturnSave.disjoint,ReturnSave.stored]
  · simp (disch := omega) only [frame,ReturnSave.elsewhere,zeroBytes]
  · intro i hi'
    simp (disch := simp only [CompactFields.width,List.length_replicate];omega) only
      [frame,cleared,store,ChallengeStack.pair,WideStack.outside]

#print axioms sites
#print axioms zeroBytes
#print axioms expanded
#print axioms executed
end Fastpq.Security.DeployConsumerStart
