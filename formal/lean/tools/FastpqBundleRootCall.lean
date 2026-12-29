import FastpqBundleRootBytes
import FastpqCaptureLoading
import Fastpq.Security.CompactFields

/-! The effect caller has just accepted the checked work update. The
VerifiedDeepProof value starts at SP+0x1340. Decode the two address
calculations, the call to row_root, its two Q-register transfers, the
return branch and the argument setup for the Vec::push import stub.
The execution ends on entry to the stub. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn row_root(
namespace Fastpq.Security.BundleRootCall
open ReturnBytes (Memory Has load load_has)
open ReportMemory (overlay placed)
open DecoderRefinement (writeLE little)
open NoritoProof (Bytes)
set_option maxHeartbeats 1600000
set_option maxRecDepth 16384

def caller : List Nat :=
  [0x914007e8,0x91226108,0x914007e0,0x910d0000,0x9400366b,
   0x14000001,0x913423e0,0x914007e1,0x91226021,0x9408b409]

def getter : List Nat := [0x3dc00000,0x3d800100,0x3dc00400,0x3d800500,0xd65f03c0]

/-- Decode the 64-bit ADD-immediate form, with a fixed register pair.
Register 31 is SP in this form. Offsets stay relative to SP until the
frame and every address calculation have been checked for overflow. -/
def add (rd rn w : Nat) : Option Nat := do
  guard (w / 2^23 = 290 ∧ w % 1024 = 32*rn + rd)
  return (w / 1024 % 4096) * (if w / 2^22 % 2 = 1 then 4096 else 1)

/-- LDR Q0,[X0,#off] followed by STR Q0,[X8,#off]. The two unsigned
immediates are independently scaled by the width of Q0. -/
def move (src dst ld st : Nat) : Option (Nat × Nat) := do
  guard (ld / 2^22 = 247 ∧ ld % 1024 = 0 ∧ st / 2^22 = 246 ∧ st % 1024 = 256)
  return (src + 16*(ld / 1024 % 4096),dst + 16*(st / 1024 % 4096))

structure Plan where
  first : Nat × Nat
  second : Nat × Nat
  x0 : Nat
  x1 : Nat

/-- PCs are offsets in the loaded image. The first BL supplies X30 for
RET. The B at the return site transfers control to the next ADD. -/
def decode (code body : List Nat) : Option Plan := do
  let [a,b,c,d,call,jump,e,f,g,push] := code | none
  let [l,s,l',s',ret] := body | none
  let x8 := (← add 8 31 a) + (← add 8 8 b)
  let x0 := (← add 0 31 c) + (← add 0 0 d)
  let pc := 0x18e584 + 4*4
  guard (call / 2^26 = 37 ∧ Link.branch pc call = 0x19bf40)
  let lr := pc+4
  let lo ← move x0 x8 l s
  let hi ← move x0 x8 l' s'
  guard (ret = 0xd65f03c0 ∧ jump / 2^26 = 5 ∧ Link.branch lr jump = lr+4)
  let arg0 ← add 0 31 e
  let arg1 := (← add 1 31 f) + (← add 1 1 g)
  guard (push / 2^26 = 37 ∧ Link.branch (lr+16) push = 0x3bb5cc)
  return ⟨lo,hi,arg0,arg1⟩

theorem decoded : decode caller getter = some
    ⟨(0x1340,0x1898),(0x1350,0x18a8),0xd08,0x1898⟩ := by rfl

def transfer (m : Memory) (sp : Nat) (p : Nat × Nat) : Option Memory := do
  guard (p.1+16 ≤ 0x2080 ∧ p.2+16 ≤ 0x2080)
  let q0 ← load m (sp+p.1) 16
  return overlay m (sp+p.2) q0

/-- The second load sees the first store. The consumer reloads the
complete by-value argument through X1 in the resulting memory. -/
def run (code body : List Nat) (sp : Nat) (m : Memory) : Option (Nat × Nat) := do
  let p ← decode code body
  if sp+0x2080 ≤ 2^64 then
    guard (p.x0+24 ≤ 0x2080 ∧ p.x1+32 ≤ 0x2080)
    let t ← transfer m sp p.first
    let z ← transfer t sp p.second
    let bytes ← load z (sp+p.x1) 32
    return (sp+p.x0,little bytes)
  else none

/-- Materialize only the initialized root field of VerifiedDeepProof. -/
def execute (code body : List Nat) (sp root : Nat) (m : Memory) :=
  run code body sp (overlay m (sp+0x1340) (writeLE 32 root))

private theorem halves (m : Memory) (p : Nat) (xs ys : Bytes)
    (nx : xs.length = 16) (h : Has m p (xs ++ ys)) :
    Has m p xs ∧ Has m (p+16) ys := by
  constructor
  · intro i b hi
    have inside := (List.getElem?_eq_some_iff.mp hi).choose
    exact h i b (by rwa [List.getElem?_append_left inside])
  · intro i b hi
    rw [Nat.add_assoc]
    exact h (16+i) b (by rw [List.getElem?_append_right (by omega),nx,Nat.add_sub_cancel_left]; exact hi)

/-- No precondition on the spill bytes or the other fields of the child. -/
theorem loaded (sp root : Nat) (room : sp+0x2080 ≤ 2^64) (fit : root < 2^256)
    (m : Memory) (ready : Has m (sp+0x1340) (writeLE 32 root)) :
    run caller getter sp m = some (sp+0xd08,root) := by
  let xs := (writeLE 32 root).take 16
  let ys := (writeLE 32 root).drop 16
  have nx : xs.length = 16 := by rfl
  have ny : ys.length = 16 := by rfl
  have whole : xs ++ ys = writeLE 32 root := List.take_append_drop _ _
  rw [← whole] at ready
  obtain ⟨lo,hi⟩ := halves _ _ _ _ nx ready
  let t := overlay m (sp+0x1898) xs
  let z := overlay t (sp+0x18a8) ys
  have keep : Has t (sp+0x1350) ys :=
    ReportMemory.retained m (sp+0x1350) (sp+0x1898) ys xs
      (by rw [Nat.add_assoc] at hi; exact hi) (Or.inl (by omega))
  have low : load m (sp+0x1340) 16 = some xs := (load_has ..).mpr lo
  have high : load t (sp+0x1350) 16 = some ys := (load_has ..).mpr keep
  have stored : Has z (sp+0x1898) (xs ++ ys) := by
    apply ReturnBytes.has_append
    · exact ReportMemory.retained t (sp+0x1898) (sp+0x18a8) xs ys
        (placed m _ _) (Or.inl (by omega))
    · rw [nx,Nat.add_assoc]; exact placed _ _ _
  have after : load z (sp+0x1898) 32 = some (writeLE 32 root) := by
    rw [whole] at stored
    exact (load_has ..).mpr stored
  have one : transfer m sp (0x1340,0x1898) = some t := by
    change (load m (sp+0x1340) 16).bind _ = _
    rw [low]; rfl
  have two : transfer t sp (0x1350,0x18a8) = some z := by
    change (load t (sp+0x1350) 16).bind _ = _
    rw [high]; rfl
  rw [run,decoded]
  simp only [bind,Option.bind_some,room,↓reduceIte]
  change ((transfer m sp (0x1340,0x1898)).bind _) = _
  rw [one,Option.bind_some,two,Option.bind_some,after,Option.bind_some]
  exact congrArg (fun n => some (sp+0xd08,n)) (CompactFields.little_write 32 root fit)

theorem issued (sp root : Nat) (room : sp+0x2080 ≤ 2^64) (fit : root < 2^256)
    (m : Memory) : execute caller getter sp root m = some (sp+0xd08,root) :=
  loaded sp root room fit _ (placed _ _ _)

end Fastpq.Security.BundleRootCall
