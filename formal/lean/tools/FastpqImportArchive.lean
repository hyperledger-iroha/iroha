import FastpqImportResolve

/-! Recover the dyld stream extents and library ordinal from the
release test. Retain all command headers, both complete library
commands and the records selected by the two helper literals. -/
namespace Fastpq.Security.ImportArchive
open Link.RelocationBytes (Bytes Records field record)
open IteratorMapping (Segment segment)
open ImportResolve (Symbol)
set_option maxRecDepth 16384
set_option maxHeartbeats 900000

def file : Records :=
  [(0,[207,250,237,254,12,0,0,1,0,0,0,0,2,0,0,0,18,0,0,0,112,8,0,0,133,0,160,0,0,0,0,0]),
   (32,[25,0,0,0,72,0,0,0,95,95,80,65,71,69,90,69,82,79,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0]),
   (104,[25,0,0,0,200,2,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,0,0,192,120,1,0,0,0,0,0,0,0,0,0,0,0,0,0,192,120,1,0,0,0,0,5,0,0,0,5,0,0,0,8,0,0,0,0,0,0,0]),
   (816,[25,0,0,0,232,0,0,0,95,95,68,65,84,65,95,67,79,78,83,84,0,0,0,0,0,192,120,1,1,0,0,0,0,128,17,0,0,0,0,0,0,192,120,1,0,0,0,0,0,128,17,0,0,0,0,0,3,0,0,0,3,0,0,0,2,0,0,0,16,0,0,0]),
   (1048,[25,0,0,0,120,2,0,0,95,95,68,65,84,65,0,0,0,0,0,0,0,0,0,0,0,64,138,1,1,0,0,0,0,0,8,0,0,0,0,0,0,64,138,1,0,0,0,0,0,64,1,0,0,0,0,0,3,0,0,0,3,0,0,0,7,0,0,0,0,0,0,0]),
   (1680,[25,0,0,0,72,0,0,0,95,95,76,73,78,75,69,68,73,84,0,0,0,0,0,0,0,64,146,1,1,0,0,0,0,0,76,0,0,0,0,0,0,128,139,1,0,0,0,0,128,196,75,0,0,0,0,0,1,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0]),
   (1752,[34,0,0,128,48,0,0,0,0,128,139,1,200,82,0,0,200,210,139,1,96,0,0,0,0,0,0,0,0,0,0,0,40,211,139,1,104,12,0,0,144,223,139,1,24,11,2,0]),
   (1800,[2,0,0,0,24,0,0,0]),
   (1824,[11,0,0,0,80,0,0,0]),
   (1904,[14,0,0,0,32,0,0,0]),
   (1936,[27,0,0,0,24,0,0,0]),
   (1960,[50,0,0,0,32,0,0,0]),
   (1992,[42,0,0,0,16,0,0,0]),
   (2008,[40,0,0,128,24,0,0,0]),
   (2032,[12,0,0,0,56,0,0,0,24,0,0,0,2,0,0,0,3,40,79,5,0,0,1,0,47,117,115,114,47,108,105,98,47,108,105,98,83,121,115,116,101,109,46,66,46,100,121,108,105,98,0,0,0,0,0,0]),
   (2088,[12,0,0,0,56,0,0,0,24,0,0,0,2,0,0,0,0,0,7,0,0,0,7,0,47,117,115,114,47,108,105,98,47,108,105,98,105,99,111,110,118,46,50,46,100,121,108,105,98,0,0,0,0,0,0,0]),
   (2144,[38,0,0,0,16,0,0,0]),
   (2160,[41,0,0,0,16,0,0,0]),
   (2176,[29,0,0,0,16,0,0,0]),
   (25940680,[17,64,95,95,95,99,104,107,115,116,107,95,100,97,114,119,105,110,0,81,114,200,233,69,144,64,95,95,95,115,116,97,99,107,95,99,104,107,95,103,117,97,114,100,0,144,64,95,95,116,108,118,95,98,111,111,116,115,116,114,97,112,0,115,144,184,4,192,70,16,144,64,100,121,108,100,95,115,116,117,98,95,98,105,110,100,101,114,0,114,216,233,69,144,0,0]),
   (25941449,[115,216,1,17,64,95,98,122,101,114,111,0,144,0]),
   (25942231,[115,192,4,17,64,95,109,101,109,99,112,121,0,144,0])]

