import FastpqCompressLoop
import FastpqWideStack

/-! Entry, feed-forward and exit of the single-block compressor. Its
incoming X0 designates the eight chaining words, X1 a 128-byte input,
and X2 the number of bytes. The stack frame is local to this call.
The model needs 224 writable bytes below the caller's stack pointer. -/
namespace Fastpq.Security.CompressMachine
open SignatureInput
open NoritoProof (Bytes)
open CompressCode (entry text table)
open CompressRound (Regs issue)
open CompressLoop (jump)
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

def initial (s t : Sha.State) : Regs
  | 8 => s.a
  | 9 => s.b
  | 11 => s.c
  | 12 => s.d
  | 13 => s.e
  | 14 => s.f
  | 16 => s.g
  | 15 => s.h
  | 26 => t.a
  | 20 => t.b
  | 3 => t.c
  | 21 => t.d
  | 25 => t.e
  | 6 => t.f
  | 4 => t.g
  | 7 => t.h
  | _ => 0

def store (ws : List Nat) (s t : Sha.State) : Option Sha.State := do
  guard (ws[19]? = some 0x91020021)
  let r ← ((ws.drop 20).take 8).foldlM (issue 0) (initial s t)
  guard ((ws.drop 28).take 2 = [0xeb0a003f,0x54000980] ∧ jump ws 29 = 105)
  guard (ws.drop 105 = [0xa901300b,0xa902380d,0xa9033c10,0xa9002408,0xa94d7bfd,0xa94c4ff4,
    0xa94b57f6,0xa94a5ff8,0xa94967fa,0xa9486ffc,0x910383ff,0xd65f03c0])
  return ⟨r 8,r 9,r 11,r 12,r 13,r 14,r 16,r 15⟩

def sum (s t : Sha.State) : Sha.State :=
  ⟨s.a+t.a,s.b+t.b,s.c+t.c,s.d+t.d,s.e+t.e,s.f+t.f,s.g+t.g,s.h+t.h⟩

theorem stored (s t : Sha.State) : store text s t = some (sum s t) := by
  change some (Sha.State.mk (t.a+s.a) (t.b+s.b) (t.c+s.c) (t.d+s.d)
    (t.e+s.e) (t.f+s.f) (t.g+s.g) (t.h+s.h)) = _
  simp only [sum,UInt64.add_comm]

def address (slide : Nat) (ws : List Nat) :=
  ScalarLink.address (slide+entry+60) (ws[15]?.getD 0) (ws[16]?.getD 0)

theorem pointer {slide : Nat} (v : ScalarLink.Valid slide) :
    address slide text = slide+table := by
  have al := v.1
  change (slide+entry+60)/4096*4096 + 1783*4096 + 1792 = _
  unfold entry table
  omega

def setup (ws : List Nat) (n : Nat) : Option Nat := do
  guard (ws.take 19 = [0xf279dc48,0x54000e60,0xd10383ff,0xa9086ffc,0xa90967fa,0xa90a5ff8,
    0xa90b57f6,0xa90c4ff4,0xa90d7bfd,0x8b08002a,0xa9402408,0xa941300b,0xa942380d,
    0x6f00e400,0x910003f1,0xf00037a2,0x911c0042,0xa9433c10,0x1400000c])
  let bytes := n &&& 0x7fffffffffffff80
  guard (bytes ≠ 0 ∧ jump ws 18 = 30)
  guard ((ws.drop 30).take 14 = [0xd2800005,0xad0303e0,0xad0203e0,0xaa0903f8,0xaa0b03e3,
    0xaa0c03f3,0xad0103e0,0xaa0e03fb,0xaa1003e4,0xaa0f03f7,0xaa0803fa,0xaa0d03f9,
    0xad0003e0,0x14000031])
  return bytes

/-- The offset of X10 from X1 equals 128, so the pointer increment at
word 19 takes the equality branch to the four paired stores. -/
def execute (ws : List Nat) (s : Sha.State) (input : Bytes) (ks : List UInt64) :
    Option Sha.State := do
  let stop ← setup ws input.length
  let out ← CompressLoop.run ws (ShaGraviola.read input) ⟨fun _ => 0,s⟩ 0 (jump ws 43) ks
  guard (128 = stop)
  store ws s out.state

theorem compress (s : Sha.State) (input : Bytes) (ks : List UInt64)
    (len : input.length = 128) (size : ks.length = 80) :
    execute text s input ks =
      some (sum s (ShaGraviola.process s (ShaGraviola.read input) ks)) := by
  have start : setup text 128 = some 128 := rfl
  have loop := CompressLoop.loop (ShaGraviola.read input) ⟨fun _ => 0,s⟩ 0 ks (by omega)
  change CompressLoop.run text _ _ _ (jump text 43) _ = _ at loop
  simp only [execute,len,start,bind,Option.bind_some,loop,guard,↓reduceIte,pure]
  exact stored s _

theorem digest (input : Bytes) (len : input.length = 128) :
    (execute text Sha.iv input Sha.constants).map WideStack.lanes =
      some (ShaGraviola.finish (ShaGraviola.read input)) := by
  rw [compress _ _ _ len (by rfl),Option.map_some,WideStack.serialized]
  rfl

end Fastpq.Security.CompressMachine
