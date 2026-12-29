import Sumeragi.CompiledJustifyProgram
import Sumeragi.CompiledSigningProgram
import Sumeragi.CompiledLearn
import Sumeragi.CompiledCertCache
import Sumeragi.RouteOrigin

/-! # The justification rule of the compiled proposal path

Theorems over `CompiledJustifyProgram`, the projection of the reviewed MIR of
`on_proposal`, `check_justify`, `justify_defect`, `check_header`,
`header_defect`, `accept_proposal` and `certified_results`.

* `accepted` and `justified_value` cover the case without an exclusion.
  A positive-view proposal must follow the preceding TC's high, if present.
* `prepare_value` identifies the candidate's block and any required execution result.
* `justified_general` proves the received-proposal disjunction for
  `HonestMemberRules.justified`. With a second TC the projection checks
  both view bounds, context, the other block and the second verifier.
  Its cache starts at the state returned by the first verifier.
* The leader's own proposals reach `accept_proposal` through
  `send_proposal` (not compiled here). -/
namespace Sumeragi.CompiledJustify

open CompiledJustifyProgram CompiledLearnProgram CompiledCertCacheProgram CompiledCertCache
open VotePool (QC)

theorem checkedSub_one {a v : UInt64} (h : checkedSub a 1 = some v) : v.toNat + 1 = a.toNat := by
  unfold checkedSub at h
  split at h
  · contradiction
  · rename_i hlt
    have le : (1 : UInt64) ≤ a := UInt64.not_lt.mp hlt
    obtain rfl := (Option.some.inj h).symm
    rw [UInt64.toNat_sub_of_le a 1 le]
    have : (1 : UInt64).toNat ≤ a.toNat := le
    have one : (1 : UInt64).toNat = 1 := rfl
    omega

/-- `justify_defect` returned `None` for a proposal above view zero. -/
theorem justifyDefect_none {view height : UInt64} {justify : Option TcHead} {verified : Bool}
    {exclusion : Option Exclusion}
    (none_ : justifyDefect view justify height verified exclusion = none) (pos : view ≠ 0) :
    ∃ tc, justify = some tc ∧ tc.height = height ∧ tc.view.toNat + 1 = view.toNat ∧
      tc.instanceOk = true ∧ verified = true := by
  unfold justifyDefect at none_
  have : (view == 0) = false := by simpa using pos
  simp only [this, Bool.false_eq_true, ite_false] at none_
  cases hj : justify with
  | none => simp [hj] at none_
  | some tc =>
    simp only [hj] at none_
    by_cases hh : tc.height = height
    · simp only [hh, bne_self_eq_false, Bool.false_eq_true, ite_false] at none_
      by_cases hv : (some tc.view != checkedSub view 1) = true
      · simp [hv] at none_
      · simp only [hv, Bool.false_eq_true, ite_false] at none_
        have eq : checkedSub view 1 = some tc.view := by
          cases hc : checkedSub view 1 with
          | none => simp [hc] at hv
          | some v =>
            simp [hc] at hv
            rw [hv]
        have hiv : (tc.instanceOk && verified) = true := by
          cases hn : (tc.instanceOk && verified)
          · rw [hn] at none_
            simp at none_
          · rfl
        obtain ⟨hi, hver⟩ := Bool.and_eq_true_iff.mp hiv
        exact ⟨tc, rfl, hh, checkedSub_one eq, hi, hver⟩
    · simp [hh] at none_

/-- Every supplied witness was checked, including the second cached verifier call. -/
theorem exclusionChecked {p : ProposalIn} {tc : TcHead} {a : Exclusion}
    (ok : justifyDefect p.view p.justify p.height p.verified p.exclusion = none)
    (main : p.justify = some tc) (attached : p.exclusion = some a) :
    permitsFresh tc a = true ∧ a.tc.instanceOk = true ∧ a.verified = true := by
  rw [main, attached] at ok
  unfold justifyDefect at ok
  split at ok
  · contradiction
  simp [Option.any] at ok
  grind

/-- The TC rule: `header_defect` returned `None` for a re-proposal of `Q`. -/
theorem headerDefect_none {first fresh : Option Defect} {view : UInt64} {justify : Option TcHead}
    {bh : Nat} (none_ : headerDefect first view justify bh fresh = none) (pos : view ≠ 0)
    {q : QC} (carriedQ : carried justify = some q) : bh = q.fields.value.blockHash := by
  unfold headerDefect at none_
  cases first with
  | some _ => simp at none_
  | none =>
    have gt : decide (view > 0) = true := by
      simp only [decide_eq_true_eq]
      exact UInt64.pos_iff_ne_zero.mpr pos
    simp only [carriedQ, Option.filter, gt, noTcRule, Bool.not_false, Bool.and_self, ite_true] at none_
    by_cases same : bh = q.fields.value.blockHash
    · exact same
    · simp [same] at none_

