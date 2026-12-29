import Sumeragi.CompiledTcVerifier

/-! # The verifier contracts from the compiled verifiers

`CompiledJustify.QcContract` and `TcContract` are built here from the compiled
`Verifier::verify_qc` (`CompiledVerifierProgram.verifyQc`) and
`Verifier::verify_tc_inner` (`CompiledTcVerifierProgram.verifyTcInner`). Their `[rust]`
fields (`packet_qc`, `verify`, `quorum`, `bounded`, `upper`, `attained`, `highKind`,
`highOk`) are theorems about the compiled programs. What is left is collected in two
structures:

* `QcSetting`: the verifier of each height (`ctx`, with `members` and `bound`), the
  `verify_aggregate` verdicts `agg`, the signing log `log`, the reached aggregate events
  `reached`, and the premises `origin` [crypto] and `recorded` [rust, the signing path].
* `TcSetting`: the TC height, the `verify_aggregate_multi` verdicts `multi`, the
  `tmo_preimage` bytes `tmo`, the reached multi-aggregate events `treached`, the timeout
  signing log `tlog`, and the premises `timeoutOrigin` [crypto] and `timeoutRecorded`
  [rust, `sign_timeout`].

`ok`/`okHigh` are the observations: a compiled run that returned `Ok` on a certificate
that denotes the abstract one, at the setting's verifier, whose aggregate calls are reached
events (`Seen`, `SeenTc`).

`learned` and `justified` restate `CompiledJustify.learned` and `.justified` for these
contracts: no verifier hypothesis is left but the settings' fields. -/
namespace Sumeragi.VerifierContracts

open CompiledVerifierProgram CompiledTcVerifierProgram CompiledVerifier CompiledTcVerifier
open CompiledJustify (QcContract TcContract Tc Digests Route)
open VotePool (QC)

/-! ## The QC contract -/

/-- **[obs]** The aggregate call of a `verify_qc` run is a reached event: the call
`verify_aggregate(pks, preimage, agg_sig)` with the keys `keys_of` returned. -/
def Seen (reached : RouteOrigin.Reached) (v : Verifier) (r : Qc) : Prop :=
  ∀ ks, CompiledSignerKeys.keysOf v.members r.signers = some ks → reached ks (qcPreimage r) r.aggSig

/-- The receiver ran the compiled `verify_qc` on a certificate denoting `q`, under the verifier
of `q`'s height; it returned `Ok` and its aggregate call is a reached event. -/
def Accepts (ctx : UInt64 → Verifier) (agg : Aggregate) (reached : RouteOrigin.Reached) (q : QC) : Prop :=
  ∃ r, toQC r = q ∧ verifyQc (ctx q.fields.height) agg r = .ok () ∧ Seen reached (ctx q.fields.height) r

/-- What the QC contract keeps. -/
structure QcSetting (C : Committee) (H : History C) where
  /-- **[obs]** The verifier `config(h)` the receiver uses at height `h`. -/
  ctx : UInt64 → Verifier
  /-- **[obs]** Its committee keys are `C`'s. -/
  members : ∀ h, (ctx h).members = C.members
  /-- **[obs]** At most 1024 validators (the range of the bitmap model). -/
  bound : C.members.length ≤ 1024
  /-- **[obs]** The verdicts of `Crypto::verify_aggregate`. -/
  agg : Aggregate
  /-- **[obs]** The signing log. -/
  log : VoteAuthentication.Log
  /-- **[obs]** The aggregate verifications the receiver ran. -/
  reached : RouteOrigin.Reached
  /-- **[crypto]** `RouteOrigin.HonestOrigin` at each height's domain. -/
  origin : ∀ h, RouteOrigin.HonestOrigin C (domain (ctx h) h) agg log reached
  /-- **[rust]** The signing path records honest logged signings as history events. -/
  recorded : ∀ h, VoteAuthentication.Recorded H (domain (ctx h) h) log

variable {C : Committee} {H : History C}

