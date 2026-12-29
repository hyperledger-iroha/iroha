import Sumeragi.CompiledOwnProposal

/-! # `HonestMemberRules.justified` for every Prepare, received or own

`CompiledJustify.justified` covers a Prepare candidate for a proposal that
`on_proposal` accepted. This module covers the leader's own proposal and joins the two.

**Where `Core.high_tc` comes from.** The writer table
`CompiledOwnProposalProgram.highTcWriters` (checked against the whole reducer) lists
every write: `on_verified_tc` (entered from `on_tc`, `try_form_tc` and `check_justify`),
`restore_round` (`clone_from(&record.high_tc)`), `enter_height` (`None`) and the
`Core::blank` aggregate (`None`). `Stored` states what each writer establishes about the
TC it stores, in the vocabulary of `CompiledJustify`:

* `on_tc`: `onTc_sound` (the cached verifier accepted it from a covered cache);
* `check_justify`: `justify_sound`;
* `try_form_tc`: the formed-TC hypothesis (`Step.formedTc.formed`), [rust]
  `crypto.rs::form_tc`;
* `restore_round`: `TcContract.ok` of the TC, [rust] `record_matches_tip` →
  `record_round_certificates_verify`, which runs `verify_tc` on `record.high_tc`.

`highTc_sound`: every value `Core.high_tc` takes through these writes, from `None`, is
`TcSound`.

**Join.** `own_justified` is `HonestMemberRules.justified` for a Prepare candidate built
by `try_prepare` for an own proposal held through `accept_proposal(None, ..)`;
`prepare_justified` covers either caller of `accept_proposal` (`Accepted`), and
`justified_event` states it for the Prepare event. The link from `try_prepare`'s
candidate to the held proposal (`held`, `certified`) and from the event to the candidate
(`value`) stay observations, as in `CompiledJustify`. -/
namespace Sumeragi.OwnProposalJustified

open CompiledOwnProposalProgram CompiledOwnProposal CompiledJustifyProgram CompiledJustify
open CompiledLearnProgram CompiledCertCacheProgram CompiledCertCache
open VotePool (QC)

variable {C : Committee} {H : History C}

/-! ## The `Core.high_tc` writer table -/

