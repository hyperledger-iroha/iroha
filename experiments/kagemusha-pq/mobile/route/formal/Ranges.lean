import Support

/-!
The exact support of the physical source. The position rule is Support.Layout.
Both prefix endpoints are allowed. All intervals here are half open.
No finite-field, commitment or probability assumption enters the range proof.
-/
namespace Gap.Ranges
open Support (Spot spots before Layout words core anchor free)

def label (i : Nat) := i ∈ spots.map Prod.fst

def cutOK (c : Nat) := 393218 ≤ c + 72 ∧ c + 72 ≤ 524288

def panel (j : Nat) :=
  (1048448 ≤ j ∧ j < 1048477) ∨ (1048480 ≤ j ∧ j < 1048488)

/-- Exact physical runs of span.rs. The first parameter counts ordinary
    live classes only. Its cutoff includes the 72 earlier labels. -/
def allowed (c i : Nat) :=
  i < c+72 ∨ (524288 ≤ i ∧ i < 524290) ∨ (786432 ≤ i ∧ i < 786434) ∨
  (983434 ≤ i ∧ i < 983780) ∨ (1048448 ≤ i ∧ i < 1048477) ∨
  (1048480 ≤ i ∧ i < 1048488) ∨ (1048512 ≤ i ∧ i < 1048530) ∨
  (1048560 ≤ i ∧ i < 1048576)

/-- All direct coordinates of the compact scatter, followed by the panel. -/
def present (pos : Nat → Nat) (c i : Nat) :=
  (∃ j, j < c ∧ pos j = i) ∨
  (∃ j, core ≤ j ∧ j < words ∧ pos j = i) ∨
  label i ∨ (∃ k, k < 18 ∧ free+k = i) ∨ panel i

private def count (xs : List Spot) (i : Nat) := xs.countP fun p => decide (p.1 < i)

private theorem increment (xs : List Spot) (h : (xs.map Prod.fst).Nodup) (i : Nat) :
    count xs (i+1) = count xs i + (if i ∈ xs.map Prod.fst then 1 else 0) := by
  induction xs with
  | nil => simp [count]
  | cons p xs ih =>
    rw [List.map_cons,List.nodup_cons] at h
    specialize ih h.2
    unfold count at *
    rw [List.countP_cons,List.countP_cons,ih,List.map_cons]
    simp only [List.mem_cons,decide_eq_true_eq]
    by_cases he : i = p.1
    · subst i
      simp [h.1]
    · simp only [he,false_or]
      by_cases lt : p.1 < i
      · rw [if_pos lt,if_pos (show p.1 < i+1 by omega)]
        omega
      · rw [if_neg lt,if_neg (show ¬ p.1 < i+1 by omega)]
        omega

private theorem bound (i : Nat) : before i ≤ i := by
  induction i with
  | zero => decide +kernel
  | succ i ih =>
    have step := increment spots Support.labels.2.2.1 i
    change before (i+1) = before i + _ at step
    split at step <;> omega

private theorem slopes (i j : Nat) (h : i ≤ j) :
    before i ≤ before j ∧ before j + i ≤ before i + j := by
  induction h with
  | refl => exact ⟨Nat.le_refl _,Nat.le_refl _⟩
  | @step j _ ih =>
    change before i ≤ before (j+1) ∧ before (j+1) + i ≤ before i + (j+1)
    have step := increment spots Support.labels.2.2.1 j
    change before (j+1) = before j + _ at step
    split at step <;> omega

/-- The ordinary index of a non-label physical position. -/
def rank (i : Nat) := i - before i

theorem rank_lt (i j : Nat) (hi : ¬label i) :
    i < j ↔ rank i < rank j := by
  unfold rank
  have a := bound i
  have b := bound j
  constructor
  · intro lt
    have h := (slopes (i+1) j lt).2
    have step := increment spots Support.labels.2.2.1 i
    change before (i+1) = before i + _ at step
    unfold label at hi
    rw [if_neg hi] at step
    omega
  · intro lt
    by_cases le : j ≤ i
    · have h := (slopes j i le).2
      omega
    · omega

