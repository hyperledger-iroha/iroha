import FastpqDecodedHeap

/-! The three words of each retained Vec are written at the slots read
by the linked destructor. Header writes can follow construction order,
whereas retirement must leave later headers readable. A release consumes
the full capacity, including any unused tail. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofPlan {
namespace Fastpq.Security.HeapWrite
open DecodedHeap (Request State released retire)
open ReportDrop (Owners consume unmap word)
open ReturnBytes (Memory Has load)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 1000000

/-- Header words in the order loaded by DecodedHeap.header. -/
def Fits (q : Request) : Prop :=
  q.header.capacity < 2^64 ∧ q.header.pointer < 2^64 ∧ q.header.length < 2^64

def Separate (q r : Request) := ReturnBytes.Apart q.slot 24 r.slot 24

/-- Only earlier releases can invalidate later loads. An empty
allocation has no effect even if its pointer lies inside a header. -/
def Before (q r : Request) := 0 < q.bytes → ReturnBytes.Apart q.header.pointer q.bytes r.slot 24

instance (q : Request) : Decidable (Fits q) := by unfold Fits; infer_instance
instance (q r : Request) : Decidable (Separate q r) := by unfold Separate; infer_instance
instance (q r : Request) : Decidable (Before q r) := by unfold Before; infer_instance

def bytes (q : Request) :=
  writeLE 8 q.header.capacity ++ (writeLE 8 q.header.pointer ++ writeLE 8 q.header.length)

theorem width (q : Request) : (bytes q).length = 24 := by rfl

def write (m : Memory) (q : Request) := ReportMemory.overlay m q.slot (bytes q)

def store (m : Memory) (qs : List Request) : Memory := qs.foldl write m

theorem store_append (m : Memory) (xs ys : List Request) :
    store m (xs ++ ys) = store (store m xs) ys := List.foldl_append

theorem frame (m : Memory) (qs : List Request) (i : Nat)
    (off : ∀ q ∈ qs, i < q.slot ∨ q.slot+24 ≤ i) : store m qs i = m i := by
  induction qs generalizing m with
  | nil => rfl
  | cons q qs ih =>
    change store (write m q) qs i = _
    rw [ih _ (fun a mem => off a (.tail _ mem)),write,ReportMemory.overlay,width]
    have far := off q (.head _)
    split
    · omega
    · rfl

theorem store_frame (m : Memory) (qs : List Request) (p n : Nat)
    (off : ∀ q ∈ qs, ReturnBytes.Apart q.slot 24 p n) :
    load (store m qs) p n = load m p n := by
  apply ReturnCleanup.load_eq
  intro i hi
  apply frame
  intro q mem
  have apart := off q mem
  unfold ReturnBytes.Apart at apart
  omega

theorem placed (m : Memory) (qs : List Request) (ok : qs.Pairwise Separate)
    (q : Request) (mem : q ∈ qs) : Has (store m qs) q.slot (bytes q) := by
  induction qs generalizing m with
  | nil => cases mem
  | cons a xs ih =>
    obtain ⟨apart,rest⟩ := List.pairwise_cons.mp ok
    change Has (store (write m a) xs) _ _
    rcases List.mem_cons.mp mem with rfl|tail
    · intro i b hi
      have lt := (List.getElem?_eq_some_iff.mp hi).choose
      rw [width] at lt
      rw [frame]
      · exact ReportMemory.placed _ _ _ _ _ hi
      · intro x hx
        have sep := apart x hx
        unfold Separate ReturnBytes.Apart at sep
        omega
    · exact ih (write m a) rest tail

private theorem load_size {m : Memory} {p n : Nat} {bs : List UInt8}
    (h : load m p n = some bs) : bs.length = n := by
  induction n generalizing p bs with
  | zero => cases h; rfl
  | succ n ih =>
    rw [load] at h
    obtain ⟨_,_,tail⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨xs,read,eq⟩ := Option.bind_eq_some_iff.mp tail
    cases eq
    exact congrArg Nat.succ (ih read)

/-- Reading an initialized word determines all eight source bytes.
The width condition excludes silent truncation by writeLE. -/
theorem word_iff (m : Memory) (p x : Nat) :
    word m p = some x ↔ x < 2^64 ∧ Has m p (writeLE 8 x) := by
  constructor
  · intro h
    obtain ⟨bs,read,rfl⟩ := Option.map_eq_some_iff.mp h
    have len := load_size read
    obtain ⟨tape,back⟩ := DecoderRefinement.from_bytes (n := 1) len
    have one : DecoderRefinement.words bs = [little bs] := by
      unfold DecoderRefinement.words
      rw [len]
      change [little (bs.take 8)] = _
      rw [List.take_of_length_le (Nat.le_of_eq len)]
    rw [one] at tape back
    constructor
    · obtain ⟨v,lt,rest⟩ := List.mem_flatMap.mp tape
      obtain ⟨_,_,eq⟩ := List.mem_map.mp rest
      cases eq
      exact List.mem_range.mp lt
    · change writeLE 8 (little bs) ++ [] = bs at back
      rw [List.append_nil] at back
      rw [back,← ReturnBytes.load_has,len,read]
  · rintro ⟨bound,has⟩
    have read : load m p 8 = some (writeLE 8 x) := (ReturnBytes.load_has _ _ _).mpr has
    have exactWord := ReturnBytes.words_exact [x] (by simpa using bound)
    change DecoderRefinement.words (writeLE 8 x ++ []) = [x] at exactWord
    have len : (writeLE 8 x).length = 8 := rfl
    rw [List.append_nil,DecoderRefinement.words,len] at exactWord
    change [little ((writeLE 8 x).take 8)] = [x] at exactWord
    rw [List.take_of_length_le (Nat.le_of_eq len)] at exactWord
    rw [word,read,Option.map_some,(List.cons.inj exactWord).1]

private theorem split_has (m : Memory) (p : Nat) (xs ys : List UInt8) :
    Has m p (xs ++ ys) ↔ Has m p xs ∧ Has m (p+xs.length) ys := by
  refine ⟨fun h => ⟨?_,?_⟩,fun ⟨a,b⟩ => ReturnBytes.has_append a b⟩
  · intro i b hi
    apply h
    rw [List.getElem?_append_left (List.getElem?_eq_some_iff.mp hi).choose,hi]
  · intro i b hi
    rw [Nat.add_assoc]
    apply h
    rw [List.getElem?_append_right (Nat.le_add_right _ _),Nat.add_sub_cancel_left,hi]

theorem header_iff (m : Memory) (q : Request) :
    DecodedHeap.header m q.slot = some q.header ↔ Fits q ∧ Has m q.slot (bytes q) := by
  rw [DecodedHeap.header_iff,word_iff,word_iff,word_iff,Fits,bytes,split_has,split_has]
  change _ ↔ _ ∧ Has m q.slot _ ∧ Has m (q.slot+8) _ ∧ Has m (q.slot+16) _
  constructor
  · rintro ⟨⟨a,d⟩,⟨b,e⟩,c,f⟩
    exact ⟨⟨a,b,c⟩,d,e,f⟩
  · rintro ⟨⟨a,b,c⟩,d,e,f⟩
    exact ⟨⟨a,d⟩,⟨b,e⟩,c,f⟩

theorem header (m : Memory) (qs : List Request) (ok : qs.Pairwise Separate)
    (fits : ∀ q ∈ qs, Fits q) (q : Request) (mem : q ∈ qs) :
    DecodedHeap.header (store m qs) q.slot = some q.header :=
  (header_iff _ _).mpr ⟨fits q mem,placed m qs ok q mem⟩

/-- Construction may populate a parent allocation before its children.
Disjoint header writes commute even when the release order is fixed. -/
theorem store_perm (m : Memory) {qs rs : List Request}
    (perm : qs.Perm rs) (ok : qs.Pairwise Separate) : store m qs = store m rs := by
  induction perm generalizing m with
  | nil => rfl
  | cons q _ ih => exact ih (write m q) (List.pairwise_cons.mp ok).2
  | swap a b tail =>
    have sep := (List.pairwise_cons.mp ok).1 a (.head _)
    unfold Separate ReturnBytes.Apart at sep
    have eq : write (write m b) a = write (write m a) b := by
      funext i
      simp only [write,ReportMemory.overlay,width]
      split <;> split <;> first | rfl | omega
    change store (write (write m b) a) tail = store (write (write m a) b) tail
    rw [eq]
  | trans first _ ih jh =>
    have symm {q r : Request} (h : Separate q r) : Separate r q := Or.symm h
    exact (ih m ok).trans (jh m ((first.pairwise_iff symm).mp ok))

/-- Materialize one permission for each nonempty backing allocation.
An empty vector can carry the same dangling pointer as another vector. -/
def alloc : List Request → Owners
  | [] => ⟨fun _ => none⟩
  | q::qs =>
    if q.bytes = 0 then alloc qs else
      ⟨fun p => if p = q.header.pointer then some (.allocation q.bytes q.alignment)
        else (alloc qs).live p⟩

theorem released_mem (qs : List Request) (q : Request) (mem : q ∈ qs)
    (positive : 0 < q.bytes) : q.header.pointer ∈ released qs := by
  induction qs with
  | nil => cases mem
  | cons r rs ih =>
    rcases List.mem_cons.mp mem with rfl|tail
    · simp only [released,Nat.ne_of_gt positive,↓reduceIte]
      exact .head _
    · rw [released]
      split
      · exact ih tail
      · exact .tail _ (ih tail)

theorem alloc_none (qs : List Request) (p : Nat) :
    (alloc qs).live p = none ↔ p ∉ released qs := by
  induction qs with
  | nil => simp [alloc,released]
  | cons q qs ih =>
    rw [alloc,released]
    split
    · exact ih
    · simp only [List.mem_cons]
      by_cases eq : p = q.header.pointer <;> simp [eq,ih]

theorem alloc_live (qs : List Request) (nd : (released qs).Nodup)
    (q : Request) (mem : q ∈ qs) (positive : 0 < q.bytes) :
    (alloc qs).live q.header.pointer = some (.allocation q.bytes q.alignment) := by
  induction qs with
  | nil => cases mem
  | cons r rs ih =>
    rw [released] at nd
    rw [alloc]
    split
    · rename_i empty
      simp only [empty,↓reduceIte] at nd
      rcases List.mem_cons.mp mem with rfl|tail
      · omega
      · exact ih nd tail
    · rename_i nonempty
      simp only [nonempty,↓reduceIte,List.nodup_cons] at nd
      rcases List.mem_cons.mp mem with rfl|tail
      · simp
      · have ne : q.header.pointer ≠ r.header.pointer := by
          intro bad
          exact nd.1 (bad ▸ released_mem rs q tail positive)
        simpa only [ne,↓reduceIte] using ih nd.2 tail

/-- Releasing q removes precisely its live bytes. A later successful
header read therefore certifies both the old header and non-overlap. -/
theorem unmap_header (m : Memory) (q r : Request) :
    DecodedHeap.header (unmap m q.header.pointer q.bytes) r.slot = some r.header ↔
      DecodedHeap.header m r.slot = some r.header ∧ Before q r := by
  rw [header_iff,header_iff]
  constructor
  · rintro ⟨fits,seen⟩
    constructor
    · refine ⟨fits,?_⟩
      intro i b hi
      have present := seen i b hi
      unfold unmap at present
      split at present
      · cases present
      · exact present
    · intro pos
      unfold ReturnBytes.Apart
      apply Classical.byContradiction
      intro overlap
      let p := max r.slot q.header.pointer
      have valid : r.slot ≤ p ∧ p < r.slot+24 ∧
          q.header.pointer ≤ p ∧ p < q.header.pointer+q.bytes := by unfold p; omega
      have index : p-r.slot < (bytes r).length := by rw [width]; omega
      have here := seen _ _ (List.getElem?_eq_getElem index)
      rw [Nat.add_sub_of_le valid.1] at here
      simp only [unmap,valid.2.2] at here
      cases here
  · rintro ⟨⟨fits,seen⟩,order⟩
    refine ⟨fits,?_⟩
    intro i b hi
    have lt := (List.getElem?_eq_some_iff.mp hi).choose
    rw [width] at lt
    unfold unmap
    split
    · have away := order (by omega)
      unfold ReturnBytes.Apart at away
      omega
    · exact seen i b hi

/-- A live grant refers to the full capacity and its original alignment.
The zero-size branch requires neither a grant nor pointer uniqueness. -/
theorem retire_ok (s : State) (qs : List Request)
    (init : ∀ q ∈ qs, DecodedHeap.header s.2 q.slot = some q.header)
    (live : ∀ q ∈ qs, 0 < q.bytes →
      s.1.live q.header.pointer = some (.allocation q.bytes q.alignment))
    (order : qs.Pairwise Before) (nd : (released qs).Nodup) :
    ∃ t, retire s qs = some t := by
  induction qs generalizing s with
  | nil => exact ⟨s,rfl⟩
  | cons q qs ih =>
    obtain ⟨before,rest⟩ := List.pairwise_cons.mp order
    have found := init q (.head _)
    rw [retire,DecodedHeap.step]
    simp only [found,↓reduceIte]
    by_cases empty : q.bytes = 0
    · simp only [empty,↓reduceIte,Option.bind_some]
      simp only [released,empty,↓reduceIte] at nd
      exact ih s (fun a ha => init a (.tail _ ha)) (fun a ha => live a (.tail _ ha)) rest nd
    · have pos := Nat.pos_of_ne_zero empty
      simp only [empty,live q (.head _) pos,↓reduceIte,Option.bind_some]
      simp only [released,empty,↓reduceIte,List.nodup_cons] at nd
      apply ih _ _ _ rest nd.2
      · intro r mem
        exact (unmap_header s.2 q r).mpr ⟨init r (.tail _ mem),before r mem⟩
      · intro r mem size
        have distinct : r.header.pointer ≠ q.header.pointer := by
          intro bad
          exact nd.1 (bad ▸ released_mem qs r mem size)
        exact ((ReportDrop.consumed s.1 q.header.pointer).2 _ distinct).trans
          (live r (.tail _ mem) size)

/-- Every required condition follows from the operational run. In
particular, even a one-byte overlap with a future header prevents success. -/
theorem retire_iff (s : State) (qs : List Request) :
    (∃ t, retire s qs = some t) ↔
      (∀ q ∈ qs, DecodedHeap.header s.2 q.slot = some q.header) ∧
      (∀ q ∈ qs, 0 < q.bytes →
        s.1.live q.header.pointer = some (.allocation q.bytes q.alignment)) ∧
      qs.Pairwise Before ∧ (released qs).Nodup := by
  refine ⟨?_,fun ⟨h,g,o,n⟩ => retire_ok s qs h g o n⟩
  induction qs generalizing s with
  | nil => intro _; simp [released]
  | cons q qs ih =>
    rintro ⟨t,ok⟩
    obtain ⟨u,first,tail⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨seen,action⟩ := DecodedHeap.request s u q first
    obtain ⟨hdr,grants,order,_⟩ := ih u ⟨t,tail⟩
    refine ⟨?_,?_,List.pairwise_cons.mpr ⟨?_,order⟩,(DecodedHeap.unique _ _ _ ok).1⟩
    · intro r mem
      rcases List.mem_cons.mp mem with rfl|later
      · exact seen
      · rcases action with ⟨_,rfl⟩|⟨_,_,rfl⟩
        · exact hdr r later
        · exact ((unmap_header s.2 q r).mp (hdr r later)).1
    · intro r mem size
      rcases List.mem_cons.mp mem with rfl|later
      · rcases action with ⟨zero,_⟩|⟨_,grant,_⟩
        · omega
        · exact grant
      · have grant := grants r later size
        rcases action with ⟨_,rfl⟩|⟨_,_,rfl⟩
        · exact grant
        · simp only [consume] at grant
          split at grant
          · cases grant
          · exact grant
    · intro r mem
      rcases action with ⟨empty,rfl⟩|⟨_,_,rfl⟩
      · intro pos; omega
      · exact ((unmap_header s.2 q r).mp (hdr r mem)).2

theorem retire_byte (s t : State) (qs : List Request) (ok : retire s qs = some t)
    (i : Nat) (off : ∀ q ∈ qs, i < q.header.pointer ∨ q.header.pointer+q.bytes ≤ i) :
    t.2 i = s.2 i := by
  induction qs generalizing s with
  | nil => cases ok; rfl
  | cons q qs ih =>
    obtain ⟨u,first,tail⟩ := Option.bind_eq_some_iff.mp ok
    rw [ih u tail (fun r mem => off r (.tail _ mem))]
    rcases (DecodedHeap.request s u q first).2 with ⟨_,rfl⟩|⟨_,_,rfl⟩
    · rfl
    · have away := off _ (.head _)
      change unmap _ _ _ i = _
      unfold unmap
      split
      · omega
      · rfl

/-- Unlike the unowned-byte rule, this includes other live allocations.
Their bytes can be initialized, partially initialized or absent. -/
theorem retire_frame (s t : State) (qs : List Request) (ok : retire s qs = some t)
    (p n : Nat) (disjoint : ∀ q ∈ qs, 0 < q.bytes →
      ReturnBytes.Apart q.header.pointer q.bytes p n) :
    ∀ i, i < n → t.2 (p+i) = s.2 (p+i) := by
  intro i hi
  apply retire_byte s t qs ok
  intro q mem
  by_cases size : 0 < q.bytes
  · have apart := disjoint q mem size
    unfold ReturnBytes.Apart at apart
    omega
  · omega

theorem released_iff (qs : List Request) (p : Nat) :
    p ∈ released qs ↔ ∃ q ∈ qs, 0 < q.bytes ∧ q.header.pointer = p := by
  refine ⟨?_,?_⟩
  · induction qs with
    | nil => intro mem; cases mem
    | cons q qs ih =>
      intro mem
      have later (h : p ∈ released qs) : ∃ r ∈ q::qs, 0 < r.bytes ∧ r.header.pointer = p := by
        obtain ⟨r,hr,positive,eq⟩ := ih h
        exact ⟨r,.tail _ hr,positive,eq⟩
      rw [released] at mem
      split at mem
      · exact later mem
      · rcases List.mem_cons.mp mem with rfl|rest
        · exact ⟨q,.head _,by omega,rfl⟩
        · exact later rest
  · rintro ⟨q,mem,size,rfl⟩
    exact released_mem qs q mem size

theorem retained (s t : State) (qs : List Request) (ok : retire s qs = some t)
    (p : Nat) (r : ReportDrop.Resource) (owns : s.1.live p = some r)
    (positive : 0 < r.size)
    (disjoint : ∀ q ∈ qs, 0 < q.bytes → ReturnBytes.Apart q.header.pointer q.bytes p r.size) :
    t.1.live p = some r ∧ ∀ i, i < r.size → t.2 (p+i) = s.2 (p+i) := by
  refine ⟨?_,retire_frame s t qs ok p r.size disjoint⟩
  have missed : p ∉ released qs := by
    intro mem
    obtain ⟨q,found,size,eq⟩ := (released_iff qs p).mp mem
    have apart := disjoint q found size
    unfold ReturnBytes.Apart at apart
    omega
  rw [DecodedHeap.remaining _ _ _ ok p,owns]
  simp only [missed,↓reduceIte]

/-- Byte-for-byte description of all the effects of a successful
retirement, including the unused capacity of every released Vec. -/
theorem retire_memory (s t : State) (qs : List Request) (ok : retire s qs = some t)
    (i : Nat) :
    t.2 i = if qs.any (fun q => decide (q.header.pointer ≤ i ∧ i < q.header.pointer+q.bytes))
      then none else s.2 i := by
  split
  · rename_i hit
    obtain ⟨q,mem,inside⟩ := List.any_eq_true.mp hit
    exact DecodedHeap.gone s t qs ok i q mem (of_decide_eq_true inside)
  · rename_i miss
    apply retire_byte s t qs ok
    intro q mem
    have off : ¬ (q.header.pointer ≤ i ∧ i < q.header.pointer+q.bytes) := by
      intro inside
      exact miss (List.any_eq_true.mpr ⟨q,mem,decide_eq_true inside⟩)
    omega

theorem alloc_empty (m : Memory) (qs : List Request) (t : State)
    (ok : retire (alloc qs,m) qs = some t) : ∀ p, t.1.live p = none := by
  intro p
  rw [DecodedHeap.remaining _ _ _ ok p]
  split
  · rfl
  · exact (alloc_none _ _).mpr (by assumption)

/-- Moving a descriptor can change its slot without changing its allocation. -/
def grant (q : Request) := (q.header.pointer,q.bytes,q.alignment)

private theorem grants_eq (qs rs : List Request) (same : qs.map grant = rs.map grant) :
    alloc qs = alloc rs ∧ released qs = released rs := by
  induction qs generalizing rs with
  | nil =>
    cases rs with
    | nil => exact ⟨rfl,rfl⟩
    | cons => cases same
  | cons q qs ih =>
    cases rs with
    | nil => cases same
    | cons r rs =>
      simp only [List.map_cons,List.cons.injEq,grant,Prod.mk.injEq] at same
      obtain ⟨⟨ptr,size,align⟩,rest⟩ := same
      obtain ⟨owners,pointers⟩ := ih rs rest
      simp only [alloc,released,ptr,size,align,owners,pointers,and_self]

theorem alloc_eq (qs rs : List Request) (same : qs.map grant = rs.map grant) :
    alloc qs = alloc rs := (grants_eq qs rs same).1

theorem released_eq (qs rs : List Request) (same : qs.map grant = rs.map grant) :
    released qs = released rs := (grants_eq qs rs same).2

/-- A point outside every requested nonempty range is unowned even
if the supplied list includes dangling zero-capacity descriptors. -/
theorem alloc_unowned (qs : List Request) (i : Nat)
    (off : ∀ q ∈ qs, 0 < q.bytes → i < q.header.pointer ∨ q.header.pointer+q.bytes ≤ i) :
    (alloc qs).unowned i := by
  induction qs with
  | nil => intro p b h; cases h
  | cons q qs ih =>
    have later := ih (fun r mem => off r (.tail _ mem))
    rw [alloc]
    split
    · exact later
    · rename_i nz
      intro p b hit
      simp only at hit
      split at hit
      · rename_i eq
        cases hit
        rw [eq]
        exact off q (.head _) (Nat.pos_of_ne_zero nz)
      · exact later p b hit

/-- The old slots need not be readable after the move. The original
permissions suffice at the new slots and no permission is left over. -/
theorem retire_moved (m : Memory) (qs rs : List Request)
    (same : qs.map grant = rs.map grant)
    (init : ∀ q ∈ rs, DecodedHeap.header m q.slot = some q.header)
    (order : rs.Pairwise Before) (nd : (released qs).Nodup) :
    ∃ t, retire (alloc qs,m) rs = some t ∧ ∀ p, t.1.live p = none := by
  rw [alloc_eq qs rs same]
  rw [released_eq qs rs same] at nd
  obtain ⟨t,ok⟩ := retire_ok (alloc rs,m) rs init (alloc_live rs nd) order nd
  exact ⟨t,ok,alloc_empty m rs t ok⟩

/-- The executable test covers the write and retirement model. Layout
and alignment at traversal time are validated by DecodedHeap.read. -/
def check (qs : List Request) : Bool :=
  decide (qs.Pairwise Separate ∧ (∀ q ∈ qs, Fits q) ∧ qs.Pairwise Before ∧
    (released qs).Nodup)

theorem check_iff (m : Memory) (qs : List Request) :
    check qs = true ↔ qs.Pairwise Separate ∧
      ∃ t, retire (alloc qs,store m qs) qs = some t := by
  rw [check,decide_eq_true_eq]
  constructor
  · rintro ⟨apart,small,order,nd⟩
    exact ⟨apart,retire_ok _ _ (header m qs apart small) (alloc_live qs nd) order nd⟩
  · rintro ⟨apart,success⟩
    obtain ⟨init,_,order,nd⟩ := (retire_iff _ _).mp success
    exact ⟨apart,fun q mem => ((header_iff _ q).mp (init q mem)).1,order,nd⟩

end Fastpq.Security.HeapWrite
