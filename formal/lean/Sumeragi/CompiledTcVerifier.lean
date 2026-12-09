import Sumeragi.CompiledTcVerifierProgram
import Sumeragi.CompiledVerifier
import Sumeragi.CompiledJustify

/-! # The compiled TC verifier

Theorems over `CompiledTcVerifierProgram`, the projection of the reviewed MIR of
`Verifier::verify_tc_inner`, `verify_tc`, `verify_tc_with_verified_high_qc` and
`TimeoutCert::max_hq`.

* `verifyTcInner_ok`: an `Ok` return means the instance and complete epoch match, there are
  exactly `q(n)` entries, the entry scan succeeded with signer groups `g`, the attached-QC
  check passed, and `verify_aggregate_multi` accepted the timeout preimages of `g`.
* `scan_ok`: a successful scan has strictly increasing signer indices, all in range, every
  `hq ≤ view`, and each entry's key in the group of its `hq`.
* `maxHq_none`, `maxHq_some`: `max_hq` is the greatest reported `hq`.
* For a compiled TC that `Denotes` an abstract `CompiledJustify.Tc`, the `TcContract` fields
  `quorum`, `bounded`, `upper`, `attained` (also in the form `HonestTimeoutCert.attained`
  states), `highKind` and `highOk`, each from an `Ok` return (`highOk` only for
  `check_high_qc = true`; `verifyTcInner_unchecked` shows the other value makes no
  aggregate call).
-/
namespace Sumeragi.CompiledTcVerifier

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledVerifier

theorem isOk_iff {r : Except CertError Unit} : isOk r = true ↔ r = .ok () := by
  cases r with
  | ok u => cases u; simp [isOk]
  | error e => simp [isOk]

/-! ## The top-level checks -/

/-- **`verify_tc_inner`, in order.** -/
theorem verifyTcInner_ok {v : Verifier} {agg : Aggregate} {multi : MultiAggregate}
    {tmo : TmoArgs → List UInt8} {tc : CompiledTcVerifierProgram.TimeoutCert} {b : Bool}
    (ok : verifyTcInner v agg multi tmo tc b = .ok ()) :
    tc.instanceId = v.instanceId ∧ tc.epoch = v.epoch ∧ tc.epochContext = v.epochContext ∧
      tc.entries.length = committeeQ v.members.length ∧
      ∃ g, scan v.members tc.view none [] tc.entries = .ok g ∧ highCheck v agg tc b = .ok () ∧
        multi (tmoGroups tmo tc g) tc.aggSig = true := by
  unfold verifyTcInner at ok
  by_cases ninst : ¬tc.instanceId = v.instanceId
  · simp [ninst] at ok
  rw [if_neg ninst] at ok
  cases ep : epochEq tc.epoch tc.epochContext v.epoch v.epochContext with
  | false => simp [ep] at ok
  | true =>
    obtain ⟨e, c⟩ := epochEq_iff.mp ep
    simp only [ep, Bool.not_true, Bool.false_eq_true, ite_false] at ok
    by_cases few : tc.entries.length < committeeQ v.members.length
    · simp [few] at ok
    rw [if_neg few] at ok
    by_cases many : tc.entries.length > committeeQ v.members.length
    · simp [many] at ok
    rw [if_neg many] at ok
    cases sc : scan v.members tc.view none [] tc.entries with
    | error err => simp [sc] at ok
    | ok g =>
      cases hc : highCheck v agg tc b with
      | error err => simp [sc, hc] at ok
      | ok u =>
        cases u
        cases m : multi (tmoGroups tmo tc g) tc.aggSig with
        | false => simp [sc, hc, m] at ok
        | true => exact ⟨Classical.not_not.mp ninst, e, c, by omega, g, rfl, rfl, by simp [m]⟩

