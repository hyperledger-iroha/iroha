import Sumeragi.CompiledVerifierProgram
import Sumeragi.CompiledSignerKeys
import Sumeragi.CompiledPool
import Sumeragi.RouteOrigin

/-! # The compiled QC verifier

Theorems over `CompiledVerifierProgram`, the projection of the reviewed MIR of
`Verifier::verify_qc`, `Verifier::key` and `Verifier::verify_commit_qc`.

* `verifyQc_ok_iff`: `verify_qc(q)` returns `Ok` exactly when the instance and
  the complete epoch match the verifier's, the raw bitmap has the committee's
  width and no spare bit, the committee lookup of its set positions returns
  exactly `q(n) = n - (n-1)/3` keys, and the backend accepted the aggregate
  signature over exactly those keys and the vote preimage
  (`VotePreimage.encode`) of the certificate's seven signed fields.
* `verifyQc_ok_iff_bitmap`, `verifyQc_ok_iff_route`: the same verdict is the
  model verifier `CertificateBitmap.verify`, and (for committees of at most
  1024 members) `RouteCertificate.verify` of the packet the certificate
  denotes, in the verifier's domain at any height.
* `verifyQc_keys`: on `Ok`, the keys passed to the backend are
  `RouteCertificate.keys` of that packet.
* `key_ok_iff`, `verifyCommitQc_true`: the context checks of `key` and the
  light-client check.

The verdicts of `Crypto::verify_aggregate` and `BlockHeader::hash` are the
parameters `agg` and `HeaderView.hash`. -/
namespace Sumeragi.CompiledVerifier

open CompiledVerifierProgram
open CertificateBitmap (Bytes)
open VoteAuthentication (byteIdentity project)

/-- The abstract certificate a compiled `Qc` denotes: the projected signed fields, the
set positions of its bitmap, and its aggregate signature. -/
def toQC (q : Qc) : VotePool.QC :=
  ⟨project q.fields, CertificateBitmap.ones q.signers, q.aggSig⟩

/-- The packet of the route model for a compiled `Qc` (`CertificateBitmap.packet`). -/
def packetOf (c : Committee) (q : Qc) (digest : Nat) : RouteCertificate.Packet :=
  CertificateBitmap.packet c q.fields q.signers q.aggSig digest

theorem packetOf_qc (c : Committee) (q : Qc) (digest : Nat) : (packetOf c q digest).qc = toQC q := rfl

/-- The domain a verifier authenticates at height `h`: the identities of its instance and of
its complete `EpochId`, as `VoteAuthentication.project` computes them from signed fields. -/
def domain (v : Verifier) (h : UInt64) : VotePoolAgreement.Domain :=
  ⟨byteIdentity v.instanceId.toList, byteIdentity (VotePreimage.be64 v.epoch ++ v.epochContext.toList), h⟩

theorem epochEq_iff {e₁ e₂ : UInt64} {c₁ c₂ : VotePreimage.Hash32} :
    epochEq e₁ c₁ e₂ c₂ = true ↔ e₁ = e₂ ∧ c₁ = c₂ := by
  simp [epochEq]

theorem committeeQ_eq (c : Committee) : committeeQ c.members.length = c.q := rfl

theorem keysOf_eq (members : List Nat) (bs : Bytes) :
    CompiledSignerKeys.keysOf members bs =
      if CertificateBitmap.wellFormed members.length bs then
        (CertificateBitmap.ones bs).mapM (fun i => members[i]?) else none := by
  simp [CompiledSignerKeys.keysOf, CompiledSignerKeys.positions_eq, CompiledSignerKeys.widthOK_eq]

theorem qcPreimage_eq (q : Qc) : qcPreimage q = VotePreimage.encode q.fields := by
  unfold qcPreimage
  rw [CompiledPool.voteBytes_eq]

