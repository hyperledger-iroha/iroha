import FastpqDeployFlowBound

/-! Model the ten vector loads and five paired stores on the caller's
byte-addressed stack. Track the original source of every live vector.
The stores may overlap previously written destinations. -/
namespace Fastpq.Security.DeployPhysicalCopy
open DeployDalekCopy (Move Book allowed)
open DeployFlowStage (lane)
open WideStack (Stack get put)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 240000
set_option maxRecDepth 16000

/-- On entry X8 points at the tag at SP+168. The first point byte is
eight bytes later. Each STP writes two consecutive 16-byte vectors. -/
def perform (base : Nat) (m : Stack) (q : Array Nat) : Move → Stack × Array Nat
  | .fetch r j =>
    (m,q.setIfInBounds r (lane m (base+168+(j+8))))
  | .pair a b j =>
    let d := base+j
    (put (put m d (writeLE 16 (q[a]?.getD 0))) (d+16) (writeLE 16 (q[b]?.getD 0)),q)

structure Image (m : Stack) (base : Nat) (t : Stack) (done : List Nat) : Prop where
  other : ∀ i, i < base ∨ base+160 ≤ i → t i = m i
  placed : ∀ j, j ∈ done → ∀ i, base+j ≤ i → i < base+j+16 → t i = m (i+176)

structure Trace (m : Stack) (base : Nat) (t : Stack) (q : Array Nat) (b : Book) : Prop where
  width : q.size = 32
  image : Image m base t b.done
  source : ∀ r j, b.src r = some j → q[r]?.getD 0 = lane m (base+176+j)

variable {m t : Stack} {base : Nat} {done : List Nat} {q : Array Nat} {b : Book}

theorem copied (t m : Stack) (d n i : Nat) (lo : d ≤ i) (hi : i < d+n) :
    put t d (get m (d+176) n) i = m (i+176) := by
  have index : i-d < (get m (d+176) n).length := by rw [KeyStoreOps.width]; omega
  simp only [put,lo,↓reduceIte,List.getElem?_eq_getElem index,Option.getD_some]
  simp only [WideStack.get,
    List.getElem_map,List.getElem_range,show d+176+(i-d) = i+176 by omega]

theorem Image.add (h : Image m base t done) (j : Nat) (room : j+16 ≤ 160) :
    Image m base (put t (base+j) (writeLE 16 (lane m (base+176+j)))) (j::done) := by
  have pack := (CompactFields.write_little (get m (base+176+j) 16)).1
  rw [KeyStoreOps.width] at pack
  rw [lane,pack,show base+176+j = base+j+176 by omega]
  constructor
  · intro i hi
    rw [WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];omega),h.other i hi]
  intro k hk i lo hi
  by_cases hit : base+j ≤ i ∧ i < base+j+16
  · exact copied t m (base+j) 16 i hit.1 hit.2
  · rcases List.mem_cons.mp hk with eq|prev
    · omega
    rw [WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];omega)]
    exact h.placed k prev i lo hi

theorem Image.finish (h : Image m base t done)
    (all : ∀ i, i < 160 → ∃ k ∈ done, k ≤ i ∧ i < k+16) :
    t = put m base (get m (base+176) 160) := by
  funext i
  by_cases hit : base ≤ i ∧ i < base+160
  · obtain ⟨k,hk,lo,hi⟩ := all (i-base) (by omega)
    rw [h.placed k hk i (by omega) (by omega),copied _ _ _ _ _ hit.1 hit.2]
  rw [h.other i (by omega),WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];omega)]

theorem Trace.start (m : Stack) (base : Nat) (q : Array Nat) (width : q.size = 32) :
    Trace m base m q {} :=
  ⟨width,⟨fun _ _ => rfl,fun _ h => by cases h⟩,fun _ _ h => by cases h⟩

theorem Trace.step (h : Trace m base t q b) (op : Move) (ok : allowed b op = true) :
    let u := perform base t q op
    Trace m base u.1 u.2 (b.next op) := by
  cases op with
  | fetch r j =>
    simp only [allowed,Bool.and_eq_true,decide_eq_true_eq] at ok
    have value : lane t (base+168+(j+8)) = lane m (base+176+j) := by
      rw [show base+168+(j+8) = base+176+j by omega]
      unfold lane
      apply congrArg DecoderRefinement.little
      apply List.map_congr_left
      intro i _
      exact h.image.other _ (by omega)
    simp only [perform,value]
    refine ⟨by rw [Array.size_setIfInBounds,h.width],h.image,?_⟩
    intro i k hk
    simp only [Book.next] at hk
    by_cases hit : i = r
    · subst i
      simp only [↓reduceIte,Option.some.injEq] at hk
      subst k
      have room : r < q.size := by rw [h.width]; exact ok.1
      simp only [Array.getElem?_setIfInBounds_self,room,↓reduceIte,Option.getD_some]
    · simp only [hit,↓reduceIte] at hk
      rw [Array.getElem?_setIfInBounds_ne (Ne.symm hit)]
      exact h.source i k hk
  | pair a c j =>
    simp only [allowed,Bool.and_eq_true,decide_eq_true_eq,beq_iff_eq] at ok
    simp only [perform,h.source _ _ ok.1.2,h.source _ _ ok.2,Nat.add_assoc base j 16]
    exact ⟨h.width,(h.image.add j (by omega)).add (j+16) (by omega),h.source⟩

#print axioms copied
#print axioms Image.add
#print axioms Image.finish
#print axioms Trace.start
#print axioms Trace.step
end Fastpq.Security.DeployPhysicalCopy
