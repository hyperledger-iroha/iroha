import FastpqHeapGrants
import FastpqLocalRecords

/-! A witness for the joint address and lifetime conditions. The
addresses are offsets in the modeled 64-bit memory. Fixed spacing
covers every preflighted proof, including the spare capacity of the
sibling plans. This construction does not require a particular native
allocator to return these addresses. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::struct MultiproofPlan {
namespace Fastpq.Security.LocalLayout
open LocalRecords (Blocks Fits records locals)
open HeapGrants (Safe Fresh)
open HeapBridge (dst src Placed)
open HeapPlan (Address Valid)
open DecodedHeap (Request)
open ProofArrays (DeepProof preflight positions round)
open BodyArguments (entrySP proofSlot)
set_option maxRecDepth 16384
set_option maxHeartbeats 2200000

/-- Local buffers precede the proof heap. The variable-size prefix
comes last, leaving room for any legal positive isize length. -/
def blocks : Blocks :=
  ⟨0x100000,0x200000,0x300000,0x400000,0x500000,0x40000000⟩

def address (i : Nat) := (i+1)*0x1000000

/-- Slot, allocation index, alignment and stride. -/
private structure Site where
  slot : Nat
  index : Nat
  alignment : Nat
  stride : Nat

private def top (id off a w : Nat) : Site := ⟨proofSlot+off,id,a,w⟩

private def nested (i : Nat) : List Site :=
  [⟨address 8 + i*48,9+2*i,8,496⟩,⟨address 8 + i*48 + 24,10+2*i,1,32⟩]

private def sites : List Site :=
  [top 0 0 1 32,top 1 24 8 32,top 2 48 8 32,top 3 72 8 32,
   top 4 96 8 2416,top 5 120 8 104,top 6 144 1 32,top 7 168 1 32] ++
  (List.range 5).flatMap nested ++
  [top 8 192 8 48,top 19 216 8 32,top 20 304 8 8,top 21 328 8 16,
   top 22 400 8 8,top 23 424 8 8,top 24 448 8 8,top 25 472 8 8,
   top 26 496 8 8,top 27 520 8 8,top 28 544 8 16,top 29 616 8 8,
   top 30 640 8 16,top 31 712 8 8,top 32 736 8 16,top 33 808 8 8,
   top 34 832 8 16,top 35 904 8 8,top 36 928 8 16,top 37 1000 8 8,
   top 38 1024 8 16]

private def cap (s : Site) (n : Nat) :=
  if s.index < 20 then Runtime.Vec.capacity n s.stride
  else if s.stride = 16 then HeapBuild.grow n else n

private def form (s : Site) (n : Nat) : Request :=
  ⟨s.slot,s.alignment,s.stride,HeapBuild.buffer address s.index n (cap s n) s.alignment⟩

private def sizes (d : DeepProof) :=
  ((dst address d).map DecodedStorage.descriptor).map Prod.fst

/-- The site enumeration must reproduce every actual descriptor and
capacity policy, including the five parent records. -/
private theorem reproduce (d : DeepProof) :
    dst address d = List.zipWith form sites (sizes d) := by rfl

private def Site.valid (s : Site) :=
  s.slot%8 = 0 ∧ s.slot+24 ≤ 2^64 ∧
  0 < s.alignment ∧ s.alignment ≤ 8 ∧ 0 < s.stride ∧ s.stride ≤ 2416 ∧
  address s.index % s.alignment = 0 ∧ 0x1000000 ≤ address s.index ∧
  address s.index + 0x1000000 ≤ 0x40000000

private instance (s : Site) : Decidable (Site.valid s) := by unfold Site.valid; infer_instance

private theorem checked :
    (∀ s ∈ sites, s.valid) ∧ sites.Pairwise (fun a b => a.index ≠ b.index) := by
  decide +kernel

private def spaced : List Nat → Bool
  | [] => true
  | p::ps => ps.all (fun q => decide (ReturnBytes.Apart p 24 q 24)) && spaced ps

private theorem spaced_iff (ps : List Nat) :
    spaced ps = true ↔ ps.Pairwise (fun p q => ReturnBytes.Apart p 24 q 24) := by
  induction ps with
  | nil => simp [spaced]
  | cons p ps ih => simp [spaced,List.all_eq_true,ih]

private theorem separated (d : DeepProof) :
    (src address d).Pairwise HeapWrite.Separate := by
  have stat : (sites.map (fun s => HeapBridge.origin s.slot)).Pairwise
      (fun p q => ReturnBytes.Apart p 24 q 24) := by
    apply (spaced_iff _).mp
    decide +kernel
  have same : (src address d).map Request.slot =
      sites.map (fun s => HeapBridge.origin s.slot) := by rfl
  rw [← same] at stat
  exact stat.of_map Request.slot (fun _ _ h => h)

private theorem size_bound (d : DeepProof) (ok : preflight d = true) :
    ∀ n ∈ sizes d, n ≤ 2048 := by
  have match' := (of_decide_eq_true (HeapBuild.matched address (HeapPlan.base proofSlot) d ok)).1
  have lengths : (dst address d).map DecodedStorage.descriptor =
      DecodedStorage.destinations d ++ DecodedStorage.openings d := match'
  have children : ∀ r ∈ d.rounds, r.groups.length ≤ 2048 ∧ r.siblings.length ≤ 2048 := by
    intro r mem
    obtain ⟨i,hi,eq⟩ := List.getElem_of_mem mem
    have five := ok
    simp only [preflight,Bool.and_eq_true,decide_eq_true_eq] at five
    have small : i < 5 := Nat.lt_of_lt_of_eq hi five.1.1.2.1
    have total := (RuntimeLayout.group_counts d ok i small).2
    have lim : FrontierCount.cap (ProofArrays.shape i).1.log2 + 1 ≤ 2048 :=
      (by decide : ∀ k : Fin 5, FrontierCount.cap (ProofArrays.shape k.val).1.log2 + 1 ≤ 2048)
        ⟨i,small⟩
    have here : round d i = r := by simp [round,List.getElem?_eq_getElem hi,eq]
    simp only [ProofArrays.groups,List.length_map,here] at total
    omega
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,List.mem_range] at ok
  obtain ⟨⟨⟨roots,rounds,count,sorted,order,rs,ps⟩,range⟩,_⟩ := ok
  have bound := RuntimeLayout.slots 23 (positions d) sorted (Nat.le_of_eq count) range
  change _ ≤ 1360 at bound
  rw [count] at bound
  have rowsLen : d.rows.length = 77 := by simpa [positions] using count
  have quotLen : d.quotients.length = 77 := by
    simpa only [List.length_map] using (congrArg List.length order).trans count
  rw [sizes,lengths]
  have row : d.rowSiblings.length ≤ 2048 := by omega
  have pair : d.pairSiblings.length ≤ 2048 := by omega
  have group : ∀ r ∈ d.rounds, r.groups.length ≤ 2048 := fun r mem => (children r mem).1
  simp only [DecodedStorage.destinations,DecodedStorage.head,DecodedStorage.children,
    DecodedStorage.openings,List.forall_mem_map,List.forall_mem_cons,List.forall_mem_append,
    List.forall_mem_flatMap]
  simp [roots,rounds,count,rowsLen,quotLen,row,pair]
  exact ⟨children,group,children⟩

