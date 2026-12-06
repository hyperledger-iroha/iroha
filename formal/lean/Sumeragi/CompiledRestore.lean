import Sumeragi.CompiledRestoreProgram

/-! Startup restore, from the generated `Core::restore`.

`restore` either halts with exactly one `halt` and nothing else (a corrupt or
foreign record, an inconsistent R5 record, a refused or halting recommit), or
writes the three classification fields of every key that has a read record,
reports the local faults, and enters `t + 1` exactly once, last. `t` is the
tip after a possible R5 install. Each key's fields are the compiled
`classify` of that key's record against `t`, case by case R2, R3, R4, R6. -/
namespace Sumeragi.CompiledRestore
open TipWindow (sat)

variable {σ : Type}

/-- The three writes of the classification loop for slot `i`. -/
def keyOps (t : UInt64) (i : Nat) (r : Option (Record σ)) : List (Op σ) :=
  [.setAbstain i (abstainBelow (classify r t)), .setUnanchored i (unanchored (classify r t)),
   .setRestore i (record (classify r t))]

def planOps (t : UInt64) : Nat → List (Option (Record σ)) → List (Op σ)
  | _, [] => []
  | i, r :: rs => keyOps t i r ++ planOps t (i + 1) rs

def planFaults (t : UInt64) : List (Option (Record σ)) → List LocalFault
  | [] => []
  | r :: rs => (localFault (classify r t)).toList ++ planFaults t rs

/-- The slot an operation writes, if it is a classification write. -/
def Op.slot : Op σ → Option Nat
  | .setAbstain i _ => some i
  | .setUnanchored i _ => some i
  | .setRestore i _ => some i
  | _ => none

/-- Operations that write startup signing state or enter a height. -/
def Op.Writes : Op σ → Prop
  | .setAbstain .. | .setUnanchored .. | .setRestore .. | .enterHeight .. => True
  | _ => False

theorem classifyLoop_eq (tip : UInt64) :
    ∀ (rs : List (Option (Record σ))) (ks : List Nat) (i : Nat) (ops : List (Op σ)) (fs : List LocalFault),
      rs.length ≤ ks.length →
      classifyLoop tip ks rs i ops fs = (ops ++ planOps tip i rs, fs ++ planFaults tip rs)
  | [], ks, i, ops, fs, _ => by cases ks <;> simp [classifyLoop, planOps, planFaults]
  | r :: rs, [], i, ops, fs, h => by simp at h
  | r :: rs, _ :: ks, i, ops, fs, h => by
      simp only [List.length_cons, Nat.add_le_add_iff_right] at h
      simp only [classifyLoop, classifyLoop_eq tip rs ks (i + 1) _ _ h, planOps, planFaults, keyOps,
        List.append_assoc]

theorem faultLoop_eq : ∀ (fs : List LocalFault) (ops : List (Op σ)),
    faultLoop fs ops = ops ++ fs.map .localFault
  | [], ops => by simp [faultLoop]
  | f :: fs, ops => by simp [faultLoop, faultLoop_eq fs]

theorem readLoop_error (core : CoreView σ) (decode : Nat → Except RecordError (Record σ)) :
    ∀ (ks : List Nat) (ss : List RecordState) (acc : List (Option (Record σ))) (ops : List (Op σ)),
      readLoop core decode ks ss acc = .error ops → ops = [.halt .safetyRecordCorrupt]
  | [], ss, acc, ops, h => by cases ss <;> simp [readLoop] at h
  | _ :: _, [], acc, ops, h => by simp [readLoop] at h
  | k :: ks, s :: ss, acc, ops, h => by
      simp only [readLoop] at h
      split at h
      · exact readLoop_error core decode ks ss _ ops h
      · cases h; rfl

theorem readLoop_ok (core : CoreView σ) (decode : Nat → Except RecordError (Record σ)) :
    ∀ (ks : List Nat) (ss : List RecordState) (acc rs : List (Option (Record σ))),
      readLoop core decode ks ss acc = .ok rs →
      ∃ ys, rs = acc ++ ys ∧ ys.length = min ks.length ss.length ∧
        ∀ i (h₁ : i < ks.length) (h₂ : i < ss.length) (h₃ : i < ys.length),
          readRecord decode core.instanceId ks[i] ss[i] = .ok ys[i]
  | [], ss, acc, rs, h => by
      cases ss <;> simp [readLoop] at h <;> exact ⟨[], by simp [h], by simp, by simp⟩
  | _ :: _, [], acc, rs, h => by simp [readLoop] at h; exact ⟨[], by simp [h], by simp, by simp⟩
  | k :: ks, s :: ss, acc, rs, h => by
      simp only [readLoop] at h
      split at h
      · rename_i v hv
        obtain ⟨ys, rfl, hl, hg⟩ := readLoop_ok core decode ks ss _ rs h
        refine ⟨v :: ys, by simp, by simp [hl, Nat.succ_min_succ], ?_⟩
        intro i h₁ h₂ h₃
        cases i with
        | zero => simpa using hv
        | succ j => simpa using hg j (by simpa using h₁) (by simpa using h₂) (by simpa using h₃)
      · simp at h