/-- The packet of an accepted certificate: `CertificateBitmap.packet` of a compiled run's raw
certificate. -/
noncomputable def packet (S : QcSetting C H) (q : QC) : RouteCertificate.Packet :=
  @dite _ (Accepts S.ctx S.agg S.reached q) (Classical.propDecidable _)
    (fun h => packetOf C (Classical.choose h) 0) (fun _ => RouteOrigin.Witness.packetA)

theorem packet_eq (S : QcSetting C H) {q : QC} (h : Accepts S.ctx S.agg S.reached q) :
    packet S q = packetOf C (Classical.choose h) 0 := by
  unfold packet
  rw [@dif_pos _ (Classical.propDecidable _) h]

/-- **The QC contract** of the compiled `verify_qc`. -/
noncomputable def qcContract (S : QcSetting C H) : QcContract C H where
  dom h := domain (S.ctx h) h
  agg := S.agg
  log := S.log
  reached := S.reached
  origin := S.origin
  recorded := S.recorded
  packet := packet S
  ok q := @decide (Accepts S.ctx S.agg S.reached q) (Classical.propDecidable _)
  packet_qc q ok := by
    have h := @of_decide_eq_true _ (Classical.propDecidable _) ok
    rw [packet_eq S h, packetOf_qc]
    exact (Classical.choose_spec h).1
  verify q ok := by
    have h := @of_decide_eq_true _ (Classical.propDecidable _) ok
    obtain ⟨_, run, _⟩ := Classical.choose_spec h
    rw [packet_eq S h]
    exact ⟨(verifyQc_ok_iff_route C S.bound _ (S.members _) S.agg _ q.fields.height 0).mp run, rfl⟩
  seen q ok := by
    have h := @of_decide_eq_true _ (Classical.propDecidable _) ok
    obtain ⟨_, run, seen⟩ := Classical.choose_spec h
    rw [packet_eq S h]
    have wf := ((verifyQc_ok_iff _ _ _).mp run).2.2.2.1
    rw [S.members] at wf
    have keys := verifyQc_keys C S.bound (Classical.choose h) 0 wf
    have look : CompiledSignerKeys.keysOf (S.ctx q.fields.height).members (Classical.choose h).signers =
        some (RouteCertificate.keys C (packetOf C (Classical.choose h) 0)) := by
      rw [keysOf_eq, S.members, wf, if_pos rfl, keys]
    have := seen _ look
    rw [qcPreimage_eq] at this
    exact this

theorem qcContract_ok (S : QcSetting C H) (q : QC) :
    (qcContract S).ok q = true ↔ Accepts S.ctx S.agg S.reached q :=
  @decide_eq_true_iff _ (Classical.propDecidable _)

/-! ## The TC contract -/

/-- **[obs]** The aggregate calls of a `verify_tc_inner` run are reached events: the
`verify_aggregate_multi` call over the timeout preimages of the scanned groups, and, when
`check_high_qc`, the nested `verify_qc` call's aggregate call. -/
def SeenTc (reached : RouteOrigin.Reached) (treached : List (List Nat × List UInt8) → Nat → Prop)
    (tmo : TmoArgs → List UInt8) (v : Verifier) (raw : CompiledTcVerifierProgram.TimeoutCert) (b : Bool) : Prop :=
  (∀ g, scan v.members raw.view none [] raw.entries = .ok g → treached (tmoGroups tmo raw g) raw.aggSig) ∧
    (b = true → ∀ qc, raw.highPqc = some qc → Seen reached v qc)

/-- **[crypto]** The timeout-signature origin premise: an accepted, reached multi-aggregate
over groups, one of which is a key list with the `tmo_preimage` bytes of timeout arguments in
the verifier's domain at height `h₀`, has a logged timeout signing for those arguments by each
honest committee key in that list. -/
def TimeoutOrigin (C : Committee) (v : Verifier) (h₀ : UInt64) (tmo : TmoArgs → List UInt8)
    (multi : MultiAggregate) (treached : List (List Nat × List UInt8) → Nat → Prop)
    (tlog : Nat → Nat → Option (Nat × Option Nat)) : Prop :=
  ∀ groups sig, treached groups sig → multi groups sig = true →
    ∀ ks (a : TmoArgs), (ks, tmo a) ∈ groups → a.instanceId = v.instanceId → a.epoch = v.epoch →
      a.epochContext = v.epochContext → a.height = h₀ →
      ∀ key ∈ ks, key ∈ C.members → C.Honest key → ∃ s, tlog key s = some (a.view.toNat, a.hq.map UInt64.toNat)

