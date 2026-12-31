import FastpqDeployCallerCommit
import FastpqDeployCallerCalls
import FastpqDeployCallerCompress

/-! The eight instructions after the padding return select the input
length for compression. The tag is read relative to SP. The input
address is advanced from X21, which the caller saved across padding. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process)
open PlatformProcess (bytes allow)
open DeployReloc (body)
set_option maxRecDepth 26000
set_option maxHeartbeats 900000

structure Request where
  dst : Nat
  src : Nat
  len : Nat
  target : Nat
  link : Nat
  deriving DecidableEq, Repr

private structure Operands where
  tag : Nat
  cmp : Nat
  w8 : Nat
  w9 : Nat
  dst : Nat
  advance : Nat
  call : Nat
  deriving DecidableEq

/-- Check the register wiring and decode unshifted immediates. The
selector is CSEL X2,X9,X8,NE and the final instruction is a forward BL. -/
private def operands (code : List Nat) : Option Operands := do
  let [ldr,cmp,w8,w9,sel,x0,x1,bl] := code | none
  guard (code.all fun w => decide (w < 2^32))
  guard (ldr &&& 0xffc003ff = 0x394003e8 ∧ cmp &&& 0xffc003ff = 0x7100011f)
  guard (w8 &&& 0xffe0001f = 0x52800008 ∧ w9 &&& 0xffe0001f = 0x52800009)
  guard (sel = 0x9a881122)
  guard (x0 &&& 0xffc003ff = 0x910003e0 ∧ x1 &&& 0xffc003ff = 0x910002a1)
  guard (bl/2^26 = 37 ∧ bl%2^26 < 2^25)
  return ⟨ldr/1024%4096,cmp/1024%4096,w8/32%65536,w9/32%65536,
    x0/1024%4096,x1/1024%4096,bl⟩

/-- LDRB zero-extends its byte into W8. CMP sets Z on equality and
the two MOVZ instructions preserve it until the conditional select. -/
def select (m : Process) (base pc x21 : Nat) (code : List Nat) : Option Request := do
  let op ← operands code
  let p := (base+op.tag)%2^64
  guard (allow m false p 1)
  let z := (bytes m p).toNat = op.cmp
  let x2 := if z then op.w8 else op.w9
  let atBL := pc+4*7
  return ⟨(base+op.dst)%2^64,(x21+op.advance)%2^64,x2,
    (GuardControl.target atBL op.call)%2^64,(atBL+4)%2^64⟩

private theorem decoded : operands ((body.drop 112).take 8) =
    some ⟨512,0,128,256,304,1,0x940016e5⟩ := by decide +kernel

theorem selected {base s : Nat} {m : Process} (fit : s+DeployMach.endVM ≤ 2^64)
    (room : base+641 < 2^64) (rd : allow m false (base+512) 1 = true) :
    select m base (s+DeployReloc.entry+4*112) (base+512) ((body.drop 112).take 8) =
      some ⟨base+304,base+513,if bytes m (base+512) = 0 then 128 else 256,
        s+DeployHash.compressEntry,s+DeployReloc.entry+4*120⟩ := by
  change s+0x118d08000 ≤ 2^64 at fit
  have tag : (base+512)%2^64 = base+512 := Nat.mod_eq_of_lt (by omega)
  have dst : (base+304)%2^64 = base+304 := Nat.mod_eq_of_lt (by omega)
  have src : (base+512+1)%2^64 = base+513 := Nat.mod_eq_of_lt (by omega)
  have jump : (GuardControl.target (s+DeployReloc.entry+4*112+4*7) 0x940016e5)%2^64 =
      s+DeployHash.compressEntry := by
    change (s+DeployReloc.entry+4*112+4*7+23444)%2^64 = _
    unfold DeployReloc.entry DeployHash.compressEntry
    exact Nat.mod_eq_of_lt (by omega)
  have link : (s+DeployReloc.entry+4*112+4*7+4)%2^64 = s+DeployReloc.entry+4*120 := by
    unfold DeployReloc.entry
    exact Nat.mod_eq_of_lt (by omega)
  have cmp (v : UInt8) : v.toNat = 0 ↔ v = 0 := @UInt8.toNat_inj v 0
  simp only [select,decoded,Option.bind_eq_bind,Option.bind_some,tag,rd,guard,↓reduceIte,
    Option.pure_def,cmp,dst,src,jump,link]

#print axioms selected
end Fastpq.Security.DeployPadReturn