/-- `verify_tc_with_verified_high_qc` makes no aggregate QC call: its verdict does not depend
on the `verify_aggregate` backend. -/
theorem verifyTcInner_unchecked (v : Verifier) (agg agg' : Aggregate) (multi : MultiAggregate)
    (tmo : TmoArgs → List UInt8) (tc : CompiledTcVerifierProgram.TimeoutCert) :
    verifyTcInner v agg multi tmo tc false = verifyTcInner v agg' multi tmo tc false := by
  have same : highCheck v agg tc false = highCheck v agg' tc false := by
    unfold highCheck
    split <;> simp
  unfold verifyTcInner
  rw [same]

/-! ## Signer groups -/

/-- Every group of `g` survives in `g'` with at least its keys. -/
def Covers (g g' : Groups) : Prop := ∀ x ∈ g, ∃ pks, (x.1, pks) ∈ g' ∧ ∀ y ∈ x.2, y ∈ pks

theorem Covers.refl (g : Groups) : Covers g g := fun x m => ⟨x.2, m, fun _ y => y⟩

theorem Covers.trans {g g' g'' : Groups} (a : Covers g g') (b : Covers g' g'') : Covers g g'' := by
  intro x m
  obtain ⟨pks, m', sub⟩ := a x m
  obtain ⟨pks', m'', sub'⟩ := b (x.1, pks) m'
  exact ⟨pks', m'', fun y hy => sub' y (sub y hy)⟩

theorem groupPush_covers (g : Groups) (k : Key) (pk : Nat) : Covers g (groupPush g k pk) := by
  induction g with
  | nil => intro x m; simp at m
  | cons hd rest ih =>
    obtain ⟨k', pks⟩ := hd
    intro x m
    unfold groupPush
    by_cases same : k' = k
    · rw [if_pos same]
      rcases List.mem_cons.mp m with rfl | inner
      · exact ⟨pks ++ [pk], List.mem_cons_self .., fun y hy => List.mem_append_left _ hy⟩
      · exact ⟨x.2, List.mem_cons_of_mem _ inner, fun _ y => y⟩
    · rw [if_neg same]
      by_cases lt : keyLt k k' = true
      · rw [if_pos lt]
        exact ⟨x.2, List.mem_cons_of_mem _ m, fun _ y => y⟩
      · rw [if_neg lt]
        rcases List.mem_cons.mp m with rfl | inner
        · exact ⟨pks, List.mem_cons_self .., fun _ y => y⟩
        · obtain ⟨pks', m', sub⟩ := ih x inner
          exact ⟨pks', List.mem_cons_of_mem _ m', sub⟩

theorem groupPush_adds (g : Groups) (k : Key) (pk : Nat) :
    ∃ pks, (k, pks) ∈ groupPush g k pk ∧ pk ∈ pks := by
  induction g with
  | nil => exact ⟨[pk], by simp [groupPush], by simp⟩
  | cons hd rest ih =>
    obtain ⟨k', pks⟩ := hd
    unfold groupPush
    by_cases same : k' = k
    · rw [if_pos same]
      subst same
      exact ⟨pks ++ [pk], List.mem_cons_self .., by simp⟩
    · rw [if_neg same]
      by_cases lt : keyLt k k' = true
      · rw [if_pos lt]
        exact ⟨[pk], List.mem_cons_self .., by simp⟩
      · rw [if_neg lt]
        obtain ⟨pks', m', sub⟩ := ih
        exact ⟨pks', List.mem_cons_of_mem _ m', sub⟩

/-! ## The entry scan -/

/-- **The entry loop.** A successful scan from `previous` and groups `g` has signer indices
above `previous` and strictly increasing, each in range, each `hq ≤ view`, each entry's key in
the output group of its signed `(hq, load)`, and keeps every input group. -/
theorem scan_ok {members : List Nat} {view : UInt64} :
    ∀ {entries : List TcEntry} {prev : Option Nat} {g g' : Groups},
      scan members view prev g entries = .ok g' →
      (∀ e ∈ entries, ∀ p, prev = some p → p < e.signer) ∧
      entries.Pairwise (fun a b => a.signer < b.signer) ∧
      (∀ e ∈ entries, ∃ k, members[e.signer]? = some k) ∧
      (∀ e ∈ entries, ∀ x, e.hq = some x → x ≤ view) ∧
      (∀ e ∈ entries, ∀ k, members[e.signer]? = some k → ∃ pks, ((e.hq, e.load), pks) ∈ g' ∧ k ∈ pks) ∧
      Covers g g' := by
  intro entries
  induction entries with
  | nil =>
    intro prev g g' ok
    simp only [scan, Except.ok.injEq] at ok
    subst ok
    exact ⟨by simp, List.Pairwise.nil, by simp, by simp, by simp, Covers.refl g⟩
  | cons e rest ih =>
    intro prev g g' ok
    unfold scan at ok
    by_cases order : prev.any (fun p => decide (e.signer ≤ p)) = true
    · rw [if_pos order] at ok
      cases ok
    rw [if_neg order] at ok
    cases look : members[e.signer]? with
    | none => simp [look] at ok
    | some pk =>
      simp only [look] at ok
      by_cases above : e.hq.any (fun hq => decide (hq > view)) = true
      · rw [if_pos above] at ok
        cases ok
      rw [if_neg above] at ok
      by_cases wide : (!CompiledSignerKeys.widthOK members.length e.load) = true
      · rw [if_pos wide] at ok
        cases ok
      rw [if_neg wide] at ok
      obtain ⟨gt, pw, keys, hqs, groups, covers⟩ := ih ok
      have prevLt : ∀ p, prev = some p → p < e.signer := by
        intro p hp
        subst hp
        simp only [Option.any_some, decide_eq_true_eq] at order
        omega
      have hqLe : ∀ x, e.hq = some x → x ≤ view := by
        intro x hx
        rw [hx] at above
        simp only [Option.any_some, decide_eq_true_eq] at above
        rw [UInt64.le_iff_toNat_le]
        rw [gt_iff_lt, UInt64.lt_iff_toNat_lt] at above
        omega
      refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
      · intro e' m p hp
        rcases List.mem_cons.mp m with rfl | inner
        · exact prevLt p hp
        · have := gt e' inner e.signer rfl
          have := prevLt p hp
          omega
      · exact List.Pairwise.cons (fun e' m => gt e' m e.signer rfl) pw
      · intro e' m
        rcases List.mem_cons.mp m with rfl | inner
        · exact ⟨pk, look⟩
        · exact keys e' inner
      · intro e' m
        rcases List.mem_cons.mp m with rfl | inner
        · exact hqLe
        · exact hqs e' inner
      · intro e' m k hk
        rcases List.mem_cons.mp m with rfl | inner
        · rw [look] at hk
          cases hk
          obtain ⟨pks, mem, has⟩ := groupPush_adds g (e'.hq, e'.load) pk
          obtain ⟨pks', mem', sub⟩ := covers _ mem
          exact ⟨pks', mem', sub _ has⟩
        · exact groups e' inner k hk
      · exact (groupPush_covers g (e.hq, e.load) pk).trans covers

/-- **Malformed loads are rejected (§6.7).** Every entry of a successful scan carries a
well-formed `Bitmap(n)`: exactly `⌈n/8⌉` bytes and no padding bit set. -/
theorem scan_width {members : List Nat} {view : UInt64} :
    ∀ {entries : List TcEntry} {prev : Option Nat} {g g' : Groups},
      scan members view prev g entries = .ok g' →
      ∀ e ∈ entries, CompiledSignerKeys.widthOK members.length e.load = true := by
  intro entries
  induction entries with
  | nil => intro _ _ _ _ e m; cases m
  | cons e rest ih =>
    intro prev g g' ok e' m
    unfold scan at ok
    by_cases order : prev.any (fun p => decide (e.signer ≤ p)) = true
    · rw [if_pos order] at ok
      cases ok
    rw [if_neg order] at ok
    cases look : members[e.signer]? with
    | none => simp [look] at ok
    | some pk =>
      simp only [look] at ok
      by_cases above : e.hq.any (fun hq => decide (hq > view)) = true
      · rw [if_pos above] at ok
        cases ok
      rw [if_neg above] at ok
      by_cases wide : (!CompiledSignerKeys.widthOK members.length e.load) = true
      · rw [if_pos wide] at ok
        cases ok
      rw [if_neg wide] at ok
      rcases List.mem_cons.mp m with rfl | inner
      · simpa using wide
      · exact ih ok e' inner

/-! ## `max_hq` -/

private def step (acc : Option UInt64) (x : UInt64) : Option UInt64 :=
  some (match acc with | none => x | some a => if a ≤ x then x else a)

private theorem maxHq_fold (es : List TcEntry) : maxHq es = (es.filterMap TcEntry.hq).foldl step none := rfl

private theorem step_ge (acc : Option UInt64) (x : UInt64) :
    ∃ s, step acc x = some s ∧ x ≤ s ∧ (∀ a, acc = some a → a ≤ s) ∧ (s = x ∨ acc = some s) := by
  cases acc with
  | none => exact ⟨x, rfl, UInt64.le_refl x, by simp, Or.inl rfl⟩
  | some a =>
    by_cases le : a ≤ x
    · refine ⟨x, by simp [step, le], UInt64.le_refl x, ?_, Or.inl rfl⟩
      intro a' h
      cases h
      exact le
    · refine ⟨a, by simp [step, le], ?_, ?_, Or.inr rfl⟩
      · rw [UInt64.le_iff_toNat_le] at le ⊢
        omega
      · intro a' h
        cases h
        exact UInt64.le_refl _

private theorem fold_none : ∀ (xs : List UInt64) (acc : Option UInt64),
    xs.foldl step acc = none → acc = none ∧ xs = []
  | [], acc, h => ⟨h, rfl⟩
  | x :: rest, acc, h => by
    obtain ⟨s, hs, _⟩ := step_ge acc x
    have := (fold_none rest (step acc x) h).1
    rw [hs] at this
    cases this

private theorem fold_some : ∀ (xs : List UInt64) (acc : Option UInt64) (m : UInt64),
    xs.foldl step acc = some m →
      (∀ x ∈ xs, x ≤ m) ∧ (∀ a, acc = some a → a ≤ m) ∧ (m ∈ xs ∨ acc = some m)
  | [], acc, m, h => by
    refine ⟨by simp, ?_, Or.inr h⟩
    intro a ha
    simp only [List.foldl_nil] at h
    rw [h] at ha
    cases ha
    exact UInt64.le_refl _
  | x :: rest, acc, m, h => by
    obtain ⟨s, hs, xs, accs, which⟩ := step_ge acc x
    obtain ⟨restLe, accLe, mem⟩ := fold_some rest (step acc x) m h
    have sm : s ≤ m := accLe s hs
    have trans : ∀ a, a ≤ s → a ≤ m := by
      intro a h
      rw [UInt64.le_iff_toNat_le] at h sm ⊢
      omega
    refine ⟨?_, fun a ha => trans a (accs a ha), ?_⟩
    · intro y hy
      rcases List.mem_cons.mp hy with rfl | inner
      · exact trans y xs
      · exact restLe y inner
    · rcases mem with inner | same
      · exact Or.inl (List.mem_cons_of_mem _ inner)
      · rw [hs] at same
        cases same
        rcases which with rfl | accEq
        · exact Or.inl (List.mem_cons_self ..)
        · exact Or.inr accEq

/-- `max_hq` is `None` exactly when no entry reports a QC. -/
theorem maxHq_none {es : List TcEntry} (h : maxHq es = none) : ∀ e ∈ es, e.hq = none := by
  rw [maxHq_fold] at h
  have := (fold_none _ none h).2
  exact List.filterMap_eq_nil_iff.mp this

/-- `max_hq` is the greatest reported `hq`, and some entry reports it. -/
theorem maxHq_some {es : List TcEntry} {m : UInt64} (h : maxHq es = some m) :
    (∀ e ∈ es, ∀ x, e.hq = some x → x ≤ m) ∧ ∃ e ∈ es, e.hq = some m := by
  rw [maxHq_fold] at h
  obtain ⟨le, _, mem⟩ := fold_some _ none m h
  refine ⟨fun e me x hx => le x (List.mem_filterMap.mpr ⟨e, me, hx⟩), ?_⟩
  rcases mem with inner | none
  · obtain ⟨e, me, hx⟩ := List.mem_filterMap.mp inner
    exact ⟨e, me, hx⟩
  · cases none

/-! ## The attached QC -/

/-- **The attached-QC check.** -/
theorem highCheck_ok {v : Verifier} {agg : Aggregate} {tc : CompiledTcVerifierProgram.TimeoutCert} {b : Bool}
    (ok : highCheck v agg tc b = .ok ()) :
    (maxHq tc.entries = none ∧ tc.highPqc = none) ∨
      ∃ m qc, maxHq tc.entries = some m ∧ tc.highPqc = some qc ∧ qc.fields.kind = .prepare ∧
        qc.fields.instanceId = tc.instanceId ∧ qc.fields.epoch = tc.epoch ∧
        qc.fields.epochContext = tc.epochContext ∧ qc.fields.height = tc.height ∧
        qc.fields.view = m ∧ (b = true → verifyQc v agg qc = .ok ()) := by
  unfold highCheck at ok
  cases hm : maxHq tc.entries with
  | none =>
    cases hp : tc.highPqc with
    | none => exact Or.inl ⟨rfl, rfl⟩
    | some qc => simp [hm, hp] at ok
  | some m =>
    cases hp : tc.highPqc with
    | none => simp [hm, hp] at ok
    | some qc =>
      simp only [hm, hp] at ok
      by_cases bad : qc.fields.kind ≠ .prepare ∨ qc.fields.instanceId ≠ tc.instanceId ∨
          epochEq qc.fields.epoch qc.fields.epochContext tc.epoch tc.epochContext = false ∨
          qc.fields.height ≠ tc.height ∨ qc.fields.view ≠ m
      · rw [if_pos bad] at ok
        cases ok
      rw [if_neg bad] at ok
      simp only [not_or, Decidable.not_not, Bool.not_eq_false] at bad
      obtain ⟨kind, inst, ep, height, view⟩ := bad
      obtain ⟨e, c⟩ := epochEq_iff.mp ep
      refine Or.inr ⟨m, qc, rfl, rfl, kind, inst, e, c, height, view, ?_⟩
      intro hb
      subst hb
      by_cases checked : (true && !isOk (verifyQc v agg qc)) = true
      · rw [if_pos checked] at ok
        cases ok
      · simp only [Bool.true_and, Bool.not_eq_true', Bool.not_eq_false] at checked
        exact isOk_iff.mp checked

/-! ## The abstract TC -/

/-- The abstract TC of `CompiledJustify` that a compiled `TimeoutCert` denotes under the
committee keys `members`: its height, view and attached QC, its signer keys (the keys of the
entries' indices) and each signer's reported `hq`. `head.instanceOk` is not constrained. -/
def Denotes (members : List Nat) (raw : CompiledTcVerifierProgram.TimeoutCert) (t : CompiledJustify.Tc) : Prop :=
  t.head.height = raw.height ∧ t.head.view = raw.view ∧ t.head.high = raw.highPqc.map toQC ∧
    (∀ k, t.signers k = true ↔ ∃ e ∈ raw.entries, members[e.signer]? = some k) ∧
    (∀ e ∈ raw.entries, ∀ k, members[e.signer]? = some k → t.reported k = e.hq.map UInt64.toNat)

private theorem pairwise_signer {l : List TcEntry} (pw : l.Pairwise (fun a b => a.signer ≠ b.signer)) :
    ∀ {a b : TcEntry}, a ∈ l → b ∈ l → a.signer = b.signer → a = b := by
  induction l with
  | nil => intro a b ma; simp at ma
  | cons x rest ih =>
    intro a b ma mb eq
    obtain ⟨hx, pr⟩ := List.pairwise_cons.mp pw
    rcases List.mem_cons.mp ma with ra | ia <;> rcases List.mem_cons.mp mb with rb | ib
    · rw [ra, rb]
    · rw [ra] at eq
      exact absurd eq (hx b ib)
    · rw [rb] at eq
      exact absurd eq.symm (hx a ia)
    · exact ih pr ia ib eq

/-- The canonical denotation. -/
noncomputable def denote (members : List Nat) (raw : CompiledTcVerifierProgram.TimeoutCert) (instanceOk : Bool) : CompiledJustify.Tc :=
  ⟨⟨raw.height, raw.view, instanceOk, raw.highPqc.map toQC⟩,
   fun k => @decide (∃ e ∈ raw.entries, members[e.signer]? = some k) (Classical.propDecidable _),
   fun k => @dite _ (∃ e ∈ raw.entries, members[e.signer]? = some k) (Classical.propDecidable _)
     (fun h => (Classical.choose h).hq.map UInt64.toNat) (fun _ => none)⟩

/-- On distinct committee keys and distinct entry indices, the canonical denotation is a
denotation. -/
theorem denote_denotes {members : List Nat} (unique : members.Nodup) {raw : CompiledTcVerifierProgram.TimeoutCert}
    (distinct : raw.entries.Pairwise (fun a b => a.signer ≠ b.signer)) (instanceOk : Bool) :
    Denotes members raw (denote members raw instanceOk) := by
  refine ⟨rfl, rfl, rfl, fun k => ?_, fun e me k hk => ?_⟩
  · simp only [denote]
    exact @decide_eq_true_iff _ (Classical.propDecidable _)
  · have h : ∃ e ∈ raw.entries, members[e.signer]? = some k := ⟨e, me, hk⟩
    simp only [denote]
    rw [@dif_pos _ (Classical.propDecidable _) h]
    obtain ⟨me', hk'⟩ := Classical.choose_spec h
    have idx : (Classical.choose h).signer = e.signer := by
      have lt : (Classical.choose h).signer < members.length := by
        have := List.getElem?_eq_some_iff.mp hk'
        exact this.1
      exact (List.getElem?_inj lt unique).mp (hk'.trans hk.symm)
    have same : Classical.choose h = e := pairwise_signer distinct me' me idx
    rw [same]

/-! ## Distinct keys and the quorum count -/

/-- The keys of the entries' indices. -/
def entryKeys (members : List Nat) (es : List TcEntry) : List Nat := es.filterMap (fun e => members[e.signer]?)

theorem entryKeys_length {members : List Nat} {es : List TcEntry}
    (keys : ∀ e ∈ es, ∃ k, members[e.signer]? = some k) : (entryKeys members es).length = es.length := by
  induction es with
  | nil => rfl
  | cons e rest ih =>
    obtain ⟨k, hk⟩ := keys e (List.mem_cons_self ..)
    simp only [entryKeys, List.filterMap_cons, hk, List.length_cons] at ih ⊢
    rw [ih (fun e' m => keys e' (List.mem_cons_of_mem _ m))]

theorem entryKeys_nodup {members : List Nat} (unique : members.Nodup) {es : List TcEntry}
    (pw : es.Pairwise (fun a b => a.signer < b.signer)) : (entryKeys members es).Nodup := by
  induction es with
  | nil => exact List.nodup_nil
  | cons e rest ih =>
    obtain ⟨gt, pwRest⟩ := List.pairwise_cons.mp pw
    cases hk : members[e.signer]? with
    | none =>
      simp only [entryKeys, List.filterMap_cons, hk]
      exact ih pwRest
    | some k =>
      simp only [entryKeys, List.filterMap_cons, hk]
      refine List.nodup_cons.mpr ⟨?_, ih pwRest⟩
      intro mem
      obtain ⟨e', me', hk'⟩ := List.mem_filterMap.mp mem
      have lt : e.signer < members.length := (List.getElem?_eq_some_iff.mp hk).1
      have same : e.signer = e'.signer := (List.getElem?_inj lt unique).mp (hk.trans hk'.symm)
      have := gt e' me'
      omega

/-- Distinct keys of a duplicate-free committee are counted once each. -/
theorem countP_mem {members : List Nat} (unique : members.Nodup) :
    ∀ {S : List Nat}, S.Nodup → (∀ k ∈ S, k ∈ members) →
      members.countP (fun k => decide (k ∈ S)) = S.length := by
  induction members with
  | nil =>
    intro S _ sub
    cases S with
    | nil => rfl
    | cons k _ => exact absurd (sub k (List.mem_cons_self ..)) (by simp)
  | cons a rest ih =>
    intro S nd sub
    obtain ⟨notIn, uniqueRest⟩ := List.nodup_cons.mp unique
    rw [List.countP_cons]
    by_cases inS : a ∈ S
    · have congr : rest.countP (fun k => decide (k ∈ S)) = rest.countP (fun k => decide (k ∈ S.erase a)) := by
        apply List.countP_congr
        intro k mk
        have ne : k ≠ a := fun h => notIn (h ▸ mk)
        simp only [decide_eq_true_eq, List.Nodup.mem_erase_iff nd, ne, ne_eq, not_false_eq_true, true_and]
      have sub' : ∀ k ∈ S.erase a, k ∈ rest := by
        intro k mk
        obtain ⟨ne, mem⟩ := (List.Nodup.mem_erase_iff nd).mp mk
        rcases List.mem_cons.mp (sub k mem) with eq | inner
        · exact absurd eq ne
        · exact inner
      rw [congr, ih uniqueRest (nd.erase a) sub', List.length_erase_of_mem inS]
      have : 0 < S.length := List.length_pos_of_mem inS
      simp only [decide_eq_true_eq, inS, if_true]
      omega
    · have sub' : ∀ k ∈ S, k ∈ rest := by
        intro k mk
        rcases List.mem_cons.mp (sub k mk) with eq | inner
        · exact absurd (eq ▸ mk) inS
        · exact inner
      rw [ih uniqueRest nd sub']
      simp [inS]

/-! ## The contract fields -/

section Fields

variable {C : Committee} {v : Verifier} {agg : Aggregate} {multi : MultiAggregate}
  {tmo : TmoArgs → List UInt8} {raw : CompiledTcVerifierProgram.TimeoutCert} {b : Bool} {t : CompiledJustify.Tc}

/-- Each signer key of the denoted TC is the key of an entry and reports that entry's `hq`. -/
theorem signer_entry (den : Denotes C.members raw t) {p : Nat} (sig : t.signers p = true) :
    ∃ e ∈ raw.entries, C.members[e.signer]? = some p ∧ t.reported p = e.hq.map UInt64.toNat := by
  obtain ⟨e, me, hk⟩ := (den.2.2.2.1 p).mp sig
  exact ⟨e, me, hk, den.2.2.2.2 e me p hk⟩

/-- **`TcContract.quorum`.** -/
theorem quorum (members : v.members = C.members) (den : Denotes C.members raw t)
    (ok : verifyTcInner v agg multi tmo raw b = .ok ()) : C.members.countP t.signers = C.q := by
  obtain ⟨_, _, _, len, g, sc, _, _⟩ := verifyTcInner_ok ok
  obtain ⟨_, pw, keys, _, _, _⟩ := scan_ok sc
  rw [members] at len keys
  have congr : C.members.countP t.signers =
      C.members.countP (fun k => decide (k ∈ entryKeys C.members raw.entries)) := by
    apply List.countP_congr
    intro k _
    rw [den.2.2.2.1 k, decide_eq_true_eq, entryKeys, List.mem_filterMap]
  have sub : ∀ k ∈ entryKeys C.members raw.entries, k ∈ C.members := by
    intro k mk
    obtain ⟨e, _, hk⟩ := List.mem_filterMap.mp mk
    exact List.mem_of_getElem? hk
  rw [congr, countP_mem C.unique (entryKeys_nodup C.unique pw) sub, entryKeys_length keys, len,
    committeeQ_eq]

/-- **`TcContract.bounded`.** -/
theorem bounded (den : Denotes C.members raw t)
    (ok : verifyTcInner v agg multi tmo raw b = .ok ()) :
    ∀ p, t.signers p = true → Signer.rank (t.reported p) ≤ t.head.view.toNat + 1 := by
  intro p sig
  obtain ⟨_, _, _, _, g, sc, _, _⟩ := verifyTcInner_ok ok
  obtain ⟨_, _, _, hqs, _, _⟩ := scan_ok sc
  obtain ⟨e, me, _, rep⟩ := signer_entry den sig
  rw [rep, den.2.1]
  cases hq : e.hq with
  | none => simp [Signer.rank]
  | some x =>
    have le := UInt64.le_iff_toNat_le.mp (hqs e me x hq)
    simp only [Option.map_some, Signer.rank]
    omega

theorem high_fst (den : Denotes C.members raw t) :
    t.high.map Prod.fst = raw.highPqc.map (fun qc => qc.fields.view.toNat) := by
  unfold CompiledJustify.Tc.high
  rw [den.2.2.1]
  cases raw.highPqc <;> rfl

/-- **`TcContract.upper`.** -/
theorem upper (den : Denotes C.members raw t) (ok : verifyTcInner v agg multi tmo raw b = .ok ()) :
    ∀ p, t.signers p = true → Signer.rank (t.reported p) ≤ Signer.rank (t.high.map Prod.fst) := by
  intro p sig
  obtain ⟨_, _, _, _, g, _, hc, _⟩ := verifyTcInner_ok ok
  obtain ⟨e, me, _, rep⟩ := signer_entry den sig
  rw [rep, high_fst den]
  rcases highCheck_ok hc with ⟨none, _⟩ | ⟨m, qc, some, hp, _, _, _, _, _, view, _⟩
  · rw [maxHq_none none e me]
    simp [Signer.rank]
  · rw [hp]
    obtain ⟨le, _⟩ := maxHq_some some
    cases hq : e.hq with
    | none => simp [Signer.rank]
    | some x =>
      have := UInt64.le_iff_toNat_le.mp (le e me x hq)
      simp only [Option.map_some, Signer.rank, view]
      omega

/-- **`TcContract.attained`.** -/
theorem attained (members : v.members = C.members) (den : Denotes C.members raw t)
    (ok : verifyTcInner v agg multi tmo raw b = .ok ()) :
    ∃ p ∈ C.members, t.signers p = true ∧ Signer.rank (t.high.map Prod.fst) = Signer.rank (t.reported p) := by
  obtain ⟨_, _, _, len, g, sc, hc, _⟩ := verifyTcInner_ok ok
  obtain ⟨_, _, keys, _, _, _⟩ := scan_ok sc
  rw [members] at keys len
  have pick : ∀ e ∈ raw.entries, ∃ p ∈ C.members, t.signers p = true ∧
      t.reported p = e.hq.map UInt64.toNat := by
    intro e me
    obtain ⟨p, hk⟩ := keys e me
    exact ⟨p, List.mem_of_getElem? hk, (den.2.2.2.1 p).mpr ⟨e, me, hk⟩, den.2.2.2.2 e me p hk⟩
  rw [high_fst den]
  rcases highCheck_ok hc with ⟨none, hp⟩ | ⟨m, qc, some, hp, _, _, _, _, _, view, _⟩
  · have pos : 0 < raw.entries.length := by
      rw [len, committeeQ_eq]
      have := C.nonempty
      unfold Committee.q Committee.f
      omega
    obtain ⟨e, me⟩ := List.exists_mem_of_length_pos pos
    obtain ⟨p, mp, sig, rep⟩ := pick e me
    refine ⟨p, mp, sig, ?_⟩
    rw [rep, hp, maxHq_none none e me]
    rfl
  · obtain ⟨_, e, me, hq⟩ := maxHq_some some
    obtain ⟨p, mp, sig, rep⟩ := pick e me
    refine ⟨p, mp, sig, ?_⟩
    rw [rep, hp, hq]
    simp only [Option.map_some, view]

/-- `attained` in the form `HonestTimeoutCert.attained` states it. -/
theorem attained_honest (members : v.members = C.members) (den : Denotes C.members raw t)
    (ok : verifyTcInner v agg multi tmo raw b = .ok ()) :
    ∃ p, (p ∈ C.members ∧ t.signers p = true) ∧
      Signer.rank (t.high.map Prod.fst) = Signer.rank (t.reported p) ∧
      Signer.rank (t.reported p) ≤ t.head.view.toNat + 1 := by
  obtain ⟨p, mp, sig, eq⟩ := attained members den ok
  exact ⟨p, ⟨mp, sig⟩, eq, bounded den ok p sig⟩

/-- **`TcContract.highKind`.** -/
theorem highKind (den : Denotes C.members raw t) (ok : verifyTcInner v agg multi tmo raw b = .ok ()) :
    ∀ q, t.head.high = some q → q.fields.kind = .prepare := by
  intro q hq
  obtain ⟨_, _, _, _, g, _, hc, _⟩ := verifyTcInner_ok ok
  rw [den.2.2.1] at hq
  rcases highCheck_ok hc with ⟨_, hp⟩ | ⟨m, qc, _, hp, kind, _⟩
  · rw [hp] at hq
    cases hq
  · rw [hp] at hq
    cases hq
    exact kind

/-- **`TcContract.highOk`.** `verify_tc` (`check_high_qc = true`) ran `verify_qc` on the attached
QC under the same verifier, at the TC's height, and it returned `Ok`. -/
theorem highOk (den : Denotes C.members raw t) (ok : verifyTcInner v agg multi tmo raw true = .ok ()) :
    ∀ q, t.head.high = some q → ∃ qc, raw.highPqc = some qc ∧ toQC qc = q ∧
      qc.fields.height = raw.height ∧ verifyQc v agg qc = .ok () := by
  intro q hq
  obtain ⟨_, _, _, _, g, _, hc, _⟩ := verifyTcInner_ok ok
  rw [den.2.2.1] at hq
  rcases highCheck_ok hc with ⟨_, hp⟩ | ⟨m, qc, _, hp, _, _, _, _, height, _, checked⟩
  · rw [hp] at hq
    cases hq
  · rw [hp] at hq
    cases hq
    exact ⟨qc, hp, rfl, height, checked rfl⟩

/-- Each signer key of an accepted TC is in the group of its entry's signed `(hq, load)` that
`verify_aggregate_multi` received, with that group's timeout preimage. -/
theorem signer_group (members : v.members = C.members) (den : Denotes C.members raw t) {g : Groups}
    (sc : scan v.members raw.view none [] raw.entries = .ok g) {p : Nat} (sig : t.signers p = true) :
    ∃ e ∈ raw.entries, t.reported p = e.hq.map UInt64.toNat ∧ ∃ pks, p ∈ pks ∧
      (pks, tmo ⟨raw.instanceId, raw.epoch, raw.epochContext, raw.height, raw.view, e.hq, e.load⟩) ∈
        tmoGroups tmo raw g := by
  obtain ⟨e, me, hk, rep⟩ := signer_entry den sig
  obtain ⟨_, _, _, _, groups, _⟩ := scan_ok sc
  rw [members] at groups
  obtain ⟨pks, mem, has⟩ := groups e me p hk
  exact ⟨e, me, rep, pks, has, List.mem_map.mpr ⟨((e.hq, e.load), pks), mem, rfl⟩⟩

end Fields

end Sumeragi.CompiledTcVerifier
