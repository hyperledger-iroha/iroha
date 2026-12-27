import FastpqDecodedHeap
import Fastpq.Security.RuntimeLayout

/-! Match the retained proof vectors at destruction to the serial decode
requests. Norito allocates the rounds slice first. Drop glue visits its
children first. Opening plans are built separately from the sorted indices
and have their own allocation policy. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
namespace Fastpq.Security.DecodedStorage
open ProofArrays
open DecodedHeap (Request)
open Runtime.Vec (capacity)
set_option maxHeartbeats 1200000
set_option maxRecDepth 16384

abbrev Shape := Nat × Nat

def head (d : DeepProof) : List Shape :=
  [(d.friRoots.length,32),(301,32),(301,32),(2,32),(d.rows.length,2416),
   (d.quotients.length,104),(d.rowSiblings.length,32),(d.pairSiblings.length,32)]

def children (rs : List FriRound) : List Shape :=
  rs.flatMap fun r => [(r.groups.length,496),(r.siblings.length,32)]

def destinations (d : DeepProof) : List Shape :=
  head d ++ (children d.rounds ++ [(d.rounds.length,48)]) ++ [(128,32)]

def openings (d : DeepProof) : List Shape :=
  [((positions d).length,8),(d.rowSiblings.length,16)] ++
  d.rounds.map (fun r => (r.groups.length,8)) ++
  d.rounds.flatMap (fun r => [(r.groups.length,8),(r.siblings.length,16)]) ++
  [(1,8),(0,16)]

def descriptor (q : Request) : Shape := (q.header.length,q.stride)
def reserved (x : Shape) := capacity x.1 x.2

/-- A relation to check on the memory supplied to the destructor. Only
the Norito destinations were created by reserve_output. -/
def matchesProof (d : DeepProof) (qs : List Request) : Bool :=
  decide (qs.map descriptor = destinations d ++ openings d ∧
    (qs.take 20).map (fun q => (descriptor q,q.header.capacity)) =
      (destinations d).map (fun x => (x,reserved x)))

theorem counts (d : DeepProof) (ok : preflight d = true) :
    (destinations d).length = 20 ∧ (openings d).length = 19 := by
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq] at ok
  have n := ok.1.1.2.1
  have two (rs : List FriRound) (a b : Nat) :
      (rs.flatMap fun r => [(r.groups.length,a),(r.siblings.length,b)]).length =
        2*rs.length := by
    induction rs <;> simp [*,Nat.mul_add] <;> omega
  simp [destinations,head,children,openings,two,n]

theorem count (d : DeepProof) (qs : List Request) (ok : preflight d = true)
    (match' : matchesProof d qs = true) : qs.length = 39 := by
  have shape := (of_decide_eq_true match').1
  have len := congrArg List.length shape
  rw [List.length_map,List.length_append,(counts d ok).1,(counts d ok).2] at len
  exact len

def stored (v : NoritoScope.Vector) : Shape := (v.widths.length,v.storage)

theorem permutation (d : DeepProof) :
    (destinations d).Perm ((NoritoScope.plan NoritoScope.native64 d).map stored) := by
  have step (rs : List FriRound) :
      (rs.flatMap (NoritoScope.roundPlan NoritoScope.native64)).map stored = children rs := by
    induction rs with
    | nil => rfl
    | cons r rs ih =>
      rw [List.flatMap_cons,List.map_append,ih]
      simp only [children,List.flatMap_cons,NoritoScope.roundPlan,List.map_cons,
        List.map_nil,stored,NoritoScope.vector,List.length_map,NoritoScope.native64]
  have move : (children d.rounds ++ [(d.rounds.length,48)]).Perm
      ([(d.rounds.length,48)] ++ children d.rounds) := List.perm_append_comm
  have perm := move.append_left (head d)
  have perm' := perm.append_right [(128,32)]
  rw [NoritoScope.plan,List.map_append,List.map_append,step]
  simp only [List.map_cons,List.map_nil,stored,NoritoScope.vector,NoritoScope.fixed,
    List.length_replicate,List.length_map,NoritoScope.native64]
  simpa only [destinations,head,List.append_assoc,List.cons_append,List.nil_append] using perm'

def charge (x : Shape × Nat) := capacity x.1.1 16 * 16 + x.2 * x.1.2

/-- Charge each span once at decode and the persistent backing capacity
once at release. The entries for plans are excluded on both sides. -/
theorem budget (d : DeepProof) (qs : List Request) (ok : preflight d = true)
    (matched : matchesProof d qs = true) :
    let n := ((qs.take 20).map (fun q => capacity q.header.length 16 * 16 + q.bytes)).sum
    n = RuntimeLayout.total (Runtime.Vec.requests RuntimeLayout.native d) ∧ n ≤ 664664 := by
  have eq := congrArg (fun l => (List.map charge l).sum) (of_decide_eq_true matched).2
  have same {xs ys : List Nat} (perm : xs.Perm ys) : xs.sum = ys.sum := by
    induction perm with
    | nil => rfl
    | cons _ _ ih => simp only [List.sum_cons,ih]
    | swap => simp only [List.sum_cons,Nat.add_left_comm]
    | trans _ _ ih jh => exact ih.trans jh
  have order := same ((permutation d).map (fun x => charge (x,reserved x)))
  have sum : ((qs.take 20).map (fun q => capacity q.header.length 16 * 16 + q.bytes)).sum =
      RuntimeLayout.total (Runtime.Vec.requests RuntimeLayout.native d) := by
    rw [RuntimeLayout.traces]
    simp only [List.map_map,Function.comp_def] at eq order
    exact eq.trans order
  exact ⟨sum, Nat.le_trans (Nat.le_of_eq sum) (RuntimeLayout.requests_bound d ok)⟩

end Fastpq.Security.DecodedStorage
