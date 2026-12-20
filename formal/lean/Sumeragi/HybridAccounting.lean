import Sumeragi.HybridOrigin
import Sumeragi.CompiledTcVerifier
import Sumeragi.TmoEncoderProgram

/-!
# Isolated hybrid resource arithmetic (§11 of sumeragi_pq_finality)

Count positions in accepted QC lists and in the checked timeout projection.
Raw ML-DSA bytes, digest inputs and configured allowances are separate.
The parent and child may have different authenticated committee sizes.

The hybrid aggregate below is a parameter to the existing formal verifier.
This is not a translation of the paired Rust adapter, a proof of key
registration, a wire codec, an allocation bound or a network measurement.
-/

namespace Sumeragi.HybridAccounting

open HybridOrigin (hybridAgg hybridAgg_right listAgg)
open CompiledVerifierProgram (committeeQ Verifier verifyQc)
open CompiledTcVerifierProgram (TcEntry TmoArgs verifyTc MultiAggregate)
open TmoEncoderProgram (tmoBytes)

def admitted (n : Nat) : Prop := ∃ f, 1 ≤ f ∧ f ≤ 10 ∧ n = 3*f+1

def bitmap (n : Nat) := (n+7)/8
def sigBytes := 3309
def keyBytes := 1952
def rawList (n : Nat) := committeeQ n * sigBytes
def suffix (n : Nat) := 4 + rawList n

/-- The source order has one key and one signature per checked position. -/
def positions (n : Nat) (ks sigs : List Nat) : Prop :=
  ks.length = committeeQ n ∧ sigs.length = committeeQ n ∧
  (ks.zip sigs).length = committeeQ n ∧ sigs.length * sigBytes = rawList n

variable {split : Nat → Nat × Nat} {decode : Nat → List Nat}
  {bls : RouteCertificate.Aggregate} {pq : VoteAuthentication.Backend}

private theorem checkedPositions {n sig : Nat} {ks : List Nat} {bytes : List UInt8}
    (size : ks.length = committeeQ n)
    (ok : hybridAgg split bls (listAgg decode pq) ks bytes sig = true) :
    positions n ks (decode (split sig).2) := by
  have paired := hybridAgg_right ok
  simp only [listAgg, Bool.and_eq_true, beq_iff_eq] at paired
  simp [positions, rawList, paired.1, size]

/-- Same accepted-packet premise as the signature-origin proof. The list
width requires no assumption about the origin of the checked signatures. -/
theorem routed {c : Committee} {d : VotePoolAgreement.Domain} {p : RouteCertificate.Packet}
    (ok : RouteCertificate.verify c d (hybridAgg split bls (listAgg decode pq)) p = true) :
    positions c.members.length (RouteCertificate.keys c p) (decode (split p.signature).2) := by
  simp only [RouteCertificate.verify, Bool.and_eq_true, beq_iff_eq] at ok
  exact checkedPositions ok.1.2 ok.2

/-- Specialize the existing QC verifier model to the conjunctive aggregate
and use its own bitmap and key lookup. The signed bytes are shared by the
q positions, each using the same 165-byte vote preimage. -/
theorem qc {v : Verifier} {raw : CompiledVerifierProgram.Qc}
    (ok : verifyQc v (hybridAgg split bls (listAgg decode pq)) raw = .ok ()) :
    raw.signers.length = bitmap v.members.length ∧
    (VotePreimage.encode raw.fields).length = 165 ∧
    ∃ ks, (CertificateBitmap.ones raw.signers).mapM (fun i => v.members[i]?) = some ks ∧
      positions v.members.length ks (decode (split raw.aggSig).2) := by
  obtain ⟨_, _, _, valid, ks, lookup, size, checked⟩ :=
    (CompiledVerifier.verifyQc_ok_iff _ _ _).mp ok
  have width := (Bool.and_eq_true_iff.mp valid).1
  exact ⟨beq_iff_eq.mp width, VotePreimage.encode_length _, ks, lookup,
    checkedPositions size checked⟩

/-- One message per entry for the ordered list. Repeated entries of the
same reported view reuse group bytes in Rust. This sum counts positions,
not distinct group allocations. -/
def timeoutBytes (tc : CompiledTcVerifierProgram.TimeoutCert) (e : TcEntry) :=
  (tmoBytes ⟨tc.instanceId, tc.epoch, tc.epochContext, tc.height, tc.view, e.hq⟩).length

def highs (es : List TcEntry) := es.countP (fun e => e.hq.isSome)

theorem timeoutWidth (tc : CompiledTcVerifierProgram.TimeoutCert) (e : TcEntry) :
    timeoutBytes tc e = 102 + (if e.hq.isSome then 8 else 0) := by
  cases h : e.hq <;>
    simp [timeoutBytes, tmoBytes, TmoEncoderProgram.tagSig, h, VotePreimage.be64_length]

theorem timeoutTotal (tc : CompiledTcVerifierProgram.TimeoutCert) (es : List TcEntry) :
    (es.map (timeoutBytes tc)).sum = 102 * es.length + 8 * highs es := by
  induction es with
  | nil => simp [highs]
  | cons e es ih =>
    simp only [List.map_cons, List.sum_cons, timeoutWidth, ih, List.length_cons]
    unfold highs
    cases h : e.hq.isSome <;> simp [h] <;> omega