theorem rank_pos {pos : Nat → Nat} (ok : Layout pos) (j : Nat) (hj : j < words) :
    rank (pos j) = j := by
  have h := (ok j hj).1
  unfold rank
  omega

theorem inverse {pos : Nat → Nat} (ok : Layout pos) (i : Nat)
    (hi : ¬label i) (hr : rank i < words) : pos (rank i) = i := by
  have eq := rank_pos ok _ hr
  have l := rank_lt i (pos (rank i)) hi
  have r := rank_lt (pos (rank i)) i (ok _ hr).2
  omega

set_option maxRecDepth 8000 in
set_option maxHeartbeats 2000000 in
private theorem ranks :
    before 393218 = 72 ∧ before 524288 = 72 ∧
    rank 983434 = core ∧ rank 983780 = words := by decide +kernel

theorem at_cut {c : Nat} (ok : cutOK c) : rank (c+72) = c := by
  have h := (slopes _ _ ok.1).1
  have g := (slopes _ _ ok.2).1
  rw [ranks.1] at h
  rw [ranks.2.1] at g
  unfold rank
  omega

private def highLabels := List.range' 524288 2 ++ List.range' 786432 2 ++ List.range' 1048560 16

set_option maxRecDepth 8000 in
set_option maxHeartbeats 3000000 in
private theorem label_list :
    (∀ i ∈ spots.map Prod.fst, i < 393218 ∨ i ∈ highLabels) ∧
    (∀ i ∈ highLabels, i ∈ spots.map Prod.fst) ∧
    (∀ s ∈ spots, ∀ a ∈ s.2, a = anchor 0 ∨ a = anchor 1) := by decide +kernel

