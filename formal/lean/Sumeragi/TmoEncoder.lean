import Sumeragi.TmoEncoderProgram
import Sumeragi.CompiledSignSitesProgram
import Sumeragi.CompiledPool
import Sumeragi.CompiledRules

/-! # The compiled `tmo_preimage` and the settings built from it

`TmoEncoderProgram.tmoBytes` is the byte string `tmo_preimage(instance, epoch, height, view, hq)`
returns, read by `scripts/formal/sumeragi_tmo_encoder_mir.py` from the reducer MIR of
`tmo_preimage`, `signing_prefix`, `put_epoch` and `enc_view` (`crates/iroha_sumeragi/src/preimage.rs`):

`TAG_SIG ‖ 0x04 ‖ instance ‖ be64(epoch.id) ‖ epoch.context ‖ be64(height) ‖ be64(view) ‖ enc(hq)`,
with `enc(None) = [0]` and `enc(Some w) = [1] ‖ be64(w)`.

The translator also checks the call link: the only callers of `tmo_preimage` in the library are
`verify_tc_inner`'s per-group closure, `TimeoutVote::preimage` and `Core::build_timeout`, and
each passes the arguments that `CompiledTcVerifierProgram.tmoGroups`,
`CompiledFormTcProgram.preimage` and the returned `TimeoutVote` pass (`tmoCallSites`).

## Results

* `tmo_injective`: equal bytes give equal arguments (instance, epoch, context, height, view, hq).
* `tmo_ne_vote`, `tmo_ne_prop`, `tmo_ne_echo`: the byte after `TAG_SIG` (index 12) is 4, and the
  vote, proposal and echo encoders write 2/3, 1 and 5 there. `tmo_ne_availability`: the byte at
  index 9 is `'s'` and the availability statement prefix has `'a'`, whatever follows.
* `TmoBase`: the fields of `CompiledRules.Base` except `tmo`, with the two timeout origin
  premises stated against `tmoBytes`; `TmoBase.toBase` sets `tmo := tmoBytes`. `ofBase` and
  `toBase_ofBase` show that every `Base` with the compiled encoder arises this way.
* `origins_disjoint`, `timeout_origins_agree`: no byte string is both a vote preimage (read by
  `Base.origin`) and a timeout preimage (read by `timeoutOrigin` and `signatureOrigin`), and the
  two timeout premises applied to one byte string conclude the same log entry. -/
namespace Sumeragi.TmoEncoder

open TmoEncoderProgram
open CompiledTcVerifierProgram (TmoArgs Groups tmoGroups)
open CompiledRules

/-! ## Byte positions -/

private theorem tagSig_cons (rest : List UInt8) :
    tagSig ++ rest = 115 :: 117 :: 109 :: 101 :: 114 :: 97 :: 103 :: 105 :: 47 :: 115 :: 105 :: 103 :: rest := rfl

/-- The byte after `TAG_SIG` is the timeout kind. -/
theorem tmoBytes_kind (a : TmoArgs) : (tmoBytes a)[12]? = some 4 := by
  simp only [tmoBytes, List.append_assoc, tagSig_cons]
  rfl

/-- Byte 9 of every timeout preimage is `'s'` (`TAG_SIG` is `"sumeragi/sig"`). -/
theorem tmoBytes_nine (a : TmoArgs) : (tmoBytes a)[9]? = some 115 := by
  simp only [tmoBytes, List.append_assoc, tagSig_cons]
  rfl

theorem voteBytes_kind (f : VotePreimage.Fields) :
    (VotePreimage.encode f)[12]? = some (CompiledPoolProgram.compiledKindByte f.kind) := by
  rw [← CompiledPool.voteBytes_eq]
  simp only [CompiledPoolProgram.voteBytes, List.append_assoc]
  rfl

theorem propBytes_kind (a : PropArgs) : (propBytes a)[12]? = some 1 := by
  simp only [propBytes, List.append_assoc, tagSig_cons]
  rfl

theorem echoBytes_kind (a : EchoArgs) : (echoBytes a)[12]? = some 5 := by
  simp only [echoBytes, List.append_assoc, tagSig_cons]
  rfl

