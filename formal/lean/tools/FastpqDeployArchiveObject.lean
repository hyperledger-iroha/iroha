import FastpqWideStack

/-! Select Graviola's mid-level verifier from the pinned BSD ar library.
The executable lookup parses the table header, the little-endian ranlib
records and the member header. A separate certificate checks the pinned
byte ranges and excludes earlier matches in the unsorted symbol table.
Only the prefix through the selected header is needed for the walk.
Other object contents, later index entries and the archive suffix stay
outside this selection claim. -/
namespace Fastpq.Security.DeployArchiveObject
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (little)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

def archiveSize := 6237232
def memberStart := 5134664
def memberSize := 60960
def member (disk : Stack) : Stack := fun i => disk (memberStart+i)

private def ascii (s : String) : Bytes := s.toUTF8.data.toList
def magic := ascii "!<arch>\n"
def symdef := ascii "__.SYMDEF" ++ [0,0,0]
def verifier := ascii "__RNvMs0_NtNtCsjPcASPCj4je_8graviola3mid7ed25519NtB5_12VerifyingKey6verify"
def filename := ascii "graviola-4ea5f51bd51f9c1b.graviola.e6ec8c9f59416ea2-cgu.09.rcgu.o"
def padded := filename ++ [0,0,0]

structure Slice where
  header : Nat
  start : Nat
  size : Nat
  deriving DecidableEq, Repr

def target : Slice := ⟨5134536,memberStart,memberSize⟩

/-- The decimal fields are left justified and padded with spaces. -/
def decimal (bs : Bytes) : Option Nat :=
  let digits := bs.takeWhile (· != 32)
  if digits ≠ [] ∧ digits.all (fun x => 48 ≤ x && x ≤ 57) ∧
      (bs.drop digits.length).all (· == 32) then
    some (digits.foldl (fun k x => 10*k + (x.toNat - 48)) 0)
  else none

/-- The pinned BSD dialect uses extended names and eight-byte aligned
object starts. The ar size includes the padded name. -/
def parse (size p : Nat) (bs : Bytes) : Option Slice := do
  guard (bs.length = 60 ∧ bs.take 3 = ascii "#1/" ∧ bs.drop 58 = [96,10])
  let n ← decimal ((bs.drop 3).take 13)
  let m ← decimal ((bs.drop 48).take 10)
  guard (n ≤ m ∧ p % 8 = 0 ∧ (p+60+n) % 8 = 0 ∧ (p+60+m) % 8 = 0 ∧ p+60+m ≤ size)
  return ⟨p,p+60+n,m-n⟩

def header (size : Nat) (disk : Stack) (p : Nat) : Option Slice :=
  if p+60 ≤ size then parse size p (get disk p 60) else none

def walk (size : Nat) (disk : Stack) : Nat → Nat → Option Nat
  | 0,p => some p
  | n+1,p => do
    let m ← header size disk p
    walk size disk n (m.start+m.size)

structure Index where
  records : Nat
  count : Nat
  strings : Nat
  length : Nat
  deriving DecidableEq, Repr

def pinned : Index := ⟨84,533,4352,49972⟩
def word (disk : Stack) (p : Nat) : Nat := little (get disk p 4)

/-- Both length prefixes count bytes. A ranlib record consists of two
little-endian 32-bit integers. -/
def table (disk : Stack) (h : Slice) : Option Index := do
  guard (8 ≤ h.size)
  let bytes := word disk h.start
  guard (bytes % 8 = 0 ∧ bytes+8 ≤ h.size)
  let n := word disk (h.start+4+bytes)
  guard (bytes+8+n ≤ h.size)
  return ⟨h.start+4,bytes/8,h.start+8+bytes,n⟩

def index (size : Nat) (disk : Stack) : Option Index := do
  guard (8 ≤ size ∧ get disk 0 8 = magic)
  let h ← header size disk 8
  guard (h.start = 80 ∧ get disk 68 12 = symdef)
  table disk h

