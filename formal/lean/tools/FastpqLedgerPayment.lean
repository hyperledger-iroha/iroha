import FastpqTransferBridge
import FastpqBoundPayment

/-! Join the standalone ISI replay to the charged payment using the actor,
instruction and amount from the recovered transaction and the entry from
the submitted context. The path allocator need only agree with the two
dictionary entries used by this plan. The same plan works for all satisfying
AIR witnesses. This file is checked with the full Lean 4.30 ISI project.
TODO: derive the initial world, path allocation, successful replay and
loader inputs from the release node's execution. -/
namespace Fastpq.Security.LedgerPayment
open Iroha (AccountId AssetKey)
open Iroha.Isi.Asset.Numeric (Plan W)
open TransferBridge (Admitted asset decode inspect)
open FieldRealization FixedAirInputs
open LedgerRows (Witness Run old fresh liftDigest)
open IteratorExecution (Request)
open IteratorMapping (Process)
open IteratorFixups (File Imports)
open ProcessPlacement (pick base)
open AuthenticatedExecution (Evidence)
open NoritoProof (Bytes)
open ComputedPayment (budget)
open PaymentChildren (decoder)
set_option maxHeartbeats 1900000
set_option maxRecDepth 16384
noncomputable section

def actor (d : Evidence) : AccountId := ⟨TransactionAuth.actorId d.tx.payload.authority⟩
def source (d : Evidence) : AssetKey := decode d.action.source
def receiver (d : Evidence) : AccountId := ⟨d.action.destination⟩

theorem original (d : Evidence) : asset (source d) = d.action.source := by
  unfold source
  rcases d.action.source with ⟨a,b,_|s⟩ <;> simp [asset,decode]

def replay (q : Request) (d : Evidence) (c : TransferBridge.Context) (w : W) :=
  TransferBridge.check c (actor d) (source d) (receiver d) d.action.quantity w
    q.ctx.request.entry q.candidate.source.fixed

def Aligned (q : Request) (c : TransferBridge.Context) (plan : Plan) :=
  ∀ k ∈ [plan.source,plan.destination], q.ctx.request.key (c.path k) = some (asset k)

variable {q : Request} {d : Evidence} {c : TransferBridge.Context} {w : W}
    {plan : Plan} {out x y : W}

theorem endpoints (ok : replay q d c w = true)
    (ad : Admitted c (actor d) (source d) (receiver d) d.action.quantity w
      q.ctx.request.entry plan out x y)
    (paths : PaymentAuthorization.AtPaths q.ctx.request q.candidate.source.fixed.statement d)
    (allocated : Aligned q c plan) :
    q.ctx.request.source = asset plan.source ∧ q.ctx.request.destination = asset plan.destination ∧
    (q.candidate.source.fixed.statement.updates 0).path = c.path plan.source ∧
    (q.candidate.source.fixed.statement.updates 1).path = c.path plan.destination := by
  obtain ⟨_,_,_,_,_,_,_,equations⟩ := TransferBridge.replay_iff.mp ok
  obtain ⟨_,_,_,_,_,debit,credit,_⟩ := ad.matched
  have left : (q.candidate.source.fixed.statement.updates 0).path = c.path plan.source := by
    rw [equations]; exact debit
  have right : (q.candidate.source.fixed.statement.updates 1).path = c.path plan.destination := by
    rw [equations]; exact credit
  have first := paths.debit
  have second := paths.credit
  rw [left] at first
  rw [right] at second
  exact ⟨Option.some.inj (first.symm.trans (allocated _ (by simp))),
    Option.some.inj (second.symm.trans (allocated _ (by simp))),left,right⟩

variable {σ : Type} (v : Verifier.Profile Base Extension) (p : Bytes)
    (h : StatementVerifier.Program) (raw : RustLib.Failure → Fin 13 → Nat)
    (f : VerifierReport.Event → σ) (calls : Oracle.Table)

