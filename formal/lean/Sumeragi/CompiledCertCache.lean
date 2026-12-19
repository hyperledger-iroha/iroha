import Sumeragi.CompiledCertCacheProgram

/-! # Soundness of the compiled certificate cache

`CompiledCertCacheProgram` is generated from the reducer MIR. The cache holds digests
only, so a hit in `verify_qc_cached` or `verify_tc_cached` is sound exactly when every
digest inserted since the last `reset` came with a successful check of its certificate.

* `apply_mem`: one operation leaves a digest in the set only if it was there before or the
  operation inserted it under its guard (`Inserts`): a successful `verify_qc` on a miss, a
  successful `verify_tc`/`verify_tc_with_verified_high_qc` (the TC digest and its high
  PrepareQC digest), `cache_cert_qc` on the `form_qc` result, `try_form_tc` after
  `form_tc` returned `Ok`, or `restore_round` after `record_matches_tip` returned true.
* `member_run`: after `reset` (called only by `enter_height`, which starts a new height),
  every cached digest was inserted by an earlier operation of the same height under its
  guard.
* `verifyQc_accepted`, `verifyTc_accepted`: a `true` result of a cached verifier at that
  point is either the verifier's own success on this call, or a hit on a digest that an
  earlier operation of the height inserted under its guard.
* `Covered`: the predicate form used by the honest-member join (`CompiledLearn`,
  `CompiledJustify`). A `good` predicate on digests that every insertion establishes holds
  of every cached digest.

Equal digests are not equal certificates in this module. The join takes collision
resistance of `Qc::digest` and `TimeoutCert::digest` over the certificates of one run as an
explicit hypothesis. -/
namespace Sumeragi.CompiledCertCache

open CompiledCertCacheProgram

/-! ## Set facts of the compiled operations -/

theorem hit_fst (c : Cache) (d : Nat) : (hit c d).1 = decide (d ∈ c.set) := by
  unfold hit
  split <;> simp_all

theorem hit_set (c : Cache) (d : Nat) : (hit c d).2.set = c.set := by
  unfold hit
  split <;> rfl

theorem hit_eq_set {c : Cache} {d : Nat} {b : Bool} {c₁ : Cache} (h : hit c d = (b, c₁)) :
    c₁.set = c.set := by
  have := hit_set c d
  rw [h] at this
  exact this

theorem hit_eq_fst {c : Cache} {d : Nat} {b : Bool} {c₁ : Cache} (h : hit c d = (b, c₁)) :
    b = decide (d ∈ c.set) := by
  have := hit_fst c d
  rw [h] at this
  exact this

theorem setInsert_mem {s : List Nat} {d x : Nat} (h : x ∈ setInsert s d) : x ∈ s ∨ x = d := by
  unfold setInsert at h
  split at h
  · exact Or.inl h
  · rcases List.mem_cons.mp h with same | old
    · exact Or.inr same
    · exact Or.inl old

theorem evictFront_mem {c : Cache} {x : Nat} (h : x ∈ (evictFront c).set) : x ∈ c.set := by
  unfold evictFront at h
  split at h
  · exact h
  · exact List.mem_of_mem_erase h

/-- An insertion adds at most its argument. -/
theorem insert_mem {c : Cache} {d x : Nat} (h : x ∈ (CompiledCertCacheProgram.insert c d).set) :
    x ∈ c.set ∨ x = d := by
  unfold CompiledCertCacheProgram.insert at h
  split at h
  · exact Or.inl h
  · split at h
    · rename_i c₁ heq
      exact Or.inl (hit_eq_set heq ▸ h)
    · rename_i c₁ heq
      have step : ∀ y, y ∈ (({ c₁ with set := setInsert c₁.set d, order := c₁.order ++ [d] } : Cache)).set →
          y ∈ c.set ∨ y = d := by
        intro y hy
        rcases setInsert_mem hy with old | same
        · exact Or.inl (hit_eq_set heq ▸ old)
        · exact Or.inr same
      dsimp only at h
      split at h
      · exact step x (evictFront_mem h)
      · exact step x h

theorem reset_set (c : Cache) (cap : Nat) : (reset c cap).set = [] := rfl