/-- **Acceptance.** What `on_proposal` established before `accept_proposal(Some(from), ..)`. -/
theorem accepted {i : ProposalIn} (ordinary : i.exclusion = none) {h : Held} (acc : onProposalAccepts i = some h) (pos : i.view ≠ 0) :
    ∃ tc, i.justify = some tc ∧ tc.height = i.height ∧ tc.view.toNat + 1 = i.view.toNat ∧
      tc.instanceOk = true ∧ i.verified = true ∧ i.view = i.coreView ∧
      h = accept i.view i.justify i.bh ∧
      ∀ q, tc.high = some q → i.bh = q.fields.value.blockHash ∧ h.expected = some q.fields.value.result := by
  unfold onProposalAccepts at acc
  cases ha : i.admitted <;> simp only [ha, Bool.not_false, Bool.not_true, Bool.false_eq_true,
    ite_true, ite_false, reduceCtorEq] at acc
  cases hb : i.heldBefore <;> simp only [hb, Bool.false_eq_true, ite_true, ite_false, reduceCtorEq] at acc
  cases hd : justifyDefect i.view i.justify i.height i.verified i.exclusion with
  | some _ => simp [hd] at acc
  | none =>
    simp only [hd] at acc
    obtain ⟨tc, hj, height, view, inst, verified⟩ := justifyDefect_none hd pos
    cases hs : i.same <;> simp only [hs, Bool.not_false, Bool.not_true, Bool.false_eq_true,
      ite_true, ite_false, reduceCtorEq] at acc
    cases hh : i.heldAfter <;> simp only [hh, Bool.false_eq_true, ite_true, ite_false, reduceCtorEq] at acc
    by_cases lt : i.view < i.coreView
    · simp [lt] at acc
    by_cases gt : i.view > i.coreView
    · simp [lt, gt] at acc
    simp only [lt, gt, ite_false] at acc
    have eqView : i.view = i.coreView := by
      have := UInt64.not_lt.mp lt
      have := UInt64.not_lt.mp gt
      exact UInt64.le_antisymm (by assumption) (by assumption)
    cases hp : i.parent with
    | some _ => simp [hp] at acc
    | none =>
      simp only [hp] at acc
      simp only [ordinary, required, Option.isNone_none, ite_true] at acc
      cases hhd : headerDefect i.first i.view i.justify i.bh i.fresh with
      | some _ => simp [hhd] at acc
      | none =>
        simp only [hhd, Option.some.injEq] at acc
        refine ⟨tc, hj, height, view, inst, verified, eqView, acc.symm, fun q hq => ?_⟩
        have carriedQ : carried i.justify = some q := by simp [carried, hj, hq]
        refine ⟨headerDefect_none hhd pos carriedQ, ?_⟩
        have gt0 : decide (i.view > 0) = true := by
          simp only [decide_eq_true_eq]
          exact UInt64.pos_iff_ne_zero.mpr pos
        rw [← acc]
        simp [accept, carriedQ, Option.filter, gt0, noTcRule]

/-- `try_prepare`'s candidate for a held proposal: the held block hash, and the expected
result when `certified_results` reads the held proposal. -/
theorem prepare_value {pi : CompiledSigningProgram.PrepareInput} {me : Nat}
    {c : PrepareReservation.Vote} (chosen : CompiledSigningProgram.preparePrefix pi = some (me, c))
    {h : Held} {lock : Option QC} (held : pi.proposal = some (h.view, h.bh))
    (certified : pi.certified = certifiedResults (some h) lock) :
    c.view = h.view ∧ c.value.blockHash = h.bh ∧ ∀ e, h.expected = some e → c.value.result = e := by
  obtain ⟨m, _, rest⟩ := Option.bind_eq_some_iff.mp chosen
  by_cases stop : (CompiledSigningProgram.prepareFence pi.timeout pi.view || !pi.hasSafety || pi.mine) = true
  · simp [stop] at rest
  simp only [if_neg stop] at rest
  obtain ⟨v, candidate, last⟩ := Option.bind_eq_some_iff.mp rest
  by_cases bad : (pi.previous.any (fun p => CompiledSigningProgram.prepareConflict p v) ||
      (pi.certified v.value.blockHash).any (fun e => e != v.value.result)) = true
  · simp [bad] at last
  have same : v = c := congrArg Prod.snd (Option.some.inj (by simpa only [if_neg bad] using last))
  subst v
  unfold CompiledSigningProgram.prepareCandidate at candidate
  obtain ⟨⟨w, bh⟩, hp, rest'⟩ := Option.bind_eq_some_iff.mp candidate
  rw [held] at hp
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj hp)
  by_cases off : (!(h.view == pi.view) || !pi.body h.bh) = true
  · simp [off] at rest'
  simp only [if_neg off] at rest'
  obtain ⟨r, _, eq⟩ := Option.bind_eq_some_iff.mp rest'
  obtain rfl := (Option.some.inj eq)
  have view : h.view = pi.view := by
    cases hv : (h.view == pi.view) <;> simp_all
  refine ⟨view.symm, rfl, fun e he => Classical.byContradiction fun ne => ?_⟩
  have member : e ∈ certifiedResults (some h) lock h.bh := by
    simp [certifiedResults, Option.filter, he]
  apply bad
  rw [Bool.or_eq_true]
  right
  rw [certified]
  exact List.any_eq_true.mpr ⟨e, member, bne_iff_ne.mpr (Ne.symm ne)⟩

/-- **Justification.** A Prepare candidate built by `try_prepare` for the proposal that
`on_proposal` accepted at view `w + 1`: the proposal carried a verified TC at view `w`, and
when that TC carries `Q` the candidate's value is `Q.value`. -/
theorem justified_value {i : ProposalIn} (ordinary : i.exclusion = none) {h : Held} (acc : onProposalAccepts i = some h) {w : Nat}
    (view : i.view.toNat = w + 1) {pi : CompiledSigningProgram.PrepareInput} {me : Nat}
    {c : PrepareReservation.Vote} (chosen : CompiledSigningProgram.preparePrefix pi = some (me, c))
    {lock : Option QC} (held : pi.proposal = some (h.view, h.bh))
    (certified : pi.certified = certifiedResults (some h) lock) :
    ∃ tc, i.justify = some tc ∧ tc.height = i.height ∧ tc.view.toNat = w ∧ tc.instanceOk = true ∧
      i.verified = true ∧ c.view = i.view ∧
      ∀ q, tc.high = some q → c.value = q.fields.value := by
  have pos : i.view ≠ 0 := by
    intro zero
    rw [zero] at view
    simp at view
  obtain ⟨tc, hj, height, tcView, inst, verified, _, stored, rule⟩ := accepted ordinary acc pos
  obtain ⟨cv, cbh, cres⟩ := prepare_value chosen held certified
  refine ⟨tc, hj, height, by omega, inst, verified, by rw [cv, stored]; rfl, fun q hq => ?_⟩
  obtain ⟨bh, expected⟩ := rule q hq
  have hbh : h.bh = i.bh := by rw [stored]; rfl
  cases hc : c.value
  rename_i cb cr
  rw [hc] at cbh cres
  simp only at cbh cres
  rw [cres _ expected, cbh, hbh, bh]

/-! ## From "the cached verifier returned `true`" to `HonestMemberRules`

`learned` gives `HonestPrepareQC` for the certificate `on_qc` stores, by
route; `justified` gives an `HonestTimeoutCert` binding the value of a Prepare
candidate for a proposal `on_proposal` accepted. Both read the cached
verifiers through `CompiledCertCache`: a cache that is `Covered` by `Good`
(every cached digest denotes a sound certificate) answers `true` only for sound
certificates, and every compiled insertion keeps it covered (`covered_step`).