def nameOffset (d : Stack) (idx : Index) (i : Nat) := word d (idx.records+8*i)
def fileOffset (d : Stack) (idx : Index) (i : Nat) := word d (idx.records+8*i+4)

def hit (d : Stack) (idx : Index) (key : Bytes) (i : Nat) : Bool :=
  let off := nameOffset d idx i
  let len := key.length+1
  if off+len ≤ idx.length then decide (get d (idx.strings+off) len = key ++ [0]) else false

def lookup (d : Stack) (idx : Index) (key : Bytes) : Option Nat :=
  (List.range idx.count).find? (hit d idx key)

/-- Resolve the first exact NUL-terminated match in the unsorted table.
The candidate header address comes from its second ranlib word. -/
def select (size : Nat) (disk : Stack) : Option Slice := do
  let idx ← index size disk
  let i ← lookup disk idx verifier
  header size disk (fileOffset disk idx i)

structure Chunk where
  pos : Nat
  data : Bytes
  deriving DecidableEq

/-- All preceding headers in their physical order. -/
def preceding : List Chunk :=
  [⟨8,ascii "#1/12           0           0     0     0       54260     `\n"⟩,
   ⟨54328,ascii "#1/12           0           0     0     644     4349340   `\n"⟩,
   ⟨4403728,ascii "#1/20           0           0     0     644     1428      `\n"⟩,
   ⟨4405216,ascii "#1/68           0           0     0     644     90196     `\n"⟩,
   ⟨4495472,ascii "#1/68           0           0     0     644     113028    `\n"⟩,
   ⟨4608560,ascii "#1/68           0           0     0     644     306284    `\n"⟩,
   ⟨4914904,ascii "#1/68           0           0     0     644     41252     `\n"⟩,
   ⟨4956216,ascii "#1/68           0           0     0     644     29196     `\n"⟩,
   ⟨4985472,ascii "#1/68           0           0     0     644     10996     `\n"⟩,
   ⟨4996528,ascii "#1/68           0           0     0     644     41220     `\n"⟩,
   ⟨5037808,ascii "#1/68           0           0     0     644     18020     `\n"⟩,
   ⟨5055888,ascii "#1/68           0           0     0     644     78588     `\n"⟩]

def selectedHeader : Chunk :=
  ⟨5134536,ascii "#1/68           0           0     0     644     61028     `\n"⟩

/-- Structural bytes for the table header, first matching symbol and
selected member. The symbol's preceding byte and terminator are checked. -/
def chunks : List Chunk :=
  [⟨0,magic⟩,⟨68,symdef⟩,⟨80,[168,16,0,0]⟩,⟨2244,[84,90,0,0]⟩,⟨2248,[200,88,78,0]⟩,
   ⟨4348,[52,195,0,0]⟩,⟨27475,[0]⟩,⟨27476,verifier ++ [0]⟩,
   selectedHeader,⟨5134596,padded⟩] ++ preceding

def Exact (d : Stack) : Prop := ∀ c ∈ chunks, get d c.pos c.data.length = c.data
instance (d : Stack) : Decidable (Exact d) := by unfold Exact; infer_instance

def Earlier (d : Stack) : Prop := ∀ i ∈ List.range 270, hit d pinned verifier i = false
instance (d : Stack) : Decidable (Earlier d) := by unfold Earlier; infer_instance

def check (size : Nat) (disk : Stack) : Bool :=
  decide (size = archiveSize ∧ Exact disk ∧ Earlier disk)

theorem check_iff {size disk} : check size disk = true ↔
    size = archiveSize ∧ Exact disk ∧ Earlier disk := decide_eq_true_iff

private def trace (size : Nat) : List Chunk → Nat → Option Nat
  | [],p => some p
  | c::cs,p => do
    guard (c.pos = p ∧ c.data.length = 60 ∧ p+60 ≤ size)
    let h ← parse size p c.data
    trace size cs (h.start+h.size)