theorem foldl_cacheCertQc_mem {l : List Nat} {c : Cache} {x : Nat}
    (h : x ∈ (l.foldl cacheCertQc c).set) : x ∈ c.set ∨ x ∈ l := by
  induction l generalizing c with
  | nil => exact Or.inl h
  | cons d rest ih =>
    rcases ih h with old | later
    · rcases insert_mem old with older | same
      · exact Or.inl older
      · exact Or.inr (List.mem_cons.mpr (Or.inl same))
    · exact Or.inr (List.mem_cons_of_mem d later)

/-! ## What each operation inserts -/

/-- The digests an operation inserts, with the guard under which it inserts them. -/
def Inserts : Op → Nat → Prop
  | .qc i, d => d = i.digest ∧ i.config = true ∧ i.verified = true
  | .tc i, d => (d = i.digest ∨ i.high = some d) ∧ (i.full = true ∨ i.withHigh = true)
  | .formedQc d', d => d = d'
  | .formedTc i, d => i.fresh = true ∧ i.enough = true ∧ i.formed = some d
  | .restore r, d => r.tipMatches = true ∧ r.signer = true ∧
      (r.lock = some d ∨ r.parent = some d ∨ r.highTc = some d)
  | .lookup _, _ => False

/-- The three shapes of a `verify_qc_cached` call: a refused guard, a hit, or a miss. -/
theorem verifyQc_cases (i : QcCall) (c : Cache) :
    verifyQcCached i c = (false, c) ∨
    (i.active = true ∧ i.qcEpoch = i.activeEpoch ∧ i.covers = true ∧ ∃ c₁,
      (hit c i.digest = (true, c₁) ∧ verifyQcCached i c = (true, c₁)) ∨
      (hit c i.digest = (false, c₁) ∧ verifyQcCached i c =
        if i.config && i.verified then (true, CompiledCertCacheProgram.insert c₁ i.digest)
        else (false, c₁))) := by
  rcases hres : hit c i.digest with ⟨b, c₁⟩
  cases ha : i.active
  · left; simp [verifyQcCached, ha]
  · by_cases he : i.qcEpoch = i.activeEpoch
    · cases hc : i.covers
      · left; simp [verifyQcCached, ha, he, hc]
      · right
        refine ⟨rfl, he, rfl, c₁, ?_⟩
        cases b
        · right
          refine ⟨rfl, ?_⟩
          cases hcfg : i.config <;> cases hv : i.verified <;>
            simp [verifyQcCached, ha, he, hc, hres, hcfg, hv]
        · left
          exact ⟨rfl, by simp [verifyQcCached, ha, he, hc, hres]⟩
    · left; simp [verifyQcCached, ha, he]

/-- The three shapes of a `verify_tc_cached` call: a refused guard, a hit, or a miss. -/
theorem verifyTc_cases (i : TcCall) (c : Cache) :
    verifyTcCached i c = (false, c) ∨
    (i.awaiting = false ∧ i.tcHeight = i.height ∧ i.tcEpoch = i.cfgEpoch ∧ ∃ c₁,
      (hit c i.digest = (true, c₁) ∧ verifyTcCached i c = (true, c₁)) ∨
      (hit c i.digest = (false, c₁) ∧ verifyTcCached i c =
        if (if highCached i c₁ then i.withHigh else i.full) then
          (true, CompiledCertCacheProgram.insert
            (match i.high with | some h => CompiledCertCacheProgram.insert c₁ h | none => c₁) i.digest)
        else (false, c₁))) := by
  rcases hres : hit c i.digest with ⟨b, c₁⟩
  cases ha : i.awaiting
  · by_cases hh : i.tcHeight = i.height
    · by_cases he : i.tcEpoch = i.cfgEpoch
      · right
        refine ⟨rfl, hh, he, c₁, ?_⟩
        have guards : verifyTcCached i c = match hit c i.digest with
            | (true, c₁) => (true, c₁)
            | (false, c₁) =>
              if (if highCached i c₁ then i.withHigh else i.full) then
                (true, CompiledCertCacheProgram.insert
                  (match i.high with | some h => CompiledCertCacheProgram.insert c₁ h | none => c₁)
                  i.digest)
              else (false, c₁) := by
          rw [verifyTcCached, if_neg (by simp [ha]), if_neg (by simp [hh]), if_neg (by simp [he])]
          rfl
        rw [hres] at guards
        cases b
        · exact Or.inr ⟨rfl, guards⟩
        · exact Or.inl ⟨rfl, guards⟩
      · left; simp [verifyTcCached, ha, hh, he]
    · left; simp [verifyTcCached, ha, hh]
  · left; simp [verifyTcCached, ha]

