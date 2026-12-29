import FastpqHeapWrite
import FastpqIteratorMachine
import FastpqBundleCapture

/-! Bridge the linked library steps to the Rust slice iterator over Vec<u8>.
On arm64 the iterator contains two pointers and a count. Each yielded
reference points at a 24-byte buffer descriptor, including for an empty
inner vector. The one-past pointer and count are checked without wrapping. -/
namespace Fastpq.Security.IteratorFrames
open IteratorMachine (Triple Result execute)
open BundleCall (Input)
open ReturnBytes (Memory Has)
open DecodedHeap (Header header)
open ReportDrop (word)
open NoritoProof (Bytes)
set_option maxRecDepth 8192
set_option maxHeartbeats 1000000

/-- The non-ZST branch of slice::Iter::next followed by the checked
increment in Enumerate::next. The iterator advances before that check. -/
def rust (d : Triple) : Result :=
  if d.first = d.middle then .returned d .unknown (.word 0)
  else
    let t := {d with first := d.first+24}
    if d.last+1 < 2^64 then
      .returned {t with last := d.last+1} (.word d.last) (.word d.first)
    else .panic t (.word 16384)

theorem next (d : Triple) (positive : 0 < d.first) (bounded : d.last < 2^64)
    (fit : d.first ≠ d.middle → d.first+24 < 2^64) :
    execute 26 d = rust d := by
  rw [execute,IteratorMachine.expansion,IteratorMachine.eval,rust]
  by_cases last : d.first = d.middle
  · simp only [last,beq_self_eq_true,↓reduceIte]
    rfl
  have nz : (d.first == 0) = false := by simp [Nat.ne_of_gt positive]
  have ne : (d.first == d.middle) = false := by simp [last]
  simp only [ne,Bool.false_eq_true,↓reduceIte,last,IteratorMachine.branches,
    IteratorMachine.bump,IteratorMachine.eval,nz,Bool.not_false,Nat.mod_eq_of_lt (fit last)]
  by_cases h : d.last+1 < 2^64
  · simp [h,Nat.mod_eq_of_lt h]
  · have ex : d.last+1 = 2^64 := by omega
    simp only [ex,Nat.mod_self,show 0 < d.last by omega,decide_true,↓reduceIte]
    rfl

def cursor (h : Header) (i : Nat) : Triple :=
  ⟨h.pointer+24*i,h.pointer+24*h.length,i⟩

structure Valid (h : Header) : Prop where
  nonnull : 0 < h.pointer
  aligned : h.pointer%8 = 0
  capacity : h.length ≤ h.capacity
  extent : 24*h.capacity < 2^63
  bound : h.pointer+24*h.capacity < 2^64

theorem yielded {h : Header} (v : Valid h) (i : Nat) (inside : i < h.length) :
    execute 26 (cursor h i) = .returned (cursor h (i+1)) (.word i) (.word (h.pointer+24*i)) := by
  obtain ⟨nz,_,len,lim,cap⟩ := v
  rw [next _ (by simp only [cursor]; omega) (by simp only [cursor]; omega)
    (by simp only [cursor]; omega)]
  have ne : h.pointer + 24*i ≠ h.pointer + 24*h.length := by omega
  have room : i+1 < 2^64 := by omega
  simp only [rust,cursor,ne,room,↓reduceIte,Nat.mul_add,Nat.mul_one,Nat.add_assoc]

theorem exhausted {h : Header} (v : Valid h) :
    execute 26 (cursor h h.length) = .returned (cursor h h.length) .unknown (.word 0) := by
  obtain ⟨nz,_,len,lim,_⟩ := v
  rw [next _ (by simp only [cursor]; omega) (by simp only [cursor]; omega)
    (fun bad => (bad rfl).elim)]
  simp [rust,cursor]

def resume (d : Triple) : Option Triple :=
  match execute 26 d with
  | .returned t (.word _) (.word _) => some t
  | _ => none

/-- Replaying a prefix models only advancement to the next frame.
The bundle loop also needs each preceding verification to succeed. -/
def advance (h : Header) : Nat → Option Triple
  | 0 => some (cursor h 0)
  | n+1 => (advance h n).bind resume

theorem advance_eq {h : Header} (v : Valid h) (i : Nat) :
    advance h i = if i ≤ h.length then some (cursor h i) else none := by
  induction i with
  | zero => simp [advance]
  | succ i ih =>
    rw [advance,ih]
    rcases Nat.lt_trichotomy i h.length with lt|eq|gt
    · simp only [Nat.le_of_lt lt,Nat.succ_le_of_lt lt,↓reduceIte,Option.bind_some,
        resume,yielded v i lt]
    · subst i
      simp [resume,exhausted v]
    · simp [Nat.not_le.mpr gt,show ¬i+1 ≤ h.length by omega]

def descriptor (h : Header) : Triple := ⟨h.capacity,h.pointer,h.length⟩

def borrow (m : Memory) (ord frame : Nat) : Option (Input UInt64) := do
  let inner ← header m frame
  let .returned _ (.word p) (.word n) := execute 68 (descriptor inner) | none
  let budget ← word m 0x12000
  return ⟨ord.toUInt64,frame.toUInt64,p.toUInt64,n.toUInt64,budget.toUInt64⟩

