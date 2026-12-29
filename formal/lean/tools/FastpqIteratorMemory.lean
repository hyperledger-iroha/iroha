import FastpqIteratorFrames

/-! Install the initialized portions of the decoded vectors, the outer
descriptor, the nine limits and the verifier ceiling. Addresses and
capacities come from the allocation layout. The initial memory is arbitrary.
Every disjoint placement recovers the same bytes and limits. -/
namespace Fastpq.Security.IteratorMemory
open NoritoProof (Bytes)
open ReturnBytes (Has Memory)
open DecodedHeap (Header)
open IteratorFrames (Stored)
open BundleVerify (limits)
set_option maxRecDepth 8192
set_option maxHeartbeats 900000

structure Write where
  addr : Nat
  data : Bytes

def apart (a b : Write) := ReturnBytes.Apart a.addr a.data.length b.addr b.data.length

def store (m : Memory) (ws : List Write) :=
  ws.foldl (fun acc w => ReportMemory.overlay acc w.addr w.data) m

theorem untouched (m : Memory) (ws : List Write) (i : Nat)
    (off : ∀ w ∈ ws, i < w.addr ∨ w.addr+w.data.length ≤ i) :
    store m ws i = m i := by
  induction ws generalizing m with
  | nil => rfl
  | cons w ws ih =>
    change store (ReportMemory.overlay m w.addr w.data) ws i = m i
    rw [ih _ (fun a mem => off a (.tail _ mem)),ReportMemory.overlay]
    have dis := off w (.head _)
    split <;> first | rfl | omega

theorem placed (m : Memory) (ws : List Write) (sep : ws.Pairwise apart)
    (w : Write) (mem : w ∈ ws) : Has (store m ws) w.addr w.data := by
  induction ws generalizing m with
  | nil => cases mem
  | cons a xs ih =>
    obtain ⟨away,ok⟩ := List.pairwise_cons.mp sep
    change Has (store (ReportMemory.overlay m a.addr a.data) xs) _ _
    rcases List.mem_cons.mp mem with rfl|tail
    · intro i b hi
      have inside := (List.getElem?_eq_some_iff.mp hi).choose
      rw [untouched]
      · exact ReportMemory.placed _ _ _ _ _ hi
      · intro x hx
        have distinct := away x hx
        unfold apart ReturnBytes.Apart at distinct
        omega
    · exact ih _ ok tail

structure Layout where
  outer : Nat
  base : Nat
  capacity : Nat
  buffer : Nat → Nat
  reserved : Nat → Nat

def array (a : Layout) (fs : List Bytes) : Header := ⟨a.base,fs.length,a.capacity⟩

def buf (a : Layout) (i : Nat) (bs : Bytes) : Header :=
  ⟨a.buffer i,bs.length,a.reserved i⟩

def record (addr : Nat) (h : Header) : Write :=
  ⟨addr,HeapWrite.bytes ⟨addr,1,1,h⟩⟩

def writes (a : Layout) (fs : List Bytes) (l : Codegen.Segment) : List Write :=
  ⟨0x11030,DecoderRefinement.bytesOf (limits l)⟩ ::
  ⟨0x12000,DecoderRefinement.writeLE 8 l.allocation⟩ ::
  record a.outer (array a fs) ::
  fs.zipIdx.flatMap fun (bs,i) => [record (a.base+24*i) (buf a i bs),⟨a.buffer i,bs⟩]

def install (m : Memory) (a : Layout) (fs : List Bytes) (l : Codegen.Segment) :=
  store m (writes a fs l)

structure LayoutOK (a : Layout) (fs : List Bytes) (l : Codegen.Segment) : Prop where
  slot : a.outer%8 = 0 ∧ a.outer+24 ≤ 2^64
  outer : IteratorFrames.Valid (array a fs)
  high : 0x12008 ≤ a.base
  inner : ∀ i bs, fs[i]? = some bs →
    0x12008 ≤ a.buffer i ∧ bs.length ≤ a.reserved i ∧ a.reserved i < 2^63 ∧
      a.buffer i+a.reserved i < 2^64
  disjoint : (writes a fs l).Pairwise apart
  allocation : l.allocation < 2^64
  fit : ∀ k ∈ limits l, k < 2^64

theorem recovered (m : Memory) (a : Layout) (fs : List Bytes) (l : Codegen.Segment)
    (ok : LayoutOK a fs l) :
    Stored (install m a fs l) a.outer (array a fs) fs l := by
  have has := placed m (writes a fs l) ok.disjoint
  refine ⟨?_,ok.outer,rfl,?_,has _ (.head _),?_,ok.fit⟩
  · apply (HeapWrite.header_iff _ ⟨a.outer,1,1,array a fs⟩).mpr
    refine ⟨?_,has (record a.outer (array a fs)) (.tail _ (.tail _ (.head _)))⟩
    obtain ⟨_,_,len,fit,endPtr⟩ := ok.outer
    change (array a fs).capacity < 2^64 ∧ (array a fs).pointer < 2^64 ∧
      (array a fs).length < 2^64
    omega
  · intro i bs mem
    obtain ⟨high,len,fit,endPtr⟩ := ok.inner _ _ mem
    obtain ⟨lt,eq⟩ := List.getElem?_eq_some_iff.mp mem
    have inList : (bs,i) ∈ fs.zipIdx := by
      rw [← eq]
      exact List.mem_iff_getElem.mpr ⟨i,by simpa using lt,by simp⟩
    have member (w : Write)
        (part : w ∈ [record (a.base+24*i) (buf a i bs),⟨a.buffer i,bs⟩]) :
        w ∈ writes a fs l :=
      .tail _ (.tail _ (.tail _ (List.mem_flatMap.mpr ⟨_,inList,part⟩)))
    refine ⟨buf a i bs,?_,high,rfl,len,fit,Nat.le_of_lt endPtr,
      has _ (member _ (.tail _ (.head _)))⟩
    apply (HeapWrite.header_iff _ ⟨a.base+24*i,1,1,buf a i bs⟩).mpr
    refine ⟨?_,has _ (member _ (.head _))⟩
    change a.reserved i < 2^64 ∧ a.buffer i < 2^64 ∧ bs.length < 2^64
    omega
  · exact (HeapWrite.word_iff ..).mpr ⟨ok.allocation,has _ (.tail _ (.head _))⟩

end Fastpq.Security.IteratorMemory
