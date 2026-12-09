import Sumeragi.CompiledTimeoutPoolProgram
import Sumeragi.CompiledFormTc
import Sumeragi.RestartSigning

/-! # The timeout pool invariant

`CompiledFormTc.formed` proves a TC that `try_form_tc` forms is `TcSound` under the premise
`Pooled`: every pooled timeout is at the height and either passed this receiver's
`verify_timeout` or is the node's own. This module replaces that premise by reachability:
a pool reached from a fresh pool by the compiled writers of `Core.timeouts`
(`CompiledTimeoutPoolProgram`, writer inventory checked over the whole reducer MIR).

* `PoolOk`: what every writer establishes for the timeout it inserts: the height, a carried
  QC that is a sound Prepare QC at a view not above the timeout's (`CarriedSound`), and the
  origin of its signature: this receiver's `verify_timeout_signature` with its call reached
  (received), the node's own logged signing (`OwnTimeout`), or the durable record
  (`RestoredDurable`, in `RestartSigning`'s form).
* `PoolStep`, `Reach`: one constructor per writer (`on_timeout`, `sign_timeout`,
  `restore_round`; `enter_height` and `Core::blank` are the fresh pool). `reach_ok`:
  `PoolOk` holds of every timeout of a reachable pool.
* `formedReach`: `CompiledFormTc.formed` with `Reach` in place of `Pooled`.
* `pooled_poolOk`: `Pooled` implies `PoolOk`. The converse fails for the compiled gate:
  `on_timeout` does not run `verify_qc` on a carried QC equal to the lock or found in the
  certificate cache (`CompiledTimeoutPoolWitness.gate_not_pooled`), so `Pooled` itself is not
  an invariant of the writers; `PoolOk` asks instead for the soundness those routes give. -/
namespace Sumeragi.CompiledTimeoutPool

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledFormTcProgram CompiledTimeoutPoolProgram
open CompiledVerifier CompiledTcVerifier VerifierContracts CompiledFormTc
open CompiledSigningProgram (TimeoutBuildContext TimeoutSignerArgs BuiltTimeoutVote buildTimeoutNormal)
open CompiledJustify (Tc TcSound QcSound Digests Good)
open SigningRefinement (View)

variable {C : Committee} {H : History C}

/-! ## The facts a pooled timeout carries -/

/-- A carried QC as `form_tc` needs it: a sound Prepare QC at a view not above `w`. -/
def CarriedSound (H : History C) (w : UInt64) (qc : Qc) : Prop :=
  qc.fields.kind = .prepare ∧ qc.fields.view ≤ w ∧ QcSound H (toQC qc)

/-- **[rust]** A `RecordedTimeout { view, high_pqc }` of the safety record carries a sound
Prepare QC not above its view. `sign_timeout` writes `RecordedTimeout { view: w, high_pqc:
carried }` with the carried QC of its own timeout; `restore_round` accepts a record only after
`record_round_certificates_verify` ran `verify_qc` on `timeout.high_pqc` (restart.rs:451). -/
def RecordCarried (H : History C) (r : UInt64 × Option Qc) : Prop :=
  ∀ qc, r.2 = some qc → CarriedSound H r.1 qc

/-- **[obs]** The signature call of a `verify_timeout_signature` run (`Crypto::verify`, or
`verify_aggregate_multi` for a timeout carrying a load attestation) is a reached event. -/
def SigSeen (vreached : Nat → List UInt8 → Nat → Prop)
    (treached : List (List Nat × List UInt8) → Nat → Prop) (tmo : TmoArgs → List UInt8) (v : Verifier)
    (t : TimeoutVote) : Prop :=
  ∀ pk, key v t.instanceId t.epoch t.epochContext t.signer = .ok pk → SigReached vreached treached tmo pk t

/-- **[rust]** The timeout `restore_round` rebuilds (`restart.rs:313`, inserted at :381), in
`RestartSigning`'s form: for an honest key at the signer's index, the durable record
summarises a prefix of its history (`Summarises`) and the rebuilt `(view, hq)` is the record's
timeout (`Restored.built`). -/
def RestoredDurable (C : Committee) (H : History C) (t : TimeoutVote) : Prop :=
  ∀ k, C.members[t.signer]? = some k → C.Honest k →
    ∃ d R tv vote, RestartSigning.Summarises (H.events k) d R tv ∧
      RestartSigning.Restored R vote (some (t.view.toNat, (hq t).map UInt64.toNat))

/-- **The pool invariant**: what each compiled writer establishes for the timeout it inserts. -/
def PoolOk (S : QcSetting C H) (T : TcSetting C H S) (verify : Verify)
    (vreached : Nat → List UInt8 → Nat → Prop) (me : Nat) (t : TimeoutVote) : Prop :=
  t.height = T.height ∧ (∀ qc, t.highPqc = some qc → CarriedSound H t.view qc) ∧
    ((verifyTimeoutSignature (S.ctx T.height) verify T.multi T.tmo t = .ok () ∧
        SigSeen vreached T.treached T.tmo (S.ctx T.height) t) ∨
      (t.signer = me ∧ OwnTimeout C H T.tlog t) ∨
      (t.signer = me ∧ RestoredDurable C H t))

/-- The output of `CompiledFormTc.pooled_facts`: an honest signer's timeout event, and a
carried QC that is an honest-member PrepareQC at a view not above the timeout's. -/
def TimeoutFacts (C : Committee) (H : History C) (t : TimeoutVote) : Prop :=
  (∀ k, C.members[t.signer]? = some k → C.Honest k →
      ∃ s, H.events k s = .timeout t.view.toNat ((hq t).map UInt64.toNat)) ∧
    ∀ qc, t.highPqc = some qc → qc.fields.view ≤ t.view ∧
      HonestPrepareQC H qc.fields.view.toNat (toQC qc).fields.value

/-- `verify_timeout_signature`, in order. -/
theorem verifyTimeoutSignature_ok {v : Verifier} {verify : Verify} {multi : MultiAggregate}
    {tmo : TmoArgs → List UInt8} {t : TimeoutVote} (ok : verifyTimeoutSignature v verify multi tmo t = .ok ()) :
    ∃ pk, key v t.instanceId t.epoch t.epochContext t.signer = .ok pk ∧ sigOk verify multi tmo pk t = true ∧
      ∀ qc, t.highPqc = some qc → qc.fields.kind = .prepare ∧ qc.fields.height = t.height ∧
        qc.fields.view ≤ t.view := by
  unfold verifyTimeoutSignature at ok
  cases hk : key v t.instanceId t.epoch t.epochContext t.signer with
  | error e => simp [hk] at ok
  | ok pk =>
    simp only [hk] at ok
    by_cases late : t.loadedSince.any (fun s => decide (s > t.view)) = true
    · rw [if_pos late] at ok
      cases ok
    rw [if_neg late] at ok
    cases hc : carriedCheck t with
    | error e => simp [hc] at ok
    | ok u =>
      cases u
      simp only [hc] at ok
      cases hv : sigOk verify multi tmo pk t with
      | false => simp [hv] at ok
      | true =>
        refine ⟨pk, by first | exact hk | rfl, by first | exact hv | rfl, fun qc hq => ?_⟩
        unfold carriedCheck at hc
        rw [hq] at hc
        simp only at hc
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
        refine ⟨bad.1, bad.2.2.2, ?_⟩
        rw [UInt64.le_iff_toNat_le]
        rw [gt_iff_lt, UInt64.lt_iff_toNat_lt] at above
        omega

/-- `verify_timeout` runs `verify_timeout_signature` first. -/
theorem verifyTimeout_signature {v : Verifier} {agg : Aggregate} {verify : Verify} {multi : MultiAggregate}
    {tmo : TmoArgs → List UInt8} {t : TimeoutVote} (ok : verifyTimeout v agg verify multi tmo t = .ok ()) :
    verifyTimeoutSignature v verify multi tmo t = .ok () := by
  unfold verifyTimeout at ok
  cases sig : verifyTimeoutSignature v verify multi tmo t with
  | error e => simp [sig] at ok
  | ok u => cases u; rfl

/-- **`Pooled` implies `PoolOk`.** -/
theorem pooled_poolOk (S : QcSetting C H) (T : TcSetting C H S) {verify : Verify}
    {vreached : Nat → List UInt8 → Nat → Prop} {me : Nat} {t : TimeoutVote}
    (pooled : Pooled S T verify vreached me t) : PoolOk S T verify vreached me t := by
  obtain ⟨height, ⟨run, seen⟩ | ⟨signer, own⟩⟩ := pooled
  · obtain ⟨_, _, _, carried⟩ := verifyTimeout_ok run
    refine ⟨height, fun qc hq => ?_, Or.inl ⟨verifyTimeout_signature run, seen.1⟩⟩
    obtain ⟨kind, qcHeight, le, checked⟩ := carried qc hq
    have accepts : Accepts S.ctx S.agg S.reached (toQC qc) := by
      refine ⟨qc, rfl, ?_, ?_⟩
      · show verifyQc (S.ctx qc.fields.height) S.agg qc = .ok ()
        rw [qcHeight, height]
        exact checked
      · show Seen S.reached (S.ctx qc.fields.height) qc
        rw [qcHeight, height]
        exact seen.2 qc hq
    exact ⟨kind, le, (qcContract S).sound ((qcContract_ok S _).mpr accepts)⟩
  · exact ⟨height, own.2, Or.inr (Or.inl ⟨signer, own⟩)⟩

/-- **What a timeout satisfying `PoolOk` gives** (`CompiledFormTc.pooled_facts` for `PoolOk`). -/
theorem poolOk_facts (S : QcSetting C H) (T : TcSetting C H S) {verify : Verify}
    {vreached : Nat → List UInt8 → Nat → Prop}
    (origin : SignatureOrigin C (S.ctx T.height) T.height T.tmo verify vreached T.tlog) {me : Nat}
    {t : TimeoutVote} (ok : PoolOk S T verify vreached me t) : TimeoutFacts C H t := by
  obtain ⟨height, carried, branch⟩ := ok
  refine ⟨fun k hk honest => ?_, fun qc hq => ?_⟩
  · rcases branch with ⟨run, seen⟩ | ⟨_, own⟩ | ⟨_, restored⟩
    · obtain ⟨pk, hkey, hv, _⟩ := verifyTimeoutSignature_ok run
      obtain ⟨inst, ep, ctx, look⟩ := (key_ok_iff _ _ _ _ _ _).mp hkey
      rw [S.members] at look
      have e : pk = k := Option.some.inj (look.symm.trans hk)
      subst e
      have reached := seen pk hkey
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
    · obtain ⟨s, logged⟩ := own.1 k hk honest
      exact T.timeoutRecorded k s _ _ logged honest
    · obtain ⟨_, _, _, _, sum, res⟩ := restored k hk honest
      obtain ⟨s, _, ev⟩ := sum.timedOut _ (res.built _ rfl)
      exact ⟨s, ev⟩
  · obtain ⟨kind, le, sound⟩ := carried qc hq
    exact ⟨le, sound.prepare kind⟩

/-! ## The writers -/

/-- The checks `on_timeout(t)` passed when it reaches `timeout_insert(t)`. -/
theorem inserts_facts {v : Verifier} {verify : Verify} {multi : MultiAggregate} {tmo : TmoArgs → List UInt8}
    {i : TimeoutCall} {t : TimeoutVote} (h : onTimeoutInserts v verify multi tmo i t = true) :
    t.height = i.coreHeight ∧ verifyTimeoutSignature v verify multi tmo t = .ok () ∧
      ∀ qc, t.highPqc = some qc → i.lock = some qc ∨ i.verified = true := by
  unfold onTimeoutInserts at h
  by_cases hh : t.height ≠ i.coreHeight
  · rw [if_pos hh] at h
    cases h
  rw [if_neg hh] at h
  cases hs : i.slot with
  | none => simp [hs] at h
  | some old =>
    simp only [hs] at h
    by_cases st : stale old t = true
    · rw [if_pos st] at h
      cases h
    rw [if_neg st] at h
    cases hv : verifyTimeoutSignature v verify multi tmo t with
    | error e => rw [hv] at h; simp [isOk] at h
    | ok u =>
      cases u
      refine ⟨Decidable.not_not.mp hh, rfl, fun qc hq => ?_⟩
      rw [hv, hq] at h
      simp only [isOk, Bool.not_true, Bool.false_eq_true, ite_false] at h
      by_cases locked : i.lock = some qc
      · exact Or.inl locked
      · right
        cases hver : i.verified with
        | true => rfl
        | false => simp [locked, hver] at h

/-- `CompiledLearn`'s observation record (`TimeoutIn`) of the same `on_timeout(t)` call. -/
def learnIn (v : Verifier) (verify : Verify) (multi : MultiAggregate) (tmo : TmoArgs → List UInt8)
    (i : TimeoutCall) (t : TimeoutVote) : CompiledLearnProgram.TimeoutIn :=
  ⟨t.height, i.coreHeight, i.slot.isSome, i.slot.any (fun old => stale old t),
    isOk (verifyTimeoutSignature v verify multi tmo t), t.highPqc.map toQC, i.lock.map toQC, i.verified,
    i.slot.any (fun old => equivocates old t)⟩

/-- **The inserted timeout's QC is the one `on_timeout` passed to `on_qc`**: when `on_timeout(t)`
reaches `timeout_insert(t)` and `t` carries `qc`, `CompiledLearnProgram.timeoutQc` of the same
call is `toQC qc`, so `CompiledJustify.Route.timeout` describes that `on_qc` call. -/
theorem inserts_timeoutQc {v : Verifier} {verify : Verify} {multi : MultiAggregate} {tmo : TmoArgs → List UInt8}
    {i : TimeoutCall} {t : TimeoutVote} (h : onTimeoutInserts v verify multi tmo i t = true) {qc : Qc}
    (hq : t.highPqc = some qc) :
    CompiledLearnProgram.timeoutQc (learnIn v verify multi tmo i t) = some (toQC qc) := by
  unfold onTimeoutInserts at h
  by_cases hh : t.height ≠ i.coreHeight
  · rw [if_pos hh] at h
    cases h
  rw [if_neg hh] at h
  have hh' : t.height = i.coreHeight := Decidable.not_not.mp hh
  cases hs : i.slot with
  | none => simp [hs] at h
  | some old =>
    simp only [hs] at h
    by_cases st : stale old t = true
    · rw [if_pos st] at h
      cases h
    rw [if_neg st] at h
    cases hv : verifyTimeoutSignature v verify multi tmo t with
    | error e => rw [hv] at h; simp [isOk] at h
    | ok u =>
      cases u
      rw [hv, hq] at h
      simp only [isOk, Bool.not_true, Bool.false_eq_true, ite_false] at h
      have heq : equivocates old t = false := by
        cases he : equivocates old t
        · rfl
        · simp [he] at h
      have gate : i.lock = some qc ∨ i.verified = true := by
        by_cases locked : i.lock = some qc
        · exact Or.inl locked
        · right
          cases hver : i.verified
          · simp [locked, hver] at h
          · rfl
      rcases gate with locked | ver
      · simp [CompiledLearnProgram.timeoutQc, learnIn, hs, hq, hv, hh', st, heq, isOk, locked]
      · simp [CompiledLearnProgram.timeoutQc, learnIn, hs, hq, hv, hh', st, heq, isOk, ver]

/-- The view argument of the signing request: the carried QC's view as a `SigningRefinement.View`. -/
def qcView (qc : Qc) : View := ⟨qc.fields.view.toNat, qc.fields.view.toNat_lt_size⟩

/-- **One write of `Core.timeouts`**, one constructor per caller of `timeout_insert` (the
translator's caller inventory). Each inserts `t` with the compiled `timeoutInsert`. Premises
are observations of the call and named statements about Rust; see the report for the class
of each. `D` is the certificate digest binding of the cache that `verify_qc_cached` reads. -/
inductive PoolStep (S : QcSetting C H) (T : TcSetting C H S) (D : Digests H) (verify : Verify)
    (vreached : Nat → List UInt8 → Nat → Prop) (me : Nat) : Pool → Pool → Prop where
  /-- `on_timeout(t)` (timeout.rs:92) reached `timeout_insert(t)` (:144): `onTimeoutInserts`.
  `core` [obs]: `Core.height` is the setting's height (only `enter_height` and `Core::blank`
  write it, and both reset the pool). `seen` [obs]. `lockSound` [rust]: the lock `high_pqc`
  is sound (`CompiledJustify.learned`, `RestartSigning.restoredLockHonest`). `c`, `covered`,
  `call`, `digest`, `ok`, `observed`: the `verify_qc_cached(qc)` call against a covered
  cache, as in `CompiledJustify.Route.timeout`. `cache` [obs]: the digests' height is the
  setting's (the carried QC is of `Core.height` by `on_timeout`'s height checks). -/
  | received (pool : Pool) (t : TimeoutVote) (i : TimeoutCall)
      (core : i.coreHeight = T.height)
      (inserts : onTimeoutInserts (S.ctx T.height) verify T.multi T.tmo i t = true)
      (seen : SigSeen vreached T.treached T.tmo (S.ctx T.height) t)
      (lockSound : ∀ qc, t.highPqc = some qc → i.lock = some qc → QcSound H (toQC qc))
      (c : CompiledCertCacheProgram.Cache) (covered : CompiledCertCache.Covered (Good D) c)
      (call : CompiledCertCacheProgram.QcCall)
      (digest : ∀ qc, t.highPqc = some qc → call.digest = D.digest (.qc (toQC qc)))
      (ok : ∀ qc, t.highPqc = some qc → call.verified = true → (qcContract S).ok (toQC qc) = true)
      (observed : (CompiledCertCacheProgram.verifyQcCached call c).1 = i.verified)
      (cache : D.height = T.height) :
      PoolStep S T D verify vreached me pool (timeoutInsert pool t)
  /-- `sign_timeout(w)` (timeout.rs:17) inserted the vote its compiled `build_timeout`
  returned (`CompiledSigningProgram.buildTimeoutNormal`, frame: the domain fields are reread
  unchanged). `selected` [rust]: `carried = reserved.map_or_else(|| high_pqc, |t| t.high_pqc)`
  (`CompiledSigningProgram.timeoutCarry` on raw certificates). `asPooled`: the inserted
  `TimeoutVote` has the built vote's height, view, QC and member index. `ctxHeight` [obs].
  `logged` [obs]: a successful `Core::sign` of an honest key is in the timeout log.
  `lockOk` [rust]: the lock is a sound Prepare QC at a view `≤ w` (`CompiledViewInvariant.Inv`
  with `site_ge`, and `lockSound` above). `reservedOk` [rust]: a reservation is of view `w`
  (`timeoutReserved`) and `RecordCarried`. -/
  | own (pool : Pool) (t : TimeoutVote) (ctx : TimeoutBuildContext) (slot : Nat) (member : UInt32)
      (w : View) (lock : Option Qc) (reserved : Option (UInt64 × Option Qc)) (carried : Option Qc)
      (sign : TimeoutSignerArgs → Option Nat) (vote : BuiltTimeoutVote Qc)
      (emitted : buildTimeoutNormal qcView ctx ctx slot member w carried sign = some vote)
      (selected : carried = (reserved.map Prod.snd).getD lock)
      (asPooled : t.height = vote.height ∧ t.view.toNat = vote.view.val ∧ t.highPqc = vote.highPqc ∧
        t.signer = vote.memberIndex.toNat)
      (ctxHeight : ctx.height = T.height) (signer : member.toNat = me)
      (logged : ∀ k, C.members[me]? = some k → C.Honest k → ∀ (a : TimeoutSignerArgs) sig, sign a = some sig →
        ∃ s, T.tlog k s = some (a.view.val, a.message.hq.map Fin.val))
      (lockOk : ∀ qc, lock = some qc → CarriedSound H t.view qc)
      (reservedOk : ∀ r, reserved = some r → r.1 = t.view ∧ RecordCarried H r) :
      PoolStep S T D verify vreached me pool (timeoutInsert pool t)
  /-- `restore_round` (restart.rs:381) inserted `build_timeout(me, r.view, r.high_pqc)` for the
  record's `RecordedTimeout` `r`, after `same_height(h0)`. `height` [rust]: `build_timeout`
  reads `Core.height`, unchanged until `h0` is read and checked by `same_height(h0)`.
  `durable` [rust]: `RestoredDurable`. `recorded` [rust]: `RecordCarried`. -/
  | restored (pool : Pool) (t : TimeoutVote) (r : UInt64 × Option Qc)
      (asPooled : t.view = r.1 ∧ t.highPqc = r.2 ∧ t.signer = me) (height : t.height = T.height)
      (durable : RestoredDurable C H t) (recorded : RecordCarried H r) :
      PoolStep S T D verify vreached me pool (timeoutInsert pool t)

/-- Pools reachable from a fresh pool (`enter_height`, `Core::blank`: `vec![None; n]`) by the
compiled writers, at one height. -/
inductive Reach (S : QcSetting C H) (T : TcSetting C H S) (D : Digests H) (verify : Verify)
    (vreached : Nat → List UInt8 → Nat → Prop) (me : Nat) : Pool → Prop where
  | fresh (n : Nat) : Reach S T D verify vreached me (freshPool n)
  | step {pool pool' : Pool} (prior : Reach S T D verify vreached me pool)
      (st : PoolStep S T D verify vreached me pool pool') : Reach S T D verify vreached me pool'

/-- **The own insertion satisfies `OwnTimeout`**, from `sign_timeout`'s compiled
`build_timeout` (`CompiledSigning.buildTimeout_emitted`). -/
theorem own_timeout {S : QcSetting C H} (T : TcSetting C H S) {me : Nat} {t : TimeoutVote} {ctx : TimeoutBuildContext}
    {slot : Nat} {member : UInt32} {w : View} {lock : Option Qc} {reserved : Option (UInt64 × Option Qc)}
    {carried : Option Qc} {sign : TimeoutSignerArgs → Option Nat} {vote : BuiltTimeoutVote Qc}
    (emitted : buildTimeoutNormal qcView ctx ctx slot member w carried sign = some vote)
    (selected : carried = (reserved.map Prod.snd).getD lock)
    (asPooled : t.height = vote.height ∧ t.view.toNat = vote.view.val ∧ t.highPqc = vote.highPqc ∧
      t.signer = vote.memberIndex.toNat)
    (signer : member.toNat = me)
    (logged : ∀ k, C.members[me]? = some k → C.Honest k → ∀ (a : TimeoutSignerArgs) sig, sign a = some sig →
      ∃ s, T.tlog k s = some (a.view.val, a.message.hq.map Fin.val))
    (lockOk : ∀ qc, lock = some qc → CarriedSound H t.view qc)
    (reservedOk : ∀ r, reserved = some r → r.1 = t.view ∧ RecordCarried H r) :
    t.signer = me ∧ OwnTimeout C H T.tlog t := by
  obtain ⟨_, vHigh, vMember, _, _, _, vSign⟩ := CompiledSigning.buildTimeout_emitted qcView rfl emitted
  obtain ⟨_, tView, tHigh, tSigner⟩ := asPooled
  have isMe : t.signer = me := by rw [tSigner, vMember, signer]
  refine ⟨isMe, fun k hk honest => ?_, fun qc hq => ?_⟩
  · rw [isMe] at hk
    obtain ⟨s, logged'⟩ := logged k hk honest _ _ vSign
    refine ⟨s, ?_⟩
    rw [logged']
    have e : (vote.highPqc.map qcView).map Fin.val = (hq t).map UInt64.toNat := by
      unfold hq
      rw [tHigh]
      cases vote.highPqc <;> rfl
    show some (vote.view.val, (vote.highPqc.map qcView).map Fin.val) = _
    rw [← tView, e]
  · rw [tHigh, vHigh, selected] at hq
    cases hr : reserved with
    | none =>
      rw [hr] at hq
      exact lockOk qc hq
    | some r =>
      rw [hr] at hq
      obtain ⟨rView, rOk⟩ := reservedOk r hr
      rw [← rView]
      exact rOk qc hq

/-- **Each writer inserts a timeout satisfying `PoolOk`.** -/
theorem step_ok {S : QcSetting C H} {T : TcSetting C H S} {D : Digests H} {verify : Verify}
    {vreached : Nat → List UInt8 → Nat → Prop} {me : Nat} {pool pool' : Pool}
    (st : PoolStep S T D verify vreached me pool pool') :
    ∃ t, pool' = timeoutInsert pool t ∧ PoolOk S T verify vreached me t := by
  cases st with
  | received t i core inserts seen lockSound c covered call digest ok observed cache =>
    refine ⟨t, rfl, ?_⟩
    obtain ⟨height, sig, carriedQc⟩ := inserts_facts inserts
    obtain ⟨_, _, _, carried⟩ := verifyTimeoutSignature_ok sig
    refine ⟨height.trans core, fun qc hq => ?_, Or.inl ⟨sig, seen⟩⟩
    obtain ⟨kind, qcHeight, le⟩ := carried qc hq
    refine ⟨kind, le, ?_⟩
    by_cases locked : i.lock = some qc
    · exact lockSound qc hq locked
    · have v : i.verified = true := (carriedQc qc hq).resolve_left locked
      have h' : (toQC qc).fields.height = D.height := qcHeight.trans ((height.trans core).trans cache.symm)
      exact CompiledJustify.verifyQc_sound covered (digest qc hq) (ok qc hq) h' (observed.trans v)
  | own t ctx slot member w lock reserved carried sign vote emitted selected asPooled ctxHeight signer
      logged lockOk reservedOk =>
    refine ⟨t, rfl, ?_⟩
    have vHeight : vote.height = ctx.height :=
      (CompiledSigning.buildTimeout_emitted qcView rfl emitted).2.2.2.2.2.1
    obtain ⟨isMe, own⟩ := own_timeout T emitted selected asPooled signer logged lockOk reservedOk
    exact ⟨asPooled.1.trans (vHeight.trans ctxHeight), fun qc hq => own.2 qc hq, Or.inr (Or.inl ⟨isMe, own⟩)⟩
  | restored t r asPooled height durable recorded =>
    refine ⟨t, rfl, ?_⟩
    obtain ⟨tView, tHigh, tSigner⟩ := asPooled
    refine ⟨height, fun qc hq => ?_, Or.inr (Or.inr ⟨tSigner, durable⟩)⟩
    rw [tHigh] at hq
    rw [tView]
    exact recorded qc hq

/-- A timeout of the pool after `timeout_insert(t)` was in the pool before or is `t`. -/
theorem mem_timeoutInsert {pool : Pool} {t x : TimeoutVote} (m : some x ∈ timeoutInsert pool t) :
    some x ∈ pool ∨ x = t := by
  unfold timeoutInsert at m
  cases h : pool[t.signer]? with
  | none =>
    simp only [h] at m
    exact Or.inl m
  | some old =>
    simp only [h] at m
    split at m
    · rcases List.mem_or_eq_of_mem_set m with inner | eq
      · exact Or.inl inner
      · exact Or.inr (Option.some.inj eq)
    · exact Or.inl m

/-- **The invariant.** Every timeout of a reachable pool satisfies `PoolOk`. -/
theorem reach_ok (S : QcSetting C H) (T : TcSetting C H S) (D : Digests H) (verify : Verify)
    (vreached : Nat → List UInt8 → Nat → Prop) (me : Nat) {pool : Pool}
    (reach : Reach S T D verify vreached me pool) : ∀ t, some t ∈ pool → PoolOk S T verify vreached me t := by
  induction reach with
  | fresh n =>
    intro t m
    simp [freshPool, List.mem_replicate] at m
  | @step pool pool' _ st ih =>
    intro x m
    obtain ⟨t, rfl, ok⟩ := step_ok st
    rcases mem_timeoutInsert m with inner | rfl
    · exact ih x inner
    · exact ok

/-! ## The formed TC -/

/-- `try_form_tc` called `form_tc` on the pooled timeouts of the view. -/
theorem tryFormTc_some {members : List Nat} {aggregate : List Nat → Option Nat} {highTc : Option UInt64}
    {timeouts : Pool} {view : UInt64} {raw : CompiledTcVerifierProgram.TimeoutCert}
    (formedTc : tryFormTc members aggregate highTc timeouts view = some raw) :
    formTc members.length aggregate (sameView timeouts view) = some raw := by
  unfold tryFormTc at formedTc
  by_cases hb : highTc.all (fun w => decide (w < view)) = true
  · rw [if_pos hb] at formedTc
    by_cases he : (sameView timeouts view).length ≥ committeeQ members.length
    · rw [if_pos he] at formedTc
      exact formedTc
    · rw [if_neg he] at formedTc
      cases formedTc
  · rw [if_neg hb] at formedTc
    cases formedTc

theorem mem_sameView {timeouts : Pool} {view : UInt64} {x : TimeoutVote} (m : x ∈ sameView timeouts view) :
    some x ∈ timeouts ∧ x.view = view := by
  obtain ⟨m', hv⟩ := List.mem_filter.mp m
  obtain ⟨o, mo, ho⟩ := List.mem_filterMap.mp m'
  simp only [id] at ho
  subst ho
  exact ⟨mo, of_decide_eq_true hv⟩

/-- **A locally formed TC is sound** from per-timeout facts: `CompiledFormTc.formed` with its
`Pooled` premise replaced by `TimeoutFacts` of every pooled timeout. -/
theorem formedOf {timeouts : Pool} (facts : ∀ t, some t ∈ timeouts → TimeoutFacts C H t)
    {aggregate : List Nat → Option Nat} {highTc : Option UInt64} {view : UInt64}
    {raw : CompiledTcVerifierProgram.TimeoutCert}
    (formedTc : tryFormTc C.members aggregate highTc timeouts view = some raw)
    {t : Tc} (den : Denotes C.members raw t) : TcSound H t := by
  have formTcEq := tryFormTc_some formedTc
  have inPool : ∀ x ∈ sameView timeouts view, TimeoutFacts C H x :=
    fun x m => facts x (mem_sameView m).1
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
    have facts := inPool x (cMem x m)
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
    obtain ⟨s, ev⟩ := (inPool x (cMem x mx)).1 p hk honest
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
      exact ((inPool h (cMem h hMem)).2 qc hq').2

/-- `formed` under `PoolOk`. -/
theorem formedOk (S : QcSetting C H) (T : TcSetting C H S) (verify : Verify)
    (vreached : Nat → List UInt8 → Nat → Prop)
    (origin : SignatureOrigin C (S.ctx T.height) T.height T.tmo verify vreached T.tlog)
    (me : Nat) (timeouts : Pool) (ok : ∀ t, some t ∈ timeouts → PoolOk S T verify vreached me t)
    {aggregate : List Nat → Option Nat} {highTc : Option UInt64} {view : UInt64}
    {raw : CompiledTcVerifierProgram.TimeoutCert}
    (formedTc : tryFormTc C.members aggregate highTc timeouts view = some raw)
    {t : Tc} (den : Denotes C.members raw t) : TcSound H t :=
  formedOf (fun x m => poolOk_facts S T origin (ok x m)) formedTc den

/-- **A locally formed TC is sound** (`Step.formedTc.formed`), with the pool premise
"reachable by the compiled writers" (`Reach`) in place of `CompiledFormTc.formed`'s `Pooled`.
Hypotheses: `origin` [crypto], the settings, and the premises of the `Reach` derivation's
steps. -/
theorem formedReach (S : QcSetting C H) (T : TcSetting C H S) (D : Digests H) (verify : Verify)
    (vreached : Nat → List UInt8 → Nat → Prop)
    (origin : SignatureOrigin C (S.ctx T.height) T.height T.tmo verify vreached T.tlog)
    (me : Nat) {timeouts : Pool} (reach : Reach S T D verify vreached me timeouts)
    {aggregate : List Nat → Option Nat} {highTc : Option UInt64} {view : UInt64}
    {raw : CompiledTcVerifierProgram.TimeoutCert}
    (formedTc : tryFormTc C.members aggregate highTc timeouts view = some raw)
    {t : Tc} (den : Denotes C.members raw t) : TcSound H t :=
  formedOk S T verify vreached origin me timeouts (reach_ok S T D verify vreached me reach) formedTc den

end Sumeragi.CompiledTimeoutPool
