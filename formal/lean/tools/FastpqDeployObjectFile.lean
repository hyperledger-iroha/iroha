import FastpqDeployFileWitness

/-! Parse the complete command prefix of the arm64 MH_OBJECT that
contains the Graviola verifier. Section and table locations come from
the input bytes. The command prefix is retained from member SHA-256
663bc194566080dfed37e5b32f90a4728f7e843ab7e7688a71aa49e20963eca8. -/
namespace Fastpq.Security.DeployObject
open NoritoProof (Bytes)
open WideStack (Stack get)
open DecoderRefinement (little)
set_option maxRecDepth 24000
set_option maxHeartbeats 1700000

def fileSize := 60960

def prefixBytes : Bytes := [
  207,250,237,254,12,0,0,1,0,0,0,0,1,0,0,0,5,0,0,0,8,3,0,0,
  0,32,0,0,0,0,0,0,25,0,0,0,120,2,0,0,0,0,0,0,0,0,0,0,
  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,8,197,0,0,0,0,0,0,
  40,3,0,0,0,0,0,0,8,197,0,0,0,0,0,0,7,0,0,0,7,0,0,0,
  7,0,0,0,0,0,0,0,95,95,116,101,120,116,0,0,0,0,0,0,0,0,0,0,
  95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
  104,187,0,0,0,0,0,0,40,3,0,0,2,0,0,0,48,200,0,0,89,0,0,0,
  0,4,0,128,0,0,0,0,0,0,0,0,0,0,0,0,95,95,108,105,116,101,114,97,
  108,49,54,0,0,0,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,
  112,187,0,0,0,0,0,0,208,0,0,0,0,0,0,0,152,190,0,0,4,0,0,0,
  0,0,0,0,0,0,0,0,14,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
  95,95,99,115,116,114,105,110,103,0,0,0,0,0,0,0,95,95,84,69,88,84,0,0,
  0,0,0,0,0,0,0,0,64,188,0,0,0,0,0,0,113,0,0,0,0,0,0,0,
  104,191,0,0,0,0,0,0,0,0,0,0,0,0,0,0,2,0,0,0,0,0,0,0,
  0,0,0,0,0,0,0,0,95,95,99,111,110,115,116,0,0,0,0,0,0,0,0,0,
  95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,184,188,0,0,0,0,0,0,
  120,0,0,0,0,0,0,0,224,191,0,0,3,0,0,0,0,0,0,0,0,0,0,0,
  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,95,95,99,111,110,115,116,0,
  0,0,0,0,0,0,0,0,95,95,68,65,84,65,0,0,0,0,0,0,0,0,0,0,
  48,189,0,0,0,0,0,0,48,0,0,0,0,0,0,0,88,192,0,0,3,0,0,0,
  248,202,0,0,2,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
  95,95,99,111,109,112,97,99,116,95,117,110,119,105,110,100,95,95,76,68,0,0,0,0,
  0,0,0,0,0,0,0,0,96,189,0,0,0,0,0,0,192,4,0,0,0,0,0,0,
  136,192,0,0,3,0,0,0,8,203,0,0,38,0,0,0,0,0,0,2,0,0,0,0,
  0,0,0,0,0,0,0,0,95,95,101,104,95,102,114,97,109,101,0,0,0,0,0,0,
  95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,32,194,0,0,0,0,0,0,
  232,2,0,0,0,0,0,0,72,197,0,0,3,0,0,0,56,204,0,0,20,0,0,0,
  11,0,0,104,0,0,0,0,0,0,0,0,0,0,0,0,50,0,0,0,24,0,0,0,
  1,0,0,0,0,0,11,0,0,0,0,0,0,0,0,0,46,0,0,0,16,0,0,0,
  216,204,0,0,216,0,0,0,2,0,0,0,24,0,0,0,176,205,0,0,86,0,0,0,
  16,211,0,0,16,27,0,0,11,0,0,0,80,0,0,0,0,0,0,0,27,0,0,0,
  27,0,0,0,39,0,0,0,66,0,0,0,20,0,0,0,0,0,0,0,0,0,0,0,
  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,
  0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0]

