import FastpqFundedCharge

/-! A prefix of n assignments cannot fill the first n+1 cyclic indices.
The inverse lookup gives every occupied position a separate full key,
even if all keys supplied the same base word. This argument permits
duplicate entries in the accounting list. It also covers a final key
which brings the occupied count to exactly 2^32.

Starting from an empty table, each attempt charges at most four lookups.
On a 64-bit target the only possible refusal within the path census is
therefore the configured work limit. The result is conditional on the
original arena reservation and concerns the logical allocation loop. -/

-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect/funded_paths.rs

namespace Fastpq.Security.FundedWindow
open NoritoProof (Bytes)
open FundedIntervals (Table Valid empty top distance candidate place first_free)
open FundedCharge (attempt run Refusal)
set_option maxHeartbeats 1100000
set_option maxRecDepth 8192

variable {t : Table} {used : List Bytes} {count : Nat}

/-- Realize each offset below the full width by a genuine cyclic path. -/
theorem offset (b : UInt32) {i : Nat} (fit : i < 2^32) :
    ∃ p, p ≤ top ∧ distance b.toNat p = i := by
  have bound : b.toNat ≤ top := Nat.le_of_lt_succ b.toNat_lt
  by_cases inside : b.toNat + i ≤ top
  · exact ⟨b.toNat+i,inside,by simp [distance]⟩
  refine ⟨b.toNat + i - (top+1),?_,?_⟩
  · unfold top at *
    omega
  · unfold distance
    unfold top at *
    split <;> omega

/-- Each hit at a different offset requires a different list entry. -/
private theorem census (key : Bytes → Option Nat)
    (all : ∀ i, i < count → ∃ k ∈ used, key k = some i) : count ≤ used.length := by
  induction count generalizing used with
  | zero => exact Nat.zero_le _
  | succ n ih =>
    obtain ⟨k,mem,pos⟩ := all n (Nat.lt_succ_self _)
    have prior : n ≤ (used.erase k).length := by
      apply ih
      intro i small
      obtain ⟨u,inList,eq⟩ := all i (by omega)
      have ne : u ≠ k := by
        rintro rfl
        exact (Nat.ne_of_lt small) (Option.some.inj (eq.symm.trans pos))
      exact ⟨u,(List.mem_erase_of_ne ne).mpr inList,eq⟩
    rw [List.length_erase_of_mem mem] at prior
    have positive := List.length_pos_of_mem mem
    omega

theorem vacant (ok : Valid t) (back : ∀ p k, t.raw p = some k → k ∈ used)
    (pending : used.length < count) (fit : count ≤ 2^32) (b : UInt32) :
    ∃ p, p ≤ top ∧ distance b.toNat p < count ∧ t.raw p = none := by
  by_cases existsFree : ∃ p, p ≤ top ∧ distance b.toNat p < count ∧ t.raw p = none
  · exact existsFree
  refine False.elim (Nat.not_le_of_gt pending (census
    (fun k => (t.path k).map (distance b.toNat)) ?_))
  intro i small
  obtain ⟨p,width,step⟩ := offset b (show i < 2^32 by omega)
  cases h : t.raw p with
  | none => exact False.elim (existsFree ⟨p,width,step.symm ▸ small,h⟩)
  | some k =>
    refine ⟨k,back p k h,?_⟩
    simp only [(ok.inverse _ _).mpr h,Option.map_some,step]

/-- The only full-space branch is overflow of the span starting at zero. -/
theorem full (ok : Valid t) {b} (missing : candidate t b = none) :
    ∀ p, p ≤ top → t.raw p ≠ none := by
  unfold candidate at missing
  split at missing
  · contradiction
  split at missing
  · contradiction
  split at missing
  · contradiction
  rename_i zero
  split at missing
  · contradiction
  rename_i endWord
  obtain ⟨k,h⟩ := Option.ne_none_iff_exists'.mp zero
  obtain ⟨_,_,_,span⟩ := ok.extent 0 k h
  exact fun p hp => span p (Nat.zero_le _) (by omega)