/-! ## Injectivity -/

private theorem enc_inj {x y : Option UInt64}
    (same : (match x with | none => [0] | some w => [1] ++ VotePreimage.be64 w : List UInt8) =
      (match y with | none => [0] | some w => [1] ++ VotePreimage.be64 w)) : x = y := by
  cases x <;> cases y <;> simp_all [VotePreimage.be64_eq_iff]

/-- **`tmo_preimage` is injective**: equal bytes give equal instance, epoch, epoch context,
height, view and `hq`. -/
theorem tmo_injective {a b : TmoArgs} (same : tmoBytes a = tmoBytes b) : a = b := by
  obtain ⟨ia, ea, ca, ha, va, qa⟩ := a
  obtain ⟨ib, eb, cb, hb, vb, qb⟩ := b
  simp only [tmoBytes, List.append_assoc, List.append_nil, List.append_cancel_left_eq,
    List.cons_append, List.nil_append, List.cons.injEq, true_and] at same
  obtain ⟨inst, more⟩ := List.append_inj same (by simp)
  obtain ⟨ep, more⟩ := List.append_inj more (by simp [VotePreimage.be64_length])
  obtain ⟨ctx, more⟩ := List.append_inj more (by simp)
  obtain ⟨height, more⟩ := List.append_inj more (by simp [VotePreimage.be64_length])
  obtain ⟨view, more⟩ := List.append_inj more (by simp [VotePreimage.be64_length])
  rw [Vector.toList_inj.mp inst, VotePreimage.be64_eq_iff.mp ep, Vector.toList_inj.mp ctx,
    VotePreimage.be64_eq_iff.mp height, VotePreimage.be64_eq_iff.mp view, enc_inj more]

theorem tmo_eq_iff {a b : TmoArgs} : tmoBytes a = tmoBytes b ↔ a = b :=
  ⟨tmo_injective, fun same => same ▸ rfl⟩

/-! ## Disjointness from the other signed byte strings -/

/-- No vote preimage is a timeout preimage. -/
theorem tmo_ne_vote (f : VotePreimage.Fields) (a : TmoArgs) : VotePreimage.encode f ≠ tmoBytes a := by
  intro same
  have k := voteBytes_kind f
  rw [same, tmoBytes_kind] at k
  revert k
  cases f.kind <;> decide

theorem tmo_ne_voteBytes (f : VotePreimage.Fields) (a : TmoArgs) :
    CompiledPoolProgram.voteBytes f ≠ tmoBytes a := by
  rw [CompiledPool.voteBytes_eq]
  exact tmo_ne_vote f a

theorem tmo_ne_prop (p : PropArgs) (a : TmoArgs) : propBytes p ≠ tmoBytes a := by
  intro same
  have k := propBytes_kind p
  rw [same, tmoBytes_kind] at k
  simp at k

theorem tmo_ne_echo (e : EchoArgs) (a : TmoArgs) : echoBytes e ≠ tmoBytes a := by
  intro same
  have k := echoBytes_kind e
  rw [same, tmoBytes_kind] at k
  simp at k

/-- The availability statement bytes start with `"sumeragi/availability/sign"`; whatever
follows, they are not a timeout preimage. -/
theorem tmo_ne_availability (rest : List UInt8) (a : TmoArgs) :
    CompiledSignSitesProgram.availabilityTag.map UInt8.ofNat ++ rest ≠ tmoBytes a := by
  intro same
  have k := tmoBytes_nine a
  rw [← same] at k
  simp [CompiledSignSitesProgram.availabilityTag] at k

/-- The compiled `TAG_SIG` is the one of the signing-site inventory and of the vote encoder. -/
theorem tagSig_sites : tagSig.map UInt8.toNat = CompiledSignSitesProgram.tagSig := by decide

theorem tagSig_vote (f : VotePreimage.Fields) : (CompiledPoolProgram.voteBytes f).take 12 = tagSig := by
  simp only [CompiledPoolProgram.voteBytes, List.append_assoc]
  rfl