private theorem through {size d xs p k}
    (cover : ∀ c ∈ xs, get d c.pos c.data.length = c.data)
    (path : trace size xs p = some k) : walk size d xs.length p = some k := by
  induction xs generalizing p with
  | nil => exact path
  | cons c cs ih =>
    obtain ⟨_,guarded,tail⟩ := Option.bind_eq_some_iff.mp path
    obtain ⟨h,parsed,last⟩ := Option.bind_eq_some_iff.mp tail
    have ok : c.pos = p ∧ c.data.length = 60 ∧ p+60 ≤ size := by
      unfold guard at guarded
      split at guarded
      · assumption
      · cases guarded
    have same := cover c (by simp)
    rw [ok.1,ok.2.1] at same
    have live : header size d p = some h := by simp [header,ok.2.2,same,parsed]
    rw [List.length_cons,walk,live]
    exact ih (fun x hx => cover x (List.mem_cons_of_mem _ hx)) last

private theorem path_eq : trace archiveSize preceding 8 = some 5134536 := by decide

theorem walked {d} (ok : Exact d) : walk archiveSize d 12 8 = some 5134536 :=
  through (xs := preceding) (fun c hc => ok c (List.mem_append_right _ hc)) path_eq

private theorem chunk {d} (ok : Exact d) (c : Chunk) (belongs : c ∈ chunks)
    {n} (len : c.data.length = n) : get d c.pos n = c.data := by
  rw [← len]
  exact ok c belongs

theorem target_read {d} (ok : Exact d) : header archiveSize d 5134536 = some target := by
  have h : get d 5134536 60 = selectedHeader.data := chunk ok selectedHeader (by decide) rfl
  unfold header
  rw [h]
  decide

theorem pinned_index {d} (ok : Exact d) : index archiveSize d = some pinned := by
  have a : get d 0 8 = magic := chunk ok ⟨0,magic⟩ (by decide) rfl
  have b : get d 68 12 = symdef := chunk ok ⟨68,symdef⟩ (by decide) rfl
  have hd : get d 8 60 = (preceding[0]).data := chunk ok (preceding[0]) (by decide) rfl
  have first : header archiveSize d 8 = some ⟨8,80,54248⟩ := by
    unfold header
    rw [hd]
    decide
  have n : word d 80 = 4264 := by
    have x : get d 80 4 = [168,16,0,0] := chunk ok ⟨80,[168,16,0,0]⟩ (by decide) rfl
    rw [word,x]; decide
  have m : word d 4348 = 49972 := by
    have x : get d 4348 4 = [52,195,0,0] := chunk ok ⟨4348,[52,195,0,0]⟩ (by decide) rfl
    rw [word,x]; decide
  simp only [index,a,b,first,show 8 ≤ archiveSize by decide,guard,and_self,↓reduceIte,
    Option.pure_def,Option.bind_eq_bind,Option.bind_some,table,n,Nat.reduceAdd,m]
  decide

theorem record {d} (ok : Exact d) :
    nameOffset d pinned 270 = 23124 ∧ fileOffset d pinned 270 = 5134536 := by
  have a : get d 2244 4 = [84,90,0,0] := chunk ok ⟨2244,[84,90,0,0]⟩ (by decide) rfl
  have b : get d 2248 4 = [200,88,78,0] := chunk ok ⟨2248,[200,88,78,0]⟩ (by decide) rfl
  change little (get d 2244 4) = _ ∧ little (get d 2248 4) = _
  rw [a,b]
  decide

