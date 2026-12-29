import Fastpq.Security.ChildStorage

/-! Physical Vec backing requests of the serial q77 decoder on the
measured aarch64-apple-darwin Rust 1.99.1 target. Rust's chosen field offsets, Vec
descriptor and enum payload offset are target data. The checks below
derive strides from those offsets and the inline field types. They do
not prescribe a field order for other Rust builds.

The sum covers both span and destination requests, including spare
capacity. It is a cumulative byte total, independent of drop timing.
It excludes allocator overhead and any storage outside those vectors. -/

-- Rust: crates/norito/src/core.rs::pub struct SequenceSpan {
-- Rust: crates/norito/src/core.rs::fn plan(&self)
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<
-- Rust: crates/norito/src/core/collection.rs::impl<T> DecodeCollection<T> for Vec<T>
-- Rust: crates/iroha_data_model/src/fastpq/commitment.rs::pub struct FastpqCommitmentV1(
-- Rust: crates/fastpq_prover/src/field.rs::pub struct GoldilocksFp4V1 {
-- Rust: crates/fastpq_prover/src/gadgets/compact_blake2b_air.rs::pub const COLUMN_COUNT:
-- Rust: crates/fastpq_prover/src/gadgets/compact_smt_air.rs::pub const COLUMN_COUNT:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::pub(super) const PUBLIC_COLUMN_COUNT:
-- Rust: crates/fastpq_prover/src/backend/compact_public_columns.rs::pub(super) const COMMITTED_COLUMN_COUNT:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_proof/row_values.rs::struct RowValues(
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::enum FriValues {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct OodAnswers {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct RowOpening {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct QuotientMaskOpening {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriGroup {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn maximum_siblings(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn maximum_frame_bytes()
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(

namespace Fastpq.Security.RuntimeLayout
open Fastpq.Security.Runtime Fastpq.Security.Runtime.Vec ProofArrays
noncomputable section
set_option maxHeartbeats 1500000
set_option maxRecDepth 4096

structure Shape where
  size : Nat
  align : Nat
  deriving DecidableEq

def word : Shape := ⟨8,8⟩
def index : Shape := ⟨4,4⟩
def array (s : Shape) (n : Nat) : Shape := ⟨s.size*n,s.align⟩
def digest := array ⟨1,1⟩ 32
def fp := array word 4
def descriptor := array word 3
def columns := 310 + 4*8 - 41
def rowValues := array word columns

abbrev Fields := List (Nat × Shape)

/-- Occupied extent, rounded to an eight-byte boundary. -/
def record (xs : Fields) : Shape :=
  let stop := xs.foldl (fun n f => max n (f.1 + f.2.size)) 0
  ⟨((stop+7)/8)*8,8⟩

def valid (xs : Fields) : Bool :=
  xs.all (fun f => decide (f.2.align ∣ (record xs).align ∧ f.2.align ∣ f.1 ∧
    f.1 + f.2.size ≤ (record xs).size)) &&
    decide (xs.Pairwise (fun x y => x.1 + x.2.size ≤ y.1))

def spans : Fields := [(0,word),(8,word)]
def rows : Fields := [(0,rowValues),(2408,index)]
def pairs : Fields := [(0,fp),(32,fp),(64,fp),(96,index)]
def rounds : Fields := [(0,descriptor),(24,descriptor)]
def answers : Fields := [(0,descriptor),(24,descriptor),(48,descriptor)]
def fiber (n : Nat) : Fields := [(8,array fp n)]
def groupsLayout : Fields := [(0,record (fiber 15)),(488,index)]
def proof : Fields :=
  [(0,descriptor),(24,record answers),(96,descriptor),(120,descriptor),(144,descriptor),
   (168,descriptor),(192,descriptor),(216,descriptor),(240,digest),(272,digest)]

theorem geometry :
    [spans,rows,pairs,rounds,answers,fiber 3,fiber 7,fiber 15,groupsLayout,proof].all valid = true ∧
    (record proof) = ⟨304,8⟩ ∧ (record (fiber 15)) = ⟨488,8⟩ ∧
    (∀ n ∈ [3,7,15], 8 + (array fp n).size ≤ (record (fiber 15)).size) := by
  simp
  decide +kernel

def native : NoritoScope.Layout :=
  ⟨(record spans).size,digest.size,fp.size,(record rows).size,
    (record pairs).size,(record rounds).size,(record groupsLayout).size⟩

theorem native_eq : native = NoritoScope.native64 := by rfl

/-- At a level with q parents, 2q child positions come from the current
frontier and the missing siblings together. -/
theorem level (xs : List Nat) (l : Nat) :
    xs.length + (missing l (MerkleExecution.jobs xs)).length =
      2 * (FrontierCount.parents xs).length := by
  fun_induction MerkleExecution.jobs xs with
  | case1 => rfl
  | case2 i => rfl
  | case3 i j xs paired ih =>
    simp [missing,FrontierCount.parents,paired] at ih ⊢
    omega
  | case4 i j xs alone ih =>
    simp [missing,FrontierCount.parents,alone] at ih ⊢
    omega

/-- Summing the level equality telescopes. The final frontier contains
at most the root. Empty frontiers need no special allocation rule. -/
theorem frontier (h l : Nat) (xs : List Nat) (ord : xs.Pairwise (· < ·))
    (inside : ∀ i ∈ xs, i < 2^h) :
    xs.length + (layout h l xs).length ≤ FrontierCount.hashes h xs + 1 := by
  induction h generalizing xs l with
  | zero =>
    rw [layout,FrontierCount.hashes]
    cases xs with
    | nil => decide
    | cons x xs =>
      cases xs with
      | nil => simp
      | cons y ys =>
        have xy := (List.pairwise_cons.mp ord).1 y (.head _)
        have lim := inside y (.tail _ (.head _))
        omega
  | succ h ih =>
    obtain ⟨_,sorted,origin⟩ := FrontierCount.scan xs ord
    have next := ih (l+1) _ sorted fun k hk => by
      obtain ⟨i,hi,rfl⟩ := origin k hk
      have := inside i hi
      rw [Nat.pow_succ] at this
      omega
    rw [layout,List.length_append,(MerkleExecution.scan xs).1,FrontierCount.hashes]
    have := level xs l
    omega

theorem slots (h : Nat) (xs : List Nat) (ord : xs.Pairwise (· < ·)) (count : xs.length ≤ 77)
    (inside : ∀ i ∈ xs, i < 2^h) :
    xs.length + (layout h 0 xs).length ≤ FrontierCount.cap h + 1 :=
  Nat.le_trans (frontier h 0 xs ord inside)
    (Nat.add_le_add_right (FrontierCount.parent_bound h xs ord count inside) 1)

def backing (n w : Nat) := capacity n 16 * 16 + capacity n w * w

def amount (v : NoritoScope.Vector) := backing v.widths.length v.storage

def requested (vs : List NoritoScope.Vector) := (vs.map amount).sum

def request : Action → Nat
  | .check _ => 0
  | .storage n w => capacity n w * w

def total (ops : List Action) := (ops.map request).sum

theorem vector_amount (v : NoritoScope.Vector) : total (vector 16 v) = amount v := by
  have zero (ws : List Nat) :
      ((ws.map (fun w => Action.check (NoritoScope.reserve w))).map request).sum = 0 := by
    induction ws <;> simp only [*,List.map_cons,List.map_nil,List.sum_cons,List.sum_nil,
      request,Nat.zero_add]
  simp only [total,vector,List.map_append,List.sum_append,zero,List.map_cons,List.map_nil,
    List.sum_cons,List.sum_nil,request,Nat.zero_add,Nat.add_zero,amount,backing]

theorem traces (d : DeepProof) :
    total (requests native d) = requested (NoritoScope.plan NoritoScope.native64 d) := by
  have blocks (vs : List NoritoScope.Vector) :
      total (vs.flatMap (vector 16)) = requested vs := by
    induction vs with
    | nil => rfl
    | cons v vs ih =>
      rw [List.flatMap_cons,total,List.map_append,List.sum_append,← total,← total,ih,vector_amount]
      rfl
  rw [native_eq,requests,total,List.map_cons,List.sum_cons,request,Nat.zero_add]
  exact blocks _

theorem backing_digest (n : Nat) : backing n 32 ≤ 48 * max 4 n := by
  by_cases eq : n = 0 <;> simp [backing,capacity,minimum,eq] <;> omega

theorem backing_group (n : Nat) : backing n 496 ≤ 512 * max 4 n := by
  by_cases eq : n = 0 <;> simp [backing,capacity,minimum,eq] <;> omega

theorem group_counts (d : DeepProof) (ok : preflight d = true) (i : Nat) (hi : i < 5) :
    (groups d i).length ≤ 77 ∧
    (groups d i).length + (round d i).siblings.length ≤ FrontierCount.cap (shape i).1.log2 + 1 := by
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,List.mem_range] at ok
  obtain ⟨⟨⟨_,_,count,_,_,_,_⟩,_⟩,fri⟩ := ok
  have small (j : Nat) (hj : j < 5) : (incoming d j).length ≤ 77 := by
    induction j with
    | zero => exact Nat.le_of_eq count
    | succ j ih =>
      have h := fri j (by omega)
      simp only [checkRound,Bool.and_eq_true,decide_eq_true_eq] at h
      rw [incoming,h.1.1,expected]
      have pos : 0 < (shape j).1 := (by decide : ∀ k : Fin 5, 0 < (shape k.val).1) ⟨j,by omega⟩
      apply Nat.le_trans (FrontierCount.group_geometry _ _ pos).1
      rw [List.length_map]
      exact ih (by omega)
  have h := fri i hi
  simp only [checkRound,Bool.and_eq_true,decide_eq_true_eq] at h
  have pos : 0 < (shape i).1 := (by decide : ∀ k : Fin 5, 0 < (shape k.val).1) ⟨i,hi⟩
  have pow : (shape i).1 = 2^(shape i).1.log2 :=
    (by decide : ∀ k : Fin 5, (shape k.val).1 = 2^(shape k.val).1.log2) ⟨i,hi⟩
  have geo := FrontierCount.group_geometry ((incoming d i).map (fun j => (j,()))) _ pos
  rw [h.1.2,h.1.1,expected]
  have lim := geo.1
  rw [List.length_map] at lim
  have count' := Nat.le_trans lim (small i hi)
  exact ⟨count',slots _ _ geo.2.1 count' (fun j hj => Nat.lt_of_lt_of_eq (geo.2.2 j hj) pow)⟩

def roundCost (r : FriRound) := backing r.groups.length 496 + backing r.siblings.length 32

theorem round_bound (d : DeepProof) (ok : preflight d = true) (i : Nat) (hi : i < 5) :
    roundCost (round d i) ≤ 512*77 + 48*(FrontierCount.cap (shape i).1.log2 + 1 - 77) := by
  have lower : 81 ≤ FrontierCount.cap (shape i).1.log2 + 1 :=
    (by decide : ∀ k : Fin 5, 81 ≤ FrontierCount.cap (shape k.val).1.log2 + 1) ⟨i,hi⟩
  obtain ⟨cnt,sum⟩ := group_counts d ok i hi
  simp only [groups,List.length_map] at cnt sum
  have a := backing_group (round d i).groups.length
  have b := backing_digest (round d i).siblings.length
  unfold roundCost
  omega

theorem rounds_bound (d : DeepProof) (ok : preflight d = true) :
    (d.rounds.map roundCost).sum ≤ 5*77*512 + (975+667+436+205+51)*48 := by
  have h := ok
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq] at h
  have len := h.1.1.2.1
  have order : d.rounds = [round d 0,round d 1,round d 2,round d 3,round d 4] := by
    unfold round
    generalize d.rounds = rs at len ⊢
    revert len rs
    rintro (_|⟨a,_|⟨b,_|⟨c,_|⟨e,_|⟨f,_|⟨g,tail⟩⟩⟩⟩⟩⟩) <;> simp
  have c0 : roundCost (round d 0) ≤ 512*77 + 48*975 := round_bound d ok 0 (by decide)
  have c1 : roundCost (round d 1) ≤ 512*77 + 48*667 := round_bound d ok 1 (by decide)
  have c2 : roundCost (round d 2) ≤ 512*77 + 48*436 := round_bound d ok 2 (by decide)
  have c3 : roundCost (round d 3) ≤ 512*77 + 48*205 := round_bound d ok 3 (by decide)
  have c4 : roundCost (round d 4) ≤ 512*77 + 48*51 := round_bound d ok 4 (by decide)
  rw [order]
  simp only [List.map_cons,List.map_nil,List.sum_cons,List.sum_nil]
  omega

theorem requested_append (a b : List NoritoScope.Vector) :
    requested (a ++ b) = requested a + requested b := by
  rw [requested,List.map_append,List.sum_append]
  rfl

theorem by_round (xs : List FriRound) :
    requested (xs.flatMap (NoritoScope.roundPlan NoritoScope.native64)) = (xs.map roundCost).sum := by
  induction xs with
  | nil => rfl
  | cons r rs ih =>
    rw [List.flatMap_cons,requested_append,ih,List.map_cons,List.sum_cons]
    simp only [NoritoScope.roundPlan,requested,List.map_cons,List.map_nil,List.sum_cons,
      List.sum_nil,Nat.add_zero,amount,NoritoScope.vector,List.length_map,NoritoScope.native64,
      roundCost]

/-- No successful allocation assumptions are required. Even if every
site is reached, the two Vec requests at each site together stay under
this combined limit. -/
theorem requests_bound (d : DeepProof) (ok : preflight d = true) :
    total (requests native d) ≤ 664664 := by
  have friCost := rounds_bound d ok
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,List.mem_range] at ok
  obtain ⟨⟨⟨roots,rounds,count,sorted,order,rs,ps⟩,range⟩,_⟩ := ok
  have bound := slots 23 (positions d) sorted (Nat.le_of_eq count) range
  change _ ≤ 1360 at bound
  rw [count] at bound
  have b1 := backing_digest d.rowSiblings.length
  have b2 := backing_digest d.pairSiblings.length
  have first : backing d.rowSiblings.length 32 ≤ 1283*48 := by omega
  have second : backing d.pairSiblings.length 32 ≤ 1283*48 := by omega
  have rowsLen : d.rows.length = 77 := by simpa [positions] using count
  have quotLen : d.quotients.length = 77 := by
    simpa only [List.length_map] using (congrArg List.length order).trans count
  rw [traces,NoritoScope.plan,requested_append,requested_append,by_round]
  simp only [requested,List.map_cons,List.map_nil,List.sum_cons,List.sum_nil,amount,
    NoritoScope.vector,NoritoScope.fixed,NoritoScope.native64,List.length_map,List.length_replicate,
    roots,rounds,rowsLen,quotLen]
  have d6 : backing 6 32 = 288 := rfl
  have d301 : backing 301 32 = 14448 := rfl
  have d2 : backing 2 32 = 192 := rfl
  have d128 : backing 128 32 = 6144 := rfl
  have d5 : backing 5 48 = 320 := rfl
  have d77 : backing 77 2416 = 187264 := rfl
  have p77 : backing 77 104 = 9240 := rfl
  omega

/-- The maximal canonical fixture attains the bound at the level of
the width plan. -/
theorem maximal : requested (NoritoScope.maximal NoritoScope.native64) = 664664 := by
  simp only [requested,NoritoScope.maximal,List.flatMap_cons,List.flatMap_nil,List.cons_append,
    List.nil_append,List.map_cons,List.map_nil,List.sum_cons,List.sum_nil,amount,NoritoScope.fixed,
    List.length_replicate,List.length_cons,List.length_nil]
  decide +kernel

/-- Same grants at each site for all positive byte requests that
fit within the cumulative ceiling. Empty requests bypass the allocator. -/
def Agrees (a b : Allocator) : Prop :=
  ∀ i bytes, 0 < bytes → bytes ≤ 664664 → a i bytes = b i bytes

theorem available_eq (a b : Allocator) (grants : Agrees a b) (i : Nat)
    (ops : List Action) (bound : total ops ≤ 664664) :
    available a i ops = available b i ops := by
  induction ops generalizing i with
  | nil => rfl
  | cons op ops ih =>
    have lim : request op + total ops ≤ 664664 := bound
    rw [available,available,ih (i+1) (by omega)]
    have same : allocated (a i) op = allocated (b i) op := by
      cases op with
      | check => rfl
      | storage n w =>
        change capacity n w * w + total ops ≤ 664664 at lim
        unfold allocated allocate
        dsimp only
        split
        · rfl
        split
        · exact grants i _ (by omega) (by omega)
        · rfl
    rw [same]

/-- For a preflighted proof, changing the allocator outside this
range cannot change the serial decoder's decision. Within the range
the allocator may still refuse a request, and visitors may fail. -/
theorem reserve_iff {α : Type} (read : NativeAdmission.Visits α) (a b : Allocator)
    (grants : Agrees a b) (t : Thread) (n allocation start : Nat)
    (d : DeepProof) (ok : preflight d = true) :
    (ChildStorage.reserve read a t n allocation start native d).1 = true ↔
    (NestedRuntime.reserve read b t n allocation start NoritoScope.native64 d).1 = true := by
  rw [← native_eq,ChildStorage.reserve_iff,NestedRuntime.reserve_iff,
    NestedRuntime.reserve_iff,NativeAdmission.reserve_iff,NativeAdmission.reserve_iff]
  dsimp only [storage]
  rw [execute_exact,execute_exact,available_eq a b grants _ _ (requests_bound d ok)]


def Fits (n w : Nat) : Prop := (n ≤ 1283 ∧ w ≤ 32 ∧ 1 < w) ∨
  (n ≤ 77 ∧ w ≤ 2416 ∧ 1 < w)

theorem plan_fits (d : DeepProof) (ok : preflight d = true) (v : NoritoScope.Vector)
    (mem : v ∈ NoritoScope.plan NoritoScope.native64 d) : Fits v.widths.length v.storage := by
  have h := ok
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,List.mem_range] at h
  obtain ⟨⟨⟨roots,rounds,count,sorted,order,rs,ps⟩,range⟩,_⟩ := h
  have lim := slots 23 (positions d) sorted (Nat.le_of_eq count) range
  change _ ≤ 1360 at lim
  have rowsLen : d.rows.length = 77 := by simpa [positions] using count
  have quotLen : d.quotients.length = 77 := by
    simpa only [List.length_map] using (congrArg List.length order).trans count
  rw [NoritoScope.plan,List.mem_append,List.mem_append] at mem
  rcases mem with (front|mid)|last
  · simp only [List.mem_cons,List.not_mem_nil] at front
    rcases front with rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|rfl|contra
    all_goals try contradiction
    all_goals simp [Fits,NoritoScope.vector,NoritoScope.fixed,NoritoScope.native64] <;> omega
  · obtain ⟨r,hr,member⟩ := List.mem_flatMap.mp mid
    obtain ⟨i,hi,eq⟩ := List.getElem_of_mem hr
    have same : round d i = r := by rw [round,List.getElem?_eq_getElem hi,eq]; rfl
    obtain ⟨n,b⟩ := group_counts d ok i (by omega)
    have cap : FrontierCount.cap (shape i).1.log2 + 1 ≤ 1283 :=
      (by decide : ∀ k : Fin 5, FrontierCount.cap (shape k.val).1.log2 + 1 ≤ 1283) ⟨i,by omega⟩
    simp only [groups,same,List.length_map] at n b
    rcases List.mem_cons.mp member with rfl|m
    · simp [Fits,NoritoScope.vector,NoritoScope.native64] <;> omega
    · rw [List.mem_singleton.mp m]
      simp [Fits,NoritoScope.vector,NoritoScope.native64] <;> omega
  · rw [List.mem_singleton.mp last]
    simp [Fits,NoritoScope.fixed,NoritoScope.native64]

theorem fits_bound (n w : Nat) (h : Fits n w) :
    representable (.storage n w) = true ∧ capacity n w * w ≤ 186032 := by
  have cap : capacity n w ≤ max 4 n := by
    unfold Fits at h
    simp [capacity,minimum,show w ≠ 0 by omega,show w ≠ 1 by omega]
    split <;> (try split) <;> omega
  have bound (k : Nat) (x : k ≤ max 4 n) : k*w ≤ 186032 := by
    rcases h with ⟨small,sz,_⟩|⟨small,sz,_⟩
    · exact Nat.le_trans (Nat.mul_le_mul (show k ≤ 1283 by omega) sz) (by decide)
    · exact Nat.mul_le_mul (show k ≤ 77 by omega) sz
  refine ⟨?_,bound _ cap⟩
  have := bound _ (Nat.le_max_right 4 n)
  simp only [representable,decide_eq_true_eq]
  unfold Fits at h
  omega

/-- A canonical proof cannot hit the checked size or layout overflow
guards. The largest individual reservation is for the row openings. -/
theorem layout_fits (d : DeepProof) (ok : preflight d = true) (n w : Nat)
    (mem : Action.storage n w ∈ requests native d) :
    representable (.storage n w) = true ∧ capacity n w * w ≤ 186032 ∧
      capacity n w * w < 2^63 := by
  rw [native_eq,requests] at mem
  obtain ⟨v,member,h⟩ := List.mem_flatMap.mp (List.mem_cons.mp mem |>.resolve_left (by simp))
  have sizes := plan_fits d ok v member
  have fit : Fits n w := by
    simp [vector,NoritoScope.native64] at h
    rcases h with (⟨rfl,rfl⟩|⟨rfl,rfl⟩)
    · unfold Fits at sizes
      exact Or.inl ⟨by omega,by decide,by decide⟩
    · exact sizes
  obtain ⟨rep,lim⟩ := fits_bound n w fit
  exact ⟨rep,lim,by omega⟩

theorem row_reaches_bound (d : DeepProof) (ok : preflight d = true) :
    Action.storage 77 2416 ∈ requests native d ∧ request (.storage 77 2416) = 186032 := by
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq] at ok
  have rowsLen : d.rows.length = 77 := by simpa [positions] using ok.1.1.2.2.1
  refine ⟨?_,rfl⟩
  rw [native_eq,requests]
  apply List.mem_cons_of_mem
  apply List.mem_flatMap.mpr
  refine ⟨NoritoScope.vector NoritoProof.row d.rows 2416 2 4,?_,?_⟩
  · rw [NoritoScope.plan,List.mem_append,List.mem_append]
    exact Or.inl (Or.inl (.tail _ (.tail _ (.tail _ (.tail _ (.head _))))))
  · simp [vector,NoritoScope.vector,rowsLen]

end
end Fastpq.Security.RuntimeLayout