theorem verifyQc_mem {i : QcCall} {c : Cache} {x : Nat} (h : x ∈ (verifyQcCached i c).2.set) :
    x ∈ c.set ∨ Inserts (.qc i) x := by
  rcases verifyQc_cases i c with refused | ⟨_, _, _, c₁, ⟨heq, hv⟩ | ⟨heq, hv⟩⟩
  · rw [refused] at h; exact Or.inl h
  · rw [hv] at h; exact Or.inl (hit_eq_set heq ▸ h)
  · rw [hv] at h
    cases hcv : (i.config && i.verified)
    · rw [hcv] at h; exact Or.inl (hit_eq_set heq ▸ h)
    · rw [hcv] at h
      obtain ⟨config, verified⟩ := Bool.and_eq_true_iff.mp hcv
      rcases insert_mem h with old | same
      · exact Or.inl (hit_eq_set heq ▸ old)
      · exact Or.inr ⟨same, config, verified⟩

theorem verifyTc_mem {i : TcCall} {c : Cache} {x : Nat} (h : x ∈ (verifyTcCached i c).2.set) :
    x ∈ c.set ∨ Inserts (.tc i) x := by
  rcases verifyTc_cases i c with refused | ⟨_, _, _, c₁, ⟨heq, hv⟩ | ⟨heq, hv⟩⟩
  · rw [refused] at h; exact Or.inl h
  · rw [hv] at h; exact Or.inl (hit_eq_set heq ▸ h)
  · rw [hv] at h
    cases hok : (if highCached i c₁ then i.withHigh else i.full)
    · rw [hok] at h; exact Or.inl (hit_eq_set heq ▸ h)
    · rw [hok] at h
      have checked : i.full = true ∨ i.withHigh = true := by
        by_cases cached : highCached i c₁ = true
        · rw [if_pos cached] at hok; exact Or.inr hok
        · rw [if_neg cached] at hok; exact Or.inl hok
      rcases insert_mem h with inner | same
      · cases hh : i.high with
        | none =>
          rw [hh] at inner
          exact Or.inl (hit_eq_set heq ▸ inner)
        | some hd =>
          rw [hh] at inner
          rcases insert_mem inner with old | same
          · exact Or.inl (hit_eq_set heq ▸ old)
          · exact Or.inr ⟨Or.inr (by rw [hh, same]), checked⟩
      · exact Or.inr ⟨Or.inl same, checked⟩

/-- One operation keeps a digest only if it was cached before or it inserted it under its
guard. -/
theorem apply_mem {o : Op} {c : Cache} {x : Nat} (h : x ∈ (o.apply c).set) :
    x ∈ c.set ∨ Inserts o x := by
  cases o with
  | qc i => exact verifyQc_mem h
  | tc i => exact verifyTc_mem h
  | formedQc d =>
    rcases insert_mem h with old | same
    · exact Or.inl old
    · exact Or.inr same
  | formedTc i =>
    simp only [Op.apply, formTcCache] at h
    split at h
    · exact Or.inl h
    · split at h
      · exact Or.inl h
      · rename_i stale incomplete
        split at h
        · rename_i d formed
          rcases insert_mem h with old | same
          · exact Or.inl old
          · exact Or.inr ⟨by simpa using stale, by simpa using incomplete, same ▸ formed⟩
        · exact Or.inl h
  | restore r =>
    simp only [Op.apply, restoreCache] at h
    split at h
    · exact Or.inl h
    · split at h
      · exact Or.inl h
      · rename_i unmatched unsigned
        have guard : r.tipMatches = true ∧ r.signer = true := ⟨by simpa using unmatched, by simpa using unsigned⟩
        have listed : ∀ y, y ∈ (List.foldl cacheCertQc c (r.lock.toList ++ r.parent.toList)).set →
            y ∈ c.set ∨ Inserts (.restore r) y := by
          intro y hy
          rcases foldl_cacheCertQc_mem hy with old | listed
          · exact Or.inl old
          · rcases List.mem_append.mp listed with fromLock | fromParent
            · exact Or.inr ⟨guard.1, guard.2, Or.inl (Option.mem_toList.mp fromLock)⟩
            · exact Or.inr ⟨guard.1, guard.2, Or.inr (Or.inl (Option.mem_toList.mp fromParent))⟩
        split at h
        · rename_i d high
          rcases insert_mem h with old | same
          · exact listed x old
          · exact Or.inr ⟨guard.1, guard.2, Or.inr (Or.inr (same ▸ high))⟩
        · exact listed x h
  | lookup d => exact Or.inl h