/-- What the TC contract keeps. -/
structure TcSetting (C : Committee) (H : History C) (S : QcSetting C H) where
  /-- **[obs]** The height whose TCs the cache verifies (`verify_tc_cached` checks `tc.height`). -/
  height : UInt64
  /-- **[obs]** The verdicts of `Crypto::verify_aggregate_multi`. -/
  multi : MultiAggregate
  /-- **[rust]** The bytes of `tmo_preimage` (the encoder is not compiled). -/
  tmo : TmoArgs → List UInt8
  /-- **[obs]** The multi-aggregate verifications the receiver ran. -/
  treached : List (List Nat × List UInt8) → Nat → Prop
  /-- **[obs]** The timeout signing log. -/
  tlog : Nat → Nat → Option (Nat × Option Nat)
  /-- **[crypto]** -/
  timeoutOrigin : TimeoutOrigin C (S.ctx height) height tmo multi treached tlog
  /-- **[rust]** `sign_timeout` records honest logged timeouts as history events. -/
  timeoutRecorded : ∀ p s w r, tlog p s = some (w, r) → C.Honest p → ∃ s', H.events p s' = .timeout w r

/-- The receiver ran the compiled `verify_tc_inner(·, check_high_qc)` on a TC of the setting's
height denoting `t`; it returned `Ok` and its aggregate calls are reached events. -/
def TcAccepts (S : QcSetting C H) (T : TcSetting C H S) (b : Bool) (t : Tc) : Prop :=
  ∃ raw : CompiledTcVerifierProgram.TimeoutCert, raw.height = T.height ∧ Denotes C.members raw t ∧
    verifyTcInner (S.ctx T.height) S.agg T.multi T.tmo raw b = .ok () ∧
    SeenTc S.reached T.treached T.tmo (S.ctx T.height) raw b

theorem tcAccepts_of {S : QcSetting C H} {T : TcSetting C H S} {t : Tc}
    (any : @decide (TcAccepts S T true t) (Classical.propDecidable _) = true ∨
      @decide (TcAccepts S T false t) (Classical.propDecidable _) = true) :
    ∃ b, TcAccepts S T b t := by
  rcases any with h | h
  · exact ⟨true, @of_decide_eq_true _ (Classical.propDecidable _) h⟩
  · exact ⟨false, @of_decide_eq_true _ (Classical.propDecidable _) h⟩

