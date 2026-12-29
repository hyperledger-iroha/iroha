import FastpqBorrowedLink
import FastpqReturnMachine

/-! The slice wrapper and the status conversion in native::verify_borrowed.
The public Graviola wrapper checks X2, moves the message slice from X3/X4
to X2/X3, calls the fixed-array method and restores FP and LR. Iroha
tests the low byte of W0. These values are specific to this executable. -/
namespace Fastpq.Security.BorrowedCall
open BorrowedLink (borrowed)
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack)
open NoritoProof (Bytes)
open SignatureInput (Point compress order)
open DecoderRefinement (little)
set_option maxRecDepth 8192
set_option maxHeartbeats 1600000

/-- The flag in BICS WZR,W8,W0 depends only on W0[7:0] because W8
contains 255. CINC increments 0xfffffffffffffffe on NE. -/
def consume (w0 : Nat) : UInt64 :=
  let low := w0.toUInt8
  let ne := (255 &&& (~~~low)) != (0 : UInt8)
  if ne then 0xfffffffffffffffe+1 else 0xfffffffffffffffe

def success (x : UInt64) := x == 0xfffffffffffffffe

theorem lowByte (w : Nat) : success (consume w) = decide (w%256 = 255) := by
  have all : ∀ x : Fin 256, success (if (255 &&& (~~~x.val.toUInt8)) != (0 : UInt8)
      then 0xfffffffffffffffe+1 else 0xfffffffffffffffe) = decide (x.val = 255) := by
    decide +kernel
  have eq := all ⟨w%256,Nat.mod_lt _ (by decide)⟩
  have same : (w%256).toUInt8 = w.toUInt8 := by
    apply UInt8.toNat_inj.mp
    simp only [UInt8.toNat_ofNat',Nat.mod_mod]
  simp only [same] at eq
  exact eq

def convert (code : List Nat) (w : Nat) : Option UInt64 := do
  guard (code.drop 61 = [0x52801fe8,0x6a20011f,0x92800028,0x9a880500,0x17ffffe7])
  return consume w

def invoke (code : List Nat) (n : Nat) (body : Unit → Option ReturnFrame.Exit) : Option Nat := do
  guard (code.take 2 = [0xf100005f+64*1024,0x54000001+8*32])
  let cmp ← code[0]?
  if n ≠ cmp/1024%4096 then
    guard (code.drop 9 = [0x528000a0,0xd65f03c0])
    let mov ← code[9]?
    return mov/32%65536
  guard ((code.drop 2).take 7 = [0xa9bf7bfd,0x910003fd,0xaa0303e2,0xaa0403e3,
    0x9400155a,0xa8c17bfd,0xd65f03c0])
  let state ← body ()
  return state.w0

theorem length (n : Nat) (size : n ≠ 64) (body : Unit → Option ReturnFrame.Exit) :
    invoke BorrowedLink.high n body = some 5 := by
  rw [invoke]
  simp only [show (BorrowedLink.high.take 2 = [0xf100005f+64*1024,0x54000001+8*32]) from rfl,
    guard,↓reduceIte,show BorrowedLink.high[0]? = some 0xf101005f from rfl,bind,Option.bind_some,
    show 0xf101005f/1024%4096 = 64 from rfl,ne_eq,size]
  rfl

theorem forwarded (body : Unit → Option ReturnFrame.Exit) :
    invoke BorrowedLink.high 64 body = (body ()).map (·.w0) := by
  change (body ()).bind (fun x => some x.w0) = _
  cases body () <;> rfl

def dispatch (m : Process) (slide : Nat) (a : Caller) (s t : Stack) (lr : UInt64)
    (sig : Bytes) (compute : Unit → Option Point) : Option UInt64 := do
  let native ← ContextLink.words m (slide+BorrowedLink.entry) 66
  let call ← ContextLink.words m (slide+BorrowedLink.wrapper) 11
  let w ← invoke call sig.length fun _ => ReturnMachine.execute m slide a s t lr sig compute
  convert native w

variable {m : Process} {slide : Nat}

theorem wrongLength (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (sig : Bytes) (bad : sig.length ≠ 64)
    (compute : Unit → Option Point) :
    dispatch m slide a s t lr sig compute = some 0xffffffffffffffff := by
  obtain ⟨first,second⟩ := BorrowedLink.code h v
  simp only [dispatch,first,second,bind,Option.bind_some,length _ bad]
  rfl

theorem scalarFailure (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (sig : Bytes) (n : sig.length = 64)
    (bad : ¬ little (sig.drop 32) < order) (compute : Unit → Option Point) :
    dispatch m slide a s t lr sig compute = some 0xffffffffffffffff := by
  obtain ⟨first,second⟩ := BorrowedLink.code h v
  simp only [dispatch,first,second,bind,Option.bind_some,n,forwarded,
    ReturnMachine.refused h.1 v a s t lr sig n bad,Option.map_some]
  change convert borrowed 5 = some 0xffffffffffffffff
  decide +kernel

theorem returned (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ a.sp)
    (sig : Bytes) (n : sig.length = 64) {compute : Unit → Option Point} {p : Point}
    (result : compute () = some p) :
    dispatch m slide a s t lr sig compute = some (consume (ReturnMachine.value sig p)) := by
  obtain ⟨first,second⟩ := BorrowedLink.code h v
  simp only [dispatch,first,second,bind,Option.bind_some,n,forwarded,
    ReturnMachine.decision h.1 v a s t lr depth sig n result,Option.map_some]
  rfl

theorem decision (h : BorrowedLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s t : Stack) (lr : UInt64) (depth : 2560 ≤ a.sp)
    (sig : Bytes) (n : sig.length = 64) {compute : Unit → Option Point} {p : Point}
    (result : compute () = some p) :
    (dispatch m slide a s t lr sig compute).any success =
      (decide (little (sig.drop 32) < order) && decide (compress p = sig.take 32)) := by
  rw [returned h v a s t lr depth sig n result,Option.any_some,lowByte,
    ReturnMachine.value,ReturnMachine.exitValue]
  split <;> simp_all only [decide_true,decide_false,Bool.false_and,Bool.true_and]
  · split <;> simp_all
  · rfl

end Fastpq.Security.BorrowedCall