/-- **`verify_qc`.** `Ok` exactly when every check passes and the backend accepted the
aggregate over exactly the keys the bitmap selects and the vote preimage of the fields. -/
theorem verifyQc_ok_iff (v : Verifier) (agg : Aggregate) (q : Qc) :
    verifyQc v agg q = .ok () ↔
      q.fields.instanceId = v.instanceId ∧ q.fields.epoch = v.epoch ∧
      q.fields.epochContext = v.epochContext ∧
      CertificateBitmap.wellFormed v.members.length q.signers = true ∧
      ∃ ks, (CertificateBitmap.ones q.signers).mapM (fun i => v.members[i]?) = some ks ∧
        ks.length = committeeQ v.members.length ∧ agg ks (VotePreimage.encode q.fields) q.aggSig = true := by
  constructor
  · intro ok
    unfold verifyQc at ok
    rw [keysOf_eq] at ok
    by_cases ninst : ¬q.fields.instanceId = v.instanceId
    · simp [ninst] at ok
    rw [if_neg ninst] at ok
    have inst : q.fields.instanceId = v.instanceId := Classical.not_not.mp ninst
    cases ep : epochEq q.fields.epoch q.fields.epochContext v.epoch v.epochContext with
    | false => simp [ep] at ok
    | true =>
      obtain ⟨e, c⟩ := epochEq_iff.mp ep
      simp only [ep, Bool.not_true, Bool.false_eq_true, ite_false] at ok
      cases wf : CertificateBitmap.wellFormed v.members.length q.signers with
      | false => simp [wf] at ok
      | true =>
        rw [wf, if_pos rfl] at ok
        cases look : (CertificateBitmap.ones q.signers).mapM (fun i => v.members[i]?) with
        | none => simp [look] at ok
        | some ks =>
          rw [look] at ok
          dsimp only at ok
          by_cases few : ks.length < committeeQ v.members.length
          · simp [few] at ok
          · rw [if_neg few] at ok
            by_cases many : ks.length > committeeQ v.members.length
            · simp [many] at ok
            · rw [if_neg many] at ok
              cases good : agg ks (qcPreimage q) q.aggSig with
              | false => simp [good] at ok
              | true =>
                rw [qcPreimage_eq] at good
                exact ⟨inst, e, c, rfl, ks, rfl, by omega, good⟩
  · rintro ⟨inst, e, c, wf, ks, look, len, good⟩
    have ep : epochEq q.fields.epoch q.fields.epochContext v.epoch v.epochContext = true :=
      epochEq_iff.mpr ⟨e, c⟩
    rw [← qcPreimage_eq] at good
    unfold verifyQc
    rw [keysOf_eq, wf, if_pos rfl, look]
    simp [inst, ep, len, good]

theorem byteIdentity_eq_iff {a b : List UInt8} : byteIdentity a = byteIdentity b ↔ a = b :=
  ⟨VoteAuthentication.byteIdentity_injective, fun h => h ▸ rfl⟩

theorem instance_eq_iff {a b : VotePreimage.Hash32} :
    byteIdentity a.toList = byteIdentity b.toList ↔ a = b := by
  rw [byteIdentity_eq_iff]
  exact Vector.toList_inj

theorem epoch_eq_iff {e₁ e₂ : UInt64} {c₁ c₂ : VotePreimage.Hash32} :
    byteIdentity (VotePreimage.be64 e₁ ++ c₁.toList) = byteIdentity (VotePreimage.be64 e₂ ++ c₂.toList) ↔
      e₁ = e₂ ∧ c₁ = c₂ := by
  rw [byteIdentity_eq_iff]
  constructor
  · intro same
    obtain ⟨ep, ctx⟩ := List.append_inj same (by simp [VotePreimage.be64_length])
    exact ⟨VotePreimage.be64_eq_iff.mp ep, Vector.toList_inj.mp ctx⟩
  · rintro ⟨rfl, rfl⟩
    rfl

/-- `CertificateBitmap.verify`, unfolded. -/
theorem bitmapVerify_iff (c : Committee) (d : VotePoolAgreement.Domain) (agg : Aggregate)
    (fields : VotePreimage.Fields) (bs : Bytes) (sig : Nat) :
    CertificateBitmap.verify c d agg fields bs sig = true ↔
      (project fields).instanceId = d.instanceId ∧ (project fields).epoch = d.epoch ∧
      CertificateBitmap.wellFormed c.members.length bs = true ∧
      ∃ ks, (CertificateBitmap.ones bs).mapM (fun i => c.members[i]?) = some ks ∧
        ks.length = c.q ∧ agg ks (VotePreimage.encode fields) sig = true := by
  unfold CertificateBitmap.verify CertificateBitmap.lookup
  cases wf : CertificateBitmap.wellFormed c.members.length bs with
  | false => simp
  | true =>
    cases look : (CertificateBitmap.ones bs).mapM (fun i => c.members[i]?) with
    | none => simp
    | some ks => simp [and_assoc]

/-- **The model verifier.** Under a verifier whose committee is `c`, `verify_qc` returns `Ok`
exactly when `CertificateBitmap.verify` accepts the certificate's fields, raw bitmap and
signature in the verifier's domain (at any height). -/
theorem verifyQc_ok_iff_bitmap (c : Committee) (v : Verifier) (members : v.members = c.members)
    (agg : Aggregate) (q : Qc) (h : UInt64) :
    verifyQc v agg q = .ok () ↔
      CertificateBitmap.verify c (domain v h) agg q.fields q.signers q.aggSig = true := by
  rw [verifyQc_ok_iff, bitmapVerify_iff, members, committeeQ_eq]
  have i : (project q.fields).instanceId = (domain v h).instanceId ↔ q.fields.instanceId = v.instanceId :=
    instance_eq_iff
  have e : (project q.fields).epoch = (domain v h).epoch ↔
      q.fields.epoch = v.epoch ∧ q.fields.epochContext = v.epochContext := epoch_eq_iff
  rw [i, e, and_assoc]

