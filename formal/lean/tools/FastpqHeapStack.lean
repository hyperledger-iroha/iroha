import FastpqHeapLifetime
import FastpqPaymentHeap

/-! The rounds parent is one of the stack descriptors visited by the
linked destructor. Its release supplies the missing ownership evidence
for the two child descriptors in each of five heap records. No agreement
between the complete schedule and the constructed list is needed here. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DecodedProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
namespace Fastpq.Security.HeapStack
open ReportDrop (Owners)
open ReturnBytes (Memory)
open DecodedRecipe (Task)
open DecodedHeap (Request)
open HeapPlan (Address Item atField base outer groups siblings)
open HeapBridge (dst)
open BodyArguments (proofSlot entrySP)
open ProofArrays (DeepProof)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

def Clear (h : Owners) :=
  ∀ i, proofSlot ≤ i → i < proofSlot+1096 → h.unowned i

theorem parent_mem (a : Address) (d : DeepProof) :
    atField (base proofSlot) outer ⟨a 8,5,5⟩ ∈ dst a d := by
  have found : ∃ parts, Item.rounds (a 8) parts ∈ HeapBuild.items a d :=
    ⟨_,.tail _ (.tail _ (.tail _ (.tail _ (.tail _ (.tail _ (.tail _ (.tail _ (.head _))))))))⟩
  obtain ⟨parts,mem⟩ := found
  apply List.mem_flatMap.mpr
  exact ⟨.rounds (a 8) parts,mem,List.mem_append_right _ (.head _)⟩

private def belongs (a : Address) : Item → Prop
  | .vector .. => True
  | .rounds p _ => p = a 8

/-- The linked outer offsets determine the stack range. A child is
either the first or the second Vec of one 48-byte FriRound. -/
theorem location (a : Address) (d : DeepProof) (q : Request) (mem : q ∈ dst a d)
    (i : Nat) (inside : PaymentHeap.slotByte q i) :
    (proofSlot ≤ i ∧ i < proofSlot+1096) ∨ (a 8 ≤ i ∧ i < a 8+240) := by
  obtain ⟨x,hx,hq⟩ := List.mem_flatMap.mp mem
  have task : HeapPlan.task x ∈ DecodedRecipe.proof ++ DecodedRecipe.plans := by
    rw [← HeapBuild.program a d]
    exact List.mem_map.mpr ⟨_,hx,rfl⟩
  have endOfField := (of_decide_eq_true
    (List.all_eq_true.mp DecodedRecipe.covered.2.2.2 _ task)).2.1
  have inStack (slot : q.slot = proofSlot+(HeapPlan.task x).field.offset) :
      proofSlot ≤ i ∧ i < proofSlot+1096 := by
    unfold PaymentHeap.slotByte at inside
    omega
  have rel : belongs a x := by
    have all : ∀ y ∈ HeapBuild.items a d, belongs a y := by
      simp [HeapBuild.items,HeapBuild.entries,HeapBuild.plain,HeapBuild.indexVec,
        HeapBuild.pathVec,belongs]
    exact all x hx
  cases x with
  | vector f h =>
    simp only [HeapPlan.fields,List.mem_singleton] at hq
    subst q
    exact .inl (inStack rfl)
  | rounds ptr parts =>
    change ptr = a 8 at rel
    subst ptr
    simp only [HeapPlan.fields,List.mem_append,List.mem_singleton] at hq
    rcases hq with child|rfl
    · obtain ⟨_,row,which⟩ := List.mem_flatten.mp child
      obtain ⟨j,rfl⟩ := List.mem_ofFn.mp row
      simp only [HeapPlan.children,List.mem_cons,List.not_mem_nil,or_false] at which
      right
      rcases which with rfl|rfl <;>
        simp only [PaymentHeap.slotByte,atField,base,groups,siblings] at inside <;> omega
    · exact .inl (inStack rfl)

/-- Recover a task's own descriptor even when its children are visited
first and concatenated into the same result. -/
private theorem visited {m : Memory} {p : Nat} {task : Task} {qs : List Request}
    (ok : DecodedHeap.visit m p task = some qs) :
    ∃ q ∈ qs, DecodedHeap.read m p task.field = some q := by
  obtain ⟨q,read,rest⟩ := Option.bind_eq_some_iff.mp ok
  refine ⟨q,?_,read⟩
  split at rest
  · cases rest; exact .head _
  · obtain ⟨_,_,next⟩ := Option.bind_eq_some_iff.mp rest
    obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp next
    cases done
    exact List.mem_append_right _ (.head _)