structure Info where
  constants : Bytes
  system : Bytes
  rebase : Nat × Nat
  bind : Nat × Nat
  deferred : Nat × Nat
  deriving DecidableEq

def library (cmd : Bytes) : Option Bytes := do
  let p := field cmd 8
  guard (24 ≤ p ∧ p < cmd.length ∧ field cmd 4 = cmd.length)
  let raw := cmd.drop p
  let name := raw.takeWhile (· != 0)
  guard (0 < name.length ∧ name.length < raw.length)
  return name

def extent (link : Segment) (cmd : Bytes) (i : Nat) : Option (Nat × Nat) := do
  let p := field cmd i
  let n := field cmd (i+4)
  guard (link.off ≤ p ∧ p+n ≤ link.off+link.size)
  return (p,n)

def parse (rows : Records) : Option Info := do
  let h ← record rows 0 32
  guard (field h 0 = 0xfeedfacf ∧ field h 4 = 0x100000c ∧ field h 12 = 2)
  let short := rows.map fun (p,bs) => (p,if field bs 0 = 12 then bs.take 8 else bs)
  let cs ← IteratorExports.commands short (32+field h 20) (field h 16) 32
  let [(_,z),(_,t),(_,c),(_,d),(_,l)] := cs.filter (fun q => field q.2 0 == 25) | none
  guard (IteratorExports.named "__PAGEZERO" z && IteratorExports.named "__TEXT" t &&
    IteratorExports.named "__DATA_CONST" c && IteratorExports.named "__DATA" d &&
    IteratorExports.named "__LINKEDIT" l)
  guard (t = ScalarLink.command ∧ d = ImportLink.command)
  let seg := segment l
  guard (seg.initProt = 1 ∧ seg.off+seg.size ≤ 30884992)
  let [(_,cmd)] := cs.filter (fun q => field q.2 0 == 0x80000022) | none
  let (p,stub) :: _ := cs.filter (fun q => field q.2 0 == 12) | none
  let dylib ← record rows p (field stub 4)
  return ⟨c,← library dylib,← extent seg cmd 8,← extent seg cmd 16,← extent seg cmd 32⟩

def system := "/usr/lib/libSystem.B.dylib".toList.map Char.toNat

def info : Info :=
  ⟨(file.lookup 816).getD [],system,(25919488,21192),(25940680,96),(25940776,3176)⟩

theorem parsed : parse file = some info := by decide +kernel

def ordinary (rows : Records) : Option Bytes := do
  let hdr ← parse rows
  record rows hdr.bind.1 hdr.bind.2

def program := (file.lookup 25940680).getD []

theorem binding : ordinary file = some program := by
  simp only [ordinary,parsed,Option.bind_eq_bind,Option.bind_some]
  rfl

def literal : Symbol → Nat
  | .zero => 0x2a1
  | .copy => 0x5af

/-- Check the complete record in LINKEDIT before decoding the slot and
symbol. The offset is supplied by the LDR literal in the selected helper. -/
def deferred (rows : Records) (off : Nat) : Option (Nat × Bytes) := do
  let hdr ← parse rows
  let pos := hdr.deferred.1+off
  let bs ← rows.lookup pos
  guard (off+bs.length ≤ hdr.deferred.2)
  ContextStubs.decode bs

theorem selected (k : Symbol) :
    deferred file (literal k) =
      some (ContextStubs.dataBase+ImportResolve.offset k,
        (ImportResolve.name k).toList.map Char.toNat) := by
  simp only [deferred,parsed,Option.bind_eq_bind,Option.bind_some]
  cases k <;> rfl

theorem constants :
    segment info.constants = ⟨0x10178c000,0x118000,0x178c000,0x118000,3,3,16⟩ := by rfl

structure Checked : Prop where
  image : parse file = some info
  constantData : segment info.constants = ⟨0x10178c000,0x118000,0x178c000,0x118000,3,3,16⟩
  regular : ordinary file = some program
  lazySlots : ∀ k, deferred file (literal k) =
    some (ContextStubs.dataBase+ImportResolve.offset k,(ImportResolve.name k).toList.map Char.toNat)

theorem checked : Checked := ⟨parsed,constants,binding,selected⟩

end Fastpq.Security.ImportArchive
