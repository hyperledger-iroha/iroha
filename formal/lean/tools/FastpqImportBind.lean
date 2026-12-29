import FastpqImportArchive
import FastpqIteratorLink

/-! Decode the ordinary dyld binding program. A run records the
number of pointer stores and the stride including the store itself.
Check the entire program before selecting the binder's GOT entry. -/
namespace Fastpq.Security.ImportBind
open Link.RelocationBytes (Bytes)
open IteratorMapping (segment)
open ImportArchive (ordinary file info)
open IteratorLink (uleb)
set_option maxRecDepth 16384
set_option maxHeartbeats 550000

structure Cursor where
  ordinal : Nat := 0
  symbol : Bytes := []
  pointer : Bool := false
  start : Nat := 0
  limit : Nat := 0

structure Run where
  ordinal : Nat
  symbol : Bytes
  start : Nat
  count : Nat
  stride : Nat
  deriving DecidableEq

def setSegment (c : Cursor) (number off : Nat) : Option Cursor := do
  let seg ← match number with
    | 2 => some (segment info.constants)
    | 3 => some (segment ImportLink.command)
    | _ => none
  guard (off < seg.span)
  return {c with start := seg.vm+off, limit := seg.vm+seg.span}

def emit (c : Cursor) (count skip : Nat) : Option (Run × Cursor) := do
  let stride := 8+skip
  guard (c.pointer && 0 < c.ordinal && !c.symbol.isEmpty && 0 < count)
  guard (c.start+(count-1)*stride+8 ≤ c.limit)
  return (⟨c.ordinal,c.symbol,c.start,count,stride⟩,{c with start := c.start+count*stride})

/-- The supported opcodes are exactly the forms needed here. A missing
terminator, a truncated integer or an unsupported opcode fails. -/
def exec : Nat → Cursor → Bytes → Option (List Run)
  | 0, _, _ => none
  | _+1, _, [] => none
  | fuel+1, c, op::bs => do
    if op = 0 then
      guard (bs.all (· == 0))
      return []
    if op / 16 = 1 then
      exec fuel {c with ordinal := op%16} bs
    else if op = 0x40 then
      let sym := bs.takeWhile (· != 0)
      let 0::rest := bs.drop sym.length | none
      exec fuel {c with symbol := sym} rest
    else if op = 0x51 then
      exec fuel {c with pointer := true} bs
    else if op / 16 = 7 then
      let (offset,rest) ← uleb bs
      exec fuel (← setSegment c (op%16) offset) rest
    else if op = 0x90 then
      let (run,next) ← emit c 1 0
      return run :: (← exec fuel next bs)
    else if op = 0xc0 then
      let (n,more) ← uleb bs
      let (skip,rest) ← uleb more
      let (run,next) ← emit c n skip
      return run :: (← exec fuel next rest)
    else none

def decode (bs : Bytes) := exec bs.length {} bs

def binderName := "dyld_stub_binder".toList.map Char.toNat
def got := 0x1018a34d8
def binder : Run := ⟨1,binderName,got,1,8⟩
def tls := "__tlv_bootstrap".toList.map Char.toNat

def others : List Run :=
  [⟨1,"___chkstk_darwin".toList.map Char.toNat,0x1018a34c8,1,8⟩,
   ⟨1,"___stack_chk_guard".toList.map Char.toNat,0x1018a34d0,1,8⟩,
   ⟨1,tls,0x1018b5c10,70,24⟩,⟨1,tls,0x1018b62a0,1,8⟩]

theorem decoded : decode ImportArchive.program = some (others ++ [binder]) := by
  decide +kernel

theorem all_runs : (ordinary file).bind decode = some (others ++ [binder]) := by
  rw [ImportArchive.binding,Option.bind_some,decoded]

def writes (rs : List Run) := (rs.map Run.count).sum

theorem count : writes (others ++ [binder]) = 74 := by decide +kernel

def Outside (p a : Nat) : Prop := p+8 ≤ a ∨ a+8 ≤ p

theorem disjoint (b : Run) (mem : b ∈ others) (i : Nat) (hi : i < b.count) :
    let p := b.start+i*b.stride
    Outside p got ∧ Outside p (ContextStubs.dataBase+216) ∧
    Outside p (ContextStubs.dataBase+576) := by
  simp only [others,List.mem_cons,List.not_mem_nil,or_false] at mem
  rcases mem with rfl|rfl|rfl|rfl <;>
    simp only [Outside,got,ContextStubs.dataBase] at * <;> omega

def select (rs : List Run) : Option Run := do
  let [r] := rs.filter (fun r => r.symbol == binderName) | none
  guard (r.ordinal = 1 ∧ r.count = 1)
  return r

def request := ((ordinary file).bind decode).bind select

theorem selected : request = some binder := by
  rw [request,all_runs,Option.bind_some]
  rfl

def resolve (lookup : Bytes → Option UInt64) : Option (Nat × UInt64) := do
  let r ← request
  return (r.start,← lookup r.symbol)

theorem resolved (lookup : Bytes → Option UInt64) :
    resolve lookup = (lookup binderName).map (fun addr => (got,addr)) := by
  simp only [resolve,selected,binder,Option.bind_eq_bind,Option.bind_some]
  cases lookup binderName <;> rfl

structure Checked : Prop where
  header : ImportArchive.Checked
  runs : (ordinary file).bind decode = some (others ++ [binder])
  size : writes (others ++ [binder]) = 74
  apart : ∀ b ∈ others, ∀ i, i < b.count →
    let p := b.start+i*b.stride
    Outside p got ∧ Outside p (ContextStubs.dataBase+216) ∧ Outside p (ContextStubs.dataBase+576)
  symbol : ∀ lookup, resolve lookup = (lookup binderName).map (fun addr => (got,addr))

theorem checked : Checked := ⟨ImportArchive.checked,all_runs,count,disjoint,resolved⟩

end Fastpq.Security.ImportBind