/-- Any key whose record fails `read_record` halts the Core with
`SafetyRecordCorrupt` and nothing else. -/
theorem corrupt_halts (core : CoreView σ) decode keys states recommit install
    (i : Nat) (h₁ : i < keys.length) (h₂ : i < states.length) (e : RecordError)
    (he : readRecord decode core.instanceId keys[i] states[i] = .error e) :
    restore core decode keys states recommit install = [.halt .safetyRecordCorrupt] := by
  have hread : ∀ (ks : List Nat) (ss : List RecordState) (acc : List (Option (Record σ))) i
      (h₁ : i < ks.length) (h₂ : i < ss.length) e,
      readRecord decode core.instanceId ks[i] ss[i] = .error e →
      readLoop core decode ks ss acc = .error [.halt .safetyRecordCorrupt] := by
    intro ks
    induction ks with
    | nil => intro _ _ i h₁; simp at h₁
    | cons k ks ih =>
      intro ss acc i h₁ h₂ e he
      cases ss with
      | nil => simp at h₂
      | cons s ss =>
        simp only [readLoop]
        cases i with
        | zero => simp at he; simp [he]
        | succ j =>
          split
          · exact ih ss _ j (by simpa using h₁) (by simpa using h₂) e (by simpa using he)
          · rfl
  simp only [restore, hread keys states [] i h₁ h₂ e he]

/-- Every outcome of `restore`. -/
theorem restore_cases (core : CoreView σ) decode keys states recommit install :
    (restore core decode keys states recommit install = [.halt .safetyRecordCorrupt] ∧
        ∃ ops, readLoop core decode keys states [] = .error ops) ∨
    ∃ rs, readLoop core decode keys states [] = .ok rs ∧
      ((∃ r, restore core decode keys states recommit install = [.halt r]) ∨
       (∃ qc, restore core decode keys states recommit install = [.installCommit qc] ∧
          (install qc).2.isSome) ∨
       (∃ pre t, restore core decode keys states recommit install =
            pre ++ planOps t 0 rs ++ (planFaults t rs).map .localFault ++ [.enterHeight (sat t 1) true] ∧
          ((pre = [] ∧ t = core.tipHeight) ∨
           (∃ qc, pre = [.installCommit qc] ∧ t = (install qc).1 ∧ (install qc).2 = none)))) := by
  rcases hr : readLoop core decode keys states [] with ops | rs
  · left
    have := readLoop_error core decode keys states [] ops hr
    subst this
    exact ⟨by simp [restore, hr], _, rfl⟩
  · right
    refine ⟨rs, rfl, ?_⟩
    have hlen : rs.length ≤ keys.length := by
      obtain ⟨ys, rfl, hl, -⟩ := readLoop_ok core decode keys states [] rs hr; simp [hl]; omega
    have hc := fun t => classifyLoop_eq (σ := σ) t rs keys 0 [] [] hlen
    simp only [restore, hr]
    split
    · right; right
      refine ⟨[], core.tipHeight, ?_, Or.inl ⟨rfl, rfl⟩⟩
      simp [hc, faultLoop_eq]
    · rename_i x _
      split
      · split
        · split
          · left; exact ⟨_, rfl⟩
          · rename_i cfg _
            split
            · rename_i qc _
              split
              · right; left; exact ⟨qc, rfl, by assumption⟩
              · right; right
                refine ⟨[.installCommit qc], (install qc).1, ?_, Or.inr ⟨qc, rfl, rfl, ?_⟩⟩
                · simp [hc, faultLoop_eq]
                · rename_i hh; simpa using hh
            · left; exact ⟨_, rfl⟩
        · left; exact ⟨_, rfl⟩
      · split
        · right; right
          refine ⟨[], core.tipHeight, ?_, Or.inl ⟨rfl, rfl⟩⟩
          simp [hc, faultLoop_eq]
        · split
          · split
            · left; exact ⟨_, rfl⟩
            · split
              · rename_i qc _
                split
                · right; left; exact ⟨qc, rfl, by assumption⟩
                · right; right
                  refine ⟨[.installCommit qc], (install qc).1, ?_, Or.inr ⟨qc, rfl, rfl, ?_⟩⟩
                  · simp [hc, faultLoop_eq]
                  · rename_i hh; simpa using hh
              · left; exact ⟨_, rfl⟩
          · left; exact ⟨_, rfl⟩