private theorem capacity (s : Site) (good : s.valid) (n : Nat) (small : n ≤ 2048) :
    n ≤ cap s n ∧ cap s n ≤ 4096 := by
  unfold cap
  split
  · have stride := good.2.2.2.2.1
    simp only [Runtime.Vec.capacity,Runtime.Vec.minimum,Nat.ne_of_gt stride,↓reduceIte]
    split
    · omega
    · split
      · omega
      · split <;> omega
  · split
    · have size := HeapBuild.growth n
      omega
    · omega

private def Bounded (q : Request) :=
  Valid q ∧ HeapWrite.Fits q ∧
    (0 < q.bytes → 0x1000000 ≤ q.header.pointer ∧ q.header.pointer+q.bytes ≤ 0x40000000)

private theorem extent (s : Site) (good : s.valid) (n : Nat) (small : n ≤ 2048) :
    (form s n).bytes ≤ 0x1000000 := by
  have bound := Nat.mul_le_mul (capacity s good n small).2 good.2.2.2.2.2.1
  exact Nat.le_trans bound (by decide : 4096*2416 ≤ 0x1000000)

private theorem location (s : Site) (n : Nat) (pos : 0 < (form s n).bytes) :
    (form s n).header.pointer = address s.index := by
  simp only [form,HeapBuild.buffer,Request.bytes] at pos ⊢
  split
  · rename_i zero
    rw [zero,Nat.zero_mul] at pos
    omega
  · rfl