/-- The compiled TC projection supplies the exact count, signer ordering
and nested QC check. ML-DSA entry list length is a separate adapter premise
because the compiled TC model projects the BLS half alone. -/
theorem timeout {v : Verifier} {multi : MultiAggregate}
    {tc : CompiledTcVerifierProgram.TimeoutCert} {sigs : List Nat}
    (ok : verifyTc v bls multi tmoBytes tc = .ok ())
    (aligned : sigs.length = tc.entries.length) :
    let n := v.members.length
    let q := committeeQ n
    let m := highs tc.entries
    tc.entries.length = q ∧ sigs.length * sigBytes = rawList n ∧
    tc.entries.Pairwise (fun a b => a.signer < b.signer) ∧
    m ≤ q ∧ (tc.entries.map (timeoutBytes tc)).sum = 102*q + 8*m ∧
    ((m = 0 ∧ tc.highPqc = none) ∨
      (0 < m ∧ ∃ nested, tc.highPqc = some nested ∧ verifyQc v bls nested = .ok ())) := by
  obtain ⟨_, _, _, size, _, scan, valid, _⟩ :=
    CompiledTcVerifier.verifyTcInner_ok (b:=true) ok
  have ordered := (CompiledTcVerifier.scan_ok scan).2.1
  dsimp only
  refine ⟨size, by rw [aligned, size]; rfl, ordered, ?_, ?_, ?_⟩
  · exact Nat.le_trans List.countP_le_length (Nat.le_of_eq size)
  · rw [timeoutTotal, size]
  · rcases CompiledTcVerifier.highCheck_ok valid with ⟨empty, absent⟩ |
        ⟨u, nested, maximum, carried, _, _, _, _, _, _, verified⟩
    · left
      refine ⟨List.countP_eq_zero.mpr ?_, absent⟩
      intro e he
      simp [CompiledTcVerifier.maxHq_none empty e he]
    · right
      refine ⟨Nat.pos_of_ne_zero ?_, nested, carried, verified rfl⟩
      intro zero
      obtain ⟨e, he, h⟩ := (CompiledTcVerifier.maxHq_some maximum).2
      have absent := List.countP_eq_zero.mp zero e he
      simp [h] at absent

/-! ## Lengths of valid inputs

These are the lengths of the isolated digest preimages, not Norito or
transport lengths. The common round contributes 32 + (8+32) + 8 + 8.
Each aggregate has a four-byte length followed by 96 BLS bytes.
The TC has a tagged optional digest, never a second signature list in
the same hash input. A nested QC has its own digest preimage. -/

def roundBytes := 32 + (8+32) + 8 + 8

def qcDigest (n : Nat) :=
  11 + 1 + roundBytes + 32 + 32 + 4 + bitmap n + 4 + 96 + suffix n

def tcDigest (n reported : Nat) :=
  11 + roundBytes + 4 + 5 * committeeQ n + 8 * reported + 4 + 96 + 1 +
    (if reported = 0 then 0 else 32) + suffix n

/-- A roster of full-size ML-DSA-65 public keys gives the raw key bound. -/
def roster (n : Nat) := n * keyBytes

theorem quorum (f : Nat) : committeeQ (3*f+1) = 2*f+1 := by
  unfold committeeQ
  omega

theorem limits {n m : Nat} (legal : admitted n) (within : m ≤ committeeQ n) :
    3 ≤ committeeQ n ∧ committeeQ n ≤ 21 ∧ bitmap n ≤ 4 ∧
    rawList n ≤ 69489 ∧ suffix n ≤ 69493 ∧ roster n ≤ 60512 ∧
    qcDigest n ≤ 69765 ∧ tcDigest n m ≤ 70002 ∧
    165 * committeeQ n ≤ 3465 ∧ 102 * committeeQ n + 8*m ≤ 2310 := by
  obtain ⟨f, low, high, rfl⟩ := legal
  unfold qcDigest tcDigest suffix rawList roster sigBytes keyBytes roundBytes bitmap
  rw [quorum] at within ⊢
  split <;> omega

/-! ## Proposed raw increments across an authority boundary

The historical parent CommitQC belongs to the previous committee.
The proposal has a leader and manifest signature and up to two current
lists (TC and its high). A full safety record instead has six current
lists plus the proposal signature and the first and latest Prepare signatures. These count all
positions even when they would hold repeated copies of a certificate.
No production hybrid record or suite rollout is asserted here. -/

def proposal (prior current : Nat) (parent : Bool) (lists : Nat) :=
  (2 + (if parent then committeeQ prior else 0) + lists * committeeQ current) * sigBytes

def recordAllowance (prior current : Nat) :=
  (3 + committeeQ prior + 6 * committeeQ current) * sigBytes

/-- Apply the design estimate to each of the two current frame allowances. -/
def projectedBudget (growth : Nat) := 16777216 + 2 * (5970122 + growth)

theorem transition {prior current lists : Nat} (old : admitted prior) (now : admitted current)
    (parent : Bool) (slots : lists ≤ 2) :
    proposal prior current parent lists ≤ 215085 ∧
    recordAllowance prior current ≤ 496350 ∧
    projectedBudget (proposal prior current parent lists) + 4406802 ≤ 33554432 := by
  have before := (limits old (Nat.zero_le _)).2.1
  have after := (limits now (Nat.zero_le _)).2.1
  have here := Nat.mul_le_mul slots after
  unfold projectedBudget proposal recordAllowance sigBytes
  split <;> omega

/-- The largest committee realizes both length bounds. -/
example :
    qcDigest 31 = 69765 ∧ tcDigest 31 21 = 70002 ∧
    proposal 31 31 true 2 = 215085 ∧ recordAllowance 31 31 = 496350 ∧
    projectedBudget (proposal 31 31 true 2) + 4406802 = 33554432 := by decide

/-- A historical 31-member parent and four-member child need 21+3+3
list positions for the fully populated proposal. -/
example :
    proposal 31 4 true 2 = 95961 ∧ proposal 4 4 true 2 = 36399 ∧
    proposal 31 4 false 0 = 6618 ∧ tcDigest 4 0 = 10150 := by decide

end Sumeragi.HybridAccounting