def registers (m : Memory) (outer i : Nat) : Option (Input UInt64) := do
  let array ← header m outer
  let current ← advance array i
  let .returned _ (.word n) (.word p) := execute 26 current | none
  borrow m n p

def supplied (i frame : Nat) (buf : Header) (budget : Nat) : Input UInt64 :=
  ⟨i.toUInt64,frame.toUInt64,buf.pointer.toUInt64,buf.length.toUInt64,budget.toUInt64⟩

theorem selected {m : Memory} {outer i h} (atOuter : header m outer = some h)
    (v : Valid h) (inside : i < h.length) :
    registers m outer i = borrow m i (h.pointer+24*i) := by
  simp only [registers,atOuter,bind,Option.bind_some,advance_eq v,Nat.le_of_lt inside,
    ↓reduceIte,yielded v i inside]

theorem stopped {m : Memory} {outer i h} (atOuter : header m outer = some h)
    (v : Valid h) (past : h.length ≤ i) :
    registers m outer i = none := by
  rcases Nat.eq_or_lt_of_le past with rfl|more
  · simp [registers,atOuter,advance_eq v,exhausted v]
  · simp [registers,atOuter,advance_eq v,Nat.not_le.mpr more]

theorem issued {m : Memory} {outer i h buf budget} (atOuter : header m outer = some h)
    (v : Valid h) (inside : i < h.length)
    (atInner : header m (h.pointer+24*i) = some buf) (ceiling : word m 0x12000 = some budget) :
    registers m outer i = some (supplied i (h.pointer+24*i) buf budget) := by
  rw [selected atOuter v inside]
  simp only [borrow,atInner,bind,Option.bind_some,IteratorMachine.deref,ceiling]; rfl

structure Stored (m : Memory) (outer : Nat) (h : Header) (frames : List Bytes)
    (l : Codegen.Segment) : Prop where
  array : header m outer = some h
  valid : Valid h
  size : h.length = frames.length
  inner : ∀ i bs, frames[i]? = some bs →
    ∃ buf, header m (h.pointer+24*i) = some buf ∧ 0x12008 ≤ buf.pointer ∧
      buf.length = bs.length ∧ buf.length ≤ buf.capacity ∧ buf.capacity < 2^63 ∧
      buf.pointer+buf.capacity ≤ 2^64 ∧ Has m buf.pointer bs
  table : Has m 0x11030 (DecoderRefinement.bytesOf (BundleVerify.limits l))
  ceiling : word m 0x12000 = some l.allocation
  fit : ∀ k ∈ BundleVerify.limits l, k < 2^64

variable {m : Memory} {outer i : Nat} {h : Header} {frames : List Bytes} {l : Codegen.Segment}

theorem supplied_at (ok : Stored m outer h frames l) {bs} (get : frames[i]? = some bs) :
    ∃ x, registers m outer i = some x ∧ x.ordinal.toNat = i ∧
      x.frame.toNat = h.pointer+24*i ∧ BundleVerify.Supplied x m bs l := by
  have inside := (List.getElem?_eq_some_iff.mp get).choose
  rw [← ok.size] at inside
  obtain ⟨buf,read,high,len,_,_,_,has⟩ := ok.inner i bs get
  refine ⟨_,issued ok.array ok.valid inside read ok.ceiling,?_⟩
  have width := ((HeapWrite.header_iff m ⟨h.pointer+24*i,1,1,buf⟩).mp read).1
  have alloc := ((HeapWrite.word_iff ..).mp ok.ceiling).1
  obtain ⟨nz,_,n,sz,bound⟩ := ok.valid
  have address : h.pointer+24*i < 2^64 := by omega
  have small : i < 2^64 := by omega
  have live : (h.pointer+24*i).toUInt64 ≠ 0 := by
    intro eq
    have bad := congrArg UInt64.toNat eq
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt address] at bad
    change h.pointer+24*i = 0 at bad
    omega
  simp only [supplied,Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small,
    Nat.mod_eq_of_lt address,true_and]
  refine ⟨live,?_,?_,?_,ok.table,?_,ok.fit⟩
  · change 0x12008 ≤ buf.pointer % 2^64
    rw [Nat.mod_eq_of_lt width.2.1];exact high
  · change buf.length % 2^64 = bs.length
    rw [Nat.mod_eq_of_lt width.2.2];exact len
  · change Has m (buf.pointer % 2^64) bs
    rw [Nat.mod_eq_of_lt width.2.1];exact has
  · exact Nat.mod_eq_of_lt alloc

theorem position (ok : Stored m outer h frames l) {x}
    (got : registers m outer i = some x) :
    i < frames.length ∧ x.ordinal.toNat = i ∧ x.frame.toNat = h.pointer+24*i ∧
      ∃ bs, frames[i]? = some bs ∧ BundleVerify.Supplied x m bs l := by
  have inside : i < frames.length := by
    apply Classical.byContradiction
    intro outside
    have past : h.length ≤ i := by rw [ok.size]; omega
    rw [stopped ok.array ok.valid past] at got
    cases got
  let bs := frames[i]
  have mem : frames[i]? = some bs := List.getElem?_eq_getElem inside
  obtain ⟨y,read,number,pos,sup⟩ := supplied_at ok mem
  cases Option.some.inj (read.symm.trans got)
  exact ⟨inside,number,pos,bs,mem,sup⟩

end Fastpq.Security.IteratorFrames