/-! ## Covered caches -/

/-- Every cached digest satisfies `good`. -/
def Covered (good : Nat → Prop) (c : Cache) : Prop := ∀ d ∈ c.set, good d

theorem covered_reset (good : Nat → Prop) (c : Cache) (cap : Nat) : Covered good (reset c cap) := by
  intro d member
  simp [reset] at member

theorem covered_apply {good : Nat → Prop} {o : Op} {c : Cache} (covered : Covered good c)
    (inserted : ∀ d, Inserts o d → good d) : Covered good (o.apply c) := by
  intro d member
  rcases apply_mem member with old | fresh
  · exact covered d old
  · exact inserted d fresh

theorem covered_run {good : Nat → Prop} {ops : List Op} {c : Cache} (covered : Covered good c)
    (inserted : ∀ o ∈ ops, ∀ d, Inserts o d → good d) : Covered good (run c ops) := by
  induction ops generalizing c with
  | nil => exact covered
  | cons o rest ih =>
    exact ih (covered_apply covered (inserted o (List.mem_cons_self ..)))
      (fun o' member => inserted o' (List.mem_cons_of_mem o member))

theorem covered_hit {good : Nat → Prop} {c : Cache} (covered : Covered good c) (d : Nat) :
    Covered good (hit c d).2 := by
  intro x member
  rw [hit_set] at member
  exact covered x member

/-- After `reset`, every cached digest was inserted by an earlier operation of the same
height under its guard. -/
theorem member_run {c : Cache} {cap : Nat} {ops : List Op} {d : Nat}
    (member : d ∈ (run (reset c cap) ops).set) : ∃ o ∈ ops, Inserts o d :=
  covered_run (good := fun d => ∃ o ∈ ops, Inserts o d) (covered_reset _ c cap)
    (fun o member _ inserted => ⟨o, member, inserted⟩) d member

/-! ## Results of the cached verifiers -/

/-- A `true` result of `verify_qc_cached`: the guards held, and the digest was cached or
the verifier ran on this call and returned `Ok`. -/
theorem verifyQc_true {i : QcCall} {c : Cache} (ok : (verifyQcCached i c).1 = true) :
    i.active = true ∧ i.qcEpoch = i.activeEpoch ∧ i.covers = true ∧
      (i.digest ∈ c.set ∨ (i.digest ∉ c.set ∧ i.config = true ∧ i.verified = true)) := by
  rcases verifyQc_cases i c with refused | ⟨active, epoch, covers, c₁, ⟨heq, hv⟩ | ⟨heq, hv⟩⟩
  · rw [refused] at ok; exact absurd ok (by simp)
  · exact ⟨active, epoch, covers, Or.inl (by simpa using hit_eq_fst heq)⟩
  · rw [hv] at ok
    have miss : i.digest ∉ c.set := by simpa using (hit_eq_fst heq).symm
    cases hcv : (i.config && i.verified)
    · rw [hcv] at ok; exact absurd ok (by simp)
    · obtain ⟨config, verified⟩ := Bool.and_eq_true_iff.mp hcv
      exact ⟨active, epoch, covers, Or.inr ⟨miss, config, verified⟩⟩