private theorem bounded (s : Site) (good : s.valid) (n : Nat) (small : n ≤ 2048) :
    Bounded (form s n) := by
  have room := capacity s good n small
  have width := extent s good n small
  obtain ⟨aligned,slot,a,aMax,stride,_,modulo,lo,hi⟩ := good
  simp only [Bounded,Valid,HeapWrite.Fits,form,HeapBuild.buffer,Request.bytes] at width ⊢
  split
  · rename_i zero
    rw [zero,Nat.zero_mul,Nat.mod_self]
    omega
  · omega

private theorem spaced_pair (s t : Site) (good : s.valid) (valid : t.valid)
    (diff : s.index ≠ t.index) (n m : Nat) (small : n ≤ 2048) (lim : m ≤ 2048) :
    Fresh (form s n) (form t m) := by
  intro a b
  rw [location s n a,location t m b]
  have first := extent s good n small
  have second := extent t valid m lim
  unfold address ReturnBytes.Apart
  omega

private theorem pairwise (ss : List Site) (ns : List Nat)
    (good : ∀ s ∈ ss, s.valid) (diff : ss.Pairwise (fun a b => a.index ≠ b.index))
    (small : ∀ n ∈ ns, n ≤ 2048) :
    (∀ q ∈ List.zipWith form ss ns, Bounded q) ∧ (List.zipWith form ss ns).Pairwise Fresh := by
  induction ss generalizing ns with
  | nil => simp
  | cons s ss ih =>
    cases ns with
    | nil => simp
    | cons n ns =>
      have rest := ih ns (fun t mem => good t (.tail _ mem)) (List.pairwise_cons.mp diff).2
        (fun m mem => small m (.tail _ mem))
      rw [List.zipWith_cons_cons,List.forall_mem_cons,List.pairwise_cons]
      refine ⟨⟨bounded s (good _ (.head _)) n (small _ (.head _)),rest.1⟩,?_,rest.2⟩
      intro q mem
      obtain ⟨i,hi,rfl⟩ := List.getElem_of_mem mem
      rw [List.getElem_zipWith]
      exact spaced_pair s _ (good _ (.head _)) (good _ (.tail _ (List.getElem_mem _)))
        ((List.pairwise_cons.mp diff).1 _ (List.getElem_mem _)) n _ (small _ (.head _))
        (small _ (.tail _ (List.getElem_mem _)))

private theorem local_fit {n : Nat} (size : 0 < n ∧ n < 2^63) : Fits blocks n := by
  refine ⟨?_,?_,?_,?_,?_,?_,size⟩ <;> simp [LocalRecords.resident,blocks,entrySP] <;> omega

private theorem local_safe (n : Nat) : Safe (locals blocks n) := by
  simp [Safe,locals,blocks,entrySP,Fresh,ReturnBytes.Apart,Request.bytes]

private theorem local_range (n : Nat) (q : Request) (mem : q ∈ locals blocks n) :
    q.header.pointer + q.bytes ≤ 0x1000000 ∨ 0x40000000 ≤ q.header.pointer := by
  simp only [locals,List.mem_cons,List.not_mem_nil,or_false] at mem
  rcases mem with rfl|rfl|rfl|rfl|rfl|rfl <;> simp [blocks,Request.bytes]

private theorem assemble {qs : List Request} (n : Nat) (bounds : ∀ q ∈ qs, Bounded q)
    (fresh : qs.Pairwise Fresh) : Safe (records blocks n qs) := by
  have low := local_safe n
  refine ⟨?_,List.pairwise_append.mpr ⟨low.2,fresh,?_⟩⟩
  · intro q mem pos
    rcases List.mem_append.mp mem with a|b
    · exact low.1 q a pos
    · exact Nat.le_trans (by decide : entrySP ≤ 0x1000000) ((bounds q b).2.2 pos).1
  · intro q hq r hr _ positive
    have loc := local_range n q hq
    have inside := (bounds r hr).2.2 positive
    unfold ReturnBytes.Apart
    omega

/-- A concrete simultaneous layout for every preflighted proof. -/
theorem layout {d n} (valid : preflight d = true) (size : 0 < n ∧ n < 2^63) :
    Fits blocks n ∧ Safe (records blocks n (dst address d)) ∧ Placed address d := by
  have prop := pairwise sites (sizes d) checked.1 checked.2 (size_bound d valid)
  rw [← reproduce] at prop
  exact ⟨local_fit size,assemble n prop.1 prop.2,by decide,separated d,
    fun q mem => ⟨(prop.1 q mem).1,(prop.1 q mem).2.1⟩⟩

end Fastpq.Security.LocalLayout