/-- **The TC contract** of the compiled `verify_tc` / `verify_tc_with_verified_high_qc`. -/
noncomputable def tcContract (S : QcSetting C H) (T : TcSetting C H S) : TcContract C H (qcContract S) where
  ok t := @decide (TcAccepts S T true t) (Classical.propDecidable _)
  okHigh t := @decide (TcAccepts S T false t) (Classical.propDecidable _)
  quorum t any := by
    obtain ⟨_, raw, _, den, ok, _⟩ := tcAccepts_of any
    exact quorum (S.members _) den ok
  bounded t any := by
    obtain ⟨_, raw, _, den, ok, _⟩ := tcAccepts_of any
    exact bounded den ok
  upper t any := by
    obtain ⟨_, raw, _, den, ok, _⟩ := tcAccepts_of any
    exact upper den ok
  attained t any := by
    obtain ⟨_, raw, _, den, ok, _⟩ := tcAccepts_of any
    exact attained (S.members _) den ok
  highKind t q any hq := by
    obtain ⟨_, raw, _, den, ok, _⟩ := tcAccepts_of any
    exact highKind den ok q hq
  highHeight t q any hq := by
    obtain ⟨_, raw, _, den, ok, _⟩ := tcAccepts_of any
    obtain ⟨_, _, _, _, _, _, hc, _⟩ := verifyTcInner_ok ok
    rw [den.2.2.1] at hq
    rcases highCheck_ok hc with ⟨_, hp⟩ | ⟨_, qc, _, hp, _, _, _, _, height, _⟩
    · rw [hp] at hq
      cases hq
    · rw [hp] at hq
      cases hq
      rw [den.1]
      exact height
  highOk t q ok hq := by
    obtain ⟨raw, height, den, run, _, seen⟩ := @of_decide_eq_true _ (Classical.propDecidable _) ok
    obtain ⟨qc, hp, rfl, qcHeight, checked⟩ := highOk den run q hq
    refine (qcContract_ok S _).mpr ⟨qc, rfl, ?_, ?_⟩
    · show verifyQc (S.ctx qc.fields.height) S.agg qc = .ok ()
      rw [qcHeight, height]
      exact checked
    · show Seen S.reached (S.ctx qc.fields.height) qc
      rw [qcHeight, height]
      exact seen rfl qc hp
  tlog := T.tlog
  timeoutOrigin t any p member sig honest := by
    obtain ⟨_, raw, height, den, ok, seen, _⟩ := tcAccepts_of any
    obtain ⟨inst, ep, ctx, _, g, sc, _, accepted⟩ := verifyTcInner_ok ok
    obtain ⟨e, _, rep, pks, has, mem⟩ := signer_group (tmo := T.tmo) (S.members _) den sc sig
    obtain ⟨s, logged⟩ := T.timeoutOrigin _ _ (seen g sc) accepted pks _ mem inst ep ctx height p has
      member honest
    refine ⟨s, ?_⟩
    rw [logged, rep, den.2.1]
  timeoutRecorded := T.timeoutRecorded

/-! ## `learned` and `justified` on the compiled contracts -/

/-- `CompiledJustify.learned` for the compiled contracts. -/
theorem learned (S : QcSetting C H) (T : TcSetting C H S) {D : Digests H} {j : CompiledLearnProgram.QcIn}
    (route : Route D (qcContract S) (tcContract S T) j) (changed : (CompiledLearnProgram.onQc j).lock ≠ j.lock) :
    HonestPrepareQC H j.qc.fields.view.toNat j.qc.fields.value :=
  CompiledJustify.learned route changed