/-- A `true` result of `verify_tc_cached`: the guards held, and the TC digest was cached, or
`verify_tc` returned `Ok`, or the high PrepareQC digest was cached and
`verify_tc_with_verified_high_qc` returned `Ok`. -/
theorem verifyTc_true {i : TcCall} {c : Cache} (ok : (verifyTcCached i c).1 = true) :
    i.awaiting = false ∧ i.tcHeight = i.height ∧ i.tcEpoch = i.cfgEpoch ∧
      (i.digest ∈ c.set ∨
        (i.digest ∉ c.set ∧ ((∃ h, i.high = some h ∧ h ∈ c.set ∧ i.withHigh = true) ∨
          (highCached i c = false ∧ i.full = true)))) := by
  rcases verifyTc_cases i c with refused | ⟨awaiting, height, epoch, c₁, ⟨heq, hv⟩ | ⟨heq, hv⟩⟩
  · rw [refused] at ok; exact absurd ok (by simp)
  · exact ⟨awaiting, height, epoch, Or.inl (by simpa using hit_eq_fst heq)⟩
  · rw [hv] at ok
    have miss : i.digest ∉ c.set := by simpa using (hit_eq_fst heq).symm
    have same : c₁.set = c.set := hit_eq_set heq
    have hc : contains c₁ = contains c := by
      funext d; simp only [contains, same]
    have cached_eq : highCached i c₁ = highCached i c := by
      simp only [highCached, hc]
    refine ⟨awaiting, height, epoch, Or.inr ⟨miss, ?_⟩⟩
    cases hok : (if highCached i c₁ then i.withHigh else i.full)
    · rw [hok] at ok; exact absurd ok (by simp)
    · by_cases cached : highCached i c₁ = true
      · rw [if_pos cached] at hok
        rw [cached_eq] at cached
        simp only [highCached, contains, Option.any_eq_true, decide_eq_true_eq] at cached
        obtain ⟨h, hh, member⟩ := cached
        exact Or.inl ⟨h, hh, member, hok⟩
      · rw [if_neg cached] at hok
        rw [cached_eq] at cached
        exact Or.inr ⟨by simpa using cached, hok⟩

/-- `verify_qc_cached` returned `true` at a point of the height: the verifier returned `Ok`
on this call, or an earlier operation of the same height inserted the digest under its
guard. -/
theorem verifyQc_accepted {c : Cache} {cap : Nat} {ops : List Op} {i : QcCall}
    (ok : (verifyQcCached i (run (reset c cap) ops)).1 = true) :
    (∃ o ∈ ops, Inserts o i.digest) ∨ (i.config = true ∧ i.verified = true) := by
  obtain ⟨_, _, _, found | ⟨_, config, verified⟩⟩ := verifyQc_true ok
  · exact Or.inl (member_run found)
  · exact Or.inr ⟨config, verified⟩

/-- `verify_tc_cached` returned `true` at a point of the height: `verify_tc` returned `Ok` on
this call, or `verify_tc_with_verified_high_qc` returned `Ok` on this call and an earlier
operation inserted the high PrepareQC digest, or an earlier operation inserted the TC digest. -/
theorem verifyTc_accepted {c : Cache} {cap : Nat} {ops : List Op} {i : TcCall}
    (ok : (verifyTcCached i (run (reset c cap) ops)).1 = true) :
    (∃ o ∈ ops, Inserts o i.digest) ∨ i.full = true ∨
      (i.withHigh = true ∧ ∃ h, i.high = some h ∧ ∃ o ∈ ops, Inserts o h) := by
  obtain ⟨_, _, _, found | ⟨_, ⟨h, hh, member, withHigh⟩ | ⟨_, full⟩⟩⟩ := verifyTc_true ok
  · exact Or.inl (member_run found)
  · exact Or.inr (Or.inr ⟨withHigh, h, hh, member_run member⟩)
  · exact Or.inr (Or.inl full)

/-- `Covered` is preserved by `verify_qc_cached` when a successful verifier call establishes
`good` of the digest. -/
theorem covered_verifyQc {good : Nat → Prop} {i : QcCall} {c : Cache} (covered : Covered good c)
    (verified : i.verified = true → good i.digest) : Covered good (verifyQcCached i c).2 :=
  covered_apply (o := .qc i) covered fun _ ⟨same, _, ok⟩ => same ▸ verified ok