/-- **The route model.** For a committee of at most 1024 members, `verify_qc` returns `Ok`
exactly when `RouteCertificate.verify` accepts the packet the certificate denotes. -/
theorem verifyQc_ok_iff_route (c : Committee) (bound : c.members.length ≤ 1024) (v : Verifier)
    (members : v.members = c.members) (agg : Aggregate) (q : Qc) (h : UInt64) (digest : Nat) :
    verifyQc v agg q = .ok () ↔ RouteCertificate.verify c (domain v h) agg (packetOf c q digest) = true := by
  rw [verifyQc_ok_iff_bitmap c v members agg q h, packetOf, CertificateBitmap.refines c bound]

/-- On `Ok`, the keys `verify_qc` passed to the backend are `RouteCertificate.keys` of the
packet: the lookup of the bitmap's set positions in committee order. -/
theorem verifyQc_keys (c : Committee) (bound : c.members.length ≤ 1024) (q : Qc) (digest : Nat)
    (wf : CertificateBitmap.wellFormed c.members.length q.signers = true) :
    (CertificateBitmap.ones q.signers).mapM (fun i => c.members[i]?) =
      some (RouteCertificate.keys c (packetOf c q digest)) := by
  have := CertificateBitmap.lookup_eq c bound q.fields q.signers q.aggSig digest
  simp only [CertificateBitmap.lookup, wf, if_true] at this
  exact this

/-- The domain of a verified certificate: its projected fields match the verifier's domain at
its own height. -/
theorem verifyQc_domain {v : Verifier} {agg : Aggregate} {q : Qc} (ok : verifyQc v agg q = .ok ()) :
    (domain v q.fields.height).matches (toQC q).fields := by
  obtain ⟨inst, e, ctx, _⟩ := (verifyQc_ok_iff v agg q).mp ok
  refine ⟨?_, ?_, rfl⟩
  · show byteIdentity q.fields.instanceId.toList = byteIdentity v.instanceId.toList
    rw [inst]
  · show byteIdentity (VotePreimage.be64 q.fields.epoch ++ q.fields.epochContext.toList) = _
    rw [e, ctx]
    rfl

/-- **`key`.** The signer's key is returned exactly when the instance and the complete epoch
match and the index is in range. -/
theorem key_ok_iff (v : Verifier) (instanceId : VotePreimage.Hash32) (epoch : UInt64)
    (epochContext : VotePreimage.Hash32) (signer k : Nat) :
    key v instanceId epoch epochContext signer = .ok k ↔
      instanceId = v.instanceId ∧ epoch = v.epoch ∧ epochContext = v.epochContext ∧ v.members[signer]? = some k := by
  unfold key
  by_cases ninst : ¬instanceId = v.instanceId
  · simp [ninst]
  rw [if_neg ninst]
  have inst : instanceId = v.instanceId := Classical.not_not.mp ninst
  cases ep : epochEq epoch epochContext v.epoch v.epochContext with
  | false =>
    simp only [Bool.not_false, ite_true, reduceCtorEq, false_iff, not_and]
    intro _ e c
    rw [epochEq_iff.mpr ⟨e, c⟩] at ep
    contradiction
  | true =>
    obtain ⟨e, c⟩ := epochEq_iff.mp ep
    simp only [Bool.not_true, Bool.false_eq_true, ite_false]
    cases look : v.members[signer]? with
    | none => simp
    | some k' => simp [inst, e, c, eq_comm]

/-- **`verify_commit_qc`.** The light-client check accepts exactly a Commit certificate that
`verify_qc` accepts, whose header (when given) has the verifier's epoch, the certificate's
height and the certified block hash. -/
theorem verifyCommitQc_true (v : Verifier) (agg : Aggregate) (q : Qc) (header : Option HeaderView) :
    verifyCommitQc v agg q header = true ↔
      q.fields.kind = .commit ∧
      (∀ hd, header = some hd → hd.epoch = v.epoch ∧ hd.epochContext = v.epochContext ∧
        hd.height = q.fields.height ∧ hd.hash = q.fields.blockHash) ∧
      verifyQc v agg q = .ok () := by
  unfold verifyCommitQc
  have okEq : isOk (verifyQc v agg q) = true ↔ verifyQc v agg q = .ok () := by
    cases verifyQc v agg q with
    | ok u => cases u; simp [isOk]
    | error e => simp [isOk]
  cases header with
  | none => simp [okEq]
  | some hd =>
    simp only [Option.all_some, Bool.and_eq_true, decide_eq_true_eq, epochEq_iff, beq_iff_eq, okEq,
      Option.some.injEq, forall_eq']
    constructor
    · rintro ⟨⟨kind, ⟨⟨e, c⟩, hh⟩, hash⟩, ok⟩
      exact ⟨kind, ⟨e, c, hh, hash⟩, ok⟩
    · rintro ⟨kind, ⟨e, c, hh, hash⟩, ok⟩
      exact ⟨⟨kind, ⟨⟨e, c⟩, hh⟩, hash⟩, ok⟩

end Sumeragi.CompiledVerifier