/-- `CompiledJustify.justified` for the compiled contracts. -/
theorem justified (S : QcSetting C H) (T : TcSetting C H S) {D : Digests H}
    {p : CompiledJustifyProgram.ProposalIn} {h : CompiledJustifyProgram.Held}
    (ordinary : p.exclusion = none)
    (acc : CompiledJustifyProgram.onProposalAccepts p = some h) {w : Nat} (view : p.view.toNat = w + 1)
    {pi : CompiledSigningProgram.PrepareInput} {me : Nat} {cv : PrepareReservation.Vote}
    (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv)) {lock : Option QC}
    (held : pi.proposal = some (h.view, h.bh))
    (certified : pi.certified = CompiledJustifyProgram.certifiedResults (some h) lock)
    {t : Tc} (head : p.justify = some t.head) {c : CompiledCertCacheProgram.Cache}
    (covered : CompiledCertCache.Covered (CompiledJustify.Good D) c) {i : CompiledCertCacheProgram.TcCall}
    (digest : i.digest = D.digest (.tc t)) (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
    (full : i.full = true → (tcContract S T).ok t = true)
    (withHigh : i.withHigh = true → (tcContract S T).okHigh t = true)
    (observed : (CompiledCertCacheProgram.verifyTcCached i c).1 = p.verified) (core : p.height = D.height) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → cv.value = y :=
  CompiledJustify.justified ordinary acc view chosen held certified head covered digest high full withHigh observed core

/-- A TC accepted by the compiled `verify_tc` gives an `HonestTimeoutCert` binding its attached
QC. -/
theorem tc_sound (S : QcSetting C H) (T : TcSetting C H S) {t : Tc} (ok : TcAccepts S T true t) :
    CompiledJustify.TcSound H t :=
  (tcContract S T).sound (Or.inl (@decide_eq_true _ (Classical.propDecidable _) ok))

/-- The high and the alternate were each authenticated in the same history.
The remaining inputs are the projected view and block comparisons of
`TimeoutCert::permits_fresh_with`. This proof also accepts sound cache hits
via `CompiledJustify.verifyTc_sound`. It does not extract those comparisons
or the proposal's attachment binding from the compiled dispatcher. -/
theorem exclusion_sound {t witness : Tc} {q : QC}
    (main : CompiledJustify.TcSound H t) (other : CompiledJustify.TcSound H witness)
    (high : t.head.high = some q)
    (lower : q.fields.view ≤ witness.head.view) (upper : witness.head.view ≤ t.head.view)
    (different : ∀ a, witness.head.high = some a → a.fields.value.blockHash ≠ q.fields.value.blockHash) :
    ∃ tc : HonestTimeoutCert H t.head.view.toNat,
      tc.high = some (q.fields.view.toNat, q.fields.value) ∧
      ∀ u y, tc.high = some (u, y) → HonestOverride H t.head.view.toNat u y.blockHash := by
  obtain ⟨tc, attached⟩ := main
  obtain ⟨alt, altHigh⟩ := other
  have present : tc.high = some (q.fields.view.toNat, q.fields.value) := by
    rw [attached, CompiledJustify.Tc.high, high]
    rfl
  refine ⟨tc, present, fun u y eq => ?_⟩
  rw [present] at eq
  cases eq
  refine ⟨_, UInt64.le_iff_toNat_le.mp upper, UInt64.le_iff_toNat_le.mp lower, alt, ?_⟩
  rw [altHigh, CompiledJustify.Tc.high]
  cases wh : witness.head.high with
  | none => simp
  | some a => simpa using different a wh

/-- Two ordinary full verifier calls at the same setting supply the
evidence for the exclusion branch at the immediately following view. -/
theorem exclusion_justified (S : QcSetting C H) (T : TcSetting C H S) {t witness : Tc} {q : QC}
    (main : TcAccepts S T true t) (other : TcAccepts S T true witness)
    (high : t.head.high = some q)
    (lower : q.fields.view ≤ witness.head.view) (upper : witness.head.view ≤ t.head.view)
    (different : ∀ a, witness.head.high = some a → a.fields.value.blockHash ≠ q.fields.value.blockHash)
    (x : Value) :
    ∃ tc : HonestTimeoutCert H t.head.view.toNat, ∀ u y, tc.high = some (u, y) →
      x = y ∨ HonestOverride H t.head.view.toNat u y.blockHash := by
  obtain ⟨tc, _, excluded⟩ := exclusion_sound (tc_sound S T main) (tc_sound S T other)
    high lower upper different
  exact ⟨tc, fun u y eq => Or.inr (excluded u y eq)⟩

/-! ## A concrete setting

A setting on `CompiledJustify.Example.C4` in which nothing is reached; the setting whose
verifier accepts a real certificate is `VerifierContractsWitness`. -/

namespace Example

open CompiledJustify.Example (C4 H4)

def hash0 : VotePreimage.Hash32 := Vector.replicate 32 0

def ctx0 : UInt64 → Verifier := fun _ => ⟨hash0, 0, hash0, [0, 1, 2, 3]⟩

def setting0 : QcSetting C4 H4 where
  ctx := ctx0
  members := fun _ => rfl
  bound := by decide
  agg := fun _ _ _ => false
  log := fun _ _ => none
  reached := fun _ _ _ => False
  origin := fun _ => by intro _ _ _ _ seen; exact seen.elim
  recorded := fun _ => by intro _ _ _ _ logged; simp at logged

def tcSetting0 : TcSetting C4 H4 setting0 where
  height := 5
  multi := fun _ _ => false
  tmo := fun _ => []
  treached := fun _ _ => False
  tlog := fun _ _ => none
  timeoutOrigin := by intro _ _ seen; exact seen.elim
  timeoutRecorded := by intro _ _ _ _ logged; simp at logged

end Example

end Sumeragi.VerifierContracts
