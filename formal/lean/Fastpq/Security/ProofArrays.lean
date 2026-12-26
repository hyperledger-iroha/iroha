import Fastpq.Security.VerifierTrace

/-! Index the typed DeepProof vectors exactly as the opening plans do.
The input types fix canonical field values, both 301-entry OOD rows,
the two quotient answers, the retained row width and all 128 terminal
values. The remaining lengths and positions are checked before use. -/

-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct DeepProof {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::struct FriRound {
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn plans_for(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn exact_indices(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn reconstruct<

namespace Fastpq.Security.ProofArrays
open FieldRealization VerifierTrace MerkleExecution
noncomputable section

structure RowOpening where
  index : Nat
  values : Fin 301 → Base

structure QuotientMaskOpening where
  index : Nat
  low : Extension
  high : Extension
  mask : Extension

structure FriGroup where
  index : Nat
  values : List Extension

structure FriRound where
  groups : List FriGroup
  siblings : List Nat

structure DeepProof where
  rowRoot : Nat
  pairRoot : Nat
  friRoots : List Nat
  ood : FixedView.OodAnswers Extension
  rows : List RowOpening
  quotients : List QuotientMaskOpening
  rowSiblings : List Nat
  pairSiblings : List Nat
  rounds : List FriRound
  terminal : Fin 128 → Extension

/-- The results of hash callbacks. The proof supplies the missing children
separately and never supplies a choice of positions for them. -/
structure Registers where
  row : Digest
  pair : Digest
  last : Digest
  fri : Nat → Digest

abbrev Slot := Nat × Nat

def missing (l : Nat) (js : List Job) : List Slot :=
  js.filterMap fun j => if j.paired then none else some (l,j.index ^^^ 1)

def layout : Nat → Nat → List Nat → List Slot
  | 0, _, _ => []
  | h+1, l, xs =>
    let js := jobs xs
    missing l js ++ layout h (l+1) (indices js)

def positions (d : DeepProof) := d.rows.map RowOpening.index

def round (d : DeepProof) (i : Nat) : FriRound := d.rounds[i]?.getD ⟨[],[]⟩

def groups (d : DeepProof) (i : Nat) := (round d i).groups.map FriGroup.index

def incoming (d : DeepProof) : Nat → List Nat
  | 0 => positions d
  | i+1 => groups d i

def shape (i : Nat) := WalkRefinement.shape[i]?.getD (0,0)

def expected (d : DeepProof) (i : Nat) :=
  QueryPaths.groups (shape i).1 ((incoming d i).map (fun j => (j,())))

def checkRound (d : DeepProof) (i : Nat) : Bool :=
  decide (groups d i = expected d i ∧
    (round d i).siblings.length = (layout (shape i).1.log2 0 (groups d i)).length) &&
    (round d i).groups.all (fun row => row.values.length + 1 == (shape i).2)

/-- Each round checks its indices against the previous plan. -/
def preflight (d : DeepProof) : Bool :=
  decide (d.friRoots.length = 6 ∧ d.rounds.length = 5 ∧ (positions d).length = 77 ∧
    (positions d).Pairwise (· < ·) ∧ d.quotients.map QuotientMaskOpening.index = positions d ∧
    d.rowSiblings.length = (layout 23 0 (positions d)).length ∧
    d.pairSiblings.length = (layout 23 0 (positions d)).length) &&
    (positions d).all (· < 8388608) && (List.range 5).all (checkRound d)

def select {α β γ : Type} [DecidableEq β] (xs : List α) (key : α → β) (f : α → γ)
    (i : β) (fallback : γ) : γ :=
  ((xs.find? (fun x => decide (key x = i))).map f).getD fallback

def install (h : Nat) (xs siblings : List Nat) (regs : Digest) : Digest :=
  fun l i => select ((layout h 0 xs).zip siblings) Prod.fst Prod.snd (l,i) (regs l i)

def input (d : DeepProof) (ctx : Nat) (regs : Registers) (scheduler : TraceCalls.Scheduler) :
    VerifierTrace.Input where
  ctx := ctx
  scheduler := scheduler
  queries := positions d
  row i := select d.rows RowOpening.index RowOpening.values i (fun _ => 0)
  pair i := select d.quotients QuotientMaskOpening.index
    (fun x => ⟨x.low,x.high,x.mask⟩) i ⟨0,0,0⟩
  ood := d.ood
  terminal := d.terminal
  rowRoot := d.rowRoot
  pairRoot := d.pairRoot
  lastRoot := d.friRoots[5]?.getD 0
  rowHash := install 23 (positions d) d.rowSiblings regs.row
  pairHash := install 23 (positions d) d.pairSiblings regs.pair
  lastHash := regs.last
  fri i := {
    indices := groups d i
    payload := fun j => select (round d i).groups FriGroup.index FriGroup.values j []
    digest := install (shape i).1.log2 (groups d i) (round d i).siblings (regs.fri i)
    root := d.friRoots[i]?.getD 0
  }

variable {α β γ : Type} [DecidableEq β]

theorem selected {xs : List α} {key : α → β} (f : α → γ) (fallback : γ)
    (nd : (xs.map key).Nodup) {x : α} (hx : x ∈ xs) :
    select xs key f (key x) fallback = f x := by
  induction xs with
  | nil => contradiction
  | cons y ys ih =>
    obtain ⟨fresh,tail⟩ := List.nodup_cons.mp nd
    rcases List.mem_cons.mp hx with rfl|present
    · simp [select]
    · have ne : key y ≠ key x := fun eq => fresh (eq ▸ List.mem_map_of_mem present)
      simpa only [select,List.find?_cons,decide_eq_false ne,Bool.false_eq_true,if_false]
        using ih tail present

theorem ordered {xs : List α} {key : α → β} (f : α → γ) (fallback : β → γ)
    (nd : (xs.map key).Nodup) :
    (xs.map key).map (fun i => select xs key f i (fallback i)) = xs.map f := by
  rw [List.map_map]
  exact List.map_congr_left (fun x hx => selected f _ nd hx)

private theorem unique {xs : List Nat} (sorted : xs.Pairwise (· < ·)) : xs.Nodup :=
  List.nodup_iff_pairwise_ne.mpr (sorted.imp (fun h => Nat.ne_of_lt h))

private theorem origin {s : Slot} {l : Nat} {js : List Job} (hit : s ∈ missing l js) :
    s.1 = l ∧ s.2 / 2 ∈ indices js := by
  obtain ⟨j,hj,eq⟩ := List.mem_filterMap.mp hit
  split at eq
  · contradiction
  cases eq
  refine ⟨rfl,List.mem_map.mpr ⟨j,hj,?_⟩⟩
  simp only [other]
  split <;> omega

private theorem separate (l : Nat) {js : List Job} (nd : (indices js).Nodup) :
    (missing l js).Nodup := by
  induction js with
  | nil => exact List.nodup_nil
  | cons j js ih =>
    obtain ⟨fresh,tail⟩ := List.nodup_cons.mp nd
    specialize ih tail
    cases h : j.paired
    · simp only [missing,List.filterMap_cons,h,Bool.false_eq_true,if_false,List.nodup_cons]
      refine ⟨fun hit => fresh ?_,ih⟩
      have eq : (j.index ^^^ 1) / 2 = j.index/2 := by rw [other]; split <;> omega
      dsimp only
      rw [← eq]
      exact (origin (l := l) (js := js) hit).2
    · simpa [missing,h] using ih

private theorem above {h l : Nat} {xs : List Nat} {s : Slot}
    (hit : s ∈ layout h l xs) : l ≤ s.1 := by
  induction h generalizing l xs with
  | zero => contradiction
  | succ h ih =>
    rcases List.mem_append.mp hit with head|tail
    · exact Nat.le_of_eq (origin head).1.symm
    · exact Nat.le_of_succ_le (ih tail)

theorem distinct (h l : Nat) {xs : List Nat} (sorted : xs.Pairwise (· < ·)) :
    (layout h l xs).Nodup := by
  induction h generalizing xs l with
  | zero => exact List.nodup_nil
  | succ h ih =>
    have next : (indices (jobs xs)).Pairwise (· < ·) := by
      rw [(scan xs).1]
      exact (FrontierCount.scan xs sorted).2.1
    refine List.nodup_append.mpr ⟨separate l (unique next),ih _ next,?_⟩
    rintro x hx _ hy rfl
    have left := (origin hx).1
    have right := above hy
    omega

/-- Read the exact sibling stream in level and parent-job order. -/
theorem stream_layout (t : VerifierLog.Tree) (h l : Nat) (xs : List Nat) :
    stream t h l xs = (layout h l xs).map (fun s => t.digest s.1 s.2) := by
  induction h generalizing xs l with
  | zero => rfl
  | succ h ih =>
    rw [stream,layout,List.map_append,ih]
    simp only [missing,siblings,List.map_filterMap]
    congr 2
    funext j
    split <;> rfl

theorem stream_exact (t : VerifierLog.Tree) {h : Nat} {xs ss : List Nat} {regs : Digest}
    (sorted : xs.Pairwise (· < ·)) (size : ss.length = (layout h 0 xs).length)
    (reg : t.digest = install h xs ss regs) :
    stream t h 0 xs = ss := by
  have nd := distinct h 0 sorted
  have keys := List.map_fst_zip (l₁ := layout h 0 xs) (l₂ := ss) (Nat.le_of_eq size.symm)
  have pinned := ordered (key := Prod.fst) (xs := (layout h 0 xs).zip ss)
    Prod.snd (fun s => regs s.1 s.2) (by rw [keys]; exact nd)
  rw [keys,List.map_snd_zip (Nat.le_of_eq size)] at pinned
  rw [stream_layout,reg]
  exact pinned

/-- Each typed row and quotient is selected at its Rust vector ordinal,
including when the verifier reuses the opening plan during the walk. -/
structure Exact (d : DeepProof) (x : Input) : Prop where
  count : x.queries.length = 77
  sorted : x.queries.Pairwise (· < ·)
  range : ∀ j ∈ x.queries, j < 8388608
  rowIndices : d.rows.map RowOpening.index = x.queries
  pairIndices : d.quotients.map QuotientMaskOpening.index = x.queries
  rows : x.queries.map x.row = d.rows.map RowOpening.values
  pairs : x.queries.map x.pair = d.quotients.map
    (fun o => (⟨o.low,o.high,o.mask⟩ : DeepTables.Pair Extension))
  rowStream : ∀ t : VerifierLog.Tree, t.digest = x.rowHash →
    stream t 23 0 x.queries = d.rowSiblings
  pairStream : ∀ t : VerifierLog.Tree, t.digest = x.pairHash →
    stream t 23 0 x.queries = d.pairSiblings
  rootCount : d.friRoots.length = 6
  roots : ∀ i < 6, d.friRoots[i]? = some (x.proof.fri i)
  roundCount : d.rounds.length = 5
  roundData : ∀ i < 5, d.rounds[i]? = some (round d i) ∧
    (x.fri i).indices = expected d i ∧
    (x.fri i).indices.map (x.fri i).payload = (round d i).groups.map FriGroup.values ∧
    (∀ j ∈ (x.fri i).indices, ((x.fri i).payload j).length + 1 = (shape i).2) ∧
    ∀ t : VerifierLog.Tree, t.digest = (x.fri i).digest →
      stream t (shape i).1.log2 0 (x.fri i).indices = (round d i).siblings

variable (d : DeepProof) (ctx : Nat) (regs : Registers) (scheduler : TraceCalls.Scheduler)

theorem arrays (ok : preflight d = true) : Exact d (input d ctx regs scheduler) := by
  simp only [preflight,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,List.mem_range] at ok
  obtain ⟨⟨⟨roots,rounds,count,sorted,order,rs,ps⟩,range⟩,fri⟩ := ok
  have nd := unique sorted
  refine ⟨count,sorted,range,rfl,order,?_,?_,?_,?_,roots,?_,rounds,?_⟩
  · exact ordered RowOpening.values (fun _ _ => 0) nd
  · have qs : (input d ctx regs scheduler).queries = d.quotients.map QuotientMaskOpening.index :=
      order.symm
    rw [qs]
    have nd' : (d.quotients.map QuotientMaskOpening.index).Nodup := by rw [order]; exact nd
    exact ordered (fun o => (⟨o.low,o.high,o.mask⟩ : DeepTables.Pair Extension))
      (fun _ => ⟨0,0,0⟩) nd'
  · exact fun t eq => stream_exact t (regs := regs.row) sorted rs eq
  · exact fun t eq => stream_exact t (regs := regs.pair) sorted ps eq
  · intro i hi
    have below : i < d.friRoots.length := by omega
    change _ = some (if i = 5 then d.friRoots[5]?.getD 0 else d.friRoots[i]?.getD 0)
    split
    · subst i
      rw [List.getElem?_eq_getElem below]; rfl
    · rw [List.getElem?_eq_getElem below]; rfl
  · intro i hi
    have h := fri i hi
    simp only [checkRound,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,beq_iff_eq] at h
    have pos : 0 < (shape i).1 :=
      (by decide : ∀ j : Fin 5, 0 < (shape j.val).1) ⟨i,hi⟩
    have sorted' : (groups d i).Pairwise (· < ·) := by
      rw [h.1.1]
      exact (FrontierCount.group_geometry _ _ pos).2.1
    have un : ((round d i).groups.map FriGroup.index).Nodup := unique sorted'
    refine ⟨?_,h.1.1,ordered FriGroup.values (fun _ => []) un,?_,?_⟩
    · rw [round,List.getElem?_eq_getElem (show i < d.rounds.length by omega)]
      rfl
    · intro j hj
      obtain ⟨g,hg,rfl⟩ := List.mem_map.mp (show j ∈ (round d i).groups.map FriGroup.index from hj)
      change (select _ FriGroup.index FriGroup.values g.index []).length + 1 = _
      rw [selected _ _ un hg]
      exact h.2 g hg
    · exact fun t eq => stream_exact t (regs := regs.fri i) sorted' h.1.2 eq

/-- The final transcript challenge, rather than an arbitrary proof claim,
determines the ordinal used by each composition evaluation. -/
theorem plans_for {v : Verifier.Profile Base Extension} {p : DeepWire.Labels}
    {pub : Nat → FixedAirInputs.PublicData Extension} {log : Oracle.Table}
    {q : VerifierSchedule.Receipt} (typed : VerifierSchedule.Typed log)
    (ok : DeepEndToEnd.verifyAttempt
      (attempt v p pub (input d ctx regs scheduler) log) log = some q) :
    q.queries = positions d := by
  have gate := (VerifierSchedule.accepted typed ok).checked
  unfold VerifierSchedule.gate at gate
  split at gate
  · simp only [Bool.and_eq_true] at gate
    have eq : decide (q.queries = positions d) = true := gate.1.1.1.1
    exact of_decide_eq_true eq
  · contradiction

/-- The omittable sibling of an unpaired position is never a queried
node at the same height, even after shared paths have merged. -/
private theorem absent (l : Nat) (xs : List Nat) (sorted : xs.Pairwise (· < ·)) :
    ∀ i ∈ xs, (l,i) ∉ missing l (jobs xs) := by
  have fresh (i : Nat) (ys : List Nat) (nd : (i/2 :: indices (jobs ys)).Nodup)
      (k : Nat) (eq : k/2 = i/2) (hit : (l,k) ∈ missing l (jobs ys)) : False := by
    have h : k/2 ∈ indices (jobs ys) := (origin hit).2
    exact (List.nodup_cons.mp nd).1 (eq ▸ h)
  have nd : (indices (jobs xs)).Nodup := by
    rw [(scan xs).1]
    exact unique (FrontierCount.scan xs sorted).2.1
  fun_induction jobs xs with
  | case1 => simp
  | case2 i =>
    intro k hk hit
    have same := List.mem_singleton.mp hk
    simp only [missing,List.filterMap_cons,Bool.false_eq_true,if_false,List.filterMap_nil,
      List.mem_singleton,Prod.mk.injEq,other] at hit
    split at hit <;> omega
  | case3 i j ys pair ih =>
    intro k hk hit
    change (l,k) ∈ missing l (jobs ys) at hit
    rcases List.mem_cons.mp hk with rfl|tail
    · exact fresh _ ys nd _ rfl hit
    rcases List.mem_cons.mp tail with rfl|rest
    · exact fresh i ys nd _ (by omega) hit
    · exact ih sorted.tail.tail (List.nodup_cons.mp nd).2 k rest hit
  | case4 i j ys single ih =>
    intro k hk hit
    change (l,k) ∈ (l,i ^^^ 1) :: missing l (jobs (j::ys)) at hit
    rcases List.mem_cons.mp hit with eq|rest
    · have same := congrArg Prod.snd eq
      change k = i ^^^ 1 at same
      rw [other] at same
      have lt := (List.pairwise_cons.mp sorted).1 j (.head _)
      rcases List.mem_cons.mp hk with eq|tail
      · split at same <;> omega
      rcases List.mem_cons.mp tail with eq|hx
      · split at same <;> omega
      · have gt := (List.pairwise_cons.mp sorted.tail).1 k hx
        split at same <;> omega
    · rcases List.mem_cons.mp hk with rfl|tail
      · exact fresh _ _ nd _ rfl rest
      · exact ih sorted.tail (List.nodup_cons.mp nd).2 k tail rest

def frontier : Nat → List Nat → List Nat
  | 0, xs => xs
  | n+1, xs => frontier n (indices (jobs xs))

theorem disjoint (h l n : Nat) {xs : List Nat} (sorted : xs.Pairwise (· < ·))
    {i : Nat} (hi : i ∈ frontier n xs) : (l+n,i) ∉ layout h l xs := by
  induction h generalizing l n xs with
  | zero => simp [layout]
  | succ h ih =>
    intro hit
    rcases List.mem_append.mp hit with head|tail
    · have eq : l+n = l := (origin head).1
      have z : n = 0 := by omega
      subst n
      exact absent l xs sorted i hi head
    · cases n with
      | zero =>
        have below : l+1 ≤ l := above tail
        omega
      | succ n =>
        have order : (indices (jobs xs)).Pairwise (· < ·) := by
          rw [(scan xs).1]
          exact (FrontierCount.scan xs sorted).2.1
        rw [show l+(n+1) = l+1+n by omega] at tail
        exact ih (l+1) n order hi tail

/-- Installing the proof's missing children leaves all reached leaves
and computed parents, including the root, unchanged. -/
theorem computed (h : Nat) {xs : List Nat} (ss : List Nat) (regs : Digest)
    (sorted : xs.Pairwise (· < ·)) {n i : Nat} (hi : i ∈ frontier n xs) :
    install h xs ss regs n i = regs n i := by
  have outside := disjoint h 0 n sorted hi
  rw [Nat.zero_add] at outside
  unfold install select
  have none : ((layout h 0 xs).zip ss).find? (fun x => decide (x.1 = (n,i))) = none := by
    apply List.find?_eq_none.mpr
    intro x hx
    rw [decide_eq_true_eq]
    intro eq
    apply outside
    rw [← eq]
    exact (List.of_mem_zip hx).1
  rw [none]
  rfl

end
end Fastpq.Security.ProofArrays
