import FastpqPlatformFaults

/-! Exercise the mapped process through both retained library entries.
The register record deliberately contains poison data. The running process
is the only source of code and live bytes. -/
open Fastpq.Security
open IteratorMapping (Cell Process)
open PlatformProcess (run)
open ImportResolve (Symbol)
#print axioms PlatformProcess.run_eq
#print axioms PlatformProcess.executed
#print axioms PlatformFaults.invoke
#print axioms PlatformFaults.reason

namespace MappedTests
def cache := 0x4000
def entry := ImportLoader.entry cache
def value (p : Nat) : UInt8 := ((p*71+9)%251+1).toUInt8
def cell (p perm : Nat) : Cell := ⟨value p,perm,some (p+719)⟩

def dataMap (src dst n : Nat) : Process := fun p =>
  if dst ≤ p ∧ p < dst+n then some (cell p 3)
  else if src ≤ p ∧ p < src+n then some (cell p 1)
  else if p = dst-1 ∨ p = dst+n ∨ p = src-1 ∨ p = src+n then some (cell p 0)
  else none

def regs (kind : Symbol) (src dst n : Nat) : PlatformCPU.State :=
  let x1 := match kind with | .zero => n | .copy => src
  ⟨0,dst,x1,n,999,127,156,0x5000,0x99a8,true,true,fun _ => 255⟩

def checkCell (m : Process) (p perm : Nat) (expected : UInt8) : IO Unit := do
  let some c := m p | throw (IO.userError s!"absent cell {p}")
  unless c.value == expected && c.perm == perm && c.source == some (p+719) do
    throw (IO.userError s!"cell value or metadata changed unexpectedly at {p}")

def spans : List (Symbol × Nat × Nat) :=
  [(.copy,0,6),(.copy,0x1a4,11),(.zero,0,6),(.zero,0x110,9)]

def success (kind : Symbol) (src dst n : Nat) : IO Unit := do
  let cpu := regs kind src dst n
  let m := PlatformLink.install (dataMap src dst n) cache
  let some (pc,sp,x0,out) := run m (entry kind) cpu 67
    | throw (IO.userError s!"missing return for {src} {dst} {n}")
  unless pc == cpu.lr && sp == cpu.sp && x0 == dst do
    throw (IO.userError "bad PC, SP or destination")
  for j in [:n] do
    let expected := match kind with | .zero => 0 | .copy => value (src+j)
    checkCell out (dst+j) 3 expected
    checkCell out (src+j) 1 (value (src+j))
  for p in [src-1,src+n,dst-1,dst+n] do checkCell out p 0 (value p)
  for p in [src-2,src+n+1,dst-2,dst+n+1] do
    unless (out p).isNone do throw (IO.userError s!"new mapping at {p}")
  if n == 63 then
    for (which,off,count) in spans do
      for i in [:4*count] do
        let a := entry which+off+i
        let some old := m a | throw (IO.userError "code byte absent")
        let some b := out a | throw (IO.userError "code byte removed")
        unless old.value == b.value && b.perm == 5 && b.source.isNone do
          throw (IO.userError "executable mapping changed")

def restrict (m : Process) (p : Nat) (mode : Option Nat) : Process :=
  fun a => if a == p then mode.bind fun perm => (m p).map fun c => {c with perm} else m a

def denied (m : Process) (k : Symbol) (n : Nat) (p : Nat) (mode : Option Nat) : IO Unit := do
  let altered := restrict m p mode
  if p < 1024 then
    let write := decide (405 ≤ p)
    let base := if write then 405 else 131
    let offset := p-base
    let wide := decide (offset < n/8*8)
    let width := if wide then 8 else 1
    let pc := match k with
      | .zero => if wide then 0x110 else 0x124
      | .copy => (if wide then 0x1a4 else 0x1bc) + (if write then 4 else 0)
    let s := {regs k 131 405 n with mem := PlatformProcess.bytes altered}
    let some f := PlatformFaults.first altered (PlatformLink.fetch altered cache k) s 67
      | throw (IO.userError s!"no fault predicted at {p}")
    unless f.write == write && f.pc == pc && f.width == width &&
        f.address == base+offset/width*width do
      throw (IO.userError s!"wrong first fault at {p}")
  unless (run altered (entry k) (regs k 131 405 n) 67).isNone do
    throw (IO.userError s!"missing denial at {p} for permission {mode}")

#eval show IO Unit from do
  for n in [:64] do
    for k in [:8] do
      let (src,dst) := if k%2 == 0 then (128+k,400+(7-k)) else (400+k,128+(7-k))
      success .copy src dst n
      success .zero src dst n
  IO.println "512 copies and 512 clears passed at lengths 0 through 63 across all alignments."
  IO.println "Checked every live byte, source offsets, permissions, sentinels, holes and text."
  let empty := PlatformLink.install (fun _ => none) cache
  let m := PlatformLink.install (dataMap 131 405 63) cache
  for k in [Symbol.copy,.zero] do
    unless (run empty (entry k) (regs k 131 405 0) 67).isSome do
      throw (IO.userError "empty operation accessed data")
    unless (run empty (entry k) (regs k 131 405 1) 67).isNone do
      throw (IO.userError "absent mapping accepted")
    for i in [:63] do
      for mode in [none,some 1,some 7] do denied m k 63 (405+i) mode
  for i in [:63] do
    for mode in [none,some 2] do denied m .copy 63 (131+i) mode
  IO.println "Zero-length calls needed no data mappings. Both one-byte calls required mappings."
  IO.println "Matched 504 first faults by PC offset, address, width and direction."
  IO.println "Rejected 126 missing or unreadable source bytes and 378 missing, read-only or W+X destination bytes."
  for (k,off,count) in spans do
    for i in [:4*count] do denied m k 63 (entry k+off+i) (some 1)
  IO.println "Rejected all 128 single-byte execute denials over 32 reached instructions."
end MappedTests
