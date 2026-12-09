import Sumeragi.CompiledFormTcProgram
import Sumeragi.VerifierContracts

/-! # A locally formed TC is sound

Theorems over `CompiledFormTcProgram`, the projection of the reviewed MIR of `form_tc`,
`Core::try_form_tc`, `TimeoutVote::hq`/`preimage` and `Verifier::verify_timeout`.

* `seenRows_ok`: `form_tc`'s duplicate/range loop over the physical bitmap accepts exactly
  timeouts of one instance, epoch, height and view with distinct signer indices below `n`.
* `formTc_some`: what a returned TC is built from: the `q` highest-`hq` timeouts in SR11
  order, re-sorted by signer, and the attached QC of the first of them.
* `formed`: under the pool invariant `Pooled` (every pooled timeout is at the height and was
  verified by this receiver with `verify_timeout`, or is the node's own), the single-signature
  origin premise `SignatureOrigin` [crypto], the multi-aggregate origin premise
  `TcSetting.timeoutOrigin` [crypto] (for a timeout carrying a load attestation, §2.1: its
  signature is the aggregate of the timeout and load signatures under one key) and the timeout
  record `TcSetting.timeoutRecorded`, a TC that `try_form_tc` forms is `TcSound`: the `formed`
  field of `Step.formedTc`.

`form_tc` itself checks neither `hq ≤ view` nor the attached QC: both come from `Pooled`. -/
namespace Sumeragi.CompiledFormTc

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledPoolProgram CompiledFormTcProgram
open CompiledVerifier CompiledTcVerifier VerifierContracts
open CompiledJustify (Tc TcSound QcSound)

/-! ## The `seen` loop -/

private def Tracks (n : Nat) (bs : List UInt8) (seen : List Nat) : Prop :=
  bs.length = (n + 7) / 8 ∧ (∀ j, bitmapGet bs j = seen.contains j) ∧ ∀ j ∈ seen, j < n

private theorem freshTracks (n : Nat) : Tracks n (bitmapNew n) [] := by
  refine ⟨by simp [bitmapNew], ?_, by simp⟩
  intro j
  simp only [bitmapGet, bitmapNew, List.getElem?_replicate]
  split <;> simp

/-- **The `seen` loop.** From a bitmap holding exactly `seen`, the loop accepts only timeouts
that agree with `first` on instance, epoch, height and view, whose signer indices are below
`n`, distinct, and not in `seen`. -/
private theorem rows_ok {n : Nat} {first : TimeoutVote} :
    ∀ {ts : List TimeoutVote} {bs : List UInt8} {seen : List Nat}, Tracks n bs seen →
      seenRows n first bs ts = true →
      (∀ t ∈ ts, t.instanceId = first.instanceId ∧ t.epoch = first.epoch ∧
        t.epochContext = first.epochContext ∧ t.height = first.height ∧ t.view = first.view) ∧
      (ts.map TimeoutVote.signer).Nodup ∧ (∀ t ∈ ts, t.signer ∉ seen) ∧ ∀ t ∈ ts, t.signer < n := by
  intro ts
  induction ts with
  | nil => intro _ _ _ _; simp
  | cons t rest ih =>
    intro bs seen tracked ok
    obtain ⟨width, read, bounds⟩ := tracked
    unfold seenRows at ok
    by_cases bad : t.instanceId ≠ first.instanceId ∨
        epochEq t.epoch t.epochContext first.epoch first.epochContext = false ∨
        t.height ≠ first.height ∨ t.view ≠ first.view
    · rw [if_pos bad] at ok
      cases ok
    rw [if_neg bad] at ok
    simp only [not_or, Decidable.not_not, Bool.not_eq_false] at bad
    obtain ⟨inst, ep, height, view⟩ := bad
    obtain ⟨e, c⟩ := epochEq_iff.mp ep
    by_cases dup : bitmapGet bs t.signer = true
    · rw [if_pos dup] at ok
      cases ok
    rw [if_neg dup] at ok
    have fresh : t.signer ∉ seen := by
      intro m
      rw [read] at dup
      exact dup (List.contains_iff_mem.mpr m)
    cases write : bitmapSet bs t.signer with
    | none => simp [write] at ok
    | some out =>
      simp only [write] at ok
      by_cases well : bitmapWell n out = true
      · rw [if_pos well] at ok
        obtain ⟨len, updated⟩ := CompiledPool.set_bits write
        have outWidth : out.length = (n + 7) / 8 := len.trans width
        have inside : t.signer < n := by
          refine Classical.byContradiction fun outside => ?_
          have zero := (CompiledPool.well_iff outWidth).mp well t.signer (by omega)
          simp [updated] at zero
        have tracked' : Tracks n out (t.signer :: seen) := by
          refine ⟨outWidth, fun j => ?_, ?_⟩
          · rw [updated, read]
            by_cases eq : t.signer = j
            · subst eq
              simp
            · simp [eq, Ne.symm eq]
          · intro j hj
            rcases List.mem_cons.mp hj with rfl | m
            · exact inside
            · exact bounds j m
        obtain ⟨same, nd, notSeen, below⟩ := ih tracked' ok
        refine ⟨?_, ?_, ?_, ?_⟩
        · intro x m
          rcases List.mem_cons.mp m with rfl | inner
          · exact ⟨inst, e, c, height, view⟩
          · exact same x inner
        · refine List.nodup_cons.mpr ⟨?_, nd⟩
          intro m
          obtain ⟨x, mx, sx⟩ := List.mem_map.mp m
          exact notSeen x mx (sx ▸ List.mem_cons_self ..)
        · intro x m
          rcases List.mem_cons.mp m with rfl | inner
          · exact fresh
          · exact fun mem => notSeen x inner (List.mem_cons_of_mem _ mem)
        · intro x m
          rcases List.mem_cons.mp m with rfl | inner
          · exact inside
          · exact below x inner
      · rw [if_neg well] at ok
        cases ok

theorem seenRows_ok {n : Nat} {first : TimeoutVote} {ts : List TimeoutVote}
    (ok : seenRows n first (bitmapNew n) ts = true) :
    (∀ t ∈ ts, t.instanceId = first.instanceId ∧ t.epoch = first.epoch ∧
      t.epochContext = first.epochContext ∧ t.height = first.height ∧ t.view = first.view) ∧
    (ts.map TimeoutVote.signer).Nodup ∧ ∀ t ∈ ts, t.signer < n := by
  obtain ⟨same, nd, _, below⟩ := rows_ok (freshTracks n) ok
  exact ⟨same, nd, below⟩

/-! ## The SR11 order -/

/-- The rank of a timeout's `hq` (`None` lowest). -/
def hqRank (t : TimeoutVote) : Nat := Signer.rank ((hq t).map UInt64.toNat)

theorem hqLt_iff (a b : Option UInt64) :
    hqLt a b = true ↔ Signer.rank (a.map UInt64.toNat) < Signer.rank (b.map UInt64.toNat) := by
  cases a <;> cases b <;> simp [hqLt, Signer.rank, UInt64.lt_iff_toNat_lt]

theorem hq_eq_iff (a b : Option UInt64) :
    a = b ↔ Signer.rank (a.map UInt64.toNat) = Signer.rank (b.map UInt64.toNat) := by
  cases a <;> cases b <;> simp [Signer.rank, UInt64.toNat_inj]

theorem highFirst_iff (a b : TimeoutVote) :
    highFirst a b = true ↔ hqRank b < hqRank a ∨ (hqRank b = hqRank a ∧ a.signer ≤ b.signer) := by
  unfold highFirst hqRank
  rw [Bool.or_eq_true, Bool.and_eq_true, hqLt_iff, beq_iff_eq, hq_eq_iff, decide_eq_true_iff]

theorem highFirst_trans (a b c : TimeoutVote) (ab : highFirst a b = true) (bc : highFirst b c = true) :
    highFirst a c = true := by
  rw [highFirst_iff] at *
  omega

theorem highFirst_total (a b : TimeoutVote) : (highFirst a b || highFirst b a) = true := by
  rw [Bool.or_eq_true, highFirst_iff, highFirst_iff]
  omega

/-! ## What `form_tc` returns -/

/-- The timeouts `form_tc` keeps: the first `q` in SR11 order. -/
def chosen (n : Nat) (ts : List TimeoutVote) : List TimeoutVote :=
  (ts.mergeSort highFirst).take (committeeQ n)

/-- **`form_tc`.** A returned TC comes from a nonempty input of at least `q` timeouts that the
`seen` loop accepted: its instance, epoch, height and view are the first timeout's, its
entries are the kept timeouts sorted by signer, and its attached QC is the first kept
timeout's. -/
theorem formTc_some {n : Nat} {aggregate : List Nat → Option Nat} {ts : List TimeoutVote}
    {raw : CompiledTcVerifierProgram.TimeoutCert} (formed : formTc n aggregate ts = some raw) :
    ∃ first ∈ ts, committeeQ n ≤ ts.length ∧ seenRows n first (bitmapNew n) ts = true ∧
      raw.instanceId = first.instanceId ∧ raw.epoch = first.epoch ∧ raw.epochContext = first.epochContext ∧
      raw.height = first.height ∧ raw.view = first.view ∧
      raw.entries = ((chosen n ts).mergeSort (fun a b => decide (a.signer ≤ b.signer))).map
        (fun t => (⟨t.signer, hq t, t.loadedSince⟩ : TcEntry)) ∧
      raw.highPqc = (chosen n ts).head?.bind TimeoutVote.highPqc := by
  cases ts with
  | nil => simp [formTc] at formed
  | cons first rest =>
    unfold formTc at formed
    dsimp only at formed
    by_cases few : (first :: rest).length < committeeQ n
    · rw [if_pos few] at formed
      cases formed
    rw [if_neg few] at formed
    by_cases rows : seenRows n first (bitmapNew n) (first :: rest) = true
    · rw [if_neg (by simp [rows])] at formed
      cases agg : aggregate ((((first :: rest).mergeSort highFirst).take (committeeQ n)).mergeSort
          (fun a b => decide (a.signer ≤ b.signer)) |>.map TimeoutVote.sig) with
      | none => simp only [agg] at formed; cases formed
      | some sig =>
        simp only [agg, Option.some.injEq] at formed
        subst formed
        exact ⟨first, List.mem_cons_self .., by omega, rows, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
    · rw [if_pos (by simpa using rows)] at formed
      cases formed

/-- The kept timeouts. -/
theorem chosen_facts {n : Nat} {ts : List TimeoutVote} (enough : committeeQ n ≤ ts.length)
    (nd : (ts.map TimeoutVote.signer).Nodup) :
    (chosen n ts).length = committeeQ n ∧ (∀ x ∈ chosen n ts, x ∈ ts) ∧
      ((chosen n ts).map TimeoutVote.signer).Nodup ∧ (chosen n ts).Pairwise (fun a b => highFirst a b = true) := by
  have perm := List.mergeSort_perm ts highFirst
  refine ⟨?_, ?_, ?_, ?_⟩
  · rw [chosen, List.length_take, perm.length_eq]
    omega
  · intro x m
    exact perm.mem_iff.mp (List.mem_of_mem_take m)
  · have sub := ((List.take_sublist (committeeQ n) (ts.mergeSort highFirst)).map TimeoutVote.signer)
    exact sub.nodup ((perm.map TimeoutVote.signer).nodup_iff.mpr nd)
  · exact (List.pairwise_mergeSort highFirst_trans highFirst_total ts).sublist (List.take_sublist _ _)

/-! ## The pool invariant and the premises -/

variable {C : Committee} {H : History C}

/-- **[obs]** The signature call of a `verify_timeout_signature` run is a reached event:
`Crypto::verify` on the signer's key, the preimage and the signature, or, for a timeout carrying
a load attestation, `Crypto::verify_aggregate_multi` on the timeout and load groups. -/
def SigReached (vreached : Nat → List UInt8 → Nat → Prop)
    (treached : List (List Nat × List UInt8) → Nat → Prop) (tmo : TmoArgs → List UInt8) (pk : Nat)
    (t : TimeoutVote) : Prop :=
  match loadPreimage t with
  | none => vreached pk (preimage tmo t) t.sig
  | some load => treached [([pk], preimage tmo t), ([pk], load)] t.sig

/-- **[obs]** The calls of a `verify_timeout` run are reached events: the signature call
(`SigReached`), and the nested `verify_qc`'s aggregate call. -/
def SeenTimeout (S : QcSetting C H) (vreached : Nat → List UInt8 → Nat → Prop)
    (treached : List (List Nat × List UInt8) → Nat → Prop) (tmo : TmoArgs → List UInt8)
    (v : Verifier) (t : TimeoutVote) : Prop :=
  (∀ pk, key v t.instanceId t.epoch t.epochContext t.signer = .ok pk → SigReached vreached treached tmo pk t) ∧
    (∀ qc, t.highPqc = some qc → Seen S.reached v qc)

/-- **[crypto]** The single timeout-signature origin premise: an accepted, reached signature
under an honest committee key over the `tmo_preimage` bytes of timeout arguments in the
verifier's domain at height `h₀` is a logged timeout signing of those arguments. -/
def SignatureOrigin (C : Committee) (v : Verifier) (h₀ : UInt64) (tmo : TmoArgs → List UInt8)
    (verify : Verify) (vreached : Nat → List UInt8 → Nat → Prop)
    (tlog : Nat → Nat → Option (Nat × Option Nat)) : Prop :=
  ∀ pk (a : TmoArgs) sig, vreached pk (tmo a) sig → verify pk (tmo a) sig = true →
    a.instanceId = v.instanceId → a.epoch = v.epoch → a.epochContext = v.epochContext → a.height = h₀ →
    pk ∈ C.members → C.Honest pk → ∃ s, tlog pk s = some (a.view.toNat, a.hq.map UInt64.toNat)

/-- **[rust]** What the node's own timeout (`sign_timeout`) satisfies: the signing is logged,
and the carried QC is a sound Prepare QC at a view not above the timeout's. -/
def OwnTimeout (C : Committee) (H : History C) (tlog : Nat → Nat → Option (Nat × Option Nat))
    (t : TimeoutVote) : Prop :=
  (∀ k, C.members[t.signer]? = some k → C.Honest k →
      ∃ s, tlog k s = some (t.view.toNat, (hq t).map UInt64.toNat)) ∧
    ∀ qc, t.highPqc = some qc → qc.fields.kind = .prepare ∧ qc.fields.view ≤ t.view ∧ QcSound H (toQC qc)

/-- **[rust] The pool invariant** of `timeout_insert`: a pooled timeout is at the setting's
height and either passed this receiver's `verify_timeout` (with its calls reached) or is the
node's own. -/
def Pooled (S : QcSetting C H) (T : TcSetting C H S) (verify : Verify)
    (vreached : Nat → List UInt8 → Nat → Prop) (me : Nat) (t : TimeoutVote) : Prop :=
  t.height = T.height ∧
    ((verifyTimeout (S.ctx T.height) S.agg verify T.multi T.tmo t = .ok () ∧
        SeenTimeout S vreached T.treached T.tmo (S.ctx T.height) t) ∨
      (t.signer = me ∧ OwnTimeout C H T.tlog t))

/-- `verify_timeout`, in order. -/
theorem verifyTimeout_ok {v : Verifier} {agg : Aggregate} {verify : Verify} {multi : MultiAggregate}
    {tmo : TmoArgs → List UInt8} {t : TimeoutVote} (ok : verifyTimeout v agg verify multi tmo t = .ok ()) :
    ∃ pk, key v t.instanceId t.epoch t.epochContext t.signer = .ok pk ∧ sigOk verify multi tmo pk t = true ∧
      ∀ qc, t.highPqc = some qc → qc.fields.kind = .prepare ∧ qc.fields.height = t.height ∧
        qc.fields.view ≤ t.view ∧ verifyQc v agg qc = .ok () := by
  unfold verifyTimeout at ok
  cases sig : verifyTimeoutSignature v verify multi tmo t with
  | error e => simp [sig] at ok
  | ok u =>
    cases u
    simp only [sig] at ok
    unfold verifyTimeoutSignature at sig
    cases hk : key v t.instanceId t.epoch t.epochContext t.signer with
    | error e => simp [hk] at sig
    | ok pk =>
      simp only [hk] at sig
      by_cases late : t.loadedSince.any (fun s => decide (s > t.view)) = true
      · rw [if_pos late] at sig
        cases sig
      rw [if_neg late] at sig
      cases hc : carriedCheck t with
      | error e => simp [hc] at sig
      | ok u =>
        cases u
        simp only [hc] at sig
        cases hv : sigOk verify multi tmo pk t with
        | false => simp [hv] at sig
        | true =>
          refine ⟨pk, by first | exact hk | rfl, by first | exact hv | rfl, fun qc hq => ?_⟩
          unfold carriedCheck at hc
          rw [hq] at hc ok
          simp only at hc ok
          by_cases bad : qc.fields.kind ≠ .prepare ∨ qc.fields.instanceId ≠ t.instanceId ∨
              epochEq qc.fields.epoch qc.fields.epochContext t.epoch t.epochContext = false ∨
              qc.fields.height ≠ t.height
          · rw [if_pos bad] at hc
            cases hc
          rw [if_neg bad] at hc
          simp only [not_or, Decidable.not_not] at bad
          by_cases above : qc.fields.view > t.view
          · rw [if_pos above] at hc
            cases hc
          have le : qc.fields.view ≤ t.view := by
            rw [UInt64.le_iff_toNat_le]
            rw [gt_iff_lt, UInt64.lt_iff_toNat_lt] at above
            omega
          refine ⟨bad.1, bad.2.2.2, le, ?_⟩
          cases hq' : verifyQc v agg qc with
          | ok u => cases u; rfl
          | error e => simp [hq'] at ok

/-- What a pooled timeout gives: an honest signer's timeout event, and a carried QC that is an
honest-member PrepareQC at a view not above the timeout's. -/
theorem pooled_facts (S : QcSetting C H) (T : TcSetting C H S) {verify : Verify}
    {vreached : Nat → List UInt8 → Nat → Prop}
    (origin : SignatureOrigin C (S.ctx T.height) T.height T.tmo verify vreached T.tlog) {me : Nat}
    {t : TimeoutVote} (pooled : Pooled S T verify vreached me t) :
    (∀ k, C.members[t.signer]? = some k → C.Honest k →
        ∃ s, H.events k s = .timeout t.view.toNat ((hq t).map UInt64.toNat)) ∧
      ∀ qc, t.highPqc = some qc → qc.fields.view ≤ t.view ∧
        HonestPrepareQC H qc.fields.view.toNat (toQC qc).fields.value := by
  obtain ⟨height, verified | ⟨_, own⟩⟩ := pooled
  · obtain ⟨run, seen⟩ := verified
    obtain ⟨pk, hk, hv, carried⟩ := verifyTimeout_ok run
    obtain ⟨inst, ep, ctx, look⟩ := (key_ok_iff _ _ _ _ _ _).mp hk
    rw [S.members] at look
    refine ⟨fun k hk' honest => ?_, fun qc hq => ?_⟩
    · rw [look] at hk'
      cases hk'
      have reached := seen.1 pk hk
      unfold SigReached at reached
      unfold sigOk at hv
      cases lp : loadPreimage t with
      | none =>
        rw [lp] at reached hv
        obtain ⟨s, logged⟩ := origin pk ⟨t.instanceId, t.epoch, t.epochContext, t.height, t.view, hq t⟩ t.sig
          reached hv inst ep ctx height (List.mem_of_getElem? look) honest
        exact T.timeoutRecorded pk s _ _ logged honest
      | some load =>
        rw [lp] at reached hv
        obtain ⟨s, logged⟩ := T.timeoutOrigin _ _ reached hv [pk]
          ⟨t.instanceId, t.epoch, t.epochContext, t.height, t.view, hq t⟩ (List.mem_cons_self ..)
          inst ep ctx height pk (List.mem_singleton_self pk) (List.mem_of_getElem? look) honest
        exact T.timeoutRecorded pk s _ _ logged honest
    · obtain ⟨kind, qcHeight, le, checked⟩ := carried qc hq
      refine ⟨le, ?_⟩
      have accepts : Accepts S.ctx S.agg S.reached (toQC qc) := by
        refine ⟨qc, rfl, ?_, ?_⟩
        · show verifyQc (S.ctx qc.fields.height) S.agg qc = .ok ()
          rw [qcHeight, height]
          exact checked
        · show Seen S.reached (S.ctx qc.fields.height) qc
          rw [qcHeight, height]
          exact seen.2 qc hq
      exact ((qcContract S).sound ((qcContract_ok S _).mpr accepts)).prepare kind
  · refine ⟨fun k hk honest => ?_, fun qc hq => ?_⟩
    · obtain ⟨s, logged⟩ := own.1 k hk honest
      exact T.timeoutRecorded k s _ _ logged honest
    · obtain ⟨kind, le, sound⟩ := own.2 qc hq
      exact ⟨le, sound.prepare kind⟩

/-! ## The formed TC -/

theorem entryKeys_nodup_of {members : List Nat} (unique : members.Nodup) {es : List TcEntry}
    (nd : (es.map TcEntry.signer).Nodup) : (entryKeys members es).Nodup := by
  induction es with
  | nil => exact List.nodup_nil
  | cons e rest ih =>
    obtain ⟨notIn, ndRest⟩ := List.nodup_cons.mp nd
    cases hk : members[e.signer]? with
    | none =>
      simp only [entryKeys, List.filterMap_cons, hk]
      exact ih ndRest
    | some k =>
      simp only [entryKeys, List.filterMap_cons, hk]
      refine List.nodup_cons.mpr ⟨fun mem => ?_, ih ndRest⟩
      obtain ⟨e', me', hk'⟩ := List.mem_filterMap.mp mem
      have lt : e.signer < members.length := (List.getElem?_eq_some_iff.mp hk).1
      have same : e.signer = e'.signer := (List.getElem?_inj lt unique).mp (hk.trans hk'.symm)
      exact notIn (List.mem_map.mpr ⟨e', me', same.symm⟩)

/-- **A locally formed TC is sound** (`Step.formedTc.formed`). If `try_form_tc` forms `raw` from
a pool whose timeouts satisfy `Pooled`, every abstract TC that `raw` denotes is `TcSound`. -/
theorem formed (S : QcSetting C H) (T : TcSetting C H S) (verify : Verify)
    (vreached : Nat → List UInt8 → Nat → Prop)
    (origin : SignatureOrigin C (S.ctx T.height) T.height T.tmo verify vreached T.tlog)
    (me : Nat) (timeouts : List (Option TimeoutVote))
    (pooled : ∀ t, some t ∈ timeouts → Pooled S T verify vreached me t)
    {aggregate : List Nat → Option Nat} {highTc : Option UInt64} {view : UInt64}
    {raw : CompiledTcVerifierProgram.TimeoutCert}
    (formedTc : tryFormTc C.members aggregate highTc timeouts view = some raw)
    {t : Tc} (den : Denotes C.members raw t) : TcSound H t := by
  -- `try_form_tc` called `form_tc` on the pooled timeouts of the view.
  have formTcEq : formTc C.members.length aggregate (sameView timeouts view) = some raw := by
    unfold tryFormTc at formedTc
    by_cases hb : highTc.all (fun w => decide (w < view)) = true
    · rw [if_pos hb] at formedTc
      by_cases he : (sameView timeouts view).length ≥ committeeQ C.members.length
      · rw [if_pos he] at formedTc
        exact formedTc
      · rw [if_neg he] at formedTc
        cases formedTc
    · rw [if_neg hb] at formedTc
      cases formedTc
  have inPool : ∀ x ∈ sameView timeouts view, Pooled S T verify vreached me x := by
    intro x m
    obtain ⟨m', _⟩ := List.mem_filter.mp m
    obtain ⟨o, mo, ho⟩ := List.mem_filterMap.mp m'
    simp only [id] at ho
    subst ho
    exact pooled x mo
  generalize sameView timeouts view = ts at formTcEq inPool
  obtain ⟨first, _, enough, rows, _, _, _, _, rView, rEntries, rHigh⟩ := formTc_some formTcEq
  obtain ⟨same, nd, below⟩ := seenRows_ok rows
  obtain ⟨cLen, cMem, cNd, cSorted⟩ := chosen_facts enough nd
  have qPos : 0 < committeeQ C.members.length := by
    have := C.nonempty
    unfold committeeQ
    omega
  -- The entries are the kept timeouts.
  have perm := List.mergeSort_perm (chosen C.members.length ts) (fun a b => decide (a.signer ≤ b.signer))
  have entryMem : ∀ e ∈ raw.entries, ∃ x ∈ chosen C.members.length ts, e = ⟨x.signer, hq x, x.loadedSince⟩ := by
    intro e m
    rw [rEntries] at m
    obtain ⟨x, mx, rfl⟩ := List.mem_map.mp m
    exact ⟨x, perm.mem_iff.mp mx, rfl⟩
  have memEntry : ∀ x ∈ chosen C.members.length ts, (⟨x.signer, hq x, x.loadedSince⟩ : TcEntry) ∈ raw.entries := by
    intro x m
    rw [rEntries]
    exact List.mem_map.mpr ⟨x, perm.mem_iff.mpr m, rfl⟩
  have entriesLen : raw.entries.length = C.q := by
    rw [rEntries, List.length_map, perm.length_eq, cLen, committeeQ_eq]
  have entriesNd : (raw.entries.map TcEntry.signer).Nodup := by
    rw [rEntries, List.map_map]
    exact (perm.map TimeoutVote.signer).nodup_iff.mpr cNd
  have keyOf : ∀ x ∈ chosen C.members.length ts, ∃ k, C.members[x.signer]? = some k := by
    intro x m
    exact ⟨_, List.getElem?_eq_getElem (below x (cMem x m))⟩
  -- Each signer key is the key of a kept timeout.
  have signerOf : ∀ p, t.signers p = true → ∃ x ∈ chosen C.members.length ts,
      C.members[x.signer]? = some p ∧ t.reported p = (hq x).map UInt64.toNat := by
    intro p sig
    obtain ⟨e, me', hk⟩ := (den.2.2.2.1 p).mp sig
    obtain ⟨x, mx, rfl⟩ := entryMem e me'
    exact ⟨x, mx, hk, den.2.2.2.2 _ me' p hk⟩
  have viewEq : ∀ x ∈ chosen C.members.length ts, x.view = t.head.view := by
    intro x m
    rw [den.2.1, rView]
    exact (same x (cMem x m)).2.2.2.2
  have hqLe : ∀ x ∈ chosen C.members.length ts, Signer.rank ((hq x).map UInt64.toNat) ≤ t.head.view.toNat + 1 := by
    intro x m
    have facts := pooled_facts S T origin (inPool x (cMem x m))
    cases hx : x.highPqc with
    | none => simp [hq, hx, Signer.rank]
    | some qc =>
      have le := UInt64.le_iff_toNat_le.mp (facts.2 qc hx).1
      rw [viewEq x m] at le
      simp only [hq, hx, Option.map_some, Signer.rank]
      omega
  -- The quorum.
  have quorum : C.members.countP t.signers = C.q := by
    have congr : C.members.countP t.signers =
        C.members.countP (fun k => decide (k ∈ entryKeys C.members raw.entries)) := by
      apply List.countP_congr
      intro k _
      rw [den.2.2.2.1 k, decide_eq_true_eq, entryKeys, List.mem_filterMap]
    have sub : ∀ k ∈ entryKeys C.members raw.entries, k ∈ C.members := by
      intro k mk
      obtain ⟨_, _, hk⟩ := List.mem_filterMap.mp mk
      exact List.mem_of_getElem? hk
    have keys : ∀ e ∈ raw.entries, ∃ k, C.members[e.signer]? = some k := by
      intro e m
      obtain ⟨x, mx, rfl⟩ := entryMem e m
      exact keyOf x mx
    rw [congr, countP_mem C.unique (entryKeys_nodup_of C.unique entriesNd) sub, entryKeys_length keys,
      entriesLen]
  -- The head of the kept timeouts carries the attached QC.
  obtain ⟨h, rest, hChosen⟩ : ∃ h rest, chosen C.members.length ts = h :: rest := by
    cases hc : chosen C.members.length ts with
    | nil => rw [hc] at cLen; simp at cLen; omega
    | cons h rest => exact ⟨h, rest, rfl⟩
  have hMem : h ∈ chosen C.members.length ts := by rw [hChosen]; exact List.mem_cons_self ..
  have hHigh : raw.highPqc = h.highPqc := by rw [rHigh, hChosen]; rfl
  have highFst : t.high.map Prod.fst = (hq h).map UInt64.toNat := by
    rw [high_fst den, hHigh]
    unfold hq
    cases h.highPqc <;> rfl
  have top : ∀ x ∈ chosen C.members.length ts, hqRank x ≤ hqRank h := by
    intro x m
    rw [hChosen] at m cSorted
    rcases List.mem_cons.mp m with rfl | inner
    · exact Nat.le_refl _
    · have := (highFirst_iff h x).mp ((List.pairwise_cons.mp cSorted).1 x inner)
      omega
  refine ⟨{ signers := ⟨t.signers, quorum⟩, reported := t.reported, high := t.high,
            signed := ?_, bounded := ?_, upper := ?_, attained := ?_, checked := ?_ }, rfl⟩
  · intro p mem honest
    obtain ⟨x, mx, hk, rep⟩ := signerOf p mem.2
    obtain ⟨s, ev⟩ := (pooled_facts S T origin (inPool x (cMem x mx))).1 p hk honest
    rw [rep, ← viewEq x mx]
    exact ⟨s, ev⟩
  · intro p mem _
    obtain ⟨x, mx, _, rep⟩ := signerOf p mem.2
    rw [rep]
    exact hqLe x mx
  · intro p mem _
    obtain ⟨x, mx, _, rep⟩ := signerOf p mem.2
    rw [rep, highFst]
    exact top x mx
  · obtain ⟨p, hk⟩ := keyOf h hMem
    have sig : t.signers p = true := (den.2.2.2.1 p).mpr ⟨_, memEntry h hMem, hk⟩
    have rep : t.reported p = (hq h).map UInt64.toNat := den.2.2.2.2 _ (memEntry h hMem) p hk
    refine ⟨p, ⟨List.mem_of_getElem? hk, sig⟩, ?_, ?_⟩
    · rw [highFst, rep]
    · rw [rep]
      exact hqLe h hMem
  · intro v x hh
    unfold CompiledJustify.Tc.high at hh
    rw [den.2.2.1, hHigh] at hh
    cases hq' : h.highPqc with
    | none => rw [hq'] at hh; cases hh
    | some qc =>
      rw [hq'] at hh
      simp only [Option.map_some, Option.some.injEq, Prod.mk.injEq] at hh
      obtain ⟨rfl, rfl⟩ := hh
      exact ((pooled_facts S T origin (inPool h (cMem h hMem))).2 qc hq').2

end Sumeragi.CompiledFormTc