Hypotheses, all explicit:

* `Digests.binding` (cryptographic): a digest never denotes both a sound and an
  unsound certificate (collision resistance of `Qc::digest` and
  `TimeoutCert::digest`, which hash domain-separated preimages).
* `QcContract` (aggregate QC verifier): `origin` is the signature-origin
  premise `RouteOrigin.HonestOrigin` (cryptographic); `recorded` is
  `VoteAuthentication.Recorded` (the honest signing path logs; Rust not
  derived); `verify` says `Verifier::verify_qc(q).is_ok()` is
  `RouteCertificate.verify` of the certificate's packet at its height (Rust not
  derived: `crypto.rs::Verifier::verify_qc`, `Crypto::verify_aggregate`);
  `seen` says an `Ok` result is a reached aggregate verification (the
  observation itself).
* `TcContract` (aggregate TC verifier): `quorum`, `bounded`, `upper`,
  `attained`, `highKind` and `highOk` are what `Verifier::verify_tc_inner` and
  `TimeoutCert::max_hq` check of the TC's own data (Rust not derived);
  `timeoutOrigin` is the timeout analogue of the signature-origin premise at
  the reached multi-aggregate verification (cryptographic; no such premise
  existed in the project), and `timeoutRecorded` says a logged honest timeout
  signing is a `.timeout` event of that key's history (Rust not derived:
  `timeout.rs::sign_timeout`).
* Per operation (`Step`): a locally formed QC or TC is sound (Rust not derived:
  `crypto.rs::form_qc`/`form_tc` for the own-cast, retry and restored-share
  formations `CompiledPool` does not cover), and `restore_round`'s inserts are
  sound (Rust not derived: `restart.rs::record_matches_tip`,
  `record_round_certificates_verify`). -/

section Join

variable {C : Committee} {H : History C}

/-- A TC as `verify_tc_inner` reads it: the projected head, the signer bitmap and each
entry's `hq`. -/
structure Tc where
  head : TcHead
  signers : Nat → Bool
  reported : Nat → Option Nat

/-- The attached PrepareQC as `(view, value)`. -/
def Tc.high (t : Tc) : Option (Nat × Value) :=
  t.head.high.map fun q => (q.fields.view.toNat, q.fields.value)

/-- Certificates whose digests the cache stores. -/
inductive Cert where
  | qc (q : QC)
  | tc (t : Tc)

/-- The height of a cached certificate: the QC's or the TC's own height field. -/
def Cert.height : Cert → UInt64
  | .qc q => q.fields.height
  | .tc t => t.head.height

/-- A QC known from its honest members. -/
def QcSound (H : History C) (q : QC) : Prop := HonestCertified H (VotePoolAgreement.event q.fields)

/-- A TC that gives an `HonestTimeoutCert` with its attached PrepareQC. -/
def TcSound (H : History C) (t : Tc) : Prop :=
  ∃ htc : HonestTimeoutCert H t.head.view.toNat, htc.high = t.high

def Sound (H : History C) : Cert → Prop
  | .qc q => QcSound H q
  | .tc t => TcSound H t

theorem QcSound.prepare {q : QC} (sound : QcSound H q) (kind : q.fields.kind = .prepare) :
    HonestPrepareQC H q.fields.view.toNat q.fields.value := by
  unfold QcSound VotePoolAgreement.event at sound
  rw [kind] at sound
  exact sound

/-- A locally formed certificate (`VoteOrigin.Formation`) is sound. -/
theorem QcSound.formed {d : VotePoolAgreement.Domain} (f : VoteOrigin.Formation H d) :
    QcSound H f.qc :=
  (RouteOrigin.formed f).2