def Rows (q : Request) (c : TransferBridge.Context) (plan : Plan) :=
  let stmt := q.candidate.source.fixed.statement
  let e := q.ctx.request.entry
  ∀ sheet r, Witness v h.code sheet stmt r →
    let trace := LedgerRows.project v stmt r
    Nonempty (Run stmt trace) ∧
    old trace 0 = liftDigest (c.hash (c.path plan.source) e.first.before) ∧
    fresh trace 0 = liftDigest (c.hash (c.path plan.source) e.first.afterValue) ∧
    old trace 32768 = liftDigest (c.hash (c.path plan.destination) e.second.before) ∧
    fresh trace 32768 = liftDigest (c.hash (c.path plan.destination) e.second.afterValue) ∧
    old trace 32767 = liftDigest stmt.roots.oldRoot ∧
    old trace 65535 = fresh trace 32767 ∧ fresh trace 65535 = liftDigest stmt.roots.newRoot

theorem every (ok : replay q d c w = true)
    (ad : Admitted c (actor d) (source d) (receiver d) d.action.quantity w
      q.ctx.request.entry plan out x y) : Rows v h q c plan := by
  intro sheet r air
  obtain ⟨other,_,_,_,another,_,rows⟩ := TransferBridge.witness (profile := v)
    (program := h.code) (sheet := sheet) (r := r) (src := q.candidate.source.fixed) air ok
  have same := Except.ok.inj (ad.recorded.symm.trans another.recorded)
  have eq : plan = other := (Prod.mk.inj same).1
  subst other
  exact rows

/-- The placement and every witness refer to a single signed transfer and
one retained plan. No proof of the replay or the routing choice is obtained
from an AIR witness in isolation. -/
theorem submitted {cfg ptr tls state}
    (ok : ChargedSelection.execute v p h raw f (decoder (budget cfg) ptr tls)
      q calls = some (d,state))
    (run : replay q d c w = true)
    (allocation : ∀ plan out,
      (inspect (actor d) (source d) (receiver d) d.action.quantity).run w = .ok (plan,out) →
      Aligned q c plan)
    (file : File) (prior : Process) (links : Imports) (checked : IteratorFixups.accepts file = true) :
    ∃ a t plan out x y,
      IteratorExecution.Verified v p h raw f q calls a t d state ∧
      PaymentEvidence.Bound (budget cfg) ptr tls (ChargedSelection.context a t) q.signedBytes d ∧
      PaymentAuthorization.AtPaths q.ctx.request q.candidate.source.fixed.statement d ∧
      d.ordinal.toNat = q.position ∧ LocatedPayment.EveryWitness v h q a t d ∧
      Admitted c (actor d) (source d) (receiver d) d.action.quantity w
        q.ctx.request.entry plan out x y ∧
      q.ctx.request.source = asset plan.source ∧ q.ctx.request.destination = asset plan.destination ∧
      Rows v h q c plan ∧
      (BoundPayment.Reserved a.input t → BoundPayment.Loaded v p h raw f q calls
        file prior links a t d state (base (pick a.input t 0))) := by
  obtain ⟨a,t,_,verified,bound,paths,pos,wit,_⟩ :=
    PaymentAuthorization.submitted v p h raw f q calls ok
  change PaymentAuthorization.AtPaths a.input.ctx.request _ d at paths
  rw [verified.ctx] at paths
  obtain ⟨plan,out,x,y,ad⟩ := TransferBridge.authorized run
  obtain ⟨left,right,_⟩ := endpoints run ad paths (allocation plan out ad.recorded)
  have shape := ProcessPlacement.geometry v p h raw f q calls verified
  obtain ⟨_,_,place⟩ := ProcessPlacement.selected shape 0 (by decide)
  exact ⟨a,t,plan,out,x,y,verified,bound,paths,pos,wit,ad,left,right,every v h run ad,
    BoundPayment.placed v p h raw f q calls file prior links checked
      (ProcessPlacement.realized v p h raw f q calls verified place)⟩

end
end Fastpq.Security.LedgerPayment

#print axioms Fastpq.Security.LedgerPayment.original
#print axioms Fastpq.Security.LedgerPayment.endpoints
#print axioms Fastpq.Security.LedgerPayment.every
#print axioms Fastpq.Security.LedgerPayment.submitted