/-- What each writer of `Core.high_tc` establishes about the TC `t` it stores. -/
inductive Stored (D : Digests H) (Q : QcContract C H) (T : TcContract C H Q) (t : Tc) : Prop where
  /-- `on_tc` → `on_verified_tc(tc, false)` after `verify_tc_cached(tc)` read a covered cache.
  `tcHeight`, `core` [obs]: the call's `tc.height` is `t`'s and its `Core.height` the runs'. -/
  | onTc (o : TcIn) (enters : onTcEnters o = true) (c : Cache) (covered : Covered (Good D) c)
      (i : TcCall) (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
      (observed : (verifyTcCached i c).1 = o.verified) (tcHeight : i.tcHeight = t.head.height)
      (core : i.height = D.height)
  /-- `check_justify` → `on_verified_tc(tc, true)` after `verify_tc_cached(tc)`. `core` [obs]:
  the `Core.height` that `on_proposal` read is the runs'. -/
  | checkJustify (p : ProposalIn) (enters : justifyEnters p = some t.head) (pos : p.view ≠ 0)
      (c : Cache) (covered : Covered (Good D) c) (i : TcCall) (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
      (observed : (verifyTcCached i c).1 = p.verified) (core : p.height = D.height)
  /-- `try_form_tc` → `on_verified_tc(tc, false)` after `form_tc`: the formed-TC hypothesis. -/
  | formTc (formed : TcSound H t)
  /-- `restore_round`: `verify_tc(tc)` succeeded in `record_round_certificates_verify`. -/
  | restore (verified : T.ok t = true)

theorem Stored.sound {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {t : Tc}
    (stored : Stored D Q T t) : TcSound H t := by
  cases stored with
  | onTc o enters c covered i digest high full withHigh observed tcHeight core =>
    exact onTc_sound enters covered digest high full withHigh observed tcHeight core
  | checkJustify p enters pos c covered i digest high full withHigh observed core =>
    exact justify_sound enters pos covered digest high full withHigh observed core
  | formTc formed => exact formed
  | restore verified => exact T.sound (Or.inl verified)

/-- One write of `Core.high_tc`, by writer. -/
inductive Write (D : Digests H) (Q : QcContract C H) (T : TcContract C H Q) :
    Option Tc → Option Tc → Prop where
  /-- `on_verified_tc`: `high_tc = Some(tc)` when `tc.view > high_tc.view`. -/
  | verified (old : Option Tc) (t : Tc) (stored : Stored D Q T t) :
      Write D Q T old (if newerTc (old.map (·.head.view)) t.head.view then some t else old)
  /-- `restore_round`: `high_tc.clone_from(&record.high_tc)`. -/
  | restore (old record : Option Tc) (stored : ∀ t, record = some t → Stored D Q T t) :
      Write D Q T old record
  /-- `enter_height` and `Core::blank`: `None`. -/
  | reset (old : Option Tc) : Write D Q T old none

/-- A finite sequence of writes. -/
inductive Writes (D : Digests H) (Q : QcContract C H) (T : TcContract C H Q) :
    Option Tc → Option Tc → Prop where
  | refl (a : Option Tc) : Writes D Q T a a
  | step {a b c : Option Tc} (before : Writes D Q T a b) (write : Write D Q T b c) : Writes D Q T a c

/-- Every TC `Core.high_tc` holds is sound. -/
def HighTcSound (H : History C) (high : Option Tc) : Prop := ∀ t, high = some t → TcSound H t

theorem Write.sound {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {a b : Option Tc}
    (write : Write D Q T a b) (before : HighTcSound H a) : HighTcSound H b := by
  cases write with
  | verified t stored =>
    intro t' ht'
    by_cases newer : newerTc (a.map (·.head.view)) t.head.view = true
    · rw [if_pos newer] at ht'
      cases ht'
      exact stored.sound
    · rw [if_neg newer] at ht'
      exact before t' ht'
  | restore _ stored => exact fun t ht => (stored t ht).sound
  | reset => exact fun t ht => by cases ht

theorem Writes.sound {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {a b : Option Tc}
    (writes : Writes D Q T a b) (start : HighTcSound H a) : HighTcSound H b := by
  induction writes with
  | refl => exact start
  | step _ write ih => exact write.sound ih

/-- **`high_tc` is sound.** Every value of `Core.high_tc` reached from `None` (`Core::blank`,
`enter_height`) through the compiled writers holds a sound TC. -/
theorem highTc_sound {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {high : Option Tc}
    (writes : Writes D Q T none high) : HighTcSound H high :=
  writes.sound (fun _ h => by cases h)

/-! ## Join -/

/-- A TC head that is the head of a sound TC. -/
def SoundHead (H : History C) (tc : TcHead) : Prop := ∃ t : Tc, t.head = tc ∧ TcSound H t

/-- The TC heads a decision reads from a sound `Core.high_tc` are sound. -/
theorem soundHead_of {high : Option Tc} (sound : HighTcSound H high) :
    ∀ tc, high.map Tc.head = some tc → SoundHead H tc := by
  intro tc h
  cases hh : high with
  | none => simp [hh] at h
  | some t =>
    simp only [hh, Option.map_some, Option.some.injEq] at h
    exact ⟨t, h, sound t hh⟩

/-- **Justified, own proposal.** A Prepare candidate built by `try_prepare` at view `w + 1`
for the own proposal held through `accept_proposal(None, proposal, bh, ad)` has an
`HonestTimeoutCert` at view `w` whose attached value, when present, is the candidate's
value. -/
theorem own_justified {s : SendIn} (sent : Sent (SoundHead H) s) {v : UInt64} {j : Option TcHead}
    {bh : Nat} (acc : (sendProposal s).accepts = some (v, j, bh)) {w : Nat} (view : v.toNat = w + 1)
    {pi : CompiledSigningProgram.PrepareInput} {me : Nat} {cv : PrepareReservation.Vote}
    (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv)) {lock : Option QC}
    (held : pi.proposal = some ((accept v j bh).view, (accept v j bh).bh))
    (certified : pi.certified = certifiedResults (some (accept v j bh)) lock) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → cv.value = y := by
  have pos : v ≠ 0 := by
    intro zero
    rw [zero] at view
    simp at view
  obtain ⟨tc, rfl, tcView, ⟨t, rfl, htc, hhigh⟩, rule⟩ := own_held sent acc pos
  obtain ⟨_, cbh, cres⟩ := prepare_value chosen held certified
  have hw : t.head.view.toNat = w := by omega
  subst hw
  refine ⟨htc, fun u y hy => ?_⟩
  rw [hhigh] at hy
  unfold Tc.high at hy
  cases hq : t.head.high with
  | none => simp [hq] at hy
  | some q =>
    simp only [hq, Option.map_some, Option.some.injEq, Prod.mk.injEq] at hy
    obtain ⟨hb, he⟩ := rule q hq
    rw [← hy.2]
    cases hc : cv.value
    rename_i cb cr
    rw [hc] at cbh cres
    simp only at cbh cres
    rw [cres _ he, cbh, hb]

/-- Unlike an ordinary re-proposal, the signed override binds two independent
quorums and gives no expected execution result. The writer and restore verifiers
provide each sound head in the same history. The block and view projections of
`sendProposal` do not depend on whether the witness came from disk. -/
structure OverrideSent (H : History C) (v : UInt64) (tc : TcHead) (w : Exclusion) : Prop where
  prior : tc.view.toNat + 1 = v.toNat
  main : SoundHead H tc
  other : SoundHead H w.tc
  permits : permitsFresh tc w = true

/-- Recheck the actual slot at authoring, even if the contrary quorum that
originally prompted a request has since been displaced. -/
theorem authored_override_sent {d : AuthoredIn} {b : Nat} {tc : TcHead} {w : Exclusion}
    (authored : authoredAttachments d = some (b, some tc, some w))
    (high : tc.high.isSome = true) (prior : tc.view.toNat + 1 = d.view.toNat)
    (main : SoundHead H tc) (other : ∀ x, d.alternate = some x → SoundHead H x.tc) :
    OverrideSent H d.view tc w := by
  obtain ⟨w', eq, slot, permits, _⟩ := authored_override high authored
  cases eq
  exact ⟨prior, main, other _ slot, permits⟩

/-- A different value is justified only by a covering timeout quorum. -/
theorem override_justified {v : UInt64} {tc : TcHead} {a : Exclusion}
    (sent : OverrideSent H v tc a) {w : Nat} (view : v.toNat = w + 1) :
    ∃ t : HonestTimeoutCert H w, ∀ u y, t.high = some (u, y) → HonestOverride H w u y.blockHash := by
  obtain ⟨prior, ⟨t, rfl, htc, hhigh⟩, ⟨alt, ha, wtc, whigh⟩, permits⟩ := sent
  simp only [permitsFresh, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq, Option.any_eq_true] at permits
  obtain ⟨⟨_, upper⟩, q, hq, lower, other⟩ := permits
  have prev : t.head.view.toNat = w := by omega
  subst w
  refine ⟨htc, fun u y eq => ?_⟩
  rw [hhigh, Tc.high, hq] at eq
  cases eq
  rw [← ha] at upper lower other
  refine ⟨alt.head.view.toNat, UInt64.le_iff_toNat_le.mp upper, UInt64.le_iff_toNat_le.mp lower, wtc, ?_⟩
  rw [whigh, Tc.high]
  cases eh : alt.head.high with
  | none => simp
  | some z => simpa [eh] using other

/-- `on_proposal` passes the proposal's view to `accept_proposal`. -/
theorem onProposalAccepts_view {i : ProposalIn} {h : Held} (acc : onProposalAccepts i = some h) :
    h.view = i.view := by
  unfold onProposalAccepts at acc
  repeat' split at acc
  all_goals first
    | (simp only [Option.some.injEq] at acc; rw [← acc]; rfl)
    | simp at acc

/-- A held proposal stored by one of the two callers of `accept_proposal` (call-site
inventory: `on_proposal` passes `Some(from)`, `send_proposal` passes `None`), with what
each established about the justification. -/
inductive Accepted (D : Digests H) (Q : QcContract C H) (T : TcContract C H Q) : Held → Prop where
  /-- A received proposal: the hypotheses of `CompiledJustify.justified_general`. -/
  | received {p : ProposalIn} {h : Held} (acc : onProposalAccepts p = some h) (t : Tc)
      (head : p.justify = some t.head) (c : Cache) (covered : Covered (Good D) c) (i : TcCall)
      (digest : i.digest = D.digest (.tc t))
      (high : i.high = t.head.high.map (fun q => D.digest (.qc q)))
      (full : i.full = true → T.ok t = true) (withHigh : i.withHigh = true → T.okHigh t = true)
      (observed : (verifyTcCached i c).1 = p.verified) (core : p.height = D.height)
      (witness : WitnessCall D T p (verifyTcCached i c).2) : Accepted D Q T h
  /-- An own proposal: `Sent` with sound sources. -/
  | own {s : SendIn} (sent : Sent (SoundHead H) s) {v : UInt64} {j : Option TcHead} {bh : Nat}
      (acc : (sendProposal s).accepts = some (v, j, bh)) : Accepted D Q T (accept v j bh)
  /-- An own proposal whose signed exclusion is carried through reservation or restore. -/
  | fresh {s : SendIn} {v : UInt64} {tc : TcHead} {a : Exclusion} {bh : Nat}
      (sent : OverrideSent H v tc a)
      (acc : (sendProposal s).accepts = some (v, some tc, bh)) :
      Accepted D Q T (accept v (required (some tc) (some a)) bh)

/-- **Justified, received or own.** A Prepare candidate built by `try_prepare` at view
`w + 1` for a held proposal stored by either caller of `accept_proposal`. -/
theorem prepare_justified {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {h : Held}
    (a : Accepted D Q T h) {w : Nat} (view : h.view.toNat = w + 1)
    {pi : CompiledSigningProgram.PrepareInput} {me : Nat} {cv : PrepareReservation.Vote}
    (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv)) {lock : Option QC}
    (held : pi.proposal = some (h.view, h.bh)) (certified : pi.certified = certifiedResults (some h) lock) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → cv.value = y ∨ HonestOverride H w u y.blockHash := by
  cases a with
  | received acc t head c covered i digest high full withHigh observed core witness =>
    rw [onProposalAccepts_view acc] at view
    exact justified_general acc view chosen held certified head covered digest high full withHigh observed core witness
  | own sent acc =>
    obtain ⟨tc, rule⟩ := own_justified sent acc view chosen held certified
    exact ⟨tc, fun u y eq => Or.inl (rule u y eq)⟩

  | fresh sent _ =>
    obtain ⟨tc, rule⟩ := override_justified sent view
    exact ⟨tc, fun u y eq => Or.inr (rule u y eq)⟩

/-- **`HonestMemberRules.justified` for one Prepare event.** If an honest key's event
`.prepare (w + 1) x` is the cast of `try_prepare`'s candidate `cv` (`value`, [obs]) for a
held proposal stored by either caller of `accept_proposal`, the event is justified. `_ev`
only names the event the conclusion is about; the proof does not use it: the event is tied
to the candidate by `value` alone. -/
theorem justified_event {D : Digests H} {Q : QcContract C H} {T : TcContract C H Q} {h : Held}
    (a : Accepted D Q T h) {w : Nat} {x : Value} (view : h.view.toNat = w + 1)
    {pi : CompiledSigningProgram.PrepareInput} {me : Nat} {cv : PrepareReservation.Vote}
    (chosen : CompiledSigningProgram.preparePrefix pi = some (me, cv)) {lock : Option QC}
    (held : pi.proposal = some (h.view, h.bh)) (certified : pi.certified = certifiedResults (some h) lock)
    (value : cv.value = x) {p t : Nat} (_ev : H.events p t = .prepare (w + 1) x) :
    ∃ tc : HonestTimeoutCert H w, ∀ u y, tc.high = some (u, y) → x = y ∨ HonestOverride H w u y.blockHash := by
  obtain ⟨tc, bind⟩ := prepare_justified a view chosen held certified
  exact ⟨tc, fun u y hy => value ▸ bind u y hy⟩

/-! ## The hypotheses hold together

`CompiledJustify.Example`: four validators, `tc4` the TC of view 3 carrying `qc₃`
(block 7, result 8). The leader of view 4 forms `tc4`, re-proposes block 7 and prepares
`(7, 8)` (`CompiledJustify.Example.pi4`). `OwnProposalWitness` gives the view 0 → 1
instance the package asks for. -/

namespace Example

open CompiledJustify.Example

theorem writes4 : Writes D4 Q4 T4 none (some tc4) :=
  .step (.step (.refl none) (.reset none)) (.verified none tc4 (.formTc tc4_sound))

def blocks4 : Nat → Option Nat := fun k => if k = 7 then some 70 else none

theorem keyed4 : Keyed blocks4 (fun b => b / 10) := by
  intro k b h
  by_cases hk : k = 7
  · subst hk
    simp only [blocks4, ite_true, Option.some.injEq] at h
    subst h
    rfl
  · simp [blocks4, hk] at h

def send4 : SendIn := ⟨70, some tc4.head, fun b => b / 10, none, some 0, 4, none⟩

theorem sent4 : Sent (SoundHead H4) send4 :=
  .propose ⟨some ⟨0, 0⟩, 4, (some tc4).map Tc.head, blocks4⟩ ⟨some ⟨0, 0⟩, 70, some tc4.head, fun b => b / 10, 4, true⟩
    ⟨⟨0, 0⟩, 70, some tc4.head, some ⟨4, 7, some tc4.head⟩⟩ rfl rfl rfl rfl rfl keyed4
    (soundHead_of (highTc_sound writes4))

theorem accepted4 : Accepted D4 Q4 T4 ⟨4, 7, some 8⟩ :=
  (show accept 4 (some tc4.head) 7 = ⟨4, 7, some 8⟩ from rfl) ▸ .own sent4 rfl

/-- `H4` has no Prepare event at view 4, so this stops at the candidate
(`prepare_justified`); `OwnProposalWitness.leader_justified` goes through the event. -/
theorem justified4 :
    ∃ tc : HonestTimeoutCert H4 3, ∀ u y, tc.high = some (u, y) → (⟨4, ⟨7, 8⟩⟩ : PrepareReservation.Vote).value = y :=
  own_justified sent4 rfl (w := 3) rfl pi4_prepares (lock := none) rfl rfl

end Example

end Sumeragi.OwnProposalJustified