theorem planOps_slot (t : UInt64) :
    ∀ (rs : List (Option (Record σ))) (i : Nat) (op : Op σ), op ∈ planOps t i rs →
      ∃ j r, i ≤ j ∧ rs[j - i]? = some r ∧ op ∈ keyOps t j r
  | [], _, _, h => by simp [planOps] at h
  | r :: rs, i, op, h => by
      simp only [planOps, List.mem_append] at h
      rcases h with h | h
      · exact ⟨i, r, Nat.le_refl _, by simp, h⟩
      · obtain ⟨j, r', hj, hr, hm⟩ := planOps_slot t rs (i + 1) op h
        refine ⟨j, r', by omega, ?_, hm⟩
        have : j - i = (j - (i + 1)) + 1 := by omega
        rw [this]; simpa using hr

theorem keyOps_mem_slot {t : UInt64} {j : Nat} {r : Option (Record σ)} {op : Op σ}
    (h : op ∈ keyOps t j r) : op.slot = some j := by
  simp [keyOps] at h; rcases h with h | h | h <;> subst h <;> rfl

theorem keyOps_sub (t : UInt64) :
    ∀ (rs : List (Option (Record σ))) (i j : Nat) (hj : j < rs.length),
      keyOps t (i + j) rs[j] ⊆ planOps t i rs
  | [], _, _, hj => by simp at hj
  | r :: rs, i, 0, _ => by simp [planOps]
  | r :: rs, i, j + 1, hj => by
      intro op hop
      simp only [planOps, List.mem_append]
      right
      exact keyOps_sub t rs (i + 1) j (by simpa using hj) (by simpa [Nat.add_assoc, Nat.add_comm 1 j] using hop)

/-- Slot `i`'s classification writes are exactly `keyOps t i rs[i]`. -/
theorem slot_writes (t : UInt64) (rs : List (Option (Record σ))) (i : Nat) (hi : i < rs.length) :
    keyOps t i rs[i] ⊆ planOps t 0 rs ∧
    ∀ op ∈ planOps t 0 rs, op.slot = some i → op ∈ keyOps t i rs[i] := by
  refine ⟨by simpa using keyOps_sub t rs 0 i hi, ?_⟩
  intro op hop hs
  obtain ⟨j, r, -, hr, hm⟩ := planOps_slot t rs 0 op hop
  have := keyOps_mem_slot hm
  rw [hs] at this
  cases this
  simp at hr
  rw [List.getElem?_eq_getElem hi, Option.some_inj] at hr
  exact hr ▸ hm

theorem planOps_no_halt (t : UInt64) :
    ∀ (rs : List (Option (Record σ))) (i : Nat) (r : HaltReason), .halt r ∉ planOps t i rs
  | [], _, _ => by simp [planOps]
  | _ :: rs, i, r => by simp [planOps, keyOps, planOps_no_halt t rs (i + 1) r]

theorem planOps_no_enter (t : UInt64) :
    ∀ (rs : List (Option (Record σ))) (i : Nat) h l, .enterHeight h l ∉ planOps t i rs
  | [], _, _, _ => by simp [planOps]
  | _ :: rs, i, h, l => by simp [planOps, keyOps, planOps_no_enter t rs (i + 1) h l]

/-- A halt is the only operation: no classification write and no height entry. -/
theorem halt_only (core : CoreView σ) decode keys states recommit install (r : HaltReason)
    (h : .halt r ∈ restore core decode keys states recommit install) :
    restore core decode keys states recommit install = [.halt r] := by
  rcases restore_cases core decode keys states recommit install with ⟨he, -⟩ | ⟨rs, -, hc⟩
  · rw [he] at h ⊢; simp at h; rw [h]
  · rcases hc with ⟨r', he⟩ | ⟨qc, he, -⟩ | ⟨pre, t, he, hp⟩
    · rw [he] at h ⊢; simp at h; rw [h]
    · rw [he] at h; simp at h
    · exfalso
      rw [he] at h
      simp only [List.mem_append, List.mem_map, List.mem_singleton] at h
      rcases hp with ⟨rfl, -⟩ | ⟨qc, rfl, -⟩ <;>
        rcases h with ((h | h) | ⟨_, _, h⟩) | h <;> simp_all [planOps_no_halt]

