import FastpqScalarLink

/-! Execution of the scalar gate of mid::ed25519::VerifyingKey::verify.
PC is a word offset from the function entry. X1 and X3 designate the
two disjoint four-word regions, read in little-endian order. The two
successors of CBZ are the error block and the start of digest preparation.
Only instructions reached for two inputs of length four are supported.
TODO: discharge the caller's ABI and stack ownership and execute the
group operation and the return blocks. -/
namespace Fastpq.Security.ScalarMachine
open ScalarLink
open ScalarWords (sbcs flags)
open IteratorMapping (Process Completion)
open NoritoProof (Bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 3500000

structure CPU where
  pc : Nat
  m : Nat := 0
  n : Nat := 0
  i : Nat := 0
  x5 : UInt64 := 0
  x6 : UInt64 := 0
  c : Bool := false

/-- Project away dead register values. The two LDR instructions index
X1 and X3 at byte offset 8*i. Failed reads and unknown opcodes stop. -/
def step (xs ys : List UInt64) (r : CPU) (word : Nat) : Option CPU :=
  let t := {r with pc := r.pc+1}
  match word with
  | 0x52800080 => some {t with m := 4}
  | 0x52800082 => some {t with n := 4}
  | 0xaa1f03e4 => some {t with i := 0}
  | 0xeb020000 => some {t with m := (2^64+r.m-r.n)%2^64, c := decide (r.n ≤ r.m)}
  | 0x54000203 => some {t with pc := if r.c then t.pc else r.pc+16}
  | 0xb40000e2 => some {t with pc := if r.n = 0 then r.pc+7 else t.pc}
  | 0xf8647825 => xs[r.i]?.map fun x => {t with x5 := x}
  | 0xf8647866 => ys[r.i]?.map fun x => {t with x6 := x}
  | 0xfa0600bf => some {t with c := sbcs r.c r.x5 r.x6}
  | 0x91000484 => some {t with i := if r.i = 2^64-1 then 0 else r.i+1}
  | 0xd1000442 => some {t with n := if r.n = 0 then 2^64-1 else r.n-1}
  | 0xb5ffff62 => some {t with pc := if r.n = 0 then t.pc else r.pc-5}
  | 0xb40000c0 => some {t with pc := if r.m = 0 then r.pc+6 else t.pc}
  | 0x9a9f27e0 => some {t with m := (!r.c).toNat}
  | 0x14000010 => some {t with pc := r.pc+16}
  | 0xb402d060 => some {t with pc := if r.m = 0 then r.pc+5763 else t.pc}
  | _ => none

def run (text : List Nat) (xs ys : List UInt64) (r : CPU) : Nat → Option CPU
  | 0 => some r
  | n+1 => text[r.pc]?.bind fun w => (step xs ys r w).bind fun u => run text xs ys u n

def start : CPU := { pc := 16 }

def branch (text : List Nat) (xs ys : List UInt64) :=
  (run text xs ys start 34).map fun r => (r.pc,r.m,r.n,r.i)

def exitAt (allow : Bool) := (if allow.toNat = 0 then 5814 else 52,allow.toNat,0,4)

theorem split (text : List Nat) (xs ys : List UInt64) (r : CPU) (n m : Nat) :
    run text xs ys r (n+m) =
      (run text xs ys r n).bind (fun u => run text xs ys u m) := by
  induction n generalizing r with
  | zero => rw [Nat.zero_add,run]; rfl
  | succ n ih =>
    rw [Nat.succ_add,run,run]
    simp only [ih,Option.bind_assoc]

def atLoop (i : Nat) (c : Bool) (x y : UInt64) : CPU :=
  { pc := if i=4 then 28 else 22, i, n := 4-i, c, x5 := x, x6 := y }

theorem before (xs ys : List UInt64) :
    run linked xs ys start 6 = some (atLoop 0 true 0 0) := by rfl

private theorem last (xs ys : List UInt64) (k : Bool) (x y : UInt64) :
    (run linked xs ys (atLoop 4 k x y) 4).map (fun r => (r.pc,r.m,r.n,r.i)) =
    some (exitAt (!k)) := by rfl

theorem trace (a b c d e f g h : UInt64) :
    branch linked [a,b,c,d] [e,f,g,h] =
      some (exitAt (!(flags true [a,b,c,d] [e,f,g,h]))) := by
  let xs := [a,b,c,d]
  let ys := [e,f,g,h]
  have x0 : run linked xs ys (atLoop 0 true 0 0) 6 =
      some (atLoop 1 (sbcs true a e) a e) := rfl
  have x1 (k : Bool) : run linked xs ys (atLoop 1 k a e) 6 =
      some (atLoop 2 (sbcs k b f) b f) := rfl
  have x2 (k : Bool) : run linked xs ys (atLoop 2 k b f) 6 =
      some (atLoop 3 (sbcs k c g) c g) := rfl
  have x3 (k : Bool) : run linked xs ys (atLoop 3 k c g) 6 =
      some (atLoop 4 (sbcs k d h) d h) := rfl
  change branch linked xs ys = _
  rw [branch,split _ _ _ _ 6 28,before,Option.bind_some,
    split _ _ _ _ 6 22,x0,Option.bind_some,
    split _ _ _ _ 6 16,x1,Option.bind_some,
    split _ _ _ _ 6 10,x2,Option.bind_some,
    split _ _ _ _ 6 4,x3,Option.bind_some,last]
  rfl

theorem comparison (xs ys : List UInt64) (lx : xs.length = 4) (ly : ys.length = 4) :
    branch linked xs ys = some (exitAt (!(flags true xs ys))) := by
  have four (l : List UInt64) (len : l.length = 4) : ∃ a b c d, l = [a,b,c,d] := by
    cases l with
    | nil => contradiction
    | cons a l =>
      obtain _|⟨b,_|⟨c,_|⟨d,_|⟨e,t⟩⟩⟩⟩ := l <;>
        simp only [List.length_cons,List.length_nil] at len
      · omega
      · omega
      · omega
      · exact ⟨_,_,_,_,rfl⟩
      · omega
  obtain ⟨_,_,_,_,rfl⟩ := four xs lx
  obtain ⟨_,_,_,_,rfl⟩ := four ys ly
  exact trace ..

/-- Entry registers and the disjoint stack allocation. The signature
is the 64-byte region borrowed through X1. Stack offsets are measured
from the final SP after both decrements. -/
structure Caller where
  sp : Nat
  aligned : sp % 16 = 0
  low : 864 ≤ sp
  high : sp < 2^64
  reg : Nat → UInt64

structure Frame where
  sp : Nat
  fp : Nat
  spills : List (Nat × UInt64 × UInt64)
  args : List UInt64
  scalar : Bytes
  ptr : Nat

def save (a : Caller) (sig : Bytes) : Frame :=
  let firstSP := a.sp-80
  let sp := firstSP-784
  let spill := fun pair : Nat × Nat × Nat =>
    (firstSP+pair.1,a.reg pair.2.1,a.reg pair.2.2)
  ⟨sp, firstSP+64,
    [(0,26,25),(16,24,23),(32,22,21),(48,20,19),(64,29,30)].map spill,
    [a.reg 1,a.reg 0,a.reg 3,a.reg 2],
    (sig.drop 32).take 32,sp+96⟩

theorem within (a : Caller) (sig : Bytes) :
    let f := save a sig
    f.sp%16 = 0 ∧ f.sp+864 = a.sp ∧ f.fp+16 = a.sp ∧
    f.sp ≤ f.ptr ∧ f.ptr+32 ≤ a.sp-80 ∧
    ∀ row ∈ f.spills, a.sp-80 ≤ row.1 ∧ row.1+16 ≤ a.sp := by
  have align := a.aligned
  have lo := a.low
  simp only [save,List.map_cons,List.map_nil,List.mem_cons,List.not_mem_nil,or_false]
  refine ⟨by omega,by omega,by omega,by omega,by omega,?_⟩
  rintro row (rfl|rfl|rfl|rfl|rfl) <;> dsimp only <;> omega

/-- A straight-line decoder for the exact prologue. The paired Q load at
X1+32 precedes the store at SP+96. ADRP and ADD produce X3. The last
ADD sets X1 to the new stack copy. -/
def prepare (text : List Nat) (pc : Nat) (a : Caller) (sig : Bytes) : Option (Frame × Nat) := do
  guard (sig.length = 64)
  guard (text.take 13 = [0xa9bb67fa,0xa9015ff8,0xa90257f6,0xa9034ff4,0xa9047bfd,
    0x910103fd,0xd10c43ff,0xaa0303f5,0xaa0203f6,0xaa0103f3,0xaa0003f4,0xad410420,0xad0307e0])
  let hi ← text[13]?
  let lo ← text[14]?
  guard (hi = 0x900037e3 ∧ lo = 0x91174063 ∧ text[15]? = some 0x910183e1)
  return (save a sig,address (pc+52) hi lo)

theorem prepared (a : Caller) (sig : Bytes) (len : sig.length = 64)
    {slide : Nat} (v : Valid slide) :
    prepare linked (slide+entry) a sig = some (save a sig,slide+target) := by
  rw [← resolved v]
  unfold prepare
  simp only [len,guard,↓reduceIte]
  rfl

def execute (m : Process) (slide : Nat) (a : Caller) (sig : Bytes) := do
  let text ← (List.range 52).mapM fun i => IteratorMapping.fetch m (slide+entry+4*i)
  let (frame,ptr) ← prepare text (slide+entry) a sig
  let ys ← readOrder m ptr
  branch text (ScalarWords.load 4 frame.scalar) (ScalarWords.load 4 (ys.map Nat.toUInt8))

theorem decision {m : Process} {slide : Nat} (mapped : Mapped m slide) (v : Valid slide)
    (a : Caller) (sig : Bytes) (len : sig.length = 64) :
    execute m slide a sig =
      some (exitAt (decide (DecoderRefinement.little (sig.drop 32) < SignatureInput.order))) := by
  have size : (sig.drop 32).length = 32 := by rw [List.length_drop,len]
  have copy : (save a sig).scalar = sig.drop 32 := List.take_of_length_le (by omega)
  simp only [execute,code mapped v,bind,Option.bind_some,prepared a sig len v,data mapped,
    copy,modulus]
  rw [comparison _ _ (ScalarWords.count ..) rfl,← ScalarWords.reduced,ScalarWords.canonical _ size]

end Fastpq.Security.ScalarMachine