/-- The digest function, the height of the runs, and the two cryptographic premises on the
digest. `H` is the history of one height (`height`): `Sound H x` is a statement about that
height's events, so the cache invariant (`Good`) asks soundness only of certificates of
`height`; certificates of other heights (`check_parent`'s parent CommitQC, the restored
record's parent, sync) may sit in the cache unconstrained. -/
structure Digests (H : History C) where
  digest : Cert → Nat
  /-- **[obs]** The height of the runs (`Core.height` between two `enter_height`s). -/
  height : UInt64
  /-- **[crypto]** A digest never denotes both a sound and an unsound certificate. -/
  binding : ∀ x y, digest x = digest y → Sound H x → Sound H y
  /-- **[crypto]** The digest commits to the certificate's height. `Qc::digest` and
  `TimeoutCert::digest` (`preimage::qc_digest`, `preimage::tc_digest`) hash preimages that
  start with the distinct tags `TAG_QC`/`TAG_TC` and carry `be64(height)` at a fixed offset
  (`put_round`); with the hash's collision resistance, equal digests come from one kind of
  certificate with one height. -/
  commits : ∀ x y, digest x = digest y → x.height = y.height

/-- A cached digest is good when the certificate behind it is sound if it is of the runs'
height. -/
def Good (D : Digests H) (d : Nat) : Prop := ∃ x, D.digest x = d ∧ (x.height = D.height → Sound H x)

theorem good_sound (D : Digests H) {x : Cert} {d : Nat} (hd : D.digest x = d) (good : Good D d)
    (height : x.height = D.height) : Sound H x := by
  obtain ⟨y, hy, s⟩ := good
  have same := hy.trans hd.symm
  exact D.binding y x same (s ((D.commits y x same).trans height))

/-- A sound certificate's digest is good. -/
theorem good_of_sound (D : Digests H) {x : Cert} (sound : Sound H x) : Good D (D.digest x) :=
  ⟨x, rfl, fun _ => sound⟩

/-- The digest of a certificate of another height is good. -/
theorem good_of_height (D : Digests H) {x : Cert} (other : x.height ≠ D.height) : Good D (D.digest x) :=
  ⟨x, rfl, fun same => absurd same other⟩

/-- **Digests that satisfy both premises** on any history: twice the height plus a bit that
says whether the certificate is sound. Used by the witnesses. -/
noncomputable def classicalDigests (H : History C) (h₀ : UInt64) : Digests H where
  digest x := 2 * x.height.toNat + @ite _ (Sound H x) (Classical.propDecidable _) 0 1
  height := h₀
  binding x y same sx := Classical.byContradiction fun sy => by
    rw [@if_pos _ (Classical.propDecidable _) sx, @if_neg _ (Classical.propDecidable _) sy] at same
    omega
  commits x y same := by
    apply UInt64.toNat_inj.mp
    have bx : @ite _ (Sound H x) (Classical.propDecidable _) 0 1 ≤ 1 := by split <;> omega
    have byy : @ite _ (Sound H y) (Classical.propDecidable _) 0 1 ≤ 1 := by split <;> omega
    omega

/-- The aggregate QC verifier contract. -/
structure QcContract (C : Committee) (H : History C) where
  dom : UInt64 → VotePoolAgreement.Domain
  agg : RouteCertificate.Aggregate
  log : VoteAuthentication.Log
  reached : RouteOrigin.Reached
  origin : ∀ h, RouteOrigin.HonestOrigin C (dom h) agg log reached
  recorded : ∀ h, VoteAuthentication.Recorded H (dom h) log
  packet : QC → RouteCertificate.Packet
  /-- `Verifier::verify_qc(q).is_ok()` on a call the receiver ran. -/
  ok : QC → Bool
  packet_qc : ∀ q, ok q = true → (packet q).qc = q
  verify : ∀ q, ok q = true → RouteCertificate.verify C (dom q.fields.height) agg (packet q) = true ∧
    q.fields.height = (dom q.fields.height).height
  seen : ∀ q, ok q = true →
    reached (RouteCertificate.keys C (packet q)) (VotePreimage.encode (packet q).fields) (packet q).signature

theorem QcContract.sound (K : QcContract C H) {q : QC} (ok : K.ok q = true) : QcSound H q := by
  obtain ⟨valid, height⟩ := K.verify q ok
  have auth := RouteOrigin.checked (K.origin q.fields.height) (K.recorded q.fields.height)
    (by rw [K.packet_qc q ok]; exact height) (K.seen q ok) valid
  rw [K.packet_qc q ok] at auth
  exact auth.2

/-- The aggregate TC verifier contract. -/
structure TcContract (C : Committee) (H : History C) (Q : QcContract C H) where
  /-- `Verifier::verify_tc(t).is_ok()`. -/
  ok : Tc → Bool
  /-- `Verifier::verify_tc_with_verified_high_qc(t).is_ok()`. -/
  okHigh : Tc → Bool
  quorum : ∀ t, ok t = true ∨ okHigh t = true → C.members.countP t.signers = C.q
  bounded : ∀ t, ok t = true ∨ okHigh t = true → ∀ p, t.signers p = true →
    Signer.rank (t.reported p) ≤ t.head.view.toNat + 1
  upper : ∀ t, ok t = true ∨ okHigh t = true → ∀ p, t.signers p = true →
    Signer.rank (t.reported p) ≤ Signer.rank (t.high.map Prod.fst)
  attained : ∀ t, ok t = true ∨ okHigh t = true → ∃ p ∈ C.members, t.signers p = true ∧
    Signer.rank (t.high.map Prod.fst) = Signer.rank (t.reported p)
  highKind : ∀ t q, ok t = true ∨ okHigh t = true → t.head.high = some q → q.fields.kind = .prepare
  /-- The attached QC is of the TC's height (`highCheck`'s `qc.height != tc.height` refusal). -/
  highHeight : ∀ t q, ok t = true ∨ okHigh t = true → t.head.high = some q → q.fields.height = t.head.height
  highOk : ∀ t q, ok t = true → t.head.high = some q → Q.ok q = true
  tlog : Nat → Nat → Option (Nat × Option Nat)
  timeoutOrigin : ∀ t, ok t = true ∨ okHigh t = true → ∀ p ∈ C.members, t.signers p = true →
    C.Honest p → ∃ s, tlog p s = some (t.head.view.toNat, t.reported p)
  timeoutRecorded : ∀ p s w r, tlog p s = some (w, r) → C.Honest p → ∃ s', H.events p s' = .timeout w r

/-- **The `HonestTimeoutCert`, field by field.** -/
theorem TcContract.sound {Q : QcContract C H} (T : TcContract C H Q) {t : Tc}
    (checked : T.ok t = true ∨ (T.okHigh t = true ∧ ∀ q, t.head.high = some q → QcSound H q)) :
    TcSound H t := by
  have any : T.ok t = true ∨ T.okHigh t = true := checked.imp id (·.1)
  refine ⟨{ signers := ⟨t.signers, T.quorum t any⟩, reported := t.reported, high := t.high,
            signed := ?_, bounded := ?_, upper := ?_, attained := ?_, checked := ?_ }, rfl⟩
  · intro p mem honest
    obtain ⟨s, logged⟩ := T.timeoutOrigin t any p mem.1 mem.2 honest
    exact T.timeoutRecorded p s _ _ logged honest
  · intro p mem _
    exact T.bounded t any p mem.2
  · intro p mem _
    exact T.upper t any p mem.2
  · obtain ⟨p, member, sig, eq⟩ := T.attained t any
    exact ⟨p, ⟨member, sig⟩, eq, T.bounded t any p sig⟩
  · intro v x hh
    unfold Tc.high at hh
    cases hq : t.head.high with
    | none => simp [hq] at hh
    | some q =>
      simp only [hq, Option.map_some, Option.some.injEq, Prod.mk.injEq] at hh
      obtain ⟨rfl, rfl⟩ := hh
      have sound : QcSound H q := checked.elim (fun ok => Q.sound (T.highOk t q ok hq)) (fun h => h.2 q hq)
      exact sound.prepare (T.highKind t q any hq)

