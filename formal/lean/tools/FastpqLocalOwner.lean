import FastpqHeapGrants
import FastpqLocalRecords

/-! The verifier starts with four local buffers, the prefix Arc, its
boxed byte slice and the retained proof vectors in one ownership table.
Each consume removes the head of the remaining list. During the local
drops the Arc grant is restricted to its strong counter. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/compact_sha3.rs::struct AbsorbedPrefix {
namespace Fastpq.Security.LocalOwner
open LocalRecords (Blocks Fits records)
open HeapGrants (Safe)
open HeapWrite (alloc)
open DecodedHeap (Request)
open SingleHeap (restrictAt)
open ReportDrop (Owners consume)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

def start (h : Owners) (x : Blocks) := restrictAt h x.arc .strongCounter

def freed (h : Owners) (x : Blocks) :=
  consume (consume (consume (consume (start h x) x.pairs) x.selectors) x.queries) x.alphas

def last (h : Owners) (x : Blocks) := consume (freed h x) x.arc

def grants (h : Owners) (x : Blocks) (n : Nat) : DecodedReturn.Grants :=
  ⟨start h x,restrictAt (last h x) x.arc SingleHeap.arc,SingleHeap.next (last h x) x.encoded n⟩

structure Live (h : Owners) (x : Blocks) (n : Nat) (qs : List Request) : Prop where
  first : (start h x).live x.pairs = some (.allocation (301*64) 8)
  second : (consume (start h x) x.pairs).live x.selectors = some (.allocation (512*8) 8)
  third : (consume (consume (start h x) x.pairs) x.selectors).live x.queries =
    some (.allocation (77*4) 4)
  fourth : (consume (consume (consume (start h x) x.pairs) x.selectors) x.queries).live x.alphas =
    some (.allocation (923*32) 8)
  counter : (freed h x).live x.arc = some .strongCounter
  original : h.live x.arc = some SingleHeap.arc
  payload : (last h x).live x.encoded = some (.allocation n 1)
  pairSep : ReturnBytes.Apart x.pairs (301*64) x.arc 448
  selectorSep : ReturnBytes.Apart x.selectors (512*8) x.arc 448
  querySep : ReturnBytes.Apart x.queries (77*4) x.arc 448
  alphaSep : ReturnBytes.Apart x.alphas (923*32) x.arc 448
  survive : ∀ q ∈ qs, 0 < q.bytes →
    (grants h x n).proof.live q.header.pointer = some (.allocation q.bytes q.alignment)
  boxSep : ReturnBytes.Apart x.arc 448 x.encoded n
  exactProof : (grants h x n).proof = alloc qs

private def shared (x : Blocks) : Request := ⟨ReturnCleanup.arcSlot,8,1,⟨x.arc,448,448⟩⟩
private def box (x : Blocks) (n : Nat) : Request := ⟨x.arc+16,1,1,⟨x.encoded,n,n⟩⟩

private theorem pop {q : Request} {qs : List Request} (ok : Safe (q::qs))
    (pos : 0 < q.bytes) : consume (alloc (q::qs)) q.header.pointer = alloc qs := by
  have back : Safe (qs ++ [q]) := ok.perm (List.perm_append_comm (l₁ := [q]) (l₂ := qs))
  have gone := back.unused q (.head _) pos
  simp only [consume,alloc,Nat.ne_of_gt pos,↓reduceIte]
  change Owners.mk _ = Owners.mk (alloc qs).live
  rw [Owners.mk.injEq]
  funext i
  by_cases same : i = q.header.pointer
  · simp only [same,gone,↓reduceIte]
  · simp only [same,↓reduceIte]

private theorem drop_buffer {q : Request} {qs : List Request} {x : Blocks}
    (ok : Safe (q::qs)) (pos : 0 < q.bytes) (arc : shared x ∈ qs) :
    (start (alloc (q::qs)) x).live q.header.pointer = some (.allocation q.bytes q.alignment) ∧
    consume (start (alloc (q::qs)) x) q.header.pointer = start (alloc qs) x ∧
    ReturnBytes.Apart q.header.pointer q.bytes x.arc 448 := by
  have sep := (List.pairwise_cons.mp ok.2).1 _ arc
  have size : 0 < (shared x).bytes := by change 0 < 448; decide
  have ne : q.header.pointer ≠ x.arc := sep.ne pos size
  refine ⟨?_,?_,sep pos size⟩
  · simp only [start,restrictAt,ne,↓reduceIte,ok.live q (.head _) pos]
  · rw [← pop ok pos]
    simp only [start,consume,restrictAt,Owners.mk.injEq]
    funext i
    by_cases same : i = q.header.pointer
    · simp only [same,ne,↓reduceIte]
    · simp only [same,↓reduceIte]

private theorem drop_counter {x : Blocks} {qs : List Request} (ok : Safe (shared x::qs)) :
    consume (start (alloc (shared x::qs)) x) x.arc = alloc qs := by
  have size : 0 < (shared x).bytes := by change 0 < 448; decide
  rw [← pop ok size]
  simp only [start,consume,restrictAt,Owners.mk.injEq,shared]
  funext i
  by_cases same : i = x.arc <;> simp only [same,↓reduceIte]

theorem live {x n qs} (fit : Fits x n) (ok : Safe (records x n qs)) :
    Live (alloc (records x n qs)) x n qs := by
  let all := records x n qs
  have resident : shared x ∈ all := .tail _ (.tail _ (.tail _ (.tail _ (.head _))))
  have source : (alloc all).live x.arc = some SingleHeap.arc := by
    rw [show SingleHeap.arc = .allocation 448 8 from rfl]
    exact ok.live _ resident (show 0 < 448 by decide)
  obtain ⟨one,step₁,pairSep⟩ := drop_buffer (x := x) ok
    (show 0 < 301*64 by decide) (.tail _ (.tail _ (.tail _ (.head _))))
  obtain ⟨two,step₂,selectorSep⟩ := drop_buffer (x := x) ok.tail
    (show 0 < 512*8 by decide) (.tail _ (.tail _ (.head _)))
  obtain ⟨three,step₃,querySep⟩ := drop_buffer (x := x) ok.tail.tail
    (show 0 < 77*4 by decide) (.tail _ (.head _))
  obtain ⟨four,step₄,alphaSep⟩ := drop_buffer (x := x) ok.tail.tail.tail
    (show 0 < 923*32 by decide) (.head _)
  have arc : Safe (shared x::box x n::qs) := ok.tail.tail.tail.tail
  have boxedEq : (box x n).bytes = n := Nat.mul_one n
  have boxed : 0 < (box x n).bytes := by rw [boxedEq]; exact fit.size.1
  have sep : ReturnBytes.Apart x.arc 448 x.encoded n := by
    have apart := (List.pairwise_cons.mp arc.2).1 _ (.head _) (show 0 < 448 by decide) boxed
    rw [boxedEq] at apart
    exact apart
  have cleared : freed (alloc all) x = start (alloc (shared x::box x n::qs)) x := by
    exact (congrArg (fun u => consume (consume (consume u x.selectors) x.queries) x.alphas)
      step₁).trans ((congrArg (fun u => consume (consume u x.queries) x.alphas) step₂).trans
        ((congrArg (fun u => consume u x.alphas) step₃).trans step₄))
  have after : last (alloc all) x = alloc (box x n::qs) := by
    rw [last,cleared,drop_counter arc]
  have exactProof : (grants (alloc all) x n).proof = alloc qs := by
    simp only [grants,after,SingleHeap.next,Nat.ne_of_gt fit.size.1,↓reduceIte]
    exact pop arc.tail boxed
  refine ⟨one,?_,?_,?_,?_,source,?_,pairSep,selectorSep,querySep,alphaSep,?_,sep,exactProof⟩
  · exact (congrArg (fun u => u.live x.selectors) step₁).trans two
  · exact (congrArg (fun u => (consume u x.selectors).live x.queries) step₁).trans
      ((congrArg (fun u => u.live x.queries) step₂).trans three)
  · exact (congrArg (fun u => (consume (consume u x.selectors) x.queries).live x.alphas)
      step₁).trans ((congrArg (fun u => (consume u x.queries).live x.alphas) step₂).trans
        ((congrArg (fun u => u.live x.alphas) step₃).trans four))
  · rw [cleared]
    simp only [start,restrictAt,↓reduceIte]
  · rw [after]
    have given := arc.tail.live _ (.head _) boxed
    rw [boxedEq] at given
    exact given
  · rw [exactProof]
    exact arc.tail.tail.live

end Fastpq.Security.LocalOwner