/-- The kind bytes written after `TAG_SIG` agree with the signing-site inventory: the timeout
site `build_timeout` writes 4, the proposal site 1, the echo site 5. -/
theorem kinds_sites :
    (⟨"timeout::build_timeout", .timeout, .tmo, kindTimeout.toNat⟩ : CompiledSignSitesProgram.Site).kindByte ∈
        CompiledSignSitesProgram.coreSignSites.map CompiledSignSitesProgram.Site.kindByte ∧
      kindProposal.toNat ∈ CompiledSignSitesProgram.coreSignSites.map CompiledSignSitesProgram.Site.kindByte ∧
      kindEcho.toNat ∈ CompiledSignSitesProgram.coreSignSites.map CompiledSignSitesProgram.Site.kindByte := by
  decide

/-! ## The call link

The translator checks that each MIR call of `tmo_preimage` passes these arguments; the Lean
programs pass the same ones to their `tmo` parameter. -/

/-- `verify_tc_inner`'s groups with the compiled encoder. -/
theorem tmoGroups_compiled (tc : CompiledTcVerifierProgram.TimeoutCert) (g : Groups) :
    tmoGroups tmoBytes tc g =
      g.map fun e => (e.2, tmoBytes ⟨tc.instanceId, tc.epoch, tc.epochContext, tc.height, tc.view, e.1⟩) :=
  rfl

/-- `TimeoutVote::preimage` with the compiled encoder. -/
theorem preimage_compiled (t : CompiledFormTcProgram.TimeoutVote) :
    CompiledFormTcProgram.preimage tmoBytes t =
      tmoBytes ⟨t.instanceId, t.epoch, t.epochContext, t.height, t.view, CompiledFormTcProgram.hq t⟩ :=
  rfl

/-- `build_timeout` signs `tmo_preimage(self.instance, &self.cfg.epoch, self.height, w,
high_pqc.map(view))` and returns a `TimeoutVote` with these instance, epoch, height, view and
`high_pqc`: the bytes it signs are the returned vote's preimage, whatever its signer and
signature. -/
theorem build_timeout_signs (inst ctx : VotePreimage.Hash32) (epoch height w : UInt64)
    (highPqc : Option CompiledVerifierProgram.Qc) (signer sig : Nat) :
    tmoBytes ⟨inst, epoch, ctx, height, w, highPqc.map fun qc => qc.fields.view⟩ =
      CompiledFormTcProgram.preimage tmoBytes ⟨inst, epoch, ctx, height, w, highPqc, signer, sig⟩ :=
  rfl

/-- A timeout's signed bytes determine its instance, epoch, height, view and carried view. -/
theorem preimage_injective {t u : CompiledFormTcProgram.TimeoutVote}
    (same : CompiledFormTcProgram.preimage tmoBytes t = CompiledFormTcProgram.preimage tmoBytes u) :
    t.instanceId = u.instanceId ∧ t.epoch = u.epoch ∧ t.epochContext = u.epochContext ∧
      t.height = u.height ∧ t.view = u.view ∧ CompiledFormTcProgram.hq t = CompiledFormTcProgram.hq u := by
  have h := tmo_injective same
  simp only [TmoArgs.mk.injEq] at h
  exact h

/-! ## The `Base` builder -/

variable {C : Committee} {H : History C}

/-- **`CompiledRules.Base` with the compiled `tmo_preimage`.** Every field but `tmo`; the
timeout origin premises are stated against `tmoBytes`. -/
structure TmoBase (C : Committee) (H : History C) where
  /-- **[obs]** -/
  height : UInt64
  /-- **[obs]** -/
  ctx : UInt64 → CompiledVerifierProgram.Verifier
  /-- **[obs]** -/
  members : ∀ h, (ctx h).members = C.members
  /-- **[obs]** -/
  bound : C.members.length ≤ 1024
  /-- **[obs]** -/
  agg : CompiledVerifierProgram.Aggregate
  /-- **[obs]** -/
  reached : RouteOrigin.Reached
  /-- **[obs]** -/
  sigs : Nat → Nat → Nat
  /-- **[crypto]** -/
  origin : RouteOrigin.HonestOrigin C (CompiledVerifier.domain (ctx height) height) agg
    (voteLog C H (CompiledVerifier.domain (ctx height) height) sigs) reached
  /-- **[obs]** -/
  multi : CompiledTcVerifierProgram.MultiAggregate
  /-- **[obs]** -/
  treached : List (List Nat × List UInt8) → Nat → Prop
  /-- **[crypto]** `TimeoutOrigin` over the compiled `tmo_preimage`. -/
  timeoutOrigin : VerifierContracts.TimeoutOrigin C (ctx height) height tmoBytes multi treached (timeoutLog C H)
  /-- **[obs]** -/
  verify : CompiledFormTcProgram.Verify
  /-- **[obs]** -/
  vreached : Nat → List UInt8 → Nat → Prop
  /-- **[crypto]** `SignatureOrigin` over the compiled `tmo_preimage`. -/
  signatureOrigin : CompiledFormTc.SignatureOrigin C (ctx height) height tmoBytes verify vreached (timeoutLog C H)