/-- One cache operation with the certificates its digests denote. The verifier results are
needed only where the cache keeps a certificate of the runs' height: for `verify_qc_cached`, a
QC of `D.height`; for `verify_tc_cached`, a call past its height check
`tc.height == self.height` (`i.tcHeight = i.height`; a refused call reads neither result). -/
inductive Step (D : Digests H) (Q : QcContract C H) (T : TcContract C H Q) : Op → Prop where
  | qc (q : QC) (i : QcCall) (digest : i.digest = D.digest (.qc q))
      (ok : i.verified = true → q.fields.height = D.height → Q.ok q = true) : Step D Q T (.qc i)
  | tc (t : Tc) (i : TcCall) (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → i.tcHeight = i.height → T.ok t = true)
      (withHigh : i.withHigh = true → i.tcHeight = i.height → T.okHigh t = true) :
      Step D Q T (.tc i)
  | formedQc (q : QC) (d : Nat) (digest : d = D.digest (.qc q)) (formed : QcSound H q) :
      Step D Q T (.formedQc d)
  | formedTc (t : Tc) (i : FormTcCall) (digest : i.formed = some (D.digest (.tc t)))
      (formed : TcSound H t) : Step D Q T (.formedTc i)
  | restore (r : RestoreCall) (sound : ∀ d, Inserts (.restore r) d → Good D d) : Step D Q T (.restore r)
  | lookup (d : Nat) : Step D Q T (.lookup d)

theorem high_digest {D : Digests H} {t : Tc} {i : TcCall}
    (high : i.high = t.head.high.map (fun q => D.digest (.qc q))) {h : Nat} (hh : i.high = some h) :
    ∃ q, t.head.high = some q ∧ D.digest (.qc q) = h := by
  rw [high] at hh
  cases hq : t.head.high with
  | none => simp [hq] at hh
  | some q => simp only [hq, Option.map_some, Option.some.injEq] at hh; exact ⟨q, rfl, hh⟩