theorem found {d} (ok : Exact d) (early : Earlier d) :
    lookup d pinned verifier = some 270 := by
  apply List.find?_eq_some_iff_append.mpr
  constructor
  · have spelling : get d 27476 (verifier.length+1) = verifier ++ [0] :=
      chunk ok ⟨27476,verifier ++ [0]⟩ (by decide) rfl
    have bound : 23124+(verifier.length+1) ≤ pinned.length := by decide
    unfold hit
    rw [(record ok).1]
    simp only [bound,↓reduceIte,show pinned.strings+23124 = 27476 by rfl,spelling,decide_true]
  · refine ⟨List.range 270,(List.range 262).map (fun i => 271+i),?_,?_⟩
    · change List.range (271+262) = _
      rw [List.range_add,List.range_succ,List.append_assoc]
      rfl
    · intro i hi
      rw [early i hi]
      rfl

/-- Read exactly one byte within the slice returned by symbol resolution. -/
def extract (size : Nat) (disk : Stack) (i : Nat) : Option UInt8 := do
  let h ← select size disk
  if i < h.size then some (disk (h.start+i)) else none

structure Selected (length : Nat) (disk : Stack) : Prop where
  size : length = archiveSize
  toc : index length disk = some pinned
  tableBounds : pinned.records + 8*pinned.count + 4 = pinned.strings ∧
    pinned.strings + pinned.length ≤ 54328 ∧ 54328 ≤ length
  position : 270 < pinned.count ∧ pinned.records+8*270 = 2244
  record : nameOffset disk pinned 270 = 23124 ∧ fileOffset disk pinned 270 = 5134536
  spelling : pinned.strings+23124 = 27476 ∧ 23124+verifier.length+1 ≤ pinned.length ∧
    disk 27475 = 0 ∧ get disk 27476 (verifier.length+1) = verifier ++ [0]
  earlier : Earlier disk
  first : lookup disk pinned verifier = some 270
  chain : walk length disk 12 8 = some 5134536
  object : header length disk 5134536 = some target
  ar : get disk 5134536 60 = selectedHeader.data
  name : get disk 5134596 68 = padded
  layout : filename.length = 65 ∧ padded.length = 68 ∧
    5134536 + 60 + padded.length = memberStart ∧
    padded.length + memberSize = 61028 ∧ memberStart % 8 = 0 ∧
    memberStart + memberSize = 5195624
  run : select length disk = some target
  within : memberStart + memberSize ≤ length
  bytes : ∀ i, i < memberSize → member disk i = disk (memberStart+i)
  read : ∀ i, extract length disk i = if i < memberSize then some (member disk i) else none

theorem selected {size disk} (ok : check size disk = true) : Selected size disk := by
  obtain ⟨rfl,exactBytes,earlier⟩ := check_iff.mp ok
  have toc := pinned_index exactBytes
  have first := found exactBytes earlier
  have recd := record exactBytes
  have obj := target_read exactBytes
  have run : select archiveSize disk = some target := by
    simp only [select,toc,first,Option.bind_eq_bind,Option.bind_some,recd.2,obj]
  have sep : get disk 27475 1 = [0] := chunk exactBytes ⟨27475,[0]⟩ (by decide) rfl
  have zero : disk 27475 = 0 := (List.cons.inj sep).1
  refine ⟨rfl,toc,by decide,by decide,recd,⟨rfl,by decide,zero,?_⟩,earlier,first,
    walked exactBytes,obj,?_,?_,by decide,run,by decide,fun _ _ => rfl,?_⟩
  · exact chunk exactBytes ⟨27476,verifier ++ [0]⟩ (by decide) rfl
  · exact chunk exactBytes selectedHeader (by decide) rfl
  · exact chunk exactBytes ⟨5134596,padded⟩ (by decide) rfl
  · intro i
    rw [extract,run]
    rfl

private def overlay (base : Stack) : List Chunk → Stack
  | [] => base
  | c::cs => put (overlay base cs) c.pos c.data

private def apart (a b : Chunk) :=
  a.pos + a.data.length ≤ b.pos ∨ b.pos + b.data.length ≤ a.pos

