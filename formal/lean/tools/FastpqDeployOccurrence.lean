import FastpqDeployOrdered
import FastpqDeployChecked

/-! The source key uses the intent. The ordered commitment instead covers
the complete versioned entries, including the signature. The Network index
of the payment comes from block admission.

TODO: derive the production seal and identity of the recovered job from
one linked execution, including the opaque non-External encodings. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl TransactionEntrypoint {
-- Rust: crates/iroha_core/src/state/output_seal.rs::state.set_fastpq_tx_set_hash(tx_set.into());
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory.rs::pub const fn tx_set_hash(&self)
namespace Fastpq.Security.DeployOccurrence
open NoritoProof (Bytes lengthReader length_roundtrip)
open SourceAdmission (Hash)
open BlockReader (Slot Block)
open DeployOrdered (cap cost image commit restore digest)
open IteratorExecution (Request)
open FieldRealization FixedAirInputs
open ChargedSelection (context)
open PaymentChildren (decoder)
open ComputedPayment (budget)
open EffectPublic (projected)
set_option maxHeartbeats 450000
set_option maxRecDepth 16384

/-- The nested compact External value has a zero tag and a length field.
The version belongs to the outer entrypoint. -/
def bare (raw : Bytes) : Bytes := TransactionAuth.external (raw.drop 1)

def body (other : Slot → Bytes) (s : Slot) : Bytes :=
  match s.input with
  | .external _ raw => bare raw
  | _ => other s

def bodies (other : Slot → Bytes) (b : Block) := b.slots.map (body other)

/-- A projection only on images already produced by the writer. -/
def readSigned (b : Bytes) : Option Bytes := do
  let (_,tail) ← lengthReader 10 (b.drop 4)
  return 1 :: tail

theorem readVersion {raw : Bytes} (version : raw = 1 :: raw.drop 1)
    (small : (raw.drop 1).length < 2^64) : readSigned (bare raw) = some raw := by
  have tag : (bare raw).drop 4 =
      NoritoProof.digits 10 (raw.drop 1).length ++ raw.drop 1 := rfl
  unfold readSigned
  rw [tag,length_roundtrip _ _ (by decide) (by omega)]
  exact congrArg some version.symm

def atIndex (preimage : Bytes) (i : Nat) := (restore preimage)[i]?.bind readSigned

theorem atSlot {b : Block} {i ptr raw lane space} (other : Slot → Bytes)
    (slot : b.slots[i]? = some ⟨.external ptr raw,lane,space⟩)
    (version : raw = 1 :: raw.drop 1)
    (small : (raw.drop 1).length < 2^64)
    (fits : cost (bodies other b) ≤ cap) :
    atIndex (image (bodies other b)) i = some raw := by
  rw [atIndex,DeployOrdered.roundtrip _ fits,bodies,List.getElem?_map,slot]
  exact readVersion version small

noncomputable section

def sealDigest (other : Slot → Bytes) (b : Block) : Option Hash :=
  commit (bodies other b) (bodies other b)

/-- An exact alternative for any second ordered sequence with the
same marked digest. This does not postulate an injective hash. -/
theorem distinguish {xs ys : List Bytes} {h : Hash} {i raw}
    (xsOk : commit xs xs = some h) (ysOk : commit ys ys = some h)
    (hit : atIndex (image xs) i = some raw) :
    atIndex (image ys) i = some raw ∨
      (image xs ≠ image ys ∧ digest xs = digest ys) := by
  by_cases eq : image xs = image ys
  · left
    rw [← eq]
    exact hit
  · right
    refine ⟨eq,?_⟩
    rw [DeployOrdered.immutable] at xsOk ysOk
    split at xsOk
    · split at ysOk
      · exact (Option.some.inj xsOk).trans (Option.some.inj ysOk).symm
      · cases ysOk
    · cases xsOk

/-- Recover the selected Network slot from admission before assuming any
correspondence with a proposal cache or durable producer. -/
theorem selected {σ : Type} {f : VerifierReport.Event → σ}
    {profile p h code} {q : Request} {calls a t d state r}
    (seen : ChargedSelection.Readable r q.signedBytes)
    (verified : IteratorExecution.Verified profile p h code f q calls a t d state) :
    ∃ b ptr lane space,
      q.ctx.origin.material d.block.hash = some b ∧
      b.slots[q.offered.entryIndex.toNat]? = some ⟨.external ptr q.signedBytes,lane,space⟩ ∧
      q.signedBytes = 1 :: q.signedBytes.drop 1 ∧
      (q.signedBytes.drop 1).length < 2^64 ∧
      PaymentInput.extract q.signedBytes = some d.tx := by
  have pass := (ChargedPayment.exact_gate.mp
    (ChargedSelection.selected profile p h code f r q calls seen verified)).2
  rw [StrictSource.admit_eq] at pass
  obtain ⟨got,g⟩ := (PaymentInput.exact_gate ..).mp pass
  obtain ⟨b,ptr,lane,_,space,source,slot,_,_,framed,_,_,bound⟩ := BlockReader.position g
  obtain ⟨tx,_,identity⟩ := PaymentInput.recovered got
  obtain ⟨_,_,head,_⟩ := framed
  have ver : q.signedBytes = 1 :: q.signedBytes.drop 1 := by
    cases e : q.signedBytes with
    | nil => simp [e] at head
    | cons x xs =>
      rw [e,List.head?_cons] at head
      cases Option.some.inj head
      rfl
  have leaf : d.origin.leaf = q.offered := by
    rw [identity,(ArchiveBinding.submitted verified).2.1,← verified.ctx]
    rfl
  rw [leaf] at slot
  change a.input.ctx.origin.material d.block.hash = some b at source
  rw [verified.ctx] at source
  exact ⟨b,ptr,lane,space,source,slot,ver,by rw [List.length_drop]; omega,tx⟩

/-- Recover the complete signed input from the same block material that
admission read. A matching second digest preserves the selected bytes
unless it commits a distinct image with the same marked hash. -/
def Occurs (q : Request) (d : AuthenticatedExecution.Evidence) (other : Slot → Bytes) :=
  ∃ b, q.ctx.origin.material d.block.hash = some b ∧
    PaymentInput.extract q.signedBytes = some d.tx ∧
    ∀ h, sealDigest other b = some h →
      let xs := bodies other b
      cost xs ≤ cap ∧
      digest xs = h ∧
      atIndex (image xs) q.offered.entryIndex.toNat = some q.signedBytes ∧
      ∀ ys, commit ys ys = some h →
        atIndex (image ys) q.offered.entryIndex.toNat = some q.signedBytes ∨
          (image xs ≠ image ys ∧ digest xs = digest ys)

theorem occurrence {σ : Type} {f : VerifierReport.Event → σ}
    {profile p h code} {q : Request} {calls a t d state r}
    (seen : ChargedSelection.Readable r q.signedBytes)
    (verified : IteratorExecution.Verified profile p h code f q calls a t d state)
    (other : Slot → Bytes) : Occurs q d other := by
  obtain ⟨b,ptr,lane,space,mat,slot,ver,small,tx⟩ := selected seen verified
  refine ⟨b,mat,tx,?_⟩
  intro h ok xs
  have eq := ok
  rw [sealDigest,DeployOrdered.immutable] at eq
  split at eq
  · next fit =>
    have hit := atSlot other slot ver small fit
    exact ⟨fit,Option.some.inj eq,hit,fun _ otherOk => distinguish ok otherOk hit⟩
  · cases eq

/-- The 32-byte digest starts 96 bytes into the decoded public input. -/
theorem recoveredHash {c v env o e} {q : Request}
    (receipt : DeployCredit.Receipt (DeployChecked.invoke c v) env o e)
    (fields : DeploySelection.Fields (DeploySelection.offered (DeployChecked.invoke c v) env o)
      (DeploySelection.tree (DeployChecked.invoke c v) env e) (projected q))
    (j : Fin 32) :
    DeployArtifact.decoded (DeployChecked.frame (DeployChecked.invoke c v) env o)
      (272 + j.val) = q.offered.txSetHash.toList[j.val]? := by
  have read := ((DeployChecked.criterion receipt q).mpr fields) ⟨96+j.val,by omega⟩
  simp only [DeploySelection.native,show ¬96+j.val < 32 by omega,
    show ¬96+j.val < 64 by omega,show ¬96+j.val < 96 by omega,
    show 96+j.val < 128 by omega,↓reduceIte,Nat.add_sub_cancel_left,← Nat.add_assoc] at read
  exact read

/-- A charged, admitted transfer and normal recovery using the same
ordered proposal. Only the block seal and the six shared public fields
are needed at this boundary. The proof recovers the index and signed
bytes, and the decoded hash, ledger paths and AIR relation for them.
It does not equate every field of two jobs that share public inputs. -/
theorem joined {σ : Type} (profile : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (code : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (q : Request) (calls : Oracle.Table)
    {d cfg ptr s state c v env o r started slot}
    (other : Slot → Bytes)
    (ok : ChargedSelection.execute profile p h code f (decoder (budget cfg) ptr s)
      q calls = some (d,state))
    (run : DeployDurable.Normal (DeployCredit.install (DeployChecked.invoke c v) env) o r started slot)
    (valid : DeployBinding.Addressable (DeployCredit.install (DeployChecked.invoke c v) env) o)
    (chain : DeployCredit.Chain (DeployChecked.invoke c v) env)
    (live : ∀ e, DeployBinding.selected (DeployCredit.install (DeployChecked.invoke c v) env) o = some e →
      DeployCredit.owner (DeployChecked.invoke c v) env e.pool < 2^64)
    (store : DeployRecover.decision o = 198)
    (proposal : ∀ b, q.ctx.origin.material d.block.hash = some b →
      sealDigest other b = some q.offered.txSetHash) :
    let ctx := DeployChecked.invoke c v
    ∃ b e a t,
      DeployCredit.Receipt ctx env o e ∧ q.ctx.origin.material d.block.hash = some b ∧
      PaymentEvidence.Bound (budget cfg) ptr s (context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths (context a t).request q.candidate.source.fixed.statement d ∧
      LocatedPayment.EveryWitness profile h q a t d ∧
      let xs := bodies other b
      digest xs = q.offered.txSetHash ∧
      atIndex (image xs) q.offered.entryIndex.toNat = some q.signedBytes ∧
      (atIndex (image xs) q.offered.entryIndex.toNat).bind PaymentInput.extract = some d.tx ∧
      (DeploySelection.Fields (DeploySelection.offered ctx env o)
        (DeploySelection.tree ctx env e) (projected q) →
        ∀ j : Fin 32, DeployArtifact.decoded (DeployChecked.frame ctx env o) (272+j.val) =
          (digest xs).toList[j.val]?) := by
  obtain ⟨e,a,t,receipt,verified,bound,paths,witness,_,_⟩ :=
    DeployChecked.payment profile p h code f q calls ok run valid chain live store
  have seen := ((ChargedSelection.exact_gate ..).mp ok).1
  obtain ⟨b,mat,tx,all⟩ := occurrence seen verified other
  obtain ⟨_,hash,hit,_⟩ := all _ (proposal b mat)
  refine ⟨b,e,a,t,receipt,mat,bound,paths,witness,hash,hit,?_,?_⟩
  · rw [hit]
    exact tx
  · intro fields j
    rw [hash]
    exact recoveredHash receipt fields j

#print axioms joined
#print axioms readVersion
#print axioms atSlot
#print axioms distinguish
#print axioms selected
#print axioms occurrence
#print axioms recoveredHash
end
end Fastpq.Security.DeployOccurrence
