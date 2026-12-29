import FastpqDispatchOrigin
import FastpqExecutorMemo

/-! The two successful digest calls on the ordinary selector path.
Each reply may follow a different interleaving of memo operations.
A successful charged execution fixes the hash implementation in the
recovered evidence. The identity need not be supplied by the caller.

TODO: refine the memo steps, including publication, to compiled atomics
and the actual lifetime of the borrowed signed transaction. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn hash_as_entrypoint(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn hash(&self)
namespace Fastpq.Security.DispatchIdentity
open SourceAdmission (Hash)
open AuthenticatedExecution (Evidence)
open FieldRealization FixedAirInputs
open PaymentChildren (decoder)
open ComputedPayment (budget)
open DispatchOrigin (digest)
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

/-- Successful returns on the transaction pointer in X0. Nothing is
assumed about a reply on a different pointer. -/
structure Replies where
  entry : Nat → Hash
  tx : Nat → Hash

def Hit (b : NoritoProof.Bytes) (h : Hash) : Prop :=
  ∃ s i op t, ExecutorMemo.Reached b s ∧
    ExecutorMemo.step b s i op = some (t,.hash h)

def Valid (d : Evidence) (tx : Nat) (r : Replies) :=
  Hit d.tx.payloadBytes (r.entry tx) ∧ Hit d.tx.payloadBytes (r.tx tx)

theorem value {b h} (ok : Hit b h) : h = ExecutorEntry.entry b := by
  obtain ⟨_,_,_,_,history,reply⟩ := ok
  exact (ExecutorMemo.next (ExecutorMemo.reached history) reply).2.1

theorem agree {d tx r} (source : digest d = ExecutorEntry.entry d.tx.payloadBytes)
    (ok : Valid d tx r) : r.entry tx = digest d ∧ r.tx tx = digest d :=
  ⟨(value ok.1).trans source.symm,(value ok.2).trans source.symm⟩

/-- The environment of arbitrary evidence is a parameter. At this gate
it comes from PaymentInput.evidence, which installs PaymentDigest. -/
theorem identity {σ : Type} (v : Verifier.Profile Base Extension) (p : NoritoProof.Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (calls : Oracle.Table)
    {q : IteratorExecution.Request} {cfg ptr tls state d}
    (ok : ChargedSelection.execute v p h raw f (decoder (budget cfg) ptr tls)
      q calls = some (d,state)) : digest d = ExecutorEntry.entry d.tx.payloadBytes := by
  obtain ⟨read,pass⟩ := (ChargedSelection.exact_gate ..).mp ok
  obtain ⟨_,_,verified,_⟩ := ProcessPlacement.executed v p h raw f q calls pass
  have adm := ChargedSelection.selected v p h raw f _ q calls read verified
  have underlying := (ChargedPayment.exact_gate.mp adm).2
  rw [StrictSource.admit_eq] at underlying
  obtain ⟨get,_⟩ := (PaymentInput.exact_gate ..).mp underlying
  rw [(PaymentInput.recovered get).2.2]
  rfl

/-- A publication from cold storage supplies both replies on a subsequent
pair of hot reads. The universal reply theorem is therefore inhabited. -/
theorem available (d : Evidence) (tx : Nat) : ∃ r, Valid d tx r := by
  let b := d.tx.payloadBytes
  obtain ⟨s,history,_,reply⟩ := ExecutorMemo.warmed b 0 ⟨false,0,.ok ()⟩ (Or.inr rfl)
  have hit : Hit b (ExecutorEntry.entry b) := ⟨s,0,.begin .get,s,history,reply⟩
  exact ⟨⟨fun _ => ExecutorEntry.entry b,fun _ => ExecutorEntry.entry b⟩,hit,hit⟩

#print axioms available
#print axioms value
#print axioms agree
#print axioms identity
end Fastpq.Security.DispatchIdentity