private theorem in_range (i s n : Nat) : i ∈ List.range' s n ↔ s ≤ i ∧ i < s+n := by
  rw [List.mem_range']
  constructor
  · rintro ⟨j,h,e⟩
    omega
  · intro h
    exact ⟨i-s, by omega, by omega⟩

theorem label_positions (i : Nat) (hi : 393218 ≤ i) :
    label i ↔ (524288 ≤ i ∧ i < 524290) ∨ (786432 ≤ i ∧ i < 786434) ∨
      (1048560 ≤ i ∧ i < 1048576) := by
  have equiv : label i ↔ i ∈ highLabels := by
    exact ⟨fun h => (label_list.1 i h).resolve_left (by omega),label_list.2.1 i⟩
  rw [equiv,highLabels]
  simp only [List.mem_append,in_range]
  omega

theorem prefix_positions {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (i : Nat) : (∃ j, j < c ∧ pos j = i) ↔ i < c+72 ∧ ¬label i := by
  have small : c ≤ words := by have := cut.2; unfold words; omega
  constructor
  · rintro ⟨j,hj,rfl⟩
    have hw := Nat.lt_of_lt_of_le hj small
    have non : ¬label (pos j) := (ok j hw).2
    rw [rank_lt _ _ non,rank_pos ok _ hw,at_cut cut]
    exact ⟨hj,non⟩
  · rintro ⟨hi,non⟩
    rw [rank_lt _ _ non,at_cut cut] at hi
    exact ⟨rank i,hi,inverse ok i non (Nat.lt_of_lt_of_le hi small)⟩

theorem mask_positions {pos : Nat → Nat} (ok : Layout pos) (i : Nat) :
    (∃ j, core ≤ j ∧ j < words ∧ pos j = i) ↔ 983434 ≤ i ∧ i < 983780 := by
  have aux (non : ¬label i) :
      (core ≤ rank i ∧ rank i < words) ↔ (983434 ≤ i ∧ i < 983780) := by
    have h := rank_lt i 983434 non
    have k := rank_lt i 983780 non
    rw [ranks.2.2.1] at h
    rw [ranks.2.2.2] at k
    omega
  constructor
  · rintro ⟨j,left,right,eq⟩
    have non : ¬label i := eq ▸ (show ¬label (pos j) from (ok j right).2)
    apply (aux non).mp
    rw [←eq,rank_pos ok j right]
    exact ⟨left,right⟩
  · intro hx
    have non : ¬label i := by rw [label_positions i (by omega)]; omega
    have h := (aux non).mpr hx
    exact ⟨rank i,h.1,h.2,inverse ok i non h.2⟩

theorem coverage {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c) (i : Nat) :
    present pos c i ↔ allowed c i := by
  have free_iff : (∃ k, k < 18 ∧ free+k = i) ↔ 1048512 ≤ i ∧ i < 1048530 := by
    unfold free Support.size
    constructor
    · rintro ⟨k,hk,h⟩
      omega
    · intro h
      exact ⟨i-1048512,by omega,by omega⟩
  rw [present,prefix_positions ok cut,mask_positions ok,free_iff,allowed,panel]
  by_cases first : i < c+72
  · by_cases h : label i <;> simp [h,first]
  · have := cut.1
    rw [label_positions i (by omega)]
    omega

open Lean.Grind
open Support (Cell compact expand raw entry bump)
variable {K : Type}

/-- Actual coordinate membership in the source scatter, before the label
    subtraction. The two anchors are also ordinary mask addresses. -/
theorem compact_coverage {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) (i : Nat) :
    ((∃ z ∈ compact pos c v p b, z.1.1 = i) ∨ panel i) ↔ allowed c i := by
  have in_raw (s n : Nat) : (∃ z ∈ raw pos v s n, z.1.1 = i) ↔
      (∃ j, s ≤ j ∧ j < s+n ∧ pos j = i) := by
    constructor
    · rintro ⟨z,hz,e⟩
      obtain ⟨j,hj,rfl⟩ := List.mem_map.mp hz
      exact ⟨j,(in_range j s n).mp hj |>.1,(in_range j s n).mp hj |>.2,e⟩
    · rintro ⟨j,lo,hi,e⟩
      exact ⟨((pos j,none),v j),List.mem_map.mpr ⟨j,(in_range j s n).mpr ⟨lo,hi⟩,rfl⟩,e⟩
  have extra : (∃ z ∈ Support.extra p b, z.1.1 = i) ↔
      label i ∨ (∃ k, k < 18 ∧ free+k = i) := by
    constructor
    · rintro ⟨z,hz,e⟩
      rcases List.mem_append.mp hz with hz|hz
      · obtain ⟨s,hs,rfl⟩ := List.mem_map.mp hz
        exact .inl (List.mem_map.mpr ⟨s,hs,e⟩)
      · obtain ⟨k,hk,rfl⟩ := List.mem_map.mp hz
        exact .inr ⟨k,List.mem_range.mp hk,e⟩
    · rintro (h|⟨k,hk,e⟩)
      · obtain ⟨s,hs,e⟩ := List.mem_map.mp h
        exact ⟨(s,p s.1),List.mem_append.mpr (.inl (List.mem_map.mpr ⟨s,hs,rfl⟩)),e⟩
      · exact ⟨((free+k,none),b k),List.mem_append.mpr
          (.inr (List.mem_map.mpr ⟨k,List.mem_range.mpr hk,rfl⟩)),e⟩
  have app (xs ys : List (Cell K)) :
      (∃ z ∈ xs ++ ys, z.1.1 = i) ↔ (∃ z ∈ xs, z.1.1 = i) ∨ (∃ z ∈ ys, z.1.1 = i) := by
    simp only [List.mem_append,or_and_right,_root_.exists_or]
  rw [← coverage ok cut,compact,app,app,in_raw,in_raw,extra,present,
    show core+(words-core) = words by decide]
  simp only [Nat.zero_le,true_and,Nat.zero_add,_root_.or_assoc]

theorem anchors {pos : Nat → Nat} (ok : Layout pos) (s : Spot) (hs : s ∈ spots)
    (a : Nat) (ha : a ∈ s.2) :
    983778 ≤ a ∧ a < 983780 ∧ ¬label a ∧
      (∃ j, core ≤ j ∧ j < words ∧ pos j = a) := by
  have h := label_list.2.2 s hs a ha
  unfold anchor at h
  rw [mask_positions ok,label_positions a (by omega)]
  omega

/-- Width is counted before lifting into a field. -/
theorem width (pos : Nat → Nat) (c : Nat) (v p b : Nat → K) :
    (compact pos c v p b).length + 29 + 8 = c + 493 ∧
    c+72 + 2 + 2 + 346 + 29 + 8 + 18 + 16 = c + 493 := by
  rw [Support.compact_length]
  omega

variable [Field K]

/-- Sum every label directed to i, using the physical table at label positions. -/
def contributions (x : Nat → K) (i : Nat) : List Spot → K
  | [] => 0
  | s :: ss => (if i ∈ s.2 then x s.1 else 0) + contributions x i ss

def shear (x : Nat → K) (i : Nat) := x i - contributions x i spots
def undo (x : Nat → K) (i : Nat) := x i + contributions x i spots

private theorem absent (x : Nat → K) (i : Nat) (ss : List Spot)
    (h : ∀ s ∈ ss, i ∉ s.2) : contributions x i ss = 0 := by
  induction ss with
  | nil => rfl
  | cons s ss ih =>
    rw [contributions,if_neg (h s List.mem_cons_self),
      ih (fun t ht => h t (List.mem_cons_of_mem s ht))]
    grind

theorem unchanged (x : Nat → K) (i : Nat) (h : i < 983778 ∨ 983780 ≤ i) :
    shear x i = x i ∧ undo x i = x i := by
  have no : ∀ s ∈ spots, i ∉ s.2 := by
    intro s hs hi
    have eq := label_list.2.2 s hs i hi
    unfold anchor at eq
    omega
  rw [shear,undo,absent x i spots no]
  grind

private theorem same (x y : Nat → K) (i : Nat) (ss : List Spot)
    (h : ∀ s ∈ ss, x s.1 = y s.1) : contributions x i ss = contributions y i ss := by
  induction ss with
  | nil => rfl
  | cons s ss ih =>
    rw [contributions,contributions,h s List.mem_cons_self,
      ih (fun t ht => h t (List.mem_cons_of_mem s ht))]

private theorem untouched (s : Spot) (hs : s ∈ spots) : s.1 < 983778 ∨ 983780 ≤ s.1 := by
  have member : label s.1 := List.mem_map.mpr ⟨s,hs,rfl⟩
  by_cases hi : 393218 ≤ s.1
  · rw [label_positions _ hi] at member
    omega
  · omega

theorem undo_shear (x : Nat → K) : undo (shear x) = x := by
  funext i
  rw [undo,same (shear x) x i spots (fun s hs => (unchanged x s.1 (untouched s hs)).1),shear]
  grind

theorem shear_undo (x : Nat → K) : shear (undo x) = x := by
  funext i
  rw [shear,same (undo x) x i spots (fun s hs => (unchanged x s.1 (untouched s hs)).2),undo]
  grind

theorem measured : cutOK 493655 ∧ 493655+72 = 493727 ∧ 493655+493 = 494148 ∧
    2^20 - 494148 = 554428 ∧ 493655+456+29 = 494140 := by
  unfold cutOK
  omega

private theorem app (xs ys : List (Cell K)) (i : Nat) :
    expand (xs ++ ys) i = expand xs i + expand ys i := by
  induction xs with
  | nil => rw [List.nil_append,expand]; grind
  | cons z xs ih =>
    obtain ⟨s,v⟩ := z
    rw [List.cons_append,expand,expand,ih]
    grind

private theorem direct (xs : List Nat) (h : xs.Nodup) (p : Nat → K) (i : Nat) :
    expand (xs.map fun j => ((j,none),p j)) i = if i ∈ xs then p i else 0 := by
  induction xs with
  | nil => simp [expand]
  | cons j xs ih =>
    rw [List.nodup_cons] at h
    rw [List.map_cons,expand,ih h.2]
    change bump j (p j) i + _ = _
    by_cases eq : i = j
    · subst i
      simp [bump,h.1]
      grind
    · simp [bump,eq]
      grind

private theorem tags (ss : List Spot) (h : (ss.map Prod.fst).Nodup)
    (p : Nat → K) (i : Nat) :
    expand (ss.map fun s => (s,p s.1)) i =
      (if i ∈ ss.map Prod.fst then p i else 0) - contributions p i ss := by
  rw [←direct _ h]
  clear h
  induction ss with
  | nil => simp only [List.map_nil,expand,contributions]; grind
  | cons s ss ih =>
    obtain ⟨j,a⟩ := s
    cases a with
    | none =>
      rw [List.map_cons,List.map_cons,List.map_cons,expand,expand,ih,contributions]
      simp only [entry,Option.not_mem_none,if_false]
      grind
    | some a =>
      rw [List.map_cons,List.map_cons,List.map_cons,expand,expand,ih,contributions]
      simp only [entry,bump,Option.mem_def,Option.some.injEq]
      by_cases hi : i = a <;> grind

private theorem indexed (xs : List Nat) (h : xs.Nodup) (pos inv : Nat → Nat)
    (left : ∀ j ∈ xs, inv (pos j) = j) (v : Nat → K) (i : Nat) :
    expand (xs.map fun j => ((pos j,none),v j)) i =
      if i ∈ xs.map pos then v (inv i) else 0 := by
  have nd : (xs.map pos).Nodup := by
    rw [List.Nodup,List.pairwise_map]
    apply List.Pairwise.imp_of_mem _ h
    intro a b ha hb ne eq
    apply ne
    rw [← left a ha, ← left b hb, eq]
  rw [←direct _ nd (fun j => v (inv j)), List.map_map]
  have change_of_indices :
      (xs.map fun j => ((pos j,(none : Option Nat)),v j)) =
        xs.map ((fun j => ((j,none),v (inv j))) ∘ pos) := by
    apply List.map_congr_left
    intro j hj
    simp only [Function.comp_apply,left j hj]
  rw [change_of_indices]

open scoped Classical

private theorem ordinary {pos : Nat → Nat} (ok : Layout pos)
    (s n : Nat) (le : s + n ≤ words) (v : Nat → K) (i : Nat) :
    expand (raw pos v s n) i =
      if ∃ j, s ≤ j ∧ j < s+n ∧ pos j = i then v (rank i) else 0 := by
  have left : ∀ j ∈ List.range' s n, rank (pos j) = j := by
    intro j hj
    exact rank_pos ok j (Nat.lt_of_lt_of_le ((in_range j s n).mp hj).2 le)
  rw [raw,indexed _ (List.nodup_range' 1) _ rank left]
  simp only [List.mem_map,in_range,_root_.and_assoc]


/-- The unsheared table has exactly three types of direct entries.
    Masks use the same ordinary position rule as live classes. -/
noncomputable def plain (c : Nat) (v p b : Nat → K) (i : Nat) : K :=
  ((if i < c+72 ∧ ¬label i then v (rank i) else 0) +
   (if 983434 ≤ i ∧ i < 983780 then v (rank i) else 0)) +
  ((if label i then p i else 0) +
   (if free ≤ i ∧ i < free+18 then b (i-free) else 0))

theorem expanded {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) (i : Nat) :
    expand (compact pos c v p b) i = plain c v p b i - contributions p i spots := by
  have small : 0+c ≤ words := by have := cut.2; unfold words; omega
  have endMask : core + (words-core) = words := by decide
  have pref : (∃ j, 0 ≤ j ∧ j < 0+c ∧ pos j = i) ↔ i < c+72 ∧ ¬label i := by
    simp only [Nat.zero_le,true_and,Nat.zero_add,prefix_positions ok cut]
  have masks : (∃ j, core ≤ j ∧ j < core+(words-core) ∧ pos j = i) ↔
        983434 ≤ i ∧ i < 983780 := by rw [endMask,mask_positions ok]
  have f : i ∈ (List.range 18).map (fun j => free+j) ↔ free ≤ i ∧ i < free+18 := by
    simp only [List.mem_map,List.mem_range]
    constructor
    · rintro ⟨k,hk,e⟩
      omega
    · intro h
      exact ⟨i-free, by omega, by omega⟩
  rw [compact,Support.extra,app,app,app,ordinary ok _ _ small,
      ordinary ok _ _ (Nat.le_of_eq endMask),tags _ Support.labels.2.2.1,
      indexed _ List.nodup_range (fun j => free+j) (fun j => j-free) (by simp)]
  unfold plain label
  simp only [pref,masks,f,label]
  grind

theorem read_label (c : Nat) (v p b : Nat → K) (i : Nat) (hi : label i) :
    plain c v p b i = p i := by
  have out : ¬ (983434 ≤ i ∧ i < 983780) ∧ ¬ (free ≤ i ∧ i < free+18) := by
    unfold free Support.size
    by_cases lo : 393218 ≤ i
    · rw [label_positions _ lo] at hi
      omega
    · omega
  rw [plain,if_neg (fun h => h.2 hi),if_neg out.1,if_pos hi,if_neg out.2]
  grind

theorem compact_shear {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) :
    expand (compact pos c v p b) = shear (plain c v p b) := by
  funext i
  rw [expanded ok cut,shear]
  rw [same (plain c v p b) p i spots
    (fun s hs => read_label c v p b s.1 (List.mem_map.mpr ⟨s,hs,rfl⟩))]

theorem recover {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) :
    undo (expand (compact pos c v p b)) = plain c v p b := by
  rw [compact_shear ok cut,undo_shear]

theorem read_ordinary {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) (j : Nat) (hj : j < c ∨ core ≤ j ∧ j < words) :
    undo (expand (compact pos c v p b)) (pos j) = v j := by
  have small : c ≤ core := by have := cut.2; unfold core words; omega
  have hw : j < words := by unfold core at *; omega
  have off : ¬label (pos j) := (ok j hw).2
  have low := (Support.bounded ok j hw).2
  rw [recover ok cut,plain,if_neg off,if_neg (show ¬(free ≤ pos j ∧ pos j < free+18) by omega),rank_pos ok j hw]
  have top := cut.2
  rcases hj with h|h
  · have hx := (prefix_positions ok cut (pos j)).mp ⟨j,h,rfl⟩
    rw [if_pos hx,if_neg (show ¬(983434 ≤ pos j ∧ pos j < 983780) by omega)]
    grind
  · have hx := (mask_positions ok (pos j)).mp ⟨j,h.1,h.2,rfl⟩
    rw [if_pos hx,if_neg (show ¬(pos j < c+72 ∧ ¬label (pos j)) by omega)]
    grind

theorem recover_anchor {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) (k : Nat) (hk : k < 2) :
    undo (expand (compact pos c v p b)) (anchor k) = v (words-2+k) := by
  rw [← Support.physical ok k hk]
  exact read_ordinary ok cut v p b _ (.inr (by unfold core words; omega))

theorem read_free {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) (k : Nat) (hk : k < 18) :
    undo (expand (compact pos c v p b)) (free+k) = b k := by
  have off : ¬label (free+k) := (Support.block_separate ok k hk).2.1
  have top := cut.2
  rw [recover ok cut,plain,if_neg off,if_pos (show free ≤ free+k ∧ free+k < free+18 by omega),
    Nat.add_sub_cancel_left,if_neg (show ¬(free+k < c+72 ∧ ¬label (free+k)) by
      unfold free Support.size; omega),
    if_neg (show ¬(983434 ≤ free+k ∧ free+k < 983780) by unfold free Support.size; omega)]
  grind

theorem outside {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) (i : Nat) (out : ¬allowed c i) :
    expand (compact pos c v p b) i = 0 ∧ ¬panel i := by
  have no : ¬present pos c i := fun h => out ((coverage ok cut i).mp h)
  have off : ¬label i := fun h => no (.inr (.inr (.inl h)))
  have offPanel : ¬panel i := fun h => no (.inr (.inr (.inr (.inr h))))
  unfold allowed at out
  have na : i < 983778 ∨ 983780 ≤ i := by omega
  rw [compact_shear ok cut,(unchanged _ i na).1,plain,if_neg off,
    if_neg (show ¬(i < c+72 ∧ ¬label i) by omega),
    if_neg (show ¬(983434 ≤ i ∧ i < 983780) by omega),
    if_neg (show ¬(free ≤ i ∧ i < free+18) by unfold free Support.size; omega)]
  exact ⟨by grind,offPanel⟩

/-- The 29 offsets and 8 pad values can use arbitrary field values, and
    occupy positions that were zero in the expanded compact source. -/
theorem vacant {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b : Nat → K) (i : Nat) (hi : panel i) :
    expand (compact pos c v p b) i = 0 := by
  unfold panel at hi
  have top := cut.2
  have off : ¬label i := by rw [label_positions i (by omega)]; omega
  have na : i < 983778 ∨ 983780 ≤ i := by omega
  rw [compact_shear ok cut,(unchanged _ i na).1,plain,if_neg off,
    if_neg (show ¬(i < c+72 ∧ ¬label i) by omega),
    if_neg (show ¬(983434 ≤ i ∧ i < 983780) by omega),
    if_neg (show ¬(free ≤ i ∧ i < free+18) by unfold free Support.size; omega)]
  grind

noncomputable def addPanel (x a : Nat → K) (i : Nat) := x i + if panel i then a i else 0

theorem joint {pos : Nat → Nat} (ok : Layout pos) {c : Nat} (cut : cutOK c)
    (v p b a : Nat → K) (i : Nat) :
    let y := addPanel (expand (compact pos c v p b)) a
    (¬allowed c i → y i = 0) ∧ (panel i → y i = a i) ∧
    undo y i = addPanel (plain c v p b) a i := by
  dsimp only
  refine ⟨?_,?_,?_⟩
  · intro h
    obtain ⟨z,off⟩ := outside ok cut v p b i h
    rw [addPanel,z,if_neg off]
    grind
  · intro h
    rw [addPanel,vacant ok cut v p b i h,if_pos h]
    grind
  · let x := expand (compact pos c v p b)
    have eq : contributions (addPanel x a) i spots = contributions x i spots := by
      apply same
      intro s hs
      have off : ¬panel s.1 := by
        intro h
        have mem : label s.1 := List.mem_map.mpr ⟨s,hs,rfl⟩
        unfold panel at h
        rw [label_positions _ (by omega)] at mem
        omega
      rw [addPanel,if_neg off]
      grind
    rw [←recover ok cut v p b]
    change addPanel x a i + contributions (addPanel x a) i spots =
      (x i + contributions x i spots) + (if panel i then a i else 0)
    rw [eq,addPanel]
    grind

end Gap.Ranges

#print axioms Gap.Ranges.inverse
#print axioms Gap.Ranges.coverage
#print axioms Gap.Ranges.compact_coverage
#print axioms Gap.Ranges.anchors
#print axioms Gap.Ranges.width
#print axioms Gap.Ranges.measured
#print axioms Gap.Ranges.undo_shear
#print axioms Gap.Ranges.shear_undo
#print axioms Gap.Ranges.compact_shear
#print axioms Gap.Ranges.recover
#print axioms Gap.Ranges.read_label
#print axioms Gap.Ranges.read_ordinary
#print axioms Gap.Ranges.recover_anchor
#print axioms Gap.Ranges.read_free
#print axioms Gap.Ranges.outside
#print axioms Gap.Ranges.vacant
#print axioms Gap.Ranges.joint