theorem window (ok : Valid t) (back : ∀ p k, t.raw p = some k → k ∈ used)
    (pending : used.length < count) (fit : count ≤ 2^32) (b : UInt32) :
    ∃ p cost, candidate t b.toNat = some (p,cost) ∧ distance b.toNat p < count := by
  obtain ⟨v,width,small,hole⟩ := vacant ok back pending fit b
  cases h : candidate t b.toNat with
  | none => exact False.elim (full ok h v width hole)
  | some result =>
    obtain ⟨p,cost⟩ := result
    refine ⟨p,cost,rfl,?_⟩
    have first := (first_free ok (Nat.le_of_lt_succ b.toNat_lt) h).2.2.2
    by_cases late : distance b.toNat v < distance b.toNat p
    · exact False.elim (first v width late hole)
    omega

theorem scan_cost {rows : List Bytes} {cap out} (ok : Valid t)
    (pass : FundedDictionary.scan count cap t rows = some out) :
    out.steps ≤ t.steps + 4 * rows.length := by
  induction rows generalizing t with
  | nil =>
    cases pass
    simp
  | cons k ks ih =>
    obtain ⟨u,next,rest⟩ := Option.bind_eq_some_iff.mp pass
    have tail := ih (FundedIntervals.placed ok next).1 rest
    have bound : u.steps ≤ t.steps + 4 := by
      unfold place at next
      split at next
      · cases next; omega
      obtain ⟨⟨p,cost⟩,chosen,h⟩ := Option.bind_eq_some_iff.mp next
      have paid := (first_free ok (Nat.le_of_lt_succ (FundedLeaf.base k).toNat_lt) chosen).2.2.1
      dsimp only at h
      split at h
      · cases h
        simp only [FundedIntervals.insert]
        omega
      contradiction
    rw [List.length_cons]
    omega

theorem limit {rows : List Bytes} {cap : Nat} {r : Refusal} (fit : rows.length ≤ 2^32)
    (halt : run rows.length cap empty rows = .error r) :
    r.halt = ⟨.limit,cap+1⟩ ∧ cap < 4 * rows.length := by
  obtain ⟨pre,k,post,seq,pass,ok,live,width,error⟩ :=
    FundedCharge.stopped FundedIntervals.initial (Nat.zero_le _) (by decide) halt
  have pending : pre.length < rows.length := by rw [seq,List.length_append,List.length_cons]; omega
  have back : ∀ p key, r.committed.raw p = some key → key ∈ pre := by
    intro p key h
    have acquired := (ok.inverse key p).mpr h
    have seen := (FundedDictionary.scanned FundedIntervals.initial pass).2.1 key
    simpa [acquired,empty] using seen
  have fresh : r.committed.path k = none := by
    cases e : r.committed.path k with
    | none => rfl
    | some _ => simp [attempt,e] at error
  obtain ⟨p,cost,h,within⟩ := window ok back pending fit (FundedLeaf.base k)
  have costBound := (first_free ok (Nat.le_of_lt_succ (FundedLeaf.base k).toNat_lt) h).2.2.1
  have paid := scan_cost FundedIntervals.initial pass
  simp only [empty,Nat.zero_add] at paid
  have reason := (FundedCharge.refused ok fresh h within live width error).1
  rcases reason with ⟨_,eq,over⟩|⟨_,_,overflow⟩
  · exact ⟨eq,by omega⟩
  · omega

theorem sufficient (rows : List Bytes) (fit : rows.length ≤ 2^32)
    {cap} (funded : 4 * rows.length ≤ cap) :
    ∃ out, run rows.length cap empty rows = .ok out ∧ out.steps ≤ 4 * rows.length := by
  cases eq : run rows.length cap empty rows with
  | error r => exact False.elim (Nat.not_lt_of_ge funded (limit fit eq).2)
  | ok out =>
    have pass := FundedCharge.scan rows.length cap rows FundedIntervals.initial
      (Nat.zero_le _) (by decide)
    rw [eq] at pass
    have h : FundedDictionary.scan rows.length cap empty rows = some out := pass.symm
    exact ⟨out,rfl,by simpa [empty] using scan_cost FundedIntervals.initial h⟩

end Fastpq.Security.FundedWindow