theorem gathered {m : Memory} {p : Nat} {tasks : List Task} {qs : List Request}
    (ok : DecodedHeap.gather m p tasks = some qs) (task : Task) (mem : task ∈ tasks) :
    ∃ q ∈ qs, DecodedHeap.read m p task.field = some q := by
  obtain ⟨parts,visits,rfl⟩ := Option.map_eq_some_iff.mp ok
  clear ok
  have one : ∃ part ∈ parts, DecodedHeap.visit m p task = some part := by
    induction tasks generalizing parts with
    | nil => cases mem
    | cons x xs ih =>
      rw [List.mapM_cons] at visits
      obtain ⟨first,head,rest⟩ := Option.bind_eq_some_iff.mp visits
      obtain ⟨tail,more,eq⟩ := Option.bind_eq_some_iff.mp rest
      cases eq
      rcases List.mem_cons.mp mem with rfl|later
      · exact ⟨_,.head _,head⟩
      · obtain ⟨part,hp,got⟩ := ih later tail more
        exact ⟨part,.tail _ hp,got⟩
  obtain ⟨part,hp,ok⟩ := one
  obtain ⟨q,hq,read⟩ := visited ok
  exact ⟨q,List.mem_flatten.mpr ⟨part,hp,hq⟩,read⟩

/-- The parent is recovered by the actual post-binding read. Child
addresses and even their readability are not premises. -/
theorem scheduled_parent {m : Memory} {qs : List Request} {p : Nat}
    (ok : DecodedHeap.schedule m proofSlot = some qs)
    (parent : DecodedHeap.header m (proofSlot+192) = some ⟨p,5,5⟩) :
    atField (base proofSlot) outer ⟨p,5,5⟩ ∈ qs := by
  rw [DecodedHeap.schedule_eq] at ok
  obtain ⟨q,mem,read⟩ := gathered ok ⟨outer,[groups,siblings]⟩ (by decide +kernel)
  obtain ⟨slot,alignment,stride,_,_,hdr,_⟩ := (DecodedHeap.read_iff _ _ _ _).mp read
  change q.slot = proofSlot+192 at slot
  rw [slot,parent] at hdr
  have eq : q = atField (base proofSlot) outer ⟨p,5,5⟩ := by
    cases q
    rw [DecodedHeap.Request.mk.injEq]
    exact ⟨slot,alignment,stride,(Option.some.inj hdr).symm⟩
  exact eq ▸ mem

theorem keep {h m g z a d}
    (derived : SingleHeap.derive h m = some g) (done : DecodedReturn.trace g m = some z)
    (sep : HeapLifetime.Disjoint h) (clear : Clear h) (placed : HeapBridge.Placed a d)
    (parent : DecodedHeap.header m (proofSlot+192) = some ⟨a 8,5,5⟩) :
    ∀ q ∈ HeapBridge.dst a d, ∀ i, PaymentHeap.slotByte q i → z.bindingExit i = m i := by
  have stack (i : Nat) (lo : proofSlot ≤ i) (hi : i < proofSlot+1096) :
      z.bindingExit i = m i :=
    HeapLifetime.unowned derived done (PaymentHeap.above (.inl ⟨lo,hi⟩)) (clear i lo hi)
  have head : DecodedHeap.header z.bindingExit (proofSlot+192) = some ⟨a 8,5,5⟩ := by
    refine (DecodeMoves.header_eq z.bindingExit m _ _ ?_).trans parent
    intro i hi
    exact stack _ (by omega) (by omega)
  have member := scheduled_parent (DecodedReturn.traced done).2.2.2.1 head
  intro q mem i inside
  rcases location a d q mem i inside with ⟨lo,hi⟩|slice
  · exact stack i lo hi
  · have above : entrySP ≤ i := Nat.le_trans placed.1 slice.1
    exact HeapLifetime.released_frame derived done sep (PaymentHeap.above (.inr above))
      _ member slice

end Fastpq.Security.HeapStack
