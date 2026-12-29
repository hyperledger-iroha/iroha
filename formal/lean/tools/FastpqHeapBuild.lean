import FastpqHeapPlan

/-! Retained vectors for a successful serial q77 decode. The address
function supplies the backing pointers returned by the allocator. Its
indices name fields, not the order of transient allocation calls. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn reserved<T>(
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
namespace Fastpq.Security.HeapBuild
open HeapPlan ProofArrays
open DecodedHeap (Header)
open Runtime.Vec (capacity)
set_option maxRecDepth 8192
set_option maxHeartbeats 1400000

/-- Each missing sibling calls try_reserve(1) before push. Specialize
RawVec::grow_amortized to a nonempty request of stride 16. -/
def grow : Nat → Nat
  | 0 => 0
  | n+1 =>
    let c := grow n
    if n < c then c else max 4 (max (2*c) (n+1))

theorem growth (n : Nat) : n ≤ grow n ∧ grow n ≤ max 4 (2*n) := by
  induction n with
  | zero => decide
  | succ n ih =>
    simp only [grow]
    split <;> omega

theorem push (n : Nat) :
    grow (n+1) = if n = grow n then max 4 (2*n) else grow n := by
  have bound := growth n
  rw [grow]
  split <;> split <;> omega

def buffer (a : Address) (id len cap align : Nat) : Header :=
  ⟨if cap = 0 then align else a id,len,cap⟩

def typed (a : Address) (id align stride len : Nat) :=
  buffer a id len (capacity len stride) align

def plain (a : Address) (id off align stride len : Nat) : Item :=
  .vector ⟨off,align,stride⟩ (typed a id align stride len)

def indexVec (a : Address) (id off len : Nat) : Item :=
  .vector ⟨off,8,8⟩ (buffer a id len len 8)

def pathVec (a : Address) (id off len : Nat) : Item :=
  .vector ⟨off,8,16⟩ (buffer a id len (grow len) 8)

def entries (a : Address) (d : DeepProof) (initial : Nat)
    (nums : Fin 5 → Nat × Nat) : List Item :=
  [plain a 0 0 1 32 d.friRoots.length, plain a 1 24 8 32 301,
   plain a 2 48 8 32 301, plain a 3 72 8 32 2,
   plain a 4 96 8 2416 d.rows.length, plain a 5 120 8 104 d.quotients.length,
   plain a 6 144 1 32 d.rowSiblings.length, plain a 7 168 1 32 d.pairSiblings.length,
   .rounds (a 8) (fun i =>
     (typed a (9+2*i.val) 8 496 (round d i.val).groups.length,
      typed a (10+2*i.val) 1 32 (round d i.val).siblings.length)),
   plain a 19 216 8 32 128,
   indexVec a 20 304 (positions d).length, pathVec a 21 328 initial,
   indexVec a 22 400 (nums 0).1, indexVec a 23 424 (nums 1).1,
   indexVec a 24 448 (nums 2).1, indexVec a 25 472 (nums 3).1,
   indexVec a 26 496 (nums 4).1,
   indexVec a 27 520 (nums 0).1, pathVec a 28 544 (nums 0).2,
   indexVec a 29 616 (nums 1).1, pathVec a 30 640 (nums 1).2,
   indexVec a 31 712 (nums 2).1, pathVec a 32 736 (nums 2).2,
   indexVec a 33 808 (nums 3).1, pathVec a 34 832 (nums 3).2,
   indexVec a 35 904 (nums 4).1, pathVec a 36 928 (nums 4).2,
   indexVec a 37 1000 1, pathVec a 38 1024 0]

def dimensions (d : DeepProof) (i : Fin 5) :=
  let xs := expected d i.val
  (xs.length,(layout (shape i.val).1.log2 0 xs).length)

def items (a : Address) (d : DeepProof) :=
  entries a d (layout 23 0 (positions d)).length (dimensions d)

theorem program (a : Address) (d : DeepProof) :
    (items a d).map task = DecodedRecipe.proof ++ DecodedRecipe.plans := by rfl

theorem dimensions_eq (d : DeepProof) (ok : preflight d = true) :
    dimensions d = fun i => ((round d i.val).groups.length,(round d i.val).siblings.length) := by
  simp only [preflight,Bool.and_eq_true,List.all_eq_true,List.mem_range] at ok
  funext i
  have check := ok.2 i.val i.isLt
  simp only [checkRound,Bool.and_eq_true,decide_eq_true_eq] at check
  simp only [dimensions,← check.1.1,← check.1.2]
  simp only [ProofArrays.groups,List.length_map]

private theorem five {α : Type} (xs : List α) (len : xs.length = 5) :
    ∃ a b c d e, xs = [a,b,c,d,e] := by
  rcases xs with _|⟨a,_|⟨b,_|⟨c,_|⟨d,_|⟨e,_|⟨_,_⟩⟩⟩⟩⟩⟩ <;> simp_all

theorem matched (a addr : Address) (d : DeepProof) (ok : preflight d = true) :
    DecodedStorage.matchesProof d (requests addr (items a d)) = true := by
  rw [items,dimensions_eq d ok]
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq] at ok
  obtain ⟨⟨⟨_,rounds,_,_,_,initial,_⟩,_⟩,_⟩ := ok
  rw [← initial]
  have split : d.rounds = [round d 0,round d 1,round d 2,round d 3,round d 4] := by
    unfold round
    obtain ⟨r,s,t,u,v,h⟩ := five d.rounds rounds
    rw [h]
    rfl
  unfold DecodedStorage.matchesProof
  apply decide_eq_true
  unfold DecodedStorage.destinations DecodedStorage.openings
  rw [split]
  constructor <;> rfl

end Fastpq.Security.HeapBuild