/-- The settings, with `tmo` the compiled encoder. -/
def TmoBase.toBase (T : TmoBase C H) : Base C H where
  height := T.height
  ctx := T.ctx
  members := T.members
  bound := T.bound
  agg := T.agg
  reached := T.reached
  sigs := T.sigs
  origin := T.origin
  multi := T.multi
  tmo := tmoBytes
  treached := T.treached
  timeoutOrigin := T.timeoutOrigin
  verify := T.verify
  vreached := T.vreached
  signatureOrigin := T.signatureOrigin

@[simp] theorem TmoBase.toBase_tmo (T : TmoBase C H) : T.toBase.tmo = tmoBytes := rfl

/-- A `Base` whose `tmo` is the compiled encoder. -/
def TmoBase.ofBase (B : Base C H) (compiled : B.tmo = tmoBytes) : TmoBase C H where
  height := B.height
  ctx := B.ctx
  members := B.members
  bound := B.bound
  agg := B.agg
  reached := B.reached
  sigs := B.sigs
  origin := B.origin
  multi := B.multi
  treached := B.treached
  timeoutOrigin := compiled ▸ B.timeoutOrigin
  verify := B.verify
  vreached := B.vreached
  signatureOrigin := compiled ▸ B.signatureOrigin

theorem TmoBase.toBase_ofBase (B : Base C H) (compiled : B.tmo = tmoBytes) :
    (TmoBase.ofBase B compiled).toBase = B := by
  cases B with
  | mk height ctx members bound agg reached sigs origin multi tmo treached timeoutOrigin verify vreached
      signatureOrigin =>
    dsimp only at compiled
    subst compiled
    rfl

/-! ## The three origin premises do not constrain one signature twice -/

/-- **No byte string is read by both `Base.origin` and a timeout origin premise**: the vote
preimages that `origin` constrains and the timeout preimages that `timeoutOrigin` and
`signatureOrigin` constrain are disjoint. -/
theorem origins_disjoint (T : TmoBase C H) (f : VotePreimage.Fields) (a : TmoArgs) :
    VotePreimage.encode f ≠ T.toBase.tmo a :=
  tmo_ne_vote f a

/-- **The two timeout premises agree on a byte string**: one byte string is the timeout
preimage of at most one argument tuple, so `timeoutOrigin` and `signatureOrigin` applied to the
same bytes conclude the same log entry `(view, hq)`. -/
theorem timeout_origins_agree (T : TmoBase C H) {a b : TmoArgs} (same : T.toBase.tmo a = T.toBase.tmo b) :
    (a.view.toNat, a.hq.map UInt64.toNat) = (b.view.toNat, b.hq.map UInt64.toNat) := by
  rw [tmo_injective same]

/-- One message is a vote preimage, a timeout preimage, or neither, and its timeout arguments
are unique. -/
theorem message_classes (m : List UInt8) :
    ¬ ((∃ f, VotePreimage.encode f = m) ∧ ∃ a, tmoBytes a = m) ∧
      ∀ a b, tmoBytes a = m → tmoBytes b = m → a = b := by
  refine ⟨?_, fun a b ha hb => tmo_injective (ha.trans hb.symm)⟩
  rintro ⟨⟨f, rfl⟩, a, same⟩
  exact tmo_ne_vote f a same.symm

end Sumeragi.TmoEncoder