/-- `Covered` is preserved by `verify_tc_cached` when each successful verifier result
establishes `good` of what it inserts. On the `verify_tc_with_verified_high_qc` path the
high PrepareQC digest is cached, so it is already `good`. -/
theorem covered_verifyTc {good : Nat → Prop} {i : TcCall} {c : Cache} (covered : Covered good c)
    (full : i.full = true → good i.digest ∧ ∀ h, i.high = some h → good h)
    (withHigh : ∀ h, i.high = some h → good h → i.withHigh = true → good i.digest) :
    Covered good (verifyTcCached i c).2 := by
  intro x member
  rcases verifyTc_cases i c with refused | ⟨_, _, _, c₁, ⟨heq, hv⟩ | ⟨heq, hv⟩⟩
  · rw [refused] at member; exact covered x member
  · rw [hv] at member; exact covered x (hit_eq_set heq ▸ member)
  · rw [hv] at member
    have same : c₁.set = c.set := hit_eq_set heq
    cases hok : (if highCached i c₁ then i.withHigh else i.full)
    · rw [hok] at member; exact covered x (same ▸ member)
    · rw [hok] at member
      have inserted : x ∈ c₁.set ∨ x = i.digest ∨ i.high = some x := by
        rcases insert_mem member with inner | same
        · cases hh : i.high with
          | none => rw [hh] at inner; exact Or.inl inner
          | some hd =>
            rw [hh] at inner
            rcases insert_mem inner with old | same
            · exact Or.inl old
            · exact Or.inr (Or.inr (by rw [same]))
        · exact Or.inr (Or.inl same)
      by_cases cached : highCached i c₁ = true
      · rw [if_pos cached] at hok
        simp only [highCached, contains, Option.any_eq_true, decide_eq_true_eq] at cached
        obtain ⟨h, hh, inCache⟩ := cached
        have goodH : good h := covered h (same ▸ inCache)
        rcases inserted with old | isTc | isHigh
        · exact covered x (same ▸ old)
        · exact isTc ▸ withHigh h hh goodH hok
        · rw [hh] at isHigh
          cases isHigh
          exact goodH
      · rw [if_neg cached] at hok
        obtain ⟨goodTc, goodHigh⟩ := full hok
        rcases inserted with old | isTc | isHigh
        · exact covered x (same ▸ old)
        · exact isTc ▸ goodTc
        · exact goodHigh x isHigh

/-! ## A run at one height -/

namespace Example

/-- Capacity `4 * n` for four validators. -/
def start : Cache := reset ⟨[7], [7], 3⟩ 16

/-- A QC with digest 5 is verified on a miss and cached; a later call with the same digest
hits. A TC with digest 9 whose high PrepareQC has digest 5 is then accepted through the
cached high PrepareQC. -/
def first : QcCall := ⟨true, 2, 2, true, 5, true, true⟩
def again : QcCall := ⟨true, 2, 2, true, 5, true, false⟩
def tc : TcCall := ⟨false, 3, 3, 2, 2, 9, some 5, false, true⟩

theorem first_ok : (verifyQcCached first start).1 = true := by decide
theorem again_hits : (verifyQcCached again (run start [.qc first])).1 = true := by decide
theorem tc_ok : (verifyTcCached tc (run start [.qc first, .qc again])).1 = true := by decide

/-- The hit is attributed to the earlier successful verification. -/
theorem again_attributed : ∃ o ∈ [Op.qc first], Inserts o again.digest := by
  rcases verifyQc_accepted (c := ⟨[7], [7], 3⟩) (cap := 16) (ops := [.qc first]) again_hits with found | ⟨_, bad⟩
  · exact found
  · exact absurd bad (by decide)

/-- The TC is accepted with `verify_tc` refused and the high PrepareQC digest attributed to
the first verification. -/
theorem tc_attributed : ∃ h, tc.high = some h ∧ ∃ o ∈ [Op.qc first, .qc again], Inserts o h := by
  rcases verifyTc_accepted (c := ⟨[7], [7], 3⟩) (cap := 16) (ops := [.qc first, .qc again]) tc_ok with
    ⟨o, member, inserted⟩ | full | ⟨_, found⟩
  · simp only [List.mem_cons, List.mem_nil_iff, or_false] at member
    rcases member with rfl | rfl <;> simp [Inserts, tc, first, again] at inserted
  · exact absurd full (by decide)
  · exact found

end Example

end Sumeragi.CompiledCertCache
