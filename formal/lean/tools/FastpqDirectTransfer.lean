import FastpqTransferBridge

/-! Direct transfers in the registered executor with signed swap debits.
The executor supplies the origin. A direct instruction has neither a
contract context nor a signed swap debit. Either absence suffices.
The AIR witness is for the same statement that passed the replay check. -/

namespace Fastpq.Security.DirectTransfer
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open Fastpq.SmtFixedRows FieldRealization FixedAirInputs
open LedgerRows (Witness Columns old fresh liftDigest)

/-- Even a populated debit record cannot authorize a call outside its contract. -/
theorem authority (o : Transfer.Origin) (a s t q)
    (direct : o.context = none ∨ o.debit = none) :
    Transfer.debitAuthority o a s t q = a := by
  rcases direct with absent | absent
  · cases h : o.debit <;> simp [Transfer.debitAuthority, Transfer.usesDebit, absent, h]
  · simp [Transfer.debitAuthority, Transfer.usesDebit, absent]

/-- Equality of programs preserves refusal, execution state and the event trace. -/
theorem program (o : Transfer.Origin) (a s t q)
    (direct : o.context = none ∨ o.debit = none) :
    Transfer.exec (Transfer.debitAuthority o a s t q) s t q = Transfer.exec a s t q := by
  rw [authority o a s t q direct]

/-- In particular, the swap path cannot rescue a denied direct debit. -/
theorem refused (o : Transfer.Origin) {a s t q w v}
    (direct : o.context = none ∨ o.debit = none)
    (denied : sourceAuthority w a s = false) :
    (Transfer.exec (Transfer.debitAuthority o a s t q) s t q).run w ≠ .ok ((), v) := by
  rw [program o a s t q direct]
  intro ok
  obtain ⟨_, _, _, _, _, _, _, allowed, _⟩ := TransferAuthority.executed ok
  simp [denied] at allowed

/-- Both leaf pairs use the plan admitted for the submitting authority.
The execution below uses the current executor's selected debit authority. -/
theorem witness (o : Transfer.Origin) (direct : o.context = none ∨ o.debit = none)
    {profile : Verifier.Profile Base Extension} {src : Checked}
    {code : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {r : Columns} (air : Witness profile code sheet src.statement r)
    {c a s t q w e} (ok : TransferBridge.check c a s t q w e src = true) :
    let trace := LedgerRows.project profile src.statement r
    ∃ p v x y, TransferBridge.Admitted c a s t q w e p v x y ∧
      (Transfer.exec (Transfer.debitAuthority o a s t q) s t q).run w = .ok ((), v) ∧
      old trace 0 = liftDigest (c.hash (c.path p.source) e.first.before) ∧
      fresh trace 0 = liftDigest (c.hash (c.path p.source) e.first.afterValue) ∧
      old trace 32768 = liftDigest (c.hash (c.path p.destination) e.second.before) ∧
      fresh trace 32768 = liftDigest (c.hash (c.path p.destination) e.second.afterValue) ∧
      old trace 32767 = liftDigest src.statement.roots.oldRoot ∧
      old trace 65535 = fresh trace 32767 ∧
      fresh trace 65535 = liftDigest src.statement.roots.newRoot := by
  obtain ⟨p, v, x, y, admitted, _, _, leaves⟩ := TransferBridge.witness air ok
  exact ⟨p, v, x, y, admitted, by rw [program o a s t q direct]; exact admitted.run, leaves⟩

#print axioms authority
#print axioms program
#print axioms refused
#print axioms witness

end Fastpq.Security.DirectTransfer
