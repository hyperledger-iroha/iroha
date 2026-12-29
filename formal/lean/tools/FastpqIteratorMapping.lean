import FastpqIteratorExports
import FastpqIteratorFlat

/-! Initial mapping of the retained arm64 provider, before dyld fixups.
All four LC_SEGMENT_64 commands come from the same file as the export trie.
The sparse capture leaves some file bytes unspecified. Every text fetch
below works for every completion and every prior map outside the image.
The only zero-filled tail belongs to __LINKEDIT. There is no __bss section.

TODO: connect the model to the host loader, its reservation of the range,
post-fixup protections and the physical data memory of the running process. -/
namespace Fastpq.Security.IteratorMapping
open Link.RelocationBytes (Bytes Records field record)
open IteratorExports (file headers textBytes trieBytes words)
open IteratorFlat (State Post pc decode)
set_option maxHeartbeats 800000
set_option maxRecDepth 8192

structure Segment where
  vm : Nat
  span : Nat
  off : Nat
  size : Nat
  maxProt : Nat
  initProt : Nat
  flags : Nat
  deriving DecidableEq

def segment (bs : Bytes) : Segment :=
  ⟨field bs 24 8,field bs 32 8,field bs 40 8,field bs 48 8,field bs 56,field bs 60,field bs 68⟩

def parse (rows : Records) : Option (List Segment) := do
  let h ← record rows 0 32
  guard (field h 0 = 0xfeedfacf ∧ field h 4 = 0x100000c ∧ field h 12 = 8)
  let cs ← IteratorExports.commands rows (32 + field h 20) (field h 16) 32
  return (cs.filter fun p => field p.2 0 == 0x19).map fun p => segment p.2

def text : Segment := ⟨0,16384,0,16384,5,5,0⟩
def constants : Segment := ⟨16384,16384,16384,16384,3,3,16⟩
def data : Segment := ⟨32768,16384,32768,16384,3,3,0⟩
def link : Segment := ⟨49152,16384,49152,1360,1,1,0⟩

theorem captured : parse file = some [text,constants,data,link] := by decide +kernel

def segments := (parse file).getD []

theorem decoded : segments = [text,constants,data,link] := by
  rw [segments,captured]
  rfl

structure Valid (base : Nat) : Prop where
  aligned : base % 16384 = 0
  room : base + 65536 ≤ 2^64

theorem bounds {b : Nat} (v : Valid b) {s : Segment} (mem : s ∈ segments) :
    (b+s.vm)%16384 = 0 ∧ s.span = 16384 ∧ b+s.vm+s.span ≤ 2^64 ∧
    s.off = s.vm ∧ s.size ≤ s.span ∧ s.off+s.size ≤ 50512 := by
  have align := v.aligned
  have room := v.room
  simp only [decoded,List.mem_cons,List.not_mem_nil,or_false] at mem
  rw [Nat.add_mod,align]
  rcases mem with rfl|rfl|rfl|rfl <;> simp [text,constants,data,link] <;> omega

/-- In both file and process order, an earlier interval ends before the next
one begins, or exactly at its first byte. -/
def ordered (s t : Segment) : Bool :=
  decide (s.vm + s.span ≤ t.vm ∧ s.off + s.size ≤ t.off)

theorem nonoverlap : segments.Pairwise (fun s t => ordered s t = true) := by
  rw [decoded]
  decide

def readable (p : Nat) := p%2 == 1
def writable (p : Nat) := p/2%2 == 1
def executable (p : Nat) := p/4%2 == 1

theorem protections {s : Segment} (mem : s ∈ segments) :
    s.maxProt = s.initProt ∧ readable s.initProt = true ∧
    (executable s.initProt = true ↔ s = text) ∧
    (writable s.initProt = true ↔ s = constants ∨ s = data) ∧
    ¬ (executable s.initProt = true ∧ writable s.initProt = true) := by
  simp only [decoded,List.mem_cons,List.not_mem_nil,or_false] at mem
  rcases mem with rfl|rfl|rfl|rfl <;> decide

/-- A completion supplies only file bytes absent from the capture. -/
abbrev Completion := Nat → UInt8

def sparse (p : Nat) : Records → Option Nat
  | [] => none
  | (start,bs)::xs =>
    if start ≤ p ∧ p < start + bs.length then bs[p-start]? else sparse p xs

def disk (rest : Completion) (p : Nat) : UInt8 :=
  ((sparse p file).map UInt8.ofNat).getD (rest p)