private theorem flush (base : Stack) (xs : List Chunk) (nd : xs.Pairwise apart) :
    ∀ c ∈ xs, get (overlay base xs) c.pos c.data.length = c.data := by
  induction xs with
  | nil => simp
  | cons a as ih =>
    obtain ⟨before,after⟩ := List.pairwise_cons.mp nd
    intro c mem
    rcases List.mem_cons.mp mem with rfl|tail
    · exact WideStack.readBack _ _ _
    · have disjoint := before c tail
      unfold apart at disjoint
      rw [← ih after c tail]
      -- Keep the original length while removing the non-overlapping head.
      rw [show (get (overlay base as) c.pos c.data.length).length = c.data.length by
        simp [WideStack.get]]
      apply List.map_congr_left
      intro i hi
      have lt := List.mem_range.mp hi
      exact WideStack.outside _ _ _ _ (by omega)

private theorem outside (base : Stack) (xs : List Chunk) (i : Nat)
    (free : ∀ c ∈ xs, i < c.pos ∨ c.pos+c.data.length ≤ i) :
    overlay base xs i = base i := by
  induction xs with
  | nil => rfl
  | cons c cs ih =>
    rw [overlay,WideStack.outside _ _ _ _ (free c (by simp))]
    exact ih (fun x hx => free x (List.mem_cons_of_mem _ hx))

private theorem disjoint : chunks.Pairwise apart := by
  unfold apart
  decide

private theorem gaps : ∀ c ∈ chunks, c.pos+c.data.length ≤ memberStart ∧
    (c.pos+c.data.length ≤ 84 ∨ 2244 ≤ c.pos) ∧
    (c.pos+c.data.length ≤ 4352 ∨ 4352 < c.pos) := by decide

/-- A synthetic selection fixture. The unused records point into zero
bytes, which cannot spell the verifier's name. The remainder of the
stack after the inspected header is arbitrary. -/
def image (o : Stack) : Stack :=
  overlay (fun i => if i < memberStart then 0 else o (i-memberStart)) chunks

theorem member_image (o : Stack) : member (image o) = o := by
  funext i
  unfold member image
  rw [outside _ _ _ (fun c hc => Or.inr (Nat.le_trans (gaps c hc).1 (Nat.le_add_right _ _)))]
  simp [show ¬ memberStart+i < memberStart by omega]

private theorem zero_byte (o : Stack) {p : Nat}
    (gap : 84 ≤ p ∧ p < 2244 ∨ p = 4352) : image o p = 0 := by
  have h : p < memberStart := by unfold memberStart; omega
  unfold image
  rw [outside]
  · simp [h]
  · intro c hc
    have cut := gaps c hc
    omega

private theorem clear (o : Stack) : Earlier (image o) := by
  intro i hi
  have lt := List.mem_range.mp hi
  have off : nameOffset (image o) pinned i = 0 := by
    have all : get (image o) (84+8*i) 4 = (List.range 4).map (fun _ => (0 : UInt8)) := by
      apply List.map_congr_left
      intro j hj
      have small := List.mem_range.mp hj
      apply zero_byte
      omega
    change little (get (image o) (84+8*i) 4) = _
    rw [all]
    decide
  have different : get (image o) 4352 (verifier.length+1) ≠ verifier ++ [0] := by
    intro eq
    have first := congrArg List.head? eq
    change some (image o 4352) = some 95 at first
    rw [zero_byte o (.inr rfl)] at first
    contradiction
  unfold hit
  rw [off]
  simp only [show pinned.strings+0 = 4352 by rfl,different,decide_false,ite_self]

theorem checked_image (o : Stack) : check archiveSize (image o) = true :=
  check_iff.mpr ⟨rfl,flush _ _ disjoint,clear o⟩

theorem realize (o : Stack) : ∃ lib : Stack,
    check archiveSize lib = true ∧ member lib = o :=
  ⟨image o,checked_image o,member_image o⟩

#print axioms selected
#print axioms checked_image
#print axioms realize

end Fastpq.Security.DeployArchiveObject
