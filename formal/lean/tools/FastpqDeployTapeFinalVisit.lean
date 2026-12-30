import FastpqDeployTapeRetained

/-! Tie a completed quantity to the signed mantissa bytes and scale
observed on its last field walk. The original native digits can have
been funded on an earlier visit. The decoder determines the completed
value and the grant that backs it, even across distinct refund routes.
TODO: extract the observations from the enclosing Norito record walk. -/

-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::impl<E> DecodeField<0, BigInt> for NumericPlanFields<'_, E> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::impl<E> DecodeField<1, u32> for NumericPlanFields<'_, E> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn decode_payload_retained(
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::pub fn finish(self) -> Result<ChargedQuantity, Self> {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct QuantityDestination {
namespace Fastpq.Security.DeployTapeFinalVisit
open FundedTape (Quantity)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open DeployTapeRetained (Visit Owned Closed close finalVisit probe digits checked acquired)
open DeployTapeDigits (magnitude pack)
open DeployTapeDigitGrant (acquire)
open EffectQuantity (Valid decimal)
set_option maxHeartbeats 420000
set_option maxRecDepth 8192
set_option exponentiation.threshold 640

def signed (q : Quantity) := writeLE (decimal q).width q.magnitude

def Observed (vs : List Visit) (q : Quantity) : Prop :=
  ∃ v, vs.getLast? = some v ∧ v.payload = some (signed q) ∧ v.scale = some q.scale.val.toUInt32

variable {q : Quantity} {v : Visit} {bs : Bytes} {vs : List Visit} {o : Owned}

/-- Extract the two scalar observations from the accepted compact
Quantity body. The mantissa field starts with its four-byte length. -/
def fields (raw : Bytes) : Bytes × UInt32 :=
  let parts := TransferWire.splitField raw
  (parts.1.drop 4,(little (TransferWire.splitField parts.2).1).toUInt32)

theorem bodyFields (valid : Valid q) :
    fields (EffectQuantity.body q) = (signed q,q.scale.val.toUInt32) := by
  let d := decimal q
  have drop : (writeLE 4 d.width ++ writeLE d.width d.mantissa).drop 4 =
      writeLE d.width d.mantissa :=
    TransferWire.written 4 d.width ▸ List.drop_left
      (l₁ := writeLE 4 d.width) (l₂ := writeLE d.width d.mantissa)
  have scale := (TransferWire.decimal_bound (EffectQuantity.valid valid)).2
  change fields (TransferWire.decimal d) = (writeLE d.width d.mantissa,d.scale.toUInt32)
  change d.scale < 256^4 at scale
  simp only [fields,TransferWire.decimal,TransferWire.split_append,
    TransferWire.split_single,drop,TransferWire.load _ _ scale]

theorem observedBody (valid : Valid q) (last : vs.getLast? = some v)
    (seen : v.payload = some (fields (EffectQuantity.body q)).1)
    (word : v.scale = some (fields (EffectQuantity.body q)).2) : Observed vs q := by
  rw [bodyFields valid] at seen word
  exact ⟨v,last,seen,word⟩

theorem payload (h : probe v = .ok bs) : v.payload = some bs := by
  unfold probe at h
  split at h
  · contradiction
  · split at h
    · split at h
      · cases h;assumption
      · contradiction
    · contradiction

theorem scale {s t : Fin 29} (eq : s.val.toUInt32 = t.val.toUInt32) : s = t := by
  have small := s.isLt
  have small' := t.isLt
  have h := congrArg UInt32.toNat eq
  simp only [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt (by omega : s.val < 2^32),
    Nat.mod_eq_of_lt (by omega : t.val < 2^32)] at h
  exact Fin.ext h

/-- Incoming signed bytes include a high zero when the top bit of
the unsigned magnitude is set. That byte never becomes a sign bit. -/
theorem positive (valid : Valid q) : DeployTapeRetained.negative (signed q) = false := by
  unfold DeployTapeRetained.negative
  cases last : (signed q).getLast? with
  | none => decide
  | some b =>
    have hi := DeployTapeDigits.sign valid (b:=b) (by
      rw [DeployTapeDigits.emitted,(DeployTapeDigits.packed valid).2.2.1,
        DeployTapeDigits.width valid]
      exact last)
    simp [hi]

theorem amount (valid : Valid q) : magnitude (digits (signed q)) = q.magnitude := by
  simp only [(DeployTapeRetained.minimal (signed q)).2,DeployTapeRetained.absolute,
    positive valid,Bool.false_eq_true,↓reduceIte]
  exact TransferWire.load _ _ (TransferWire.decimal_bound (EffectQuantity.valid valid)).1

theorem value (done : close vs = some o) (valid : Valid q) (obs : Observed vs q) :
    o.value = q := by
  obtain ⟨pre,v,bs,s,shape,read,tail,_,_,out⟩ := finalVisit done
  obtain ⟨last,hit,bytes,word⟩ := obs
  have same : v = last := by simpa [shape] using hit
  subst last
  have exactBytes := Option.some.inj ((payload read).symm.trans bytes)
  have exactScale := scale (Option.some.inj ((checked tail).2.2.symm.trans word))
  rw [out,exactBytes,amount valid,exactScale]

theorem closed (done : close vs = some o) (valid : Valid q) (obs : Observed vs q) :
    Closed o.request q := ⟨vs,o,done,rfl,value done valid obs⟩

theorem grant (done : close vs = some o) (valid : Valid q) (obs : Observed vs q) :
    acquire o.request (pack q).length = .ok o.lease := by
  rw [← value done valid obs]
  exact (acquired done).1

theorem readback (done : close vs = some o) (valid : Valid q) (obs : Observed vs q) :
    o.digits = pack q ∧
    DeployTapeDigits.wire o.digits o.value.scale.val.toUInt32 = EffectQuantity.body q := by
  rw [← value done valid obs]
  exact ⟨(acquired done).2.1,(DeployTapeRetained.owner done).2.2.2.2⟩

#print axioms bodyFields
#print axioms observedBody
#print axioms payload
#print axioms scale
#print axioms positive
#print axioms amount
#print axioms value
#print axioms closed
#print axioms grant
#print axioms readback
end Fastpq.Security.DeployTapeFinalVisit