private theorem skip (p : Nat) (rows tail : Records)
    (before : ∀ x ∈ rows, x.1+x.2.length ≤ p) :
    sparse p (rows ++ tail) = sparse p tail := by
  induction rows with
  | nil => rfl
  | cons x xs ih =>
    rcases x with ⟨start,bs⟩
    have bound : start+bs.length ≤ p := before _ (.head _)
    rw [List.cons_append,sparse,ih (fun x h => before x (.tail _ h))]
    simp [Nat.not_lt_of_ge bound]

private theorem after_headers (p : Nat) (h : 1456 ≤ p) :
    sparse p file = sparse p [(1456,textBytes),(49272,trieBytes)] := by
  apply skip
  have stop : ∀ x ∈ headers, x.1+x.2.length ≤ 1456 := by decide +kernel
  exact fun x mem => Nat.le_trans (stop x mem) h

theorem text_file (rest : Completion) (j : Nat) (hj : j < 288) :
    some (disk rest (1456+j)).toNat = textBytes[j]? := by
  have n : textBytes.length = 288 := rfl
  have ix : j < textBytes.length := by omega
  have good : textBytes[j] < 256 := by
    have all : ∀ x ∈ textBytes, x < 256 := by decide +kernel
    exact all _ (List.getElem_mem ix)
  rw [disk,after_headers _ (by omega),sparse]
  simp only [show 1456 ≤ 1456+j ∧ 1456+j < 1456+textBytes.length by omega,
    and_self,↓reduceIte,Nat.add_sub_cancel_left,List.getElem?_eq_getElem ix,Option.map_some,
    Option.getD_some,UInt8.toNat_ofNat',Nat.mod_eq_of_lt good]

structure Cell where
  value : UInt8
  perm : Nat
  source : Option Nat

abbrev Process := Nat → Option Cell

def materialize (rest : Completion) (s : Segment) (i : Nat) : Cell :=
  if i < s.size then ⟨disk rest (s.off+i),s.initProt,some (s.off+i)⟩
  else ⟨0,s.initProt,none⟩

def locate (q : Nat) : List Segment → Option Segment
  | [] => none
  | s::ss => if s.vm ≤ q ∧ q < s.vm+s.span then some s else locate q ss

private theorem found {q : Nat} {segs : List Segment} {s : Segment}
    (sep : segs.Pairwise (fun a b => ordered a b = true)) (mem : s ∈ segs)
    (ok : s.vm ≤ q ∧ q < s.vm+s.span) : locate q segs = some s := by
  induction segs with
  | nil => contradiction
  | cons a ss ih =>
    rw [locate]
    rcases List.mem_cons.mp mem with rfl|tail
    · simp [ok]
    obtain ⟨all,rest⟩ := List.pairwise_cons.mp sep
    have bound := all s tail
    simp [ordered] at bound
    rw [ih rest tail]
    simp [show ¬q < a.vm+a.span by omega]

/-- The four segments share the same address space. The outside of the
reserved image retains the previous process mapping. -/
def load (rest : Completion) (prior : Process) (b : Nat) : Process := fun p =>
  if b ≤ p then
    match locate (p-b) segments with
    | some s => some (materialize rest s (p-b-s.vm))
    | none => prior p
  else prior p

variable (rest : Completion) (prior : Process) {b : Nat}

theorem mapped {s : Segment} (mem : s ∈ segments) {i : Nat} (hi : i < s.span) :
    load rest prior b (b+s.vm+i) = some (materialize rest s i) := by
  have hit := found (q := s.vm+i) nonoverlap mem (by omega)
  simp only [load,show b ≤ b+s.vm+i by omega,↓reduceIte,
    show b+s.vm+i-b = s.vm+i by omega,hit,Nat.add_sub_cancel_left]

theorem outside (p : Nat) (apart : p < b ∨ b+65536 ≤ p) :
    load rest prior b p = prior p := by
  by_cases h : b ≤ p
  · have miss : locate (p-b) segments = none := by
      simp only [decoded,locate,text,constants,data,link]
      repeat' first | rfl | omega | split
    simp [load,h,miss]
  · simp [load,h]

theorem file_backed (v : Valid b) {s : Segment} (mem : s ∈ segments)
    (i : Nat) (hi : i < s.size) :
    b+s.vm+i < 2^64 ∧ s.off+i < 50512 ∧
    load rest prior b (b+s.vm+i) = some ⟨disk rest (s.off+i),s.initProt,some (s.off+i)⟩ := by
  obtain ⟨_,_,room,_,le,bytes⟩ := bounds v mem
  refine ⟨by omega,by omega,?_⟩
  rw [mapped rest prior mem (by omega)]
  simp [materialize,hi]

theorem zero_fill (i : Nat) (lo : 50512 ≤ i) (hi : i < 65536) :
    load rest prior b (b+i) = some ⟨0,1,none⟩ := by
  have mem : link ∈ segments := by simp [decoded]
  have step := mapped rest prior (b := b) mem (i := i-49152) (by unfold link; simp; omega)
  rw [show b+i = b+link.vm+(i-49152) by unfold link; simp; omega,step]
  simp [materialize,link,show ¬i-49152 < 1360 by omega]

/-- Read a single byte using instruction-fetch permissions. -/
def readX (m : Process) (p : Nat) : Option Nat := do
  let c ← m p
  if executable c.perm then some c.value.toNat else none

theorem deny {s : Segment} (mem : s ∈ segments) (other : s ≠ text)
    (i : Nat) (hi : i < s.span) :
    readX (load rest prior b) (b+s.vm+i) = none := by
  have nx : executable s.initProt ≠ true := fun h => other ((protections mem).2.2.1.mp h)
  rw [readX,mapped rest prior mem hi]
  unfold materialize
  split <;> simp [nx]

theorem text_byte (v : Valid b) (j : Nat) (hj : j < 288) :
    readX (load rest prior b) (b+(1456+j)) = textBytes[j]? := by
  have mem : text ∈ segments := by simp [decoded]
  have h := (file_backed rest prior v mem (1456+j) (by change 1456+j < 16384; omega)).2.2
  simp only [text,Nat.add_zero,Nat.zero_add] at h
  rw [readX,h]
  simp only [bind,Option.bind_some,show executable 5 = true by decide,↓reduceIte]
  exact text_file rest j hj

def combine (a b c d : Option Nat) : Option Nat := do
  return (← a)+256*((← b)+256*((← c)+256*(← d)))

/-- AArch64 instructions are four aligned little-endian bytes. Every byte
is checked for execute permission in the same loaded process map. -/
def fetch (m : Process) (p : Nat) : Option Nat :=
  if p%4 = 0 ∧ p+4 ≤ 2^64 then
    combine (readX m p) (readX m (p+1)) (readX m (p+2)) (readX m (p+3))
  else none

private theorem packed {bs : Bytes} {ws : List Nat} (ok : words bs = some ws) (i : Nat) :
    combine bs[4*i]? bs[4*i+1]? bs[4*i+2]? bs[4*i+3]? = ws[i]? := by
  induction i generalizing bs ws with
  | zero =>
    match bs with
    | [] => simp [words] at ok; subst ws; rfl
    | [_] | [_,_] | [_,_,_] => contradiction
    | a::b::c::d::tail =>
      rw [words] at ok
      obtain ⟨_,_,rfl⟩ := Option.map_eq_some_iff.mp ok
      rfl
  | succ i ih =>
    match bs with
    | [] => simp [words] at ok; subst ws; simp [combine]
    | [_] | [_,_] | [_,_,_] => contradiction
    | a::b::c::d::tail =>
      rw [words] at ok
      obtain ⟨_,recOk,rfl⟩ := Option.map_eq_some_iff.mp ok
      rw [Nat.mul_succ]
      simp only [List.getElem?_cons_succ]
      exact ih recOk

theorem fetch_code (v : Valid b) (i : Nat) (hi : i < 72) :
    fetch (load rest prior b) (pc b i) = IteratorImage.code[i]? := by
  have h := IteratorExports.executable
  rw [IteratorExports.read,Option.bind_some] at h
  have align := v.aligned
  have room := v.room
  have ok : pc b i % 4 = 0 ∧ pc b i + 4 ≤ 2^64 := by unfold pc; omega
  simp only [fetch,ok,and_self,↓reduceIte]
  rw [pc,Nat.add_assoc b _ 1,Nat.add_assoc b _ 2,Nat.add_assoc b _ 3,
    Nat.add_assoc 1456 _ 1,Nat.add_assoc 1456 _ 2,Nat.add_assoc 1456 _ 3,
    text_byte rest prior v _ (by omega),text_byte rest prior v _ (by omega),
    text_byte rest prior v _ (by omega),text_byte rest prior v _ (by omega)]
  exact packed h i

theorem word_present (v : Valid b) (i : Nat) (hi : i < 72) :
    ∃ word, fetch (load rest prior b) (pc b i) = some word ∧
      IteratorImage.fetch b (pc b i) = some word := by
  have align : b%4096 = 0 := by have := v.aligned; omega
  rw [fetch_code rest prior v i hi,pc,← Nat.add_assoc,IteratorRoute.reads _ align]
  have ix : i < IteratorImage.code.length := by rw [IteratorImage.total.1]; exact hi
  exact ⟨_,List.getElem?_eq_getElem ix,List.getElem?_eq_getElem ix⟩

/-- Execute the captured __text section only. The bounds of this section
are narrower than those of its executable segment. For example, the panic
path can transfer control to the first stub without fetching its bytes. -/
def trace (m : Process) (base : Nat) (post : Post) : List Nat → Post
  | [],p,s => post p s
  | i::is,p,s => p = pc base i ∧ i < 72 ∧ ∃ w, fetch m p = some w ∧
      (decode w).apply base i s (trace m base post is)

/-- Same PCs, actual four-byte fetches, same decoded transitions and same
final postcondition for every path, including the overflow and return paths. -/
theorem executes (v : Valid b) (post : Post) (path : List Nat) :
    trace (load rest prior b) b post path = IteratorFlat.executes b post path := by
  have align : b%4096 = 0 := by have := v.aligned; omega
  induction path with
  | nil => rfl
  | cons i is ih =>
    funext p s
    rw [trace,IteratorFlat.executes,ih]
    apply propext
    apply and_congr_right
    intro atPC
    subst p
    have lookup : IteratorImage.fetch b (pc b i) = IteratorImage.code[i]? := by
      rw [pc,← Nat.add_assoc,IteratorRoute.reads _ align]
    rw [lookup]
    by_cases hi : i < 72
    · rw [fetch_code rest prior v i hi]
      simp [hi]
    · have out : IteratorImage.code[i]? = none :=
        List.getElem?_eq_none (by rw [IteratorImage.total.1]; omega)
      simp [hi,out]

/-- The export resolver and the process map use exactly the same slide.
Both native flat imports dispatch to an executable word in this image. -/
theorem dispatch (v : Valid b) (r : Native.Abi.Relation) (x : IteratorLink.External)
    {slide : UInt64} (hs : Link.NativeLoading.placement slide) :
    IteratorLink.dispatch r x slide (IteratorExports.resolver b) =
      some (IteratorRoute.address b x,IteratorLink.lr r x slide) ∧
    ∃ word, fetch (load rest prior b) (IteratorRoute.address b x).toNat = some word ∧
      IteratorImage.code[IteratorRoute.index x]? = some word := by
  have align : b%4096 = 0 := by have := v.aligned; omega
  have room : b+16384+24 ≤ 2^64 := by have := v.room; omega
  refine ⟨IteratorExports.dispatch r x hs align room,?_⟩
  rw [IteratorRoute.valid x (IteratorExports.linked hs align room),Nat.add_assoc]
  have hi := (IteratorRoute.identity x).2.2
  obtain ⟨w,hit,_⟩ := word_present rest prior v _ hi
  exact ⟨w,hit,(fetch_code rest prior v _ hi).symm.trans hit⟩

/-- There are no holes in the reserved range. For the first 50,512 bytes
the relative virtual address equals the file offset. -/
theorem coverage (v : Valid b) (q : Nat) (hq : q < 65536) :
    ∃ c, load rest prior b (b+q) = some c ∧ readable c.perm = true ∧
      (executable c.perm = true → writable c.perm = false) ∧
      (if q < 50512 then c.source = some q ∧ c.value = disk rest q
       else c.source = none ∧ c.value = 0) := by
  have inside : ∃ s ∈ segments, s.vm ≤ q ∧ q < s.vm+s.span := by
    by_cases t : q < 16384
    · exact ⟨text,by simp [decoded],Nat.zero_le _,t⟩
    by_cases c : q < 32768
    · exact ⟨constants,by simp [decoded],Nat.le_of_not_gt t,c⟩
    by_cases d : q < 49152
    · exact ⟨data,by simp [decoded],Nat.le_of_not_gt c,d⟩
    exact ⟨link,by simp [decoded],Nat.le_of_not_gt d,hq⟩
  obtain ⟨s,mem,lo,hi⟩ := inside
  by_cases h : q < 50512
  · have size : q-s.vm < s.size := by
      simp only [decoded,List.mem_cons,List.not_mem_nil,or_false] at mem
      rcases mem with rfl|rfl|rfl|rfl <;> simp only [text,constants,data,link] at * <;> omega
    have off := (bounds v mem).2.2.2.1
    have hit := (file_backed rest prior v mem _ size).2.2
    rw [show b+s.vm+(q-s.vm) = b+q by omega,show s.off+(q-s.vm) = q by omega] at hit
    obtain ⟨_,r,_,_,wx⟩ := protections mem
    refine ⟨_,hit,r,?_,by simp [h]⟩
    intro x
    exact Bool.eq_false_iff.mpr (fun w => wx ⟨x,w⟩)
  · exact ⟨_,zero_fill rest prior _ (Nat.le_of_not_gt h) hq,rfl,by decide,by simp [h]⟩

def readR (m : Process) (p : Nat) : Option Nat := do
  let c ← m p
  if readable c.perm then some c.value.toNat else none

theorem trie_byte (v : Valid b) (j : Nat) (hj : j < 512) :
    readR (load rest prior b) (b+49272+j) = trieBytes[j]? := by
  have n : trieBytes.length = 512 := rfl
  have ix : j < trieBytes.length := by omega
  have good : trieBytes[j] < 256 := by
    have all : ∀ x ∈ trieBytes, x < 256 := by decide +kernel
    exact all _ (List.getElem_mem ix)
  obtain ⟨c,hit,r,_,src⟩ := coverage rest prior v (49272+j) (by omega)
  simp only [show 49272+j < 50512 by omega,↓reduceIte] at src
  rw [Nat.add_assoc,readR,hit]
  simp only [bind,Option.bind_some,r,↓reduceIte,src.2]
  have len : textBytes.length = 288 := rfl
  rw [disk,after_headers _ (by omega),sparse]
  simp only [show ¬49272+j < 1456+textBytes.length by omega,and_false,↓reduceIte]
  rw [sparse]
  simp only [show 49272 ≤ 49272+j ∧ 49272+j < 49272+trieBytes.length by omega,
    and_self,↓reduceIte,Nat.add_sub_cancel_left,List.getElem?_eq_getElem ix,Option.map_some,
    Option.getD_some,UInt8.toNat_ofNat',Nat.mod_eq_of_lt good]

def readRange (m : Process) (p n : Nat) :=
  (List.range n).mapM fun i => readR m (p+i)

private theorem assemble {m : Process} {p : Nat} {bs : Bytes}
    (atByte : ∀ j, j < bs.length → readR m (p+j) = bs[j]?) :
    readRange m p bs.length = some bs := by
  let f := fun i : Nat => bs[i]?.getD 0
  have run (is : List Nat) (ok : ∀ i ∈ is, i < bs.length) :
      is.mapM (fun i => readR m (p+i)) = some (is.map f) := by
    induction is with
    | nil => rfl
    | cons i is ih =>
      have ix := ok i (.head _)
      rw [List.mapM_cons,atByte i ix,ih (fun j h => ok j (.tail _ h)),List.map_cons]
      simp only [f,List.getElem?_eq_getElem ix]
      rfl
  have eq : (List.range bs.length).map f = bs := by
    apply List.ext_getElem
    · simp
    · intro i _ hi
      simp [List.getElem_range,f,List.getElem?_eq_getElem hi]
  rw [readRange,run _ (fun _ h => List.mem_range.mp h),eq]

/-- Read the export trie through the mapping, using the file offsets
recovered from the load commands and the file-to-VM identity above. -/
def mappedExports (m : Process) (base : Nat) : Option IteratorExports.Symbols := do
  let (_,_,off,n) ← IteratorExports.ranges file
  let trie ← readRange m (base+off) n
  IteratorExports.walk trie 3 0 []

theorem exports (v : Valid b) :
    mappedExports (load rest prior b) b = IteratorExports.exports file := by
  have bytes : readRange (load rest prior b) (b+49272) 512 = some trieBytes :=
    assemble (bs := trieBytes) (trie_byte rest prior v)
  simp only [mappedExports,IteratorExports.layout,bind,Option.bind_some,bytes,
    IteratorExports.exports,IteratorExports.read]

def resolver (m : Process) (base : Nat) : IteratorLink.Resolver := fun key => do
  let names ← mappedExports m base
  let off ← names.lookup key
  guard (base + off < 2^64)
  return UInt64.ofNat (base + off)

theorem resolves (v : Valid b) :
    resolver (load rest prior b) b = IteratorExports.resolver b := by
  funext key
  rw [resolver,exports rest prior v]
  rfl

theorem linked_fetch (v : Valid b) (r : Native.Abi.Relation) (x : IteratorLink.External)
    {slide : UInt64} (hs : Link.NativeLoading.placement slide) :
    IteratorLink.dispatch r x slide (resolver (load rest prior b) b) =
      some (IteratorRoute.address b x,IteratorLink.lr r x slide) ∧
    ∃ word, fetch (load rest prior b) (IteratorRoute.address b x).toNat = some word ∧
      IteratorImage.code[IteratorRoute.index x]? = some word := by
  rw [resolves rest prior v]
  exact dispatch rest prior v r x hs

end Fastpq.Security.IteratorMapping