/-- `enter_height(t + 1, true)` runs exactly once, last, whenever it runs. -/
theorem enter_last (core : CoreView σ) decode keys states recommit install (hh : UInt64) (late : Bool)
    (h : .enterHeight hh late ∈ restore core decode keys states recommit install) :
    late = true ∧ ∃ init, restore core decode keys states recommit install = init ++ [.enterHeight hh late] ∧
      ∀ op ∈ init, ∀ h' l', op ≠ .enterHeight h' l' := by
  rcases restore_cases core decode keys states recommit install with ⟨he, -⟩ | ⟨rs, -, hc⟩
  · rw [he] at h; simp at h
  · rcases hc with ⟨r', he⟩ | ⟨qc, he, -⟩ | ⟨pre, t, he, hp⟩
    · rw [he] at h; simp at h
    · rw [he] at h; simp at h
    · rw [he] at h ⊢
      have hpre : ∀ op ∈ pre, ∀ h' l', op ≠ .enterHeight h' l' := by
        rcases hp with ⟨rfl, -⟩ | ⟨qc, rfl, -⟩ <;> simp
      simp only [List.mem_append, List.mem_map, List.mem_singleton] at h
      have hlast : hh = sat t 1 ∧ late = true := by
        rcases h with ((h | h) | ⟨_, _, h⟩) | h
        · exact absurd rfl (hpre _ h hh late)
        · exact absurd h (planOps_no_enter t rs 0 hh late)
        · cases h
        · cases h; exact ⟨rfl, rfl⟩
      obtain ⟨rfl, rfl⟩ := hlast
      refine ⟨rfl, pre ++ planOps t 0 rs ++ (planFaults t rs).map .localFault, rfl, ?_⟩
      intro op hop h' l' heq
      subst heq
      simp only [List.mem_append, List.mem_map] at hop
      rcases hop with (h | h) | ⟨_, _, h⟩
      · exact hpre _ h h' l' rfl
      · exact planOps_no_enter t rs 0 h' l' h
      · cases h

/-! The four cases of `RestartPlan::classify` (`safety.rs`, R2/R3/R4/R6). -/

theorem keyOps_R2 (t : UInt64) (i : Nat) :
    keyOps t i (none : Option (Record σ)) = [.setAbstain i 0, .setUnanchored i true, .setRestore i none] ∧
    localFault (classify (none : Option (Record σ)) t) = some .recordMissing := by
  simp [keyOps, classify, abstainBelow, unanchored, record, localFault]

theorem keyOps_R3 (t : UInt64) (i : Nat) (r : Record σ) (h : r.height ≤ t) :
    keyOps t i (some r) = [.setAbstain i 0, .setUnanchored i false, .setRestore i none] ∧
    localFault (classify (some r) t) = none := by
  simp [keyOps, classify, abstainBelow, unanchored, record, localFault, h]