structure Section where
  addr : Nat
  size : Nat
  off : Nat
  deriving DecidableEq, Repr

structure Layout where
  code : Section
  vectors : Section
  constants : Section
  reloc : Nat
  count : Nat
  symtab : Nat
  symbols : Nat
  strings : Nat
  extent : Nat
  deriving DecidableEq, Repr

def field (b : Bytes) (p : Nat) (n : Nat := 4) := little ((b.drop p).take n)
def ascii (name : String) : Bytes := name.toList.map fun c => c.toNat.toUInt8

private def named (b : Bytes) (p : Nat) (s : String) :=
  (b.drop p).take 16 == ascii s ++ List.replicate (16-(ascii s).length) 0

private def sectionAt (c : Bytes) (i : Nat) : Section :=
  let p := 72 + i*80
  ⟨field c (p+32) 8,field c (p+40) 8,field c (p+48)⟩

private def follows (c : Bytes) (i : Nat) (nm : String) (base size : Nat) : Bool :=
  let p := 72 + i*80
  let s := sectionAt c i
  named c p nm && named c (p+16) "__TEXT" &&
    decide (s.off = base+s.addr ∧ s.addr+s.size ≤ size)

def parse (n : Nat) (b : Bytes) : Option Layout := do
  guard (b.length ≥ 32 ∧ field b 0 = 0xfeedfacf ∧ field b 4 = 0x100000c ∧
    field b 8 = 0 ∧ field b 12 = 1 ∧ field b 16 = 5 ∧ field b 20 + 32 = b.length ∧ b.length ≤ n)
  let [seg,build,link,sym,dyn] ← DeployMach.scan (field b 16) (b.drop 32) | none
  guard (field seg 0 = 25 ∧ seg.length = 72+80*7 ∧ field seg 64 = 7 ∧
    field build 0 = 50 ∧ build.length = 24 ∧ field link 0 = 46 ∧ link.length = 16 ∧
    field sym 0 = 2 ∧ sym.length = 24 ∧ field dyn 0 = 11 ∧ dyn.length = 80)
  let base := field seg 40 8
  let size := field seg 48 8
  guard (field seg 24 8 = 0 ∧ base = b.length ∧ field seg 32 8 = size ∧
    base + size ≤ n)
  guard (follows seg 0 "__text" base size && follows seg 1 "__literal16" base size &&
    follows seg 3 "__const" base size)
  let x : Layout := ⟨sectionAt seg 0,sectionAt seg 1,sectionAt seg 3,
    field seg 128, field seg 132, field sym 8, field sym 12, field sym 16, field sym 20⟩
  guard (x.code.addr = 0 ∧ x.code.size % 4 = 0 ∧ field seg 124 = 2 ∧
    x.code.off+x.code.size ≤ x.vectors.off ∧ x.vectors.off+x.vectors.size ≤ x.constants.off ∧
    base + size ≤ x.reloc ∧ x.reloc + 8*x.count ≤ x.symtab ∧
    x.symtab + 16*x.symbols ≤ x.strings ∧ x.strings + x.extent ≤ n)
  return x

def layout : Layout :=
  ⟨⟨0,47976,808⟩,⟨47984,208,48792⟩,⟨48312,120,49120⟩,51248,89,52656,86,54032,6928⟩

theorem opened : parse fileSize prefixBytes = some layout := by decide +kernel

/-- These inequalities are bounds for reads of the member itself.
No offset here includes the enclosing archive's header. -/
theorem ordered :
    prefixBytes.length = layout.code.off ∧
    layout.code.off + layout.code.size ≤ layout.vectors.off ∧
    layout.vectors.off + layout.vectors.size ≤ layout.constants.off ∧
    layout.constants.off + layout.constants.size ≤ layout.reloc ∧
    layout.reloc + 8*layout.count ≤ layout.symtab ∧
    layout.symtab + 16*layout.symbols = layout.strings ∧
    layout.strings + layout.extent = fileSize := by decide

#print axioms opened
#print axioms ordered
end Fastpq.Security.DeployObject