/-- Every compiled cache operation keeps the cache covered. -/
theorem covered_step {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {o : Op} {c : Cache}
    (step : Step D Q T o) (covered : Covered (Good D) c) : Covered (Good D) (o.apply c) := by
  cases step with
  | qc q i digest ok =>
    exact covered_verifyQc covered (fun v => ⟨.qc q, digest.symm, fun hh => Q.sound (ok v hh)⟩)
  | tc t i digest high full withHigh =>
    by_cases g : i.tcHeight = i.height
    · refine covered_verifyTc covered
        (fun f => ⟨⟨.tc t, digest.symm, fun _ => T.sound (Or.inl (full f g))⟩, ?_⟩) ?_
      · intro h hh
        obtain ⟨q, hq, rfl⟩ := high_digest high hh
        exact ⟨.qc q, rfl, fun _ => Q.sound (T.highOk t q (full f g) hq)⟩
      · intro h hh goodH wh
        obtain ⟨q, hq, rfl⟩ := high_digest high hh
        refine ⟨.tc t, digest.symm, fun ht => T.sound (Or.inr ⟨withHigh wh g, fun q' hq' => ?_⟩)⟩
        rw [hq] at hq'
        cases hq'
        exact good_sound D rfl goodH ((T.highHeight t q (Or.inr (withHigh wh g)) hq).trans ht)
    · have refused : verifyTcCached i c = (false, c) := by
        by_cases a : i.awaiting = true
        · simp [verifyTcCached, a]
        · simp [verifyTcCached, a, g]
      show Covered (Good D) (verifyTcCached i c).2
      rw [refused]
      exact covered
  | formedQc q d digest formed =>
    exact covered_apply covered (fun d' ins => by
      simp only [Inserts] at ins
      subst ins
      exact ⟨.qc q, digest.symm, fun _ => formed⟩)
  | formedTc t i digest formed =>
    exact covered_apply covered (fun d' ins => by
      simp only [Inserts] at ins
      obtain ⟨_, _, formedEq⟩ := ins
      rw [digest] at formedEq
      cases formedEq
      exact ⟨.tc t, rfl, fun _ => formed⟩)
  | restore r sound => exact covered_apply covered sound
  | lookup d => exact covered_apply covered (fun _ ins => ins.elim)

/-- The cache of one height: reset by `enter_height`, then compiled operations. -/
theorem covered_height {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} (c₀ : Cache) (cap : Nat)
    (ops : List Op) (steps : ∀ o ∈ ops, Step D Q T o) : Covered (Good D) (run (reset c₀ cap) ops) := by
  have go : ∀ (ops : List Op) (c : Cache), Covered (Good D) c → (∀ o ∈ ops, Step D Q T o) →
      Covered (Good D) (run c ops) := by
    intro ops
    induction ops with
    | nil => intro c covered _; exact covered
    | cons o rest ih =>
      intro c covered steps
      exact ih (o.apply c) (covered_step (steps o (List.mem_cons_self ..)) covered)
        (fun o' m => steps o' (List.mem_cons_of_mem o m))
  exact go ops _ (covered_reset _ c₀ cap) steps

/-- `verify_qc_cached` returned `true` from a covered cache on a QC of the runs' height. -/
theorem verifyQc_sound {D : Digests H} {Q : QcContract C H} {c : Cache} (covered : Covered (Good D) c)
    {q : QC} {i : QcCall} (digest : i.digest = D.digest (.qc q)) (ok : i.verified = true → Q.ok q = true)
    (height : q.fields.height = D.height) (accepted : (verifyQcCached i c).1 = true) : QcSound H q := by
  obtain ⟨_, _, _, hit | ⟨_, _, v⟩⟩ := verifyQc_true accepted
  · exact good_sound D digest.symm (covered _ hit) height
  · exact Q.sound (ok v)

/-- `verify_tc_cached` returned `true` from a covered cache on a TC of the runs' height. -/
theorem verifyTc_sound {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {c : Cache}
    (covered : Covered (Good D) c) {t : Tc} {i : TcCall} (digest : i.digest = D.digest (.tc t))
    (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
    (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
    (height : t.head.height = D.height) (accepted : (verifyTcCached i c).1 = true) : TcSound H t := by
  obtain ⟨_, _, _, hit | ⟨_, (⟨h, hh, member, wh⟩ | ⟨_, f⟩)⟩⟩ := verifyTc_true accepted
  · exact good_sound D digest.symm (covered _ hit) height
  · obtain ⟨q, hq, rfl⟩ := high_digest high hh
    have sq : QcSound H q :=
      good_sound D rfl (covered _ member) ((T.highHeight t q (Or.inr (withHigh wh)) hq).trans height)
    refine T.sound (Or.inr ⟨withHigh wh, fun q' hq' => ?_⟩)
    rw [hq] at hq'
    cases hq'
    exact sq
  · exact T.sound (Or.inl (full f))

/-- The height of a TC that `verify_tc_cached` accepted, from its compiled height check
`tc.height == self.height`: the call's `tcHeight` is the TC's (`tcHeight` [obs]) and its
`height` is the runs' (`core` [obs]). -/
theorem verifyTc_height {D : Digests H} {c : Cache} {t : Tc} {i : TcCall}
    (tcHeight : i.tcHeight = t.head.height) (core : i.height = D.height)
    (accepted : (verifyTcCached i c).1 = true) : t.head.height = D.height :=
  tcHeight.symm.trans ((verifyTc_true accepted).2.1.trans core)

/-- What was checked before `on_qc(j.qc, j.via)`, by call site (`sumeragi_learn_mir.py` call
inventory). Each check is against a covered cache at the time it ran. `core` [obs]: the
`Core.height` that `on_qc` read is the runs' height (`on_qc` stores only a QC of that height,
`CompiledLearn.lock_rule`). -/
inductive Route (D : Digests H) (Q : QcContract C H) (T : TcContract C H Q) (j : QcIn) : Prop where
  /-- `on_current`/`on_status`: `on_qc`'s own `verify_qc_cached(qc)`. -/
  | wire (via : j.via = .wire) (c : Cache) (covered : Covered (Good D) c) (i : QcCall)
      (digest : i.digest = D.digest (.qc j.qc)) (ok : i.verified = true → Q.ok j.qc = true)
      (observed : (verifyQcCached i c).1 = j.verified) (core : j.height = D.height)
  /-- `on_timeout`: its `verify_qc_cached(qc)`, with the lock it read. -/
  | timeout (via : j.via = .timeout) (o : TimeoutIn) (passed : timeoutQc o = some j.qc)
      (same : j.lock = o.lock) (c : Cache) (covered : Covered (Good D) c) (i : QcCall)
      (digest : i.digest = D.digest (.qc j.qc)) (ok : i.verified = true → Q.ok j.qc = true)
      (observed : (verifyQcCached i c).1 = o.verified) (core : j.height = D.height)
  /-- `on_verified_tc`: the high PrepareQC of a sound TC (entered from `on_tc` or
  `check_justify` through `verify_tc_cached`, or from `try_form_tc`). -/
  | tc (via : j.via = .tc) (t : Tc) (high : t.head.high = some j.qc) (sound : TcSound H t)
  /-- `try_form_qc`: a locally formed certificate. -/
  | formed (via : j.via = .formed) (formed : QcSound H j.qc)

/-- **Learned.** A lock replacement by the compiled `on_qc`, on any route, stores a PrepareQC
known from its honest members: the `learn` event `.learn qc.view qc.value` satisfies
`HonestMemberRules.learned`. -/
theorem learned {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {j : QcIn}
    (route : Route D Q T j) (changed : (onQc j).lock ≠ j.lock) :
    HonestPrepareQC H j.qc.fields.view.toNat j.qc.fields.value := by
  obtain ⟨kind, _, height, _, _, wire⟩ := CompiledLearn.lock_rule j changed
  cases route with
  | wire via c covered i digest ok observed core =>
    exact (verifyQc_sound covered digest ok (height.trans core) (observed.trans (wire via))).prepare kind
  | timeout via o passed same c covered i digest ok observed core =>
    have v := CompiledLearn.timeout_learned passed rfl same changed
    exact (verifyQc_sound covered digest ok (height.trans core) (observed.trans v)).prepare kind
  | tc via t high sound =>
    obtain ⟨htc, hhigh⟩ := sound
    exact htc.checked _ _ (by rw [hhigh, Tc.high, high]; rfl)
  | formed via formed => exact formed.prepare kind

/-- `on_tc` entered `on_verified_tc(tc, false)`: the TC is sound. Its height is the runs' by
`verify_tc_cached`'s height check (`verifyTc_height`; `tcHeight`, `core` [obs]). -/
theorem onTc_sound {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {o : TcIn}
    (enters : onTcEnters o = true) {c : Cache} (covered : Covered (Good D) c) {t : Tc} {i : TcCall}
    (digest : i.digest = D.digest (.tc t)) (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
    (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
    (observed : (verifyTcCached i c).1 = o.verified) (tcHeight : i.tcHeight = t.head.height)
    (core : i.height = D.height) : TcSound H t :=
  have accepted := observed.trans (CompiledLearn.onTc_enters enters).2.2.2
  verifyTc_sound covered digest high full withHigh (verifyTc_height tcHeight core accepted) accepted

/-- The height of the TC that `check_justify` passed: `justify_defect`'s `tc.height != height`
refusal makes it `Core.height`, the runs' height by `core` [obs]. -/
theorem justify_height {D : Digests H} {p : ProposalIn} {t : Tc} (enters : justifyEnters p = some t.head)
    (pos : p.view ≠ 0) (core : p.height = D.height) : t.head.height = D.height := by
  unfold justifyEnters at enters
  cases hd : justifyDefect p.view p.justify p.height p.verified p.exclusion with
  | some _ => simp [hd] at enters
  | none =>
    simp only [hd] at enters
    obtain ⟨tc, hj, height, _⟩ := justifyDefect_none hd pos
    rw [enters] at hj
    cases hj
    exact height.trans core

/-- `check_justify` entered `on_verified_tc(tc, true)`: the TC is sound. -/
theorem justify_sound {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {p : ProposalIn}
    {t : Tc} (enters : justifyEnters p = some t.head) (pos : p.view ≠ 0) {c : Cache}
    (covered : Covered (Good D) c) {i : TcCall} (digest : i.digest = D.digest (.tc t))
    (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
    (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
    (observed : (verifyTcCached i c).1 = p.verified) (core : p.height = D.height) : TcSound H t := by
  have height := justify_height enters pos core
  unfold justifyEnters at enters
  cases hd : justifyDefect p.view p.justify p.height p.verified p.exclusion with
  | some _ => simp [hd] at enters
  | none =>
    obtain ⟨_, _, _, _, _, verified⟩ := justifyDefect_none hd pos
    exact verifyTc_sound covered digest high full withHigh height (observed.trans verified)

/-- **Justified.** A Prepare candidate built by `try_prepare` at view `w + 1` for the
proposal that `on_proposal` accepted has an `HonestTimeoutCert` at view `w` whose attached
value, when present, is the candidate's value: `HonestMemberRules.justified` for that event. -/
theorem justified {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {p : ProposalIn}
    (ordinary : p.exclusion = none) {h : Held} (acc : onProposalAccepts p = some h) {w : Nat} (view : p.view.toNat = w + 1)
    {pi : CompiledSigningProgram.PrepareInput} {me : Nat} {cv : PrepareReservation.Vote}
    (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv)) {lock : Option QC}
    (held : pi.proposal = some (h.view, h.bh)) (certified : pi.certified = certifiedResults (some h) lock)
    {t : Tc} (head : p.justify = some t.head) {c : Cache} (covered : Covered (Good D) c) {i : TcCall}
    (digest : i.digest = D.digest (.tc t)) (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
    (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
    (observed : (verifyTcCached i c).1 = p.verified) (core : p.height = D.height) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → cv.value = y := by
  obtain ⟨tc', hj, height, tcView, _, verified, _, bind⟩ := justified_value ordinary acc view chosen held certified
  rw [head] at hj
  cases hj
  obtain ⟨htc, hhigh⟩ := verifyTc_sound covered digest high full withHigh (height.trans core)
    (observed.trans verified)
  subst tcView
  refine ⟨htc, fun u y hy => ?_⟩
  rw [hhigh] at hy
  unfold Tc.high at hy
  cases hq : t.head.high with
  | none => simp [hq] at hy
  | some q =>
    simp only [hq, Option.map_some, Option.some.injEq, Prod.mk.injEq] at hy
    rw [bind q hq, hy.2]

/-- Link each supplied witness to the second verifier call at the cache
returned by the first. Neither validity nor a cache hit is assumed. -/
def WitnessCall (D : Digests H) {Q : QcContract C H} (T : TcContract C H Q)
    (p : ProposalIn) (after : Cache) : Prop :=
  ∀ a, p.exclusion = some a → ∃ (w : Tc) (j : TcCall),
    w.head = a.tc ∧ j.digest = D.digest (.tc w) ∧
    j.high = w.head.high.map (fun q => D.digest (.qc q)) ∧
    (j.full = true → T.ok w = true) ∧ (j.withHigh = true → T.okHigh w = true) ∧
    (verifyTcCached j after).1 = a.verified

theorem acceptChecks {p : ProposalIn} {h : Held} (acc : onProposalAccepts p = some h) :
    justifyDefect p.view p.justify p.height p.verified p.exclusion = none := by
  unfold onProposalAccepts at acc
  split at acc
  · contradiction
  split at acc
  · contradiction
  split at acc
  · contradiction
  · assumption

/-- Receive path, including a fresh block on a checked two-TC exclusion. -/
theorem justified_general {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {p : ProposalIn}
    {h : Held} (acc : onProposalAccepts p = some h) {w : Nat} (view : p.view.toNat = w + 1)
    {pi : CompiledSigningProgram.PrepareInput} {me : Nat} {cv : PrepareReservation.Vote}
    (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv)) {lock : Option QC}
    (held : pi.proposal = some (h.view, h.bh)) (certified : pi.certified = certifiedResults (some h) lock)
    {t : Tc} (head : p.justify = some t.head) {c : Cache} (covered : Covered (Good D) c) {i : TcCall}
    (digest : i.digest = D.digest (.tc t)) (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
    (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
    (observed : (verifyTcCached i c).1 = p.verified) (core : p.height = D.height)
    (witness : WitnessCall D T p (verifyTcCached i c).2) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) →
      cv.value = y ∨ HonestOverride H w u y.blockHash := by
  cases ha : p.exclusion with
  | none =>
    obtain ⟨tc, rule⟩ := justified ha acc view chosen held certified head covered digest high full withHigh observed core
    exact ⟨tc, fun u y eq => Or.inl (rule u y eq)⟩
  | some a =>
    have ok := acceptChecks acc
    have pos : p.view ≠ 0 := by intro eq; simp [eq] at view
    obtain ⟨tc', hj, height, tcView, _, verified⟩ := justifyDefect_none ok pos
    rw [head] at hj
    cases hj
    obtain ⟨htc, hhigh⟩ := verifyTc_sound covered digest high full withHigh (height.trans core)
      (observed.trans verified)
    obtain ⟨permits, _, success⟩ := exclusionChecked ok head ha
    obtain ⟨alt, j, ha', hd, hh, hf, hw, ho⟩ := witness a ha
    have after : Covered (Good D) (verifyTcCached i c).2 :=
      covered_step (Step.tc (T := T) t i digest high (fun h _ => full h) (fun h _ => withHigh h)) covered
    simp only [permitsFresh, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, Option.any_eq_true] at permits
    obtain ⟨⟨⟨_, same⟩, upper⟩, q, hq, lower, other⟩ := permits
    obtain ⟨wtc, whigh⟩ := verifyTc_sound after hd hh hf hw (by rw [ha', ← same, height, core])
      (ho.trans success)
    have prev : t.head.view.toNat = w := by omega
    subst w
    refine ⟨htc, fun u y eq => Or.inr ?_⟩
    rw [hhigh, Tc.high, hq] at eq
    cases eq
    rw [← ha'] at upper lower other
    refine ⟨alt.head.view.toNat, UInt64.le_iff_toNat_le.mp upper, UInt64.le_iff_toNat_le.mp lower, wtc, ?_⟩
    rw [whigh, Tc.high]
    cases eh : alt.head.high with
    | none => simp
    | some z => simpa [eh] using other

end Join

/-! ## Four-validator instances -/

namespace Example

open CompiledLearn.Example (qc₃ wireIn)

/-- Four validators, none faulty (`f = 1`, `q = 3`). -/
def C4 : Committee := ⟨[0, 1, 2, 3], by decide, by decide, fun _ => false, by decide⟩

/-- Every key timed out of view 3 reporting a PrepareQC at view 3, and prepared `(7, 8)` at
view 3. -/
def H4 : History C4 := ⟨fun _ t => if t = 0 then .timeout 3 (some 3) else .prepare 3 ⟨7, 8⟩⟩

theorem qc₃_sound : QcSound H4 qc₃ :=
  ⟨⟨fun p => decide (p < 3), by decide⟩, fun _ _ _ => ⟨1, rfl⟩⟩

/-- A QC contract whose verifier accepts nothing (the TC below is accepted through the
cached high PrepareQC). -/
def Q4 : QcContract C4 H4 where
  dom := fun _ => ⟨0, 0, 0⟩
  agg := fun _ _ _ => false
  log := fun _ _ => none
  reached := fun _ _ _ => False
  origin := fun _ => by intro _ _ _ _ seen; exact seen.elim
  recorded := fun _ => by intro _ _ _ _ logged; simp at logged
  packet := fun _ => RouteOrigin.Witness.packetA
  ok := fun _ => false
  packet_qc := fun _ ok => by simp at ok
  verify := fun _ ok => by simp at ok
  seen := fun _ ok => by simp at ok

/-- A TC at view 3 from keys 0, 1, 2, each reporting view 3, carrying `qc₃`. -/
def tc4 : Tc := ⟨⟨5, 3, true, some qc₃⟩, fun p => decide (p < 3), fun _ => some 3⟩

theorem tc4_is {t : Tc} (h : false = true ∨ @decide (t = tc4) (Classical.propDecidable _) = true) :
    t = tc4 := by
  rcases h with h | h
  · exact absurd h (by decide)
  · exact @of_decide_eq_true _ (Classical.propDecidable _) h

/-- The TC contract with `verify_tc_with_verified_high_qc` accepting `tc4`. -/
noncomputable def T4 : TcContract C4 H4 Q4 where
  ok := fun _ => false
  okHigh := fun t => @decide (t = tc4) (Classical.propDecidable _)
  quorum := fun t any => by obtain rfl := tc4_is any; decide
  bounded := fun t any p _ => by
    obtain rfl := tc4_is any
    show Signer.rank (some 3) ≤ (3 : UInt64).toNat + 1
    decide
  upper := fun t any p _ => by
    obtain rfl := tc4_is any
    exact Nat.le_refl _
  attained := fun t any => by
    obtain rfl := tc4_is any
    exact ⟨0, by decide, rfl, rfl⟩
  highKind := fun t q any hq => by
    obtain rfl := tc4_is any
    obtain rfl := Option.some.inj hq
    rfl
  highHeight := fun t q any hq => by
    obtain rfl := tc4_is any
    obtain rfl := Option.some.inj hq
    rfl
  highOk := fun _ _ ok => by simp at ok
  tlog := fun _ s => if s = 0 then some (3, some 3) else none
  timeoutOrigin := fun t any p _ _ _ => by
    obtain rfl := tc4_is any
    exact ⟨0, rfl⟩
  timeoutRecorded := fun p s w r logged _ => by
    by_cases hs : s = 0
    · subst hs
      simp only [ite_true, Option.some.injEq, Prod.mk.injEq] at logged
      obtain ⟨rfl, rfl⟩ := logged
      exact ⟨0, rfl⟩
    · simp [hs] at logged

/-- `TcContract.sound` builds an `HonestTimeoutCert` at view 3 for `tc4`. -/
theorem tc4_sound : TcSound H4 tc4 :=
  T4.sound (Or.inr ⟨@decide_eq_true (tc4 = tc4) (Classical.propDecidable _) rfl, fun q hq => by
    obtain rfl := Option.some.inj hq
    exact qc₃_sound⟩)

/-- Digests of height 5 that never bind a sound and an unsound certificate together and
commit to the height. -/
noncomputable def D4 : Digests H4 := classicalDigests H4 5

/-- `on_qc(qc₃, PqcVia::Tc)` with the lock at view 2 stores `qc₃`; `learned` gives its
honest-member PrepareQC. -/
def tcCall : QcIn := { wireIn with via := .tc }

theorem tcCall_changed : (onQc tcCall).lock ≠ tcCall.lock := by decide

theorem learned_example : HonestPrepareQC H4 3 ⟨7, 8⟩ :=
  learned (D := D4) (Q := Q4) (T := T4) (.tc rfl tc4 rfl tc4_sound) tcCall_changed

/-- A re-proposal of `qc₃`'s block at view 4 justified by `tc4`, accepted by `on_proposal`. -/
def prop4 : ProposalIn :=
  ⟨4, some tc4.head, 7, true, false, 5, true, true, false, 4, none, none, none, none⟩

theorem prop4_accepted : onProposalAccepts prop4 = some ⟨4, 7, some 8⟩ := by decide

/-- `try_prepare`'s candidate for the held re-proposal. -/
def pi4 : CompiledSigningProgram.PrepareInput :=
  ⟨4, none, none, none, some 0, true, false, some (4, 7), fun _ => true, fun _ => some 8,
   certifiedResults (some ⟨4, 7, some 8⟩) none, fun _ => true, 1, none, 0⟩

theorem pi4_prepares : CompiledSigningProgram.preparePrefix pi4 = some (0, ⟨4, ⟨7, 8⟩⟩) := by rfl

theorem justified_example :
    ∃ tc, prop4.justify = some tc ∧ tc.height = prop4.height ∧ tc.view.toNat = 3 ∧
      tc.instanceOk = true ∧ prop4.verified = true ∧ (⟨4, ⟨7, 8⟩⟩ : PrepareReservation.Vote).view = prop4.view ∧
      ∀ q, tc.high = some q → (⟨7, 8⟩ : Value) = q.fields.value :=
  justified_value (i := prop4) (lock := none) rfl prop4_accepted rfl pi4_prepares rfl rfl

/-- A tie in the TC views can justify a fresh block. The original result
is no longer expected. Omitting the witness, or failing its verifier, rejects it. -/
def fresh4 : ProposalIn :=
  { prop4 with bh := 99, exclusion := some ⟨⟨5, 3, true, none⟩, true, true, true⟩ }

theorem fresh4_accepted : onProposalAccepts fresh4 = some ⟨4, 99, none⟩ := by decide

theorem fresh4_needsWitness : onProposalAccepts { fresh4 with exclusion := none } = none := by decide

theorem fresh4_needsVerification :
    onProposalAccepts { fresh4 with exclusion := some ⟨⟨5, 3, true, none⟩, true, true, false⟩ } = none := by decide

end Example

end Sumeragi.CompiledJustify