theorem keyOps_R4 (t : UInt64) (i : Nat) (r : Record σ) (h : ¬ r.height ≤ t) (h' : r.height = sat t 1) :
    keyOps t i (some r) = [.setAbstain i 0, .setUnanchored i false, .setRestore i (some r)] ∧
    localFault (classify (some r) t) = none := by
  rw [h'] at h
  simp [keyOps, classify, abstainBelow, unanchored, record, localFault, h, h']

theorem keyOps_R6 (t : UInt64) (i : Nat) (r : Record σ) (h : ¬ r.height ≤ t) (h' : r.height ≠ sat t 1) :
    keyOps t i (some r) = [.setAbstain i r.height, .setUnanchored i false, .setRestore i (some r)] ∧
    localFault (classify (some r) t) = some (.storeBehindRecord r.height) := by
  simp [keyOps, classify, abstainBelow, unanchored, record, localFault, h, h']

/-- In R6 the record lies at least two heights above the tip. -/
theorem R6_height (t : UInt64) (r : Record σ) (h : ¬ r.height ≤ t) (h' : r.height ≠ sat t 1) :
    t.toNat + 2 ≤ r.height.toNat := by
  have h1 : t.toNat < r.height.toNat := by
    have := UInt64.lt_iff_toNat_lt.mp (UInt64.not_le.mp h); exact this
  have hs : (sat t 1).toNat = t.toNat + 1 := by
    have : t.toNat + 1 < 2 ^ 64 := by have := r.height.toNat_lt; omega
    simp [TipWindow.sat, Nat.min_def]; split <;> omega
  have : r.height.toNat ≠ t.toNat + 1 := by
    intro he; exact h' (UInt64.toNat_inj.mp (by rw [he, hs]))
  omega

/-- The R4 record is the one `take_restore` selects at height `t + 1`. -/
theorem R4_due (t : UInt64) (r : Record σ) (h : ¬ r.height ≤ t) (h' : r.height = sat t 1) :
    (record (classify (some r) t)).filter (fun x => x.height == sat t 1) = some r := by
  rw [h'] at h
  simp [classify, record, h, h']

/-- Item 1 in one statement: on a normal return (the Core entered a height),
every read key's fields are the compiled classification of its record against
the final tip `t`, and `t + 1` is entered once, last. -/
theorem classified (core : CoreView σ) decode keys states recommit install (hh : UInt64) (late : Bool)
    (h : .enterHeight hh late ∈ restore core decode keys states recommit install) :
    ∃ rs t, readLoop core decode keys states [] = .ok rs ∧ hh = sat t 1 ∧ late = true ∧
      (t = core.tipHeight ∨ ∃ qc, .installCommit qc ∈ restore core decode keys states recommit install ∧
          t = (install qc).1) ∧
      rs.length = min keys.length states.length ∧
      (∀ i (h₁ : i < keys.length) (h₂ : i < states.length),
        ∃ (hi : i < rs.length), readRecord decode core.instanceId keys[i] states[i] = .ok rs[i] ∧
          keyOps t i rs[i] ⊆ restore core decode keys states recommit install ∧
          ∀ op ∈ restore core decode keys states recommit install, op.slot = some i → op ∈ keyOps t i rs[i]) := by
  rcases restore_cases core decode keys states recommit install with ⟨he, -⟩ | ⟨rs, hr, hc⟩
  · rw [he] at h; simp at h
  · rcases hc with ⟨r', he⟩ | ⟨qc, he, -⟩ | ⟨pre, t, he, hp⟩
    · rw [he] at h; simp at h
    · rw [he] at h; simp at h
    · obtain ⟨ys, hys, hl, hg⟩ := readLoop_ok core decode keys states [] rs hr
      simp only [List.nil_append] at hys
      subst hys
      have hpre : ∀ op ∈ pre, op.slot = none := by
        rcases hp with ⟨rfl, -⟩ | ⟨qc, rfl, -⟩ <;> simp [Op.slot]
      have hpre' : ∀ op ∈ pre, ∀ h' l', op ≠ .enterHeight h' l' := by
        rcases hp with ⟨rfl, -⟩ | ⟨qc, rfl, -⟩ <;> simp
      rw [he] at h
      simp only [List.mem_append, List.mem_map, List.mem_singleton] at h
      have hlast : hh = sat t 1 ∧ late = true := by
        rcases h with ((h | h) | ⟨_, _, h⟩) | h
        · exact absurd rfl (hpre' _ h hh late)
        · exact absurd h (planOps_no_enter t rs 0 hh late)
        · cases h
        · cases h; exact ⟨rfl, rfl⟩
      refine ⟨rs, t, hr, hlast.1, hlast.2, ?_, hl, ?_⟩
      · rcases hp with ⟨-, rfl⟩ | ⟨qc, rfl, rfl, -⟩
        · exact Or.inl rfl
        · exact Or.inr ⟨qc, by rw [he]; simp, rfl⟩
      · intro i h₁ h₂
        have hi : i < rs.length := by omega
        refine ⟨hi, hg i h₁ h₂ hi, ?_, ?_⟩
        · intro op hop; rw [he]; simp only [List.mem_append]
          exact Or.inl (Or.inl (Or.inr ((slot_writes t rs i hi).1 hop)))
        · intro op hop hs
          rw [he] at hop
          simp only [List.mem_append, List.mem_map, List.mem_singleton] at hop
          rcases hop with ((hop | hop) | ⟨_, _, hop⟩) | hop
          · rw [hpre _ hop] at hs; cases hs
          · exact (slot_writes t rs i hi).2 op hop hs
          · subst hop; cases hs
          · subst hop; cases hs

end Sumeragi.CompiledRestore
