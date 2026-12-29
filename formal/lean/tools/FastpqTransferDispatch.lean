import FastpqDispatchMir
import FastpqPlanPayment
import FastpqDirectTransfer

/-! The signed, non-genesis transfer in the Initial executor. Recover
the typed instruction from its signed frame before selecting the debit
authority. The native attachment and generic carrier branches require
an attachment and an opaque instruction respectively. Only a contract
invocation can pass a signed swap debit to a queued instruction.

This models dispatch after the host selects the Initial executor and
admits the ordinary instruction. The snapshot inputs are arbitrary.
TODO: derive the host selection and pre-execution checks from node State. -/

-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn execute_transaction_with_fee_input(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
-- Rust: crates/iroha_core/src/executor.rs::pub fn execute_instruction(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_instruction_with_profile_and_contract_runtime_context(
-- Rust: crates/iroha_core/src/runtime/generic_carriers/admission.rs::pub(crate) fn original_candidate
namespace Fastpq.Security.TransferDispatch
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open PlanPayment (Record)
open FieldRealization FixedAirInputs
open LedgerRows (Witness old fresh liftDigest)
set_option maxHeartbeats 420000
set_option maxRecDepth 6144

/-- Read the typed instruction from field four of the signed payload.
An absent attachment vector is encoded by the single zero byte. -/
def instruction (payload : Bytes) : Option TransactionAuth.Transfer := do
  let fields ← CompactFields.read 9 payload
  guard (fields[8]? = some [0])
  let body ← fields[3]?
  TransferWire.decode body

structure Call where
  actor : AccountId
  source : AssetKey
  receiver : AccountId
  quantity : Nat

def stated (d : Evidence) : Call :=
  ⟨LedgerPayment.actor d, LedgerPayment.source d, LedgerPayment.receiver d, d.action.quantity⟩

/-- Require the independently read instruction and the signed typed view
to agree. Only a singleton transfer can enter the direct handler here. -/
def select (raw : Bytes) : Option Call := do
  let tx ← PaymentInput.extract raw
  let item ← instruction tx.payloadBytes
  guard (tx.payload.attachments = none ∧ tx.payload.instructions = [.transfer item])
  return ⟨⟨TransactionAuth.actorId tx.payload.authority⟩, TransferBridge.decode item.source,
    ⟨item.destination⟩, item.quantity⟩

theorem shape {raw tx} (read : PaymentInput.extract raw = some tx) :
    ∃ x, tx.payload = PayloadWire.project x ∧ tx.payloadBytes = PayloadWire.encode x ∧
      CompactFields.read 9 tx.payloadBytes = some (PayloadWire.parts x) ∧
      instruction tx.payloadBytes = some (TransferWire.project x.call) := by
  obtain ⟨env, wire, tail⟩ := Option.bind_eq_some_iff.mp read
  obtain ⟨p, decoded, eq⟩ := Option.bind_eq_some_iff.mp tail
  obtain ⟨x, parsed, rfl⟩ := Option.map_eq_some_iff.mp decoded
  obtain ⟨fields, action⟩ := PayloadWire.fields parsed (SignedWire.decode_iff.mp wire).1.2.1
  have same := Option.some.inj eq
  subst tx
  refine ⟨x, rfl, (PayloadWire.parse_iff.mp parsed).2.2, fields, ?_⟩
  change instruction env.payload = _
  simpa [instruction, fields, PayloadWire.parts, guard] using action

theorem selected {raw} {d : Evidence} (read : PaymentInput.extract raw = some d.tx)
    (call : d.tx.payload.instructions = [.transfer d.action]) :
    select raw = some (stated d) := by
  obtain ⟨x, payload, _, _, action⟩ := shape read
  have only : TransferWire.project x.call = d.action := by
    rw [payload] at call
    exact TransactionAuth.Instruction.transfer.inj (List.cons.inj call).1
  have empty : d.tx.payload.attachments = none := by rw [payload]; rfl
  rw [only] at action
  simp [select, read, action, empty, call, guard, stated, LedgerPayment.actor,
    LedgerPayment.source, LedgerPayment.receiver]

/-- The only instruction has ordinal zero. The ordinary caller supplies
no contract context and the profile adapter supplies no signed debit. -/
structure Snapshots where
  root : Option Nat
  effect : Option Nat
  anyone : Bool

def origin (s : Snapshots) : Transfer.Origin :=
  ⟨none, false, 0, s.root, s.effect, s.anyone, none⟩

def handler (s : Snapshots) (x : Call) :=
  Transfer.exec (Transfer.debitAuthority (origin s) x.actor x.source x.receiver x.quantity)
    x.source x.receiver x.quantity

/-- The references in the two caller frames name the same executor,
transaction, account and borrowed instruction. They are never opened
by either adapter. -/
inductive Ref where
  | initial
  | transaction
  | authority (actor : AccountId)
  | transfer (src : AssetKey) (dst : AccountId) (amount : Nat)

/-- The registered non-genesis policy branch. Calls with other argument
shapes fall outside this projection. -/
def policy (args : List (DispatchMir.Value Ref)) : Option Call :=
  match args with
  | [.ref .initial, .ref .transaction, .ref (.authority a), .ref (.transfer k t q),
     .mode true, .opt .context none, .opt .attachment none, .opt .debit none] =>
    some ⟨a, k, t, q⟩
  | _ => none

def forward (x : Call) :=
  DispatchMir.invoke Ref.initial .transaction (.authority x.actor)
    (.transfer x.source x.receiver x.quantity) policy

theorem forwarded (x : Call) : forward x = some x := by
  rw [forward, DispatchMir.ordinary]
  rfl

def enter (s : Snapshots) (x : Call) := (forward x).map (handler s)

theorem entered (s : Snapshots) (x : Call) : enter s x = some (handler s x) := by
  rw [enter, forwarded, Option.map_some]

def dispatch (raw : Bytes) (s : Snapshots) := (select raw).bind (enter s)

/-- No successful preparation or AIR witness is needed for program
equality. The equality also fixes the rejection and trace on failure. -/
theorem exact_program {raw} {d : Evidence} (read : PaymentInput.extract raw = some d.tx)
    (call : d.tx.payload.instructions = [.transfer d.action]) (s : Snapshots) :
    dispatch raw s = some (Transfer.exec (LedgerPayment.actor d) (LedgerPayment.source d)
      (LedgerPayment.receiver d) d.action.quantity) := by
  rw [dispatch, selected read call, Option.bind_some, entered]
  exact congrArg some (DirectTransfer.program (origin s) _ _ _ _ (.inl rfl))

theorem denied {raw} {d : Evidence} (read : PaymentInput.extract raw = some d.tx)
    (call : d.tx.payload.instructions = [.transfer d.action]) (s : Snapshots) {w v}
    (deny : sourceAuthority w (LedgerPayment.actor d) (LedgerPayment.source d) = false) :
    (dispatch raw s).map (fun prog => prog.run w) ≠ some (.ok ((), v)) := by
  rw [dispatch, selected read call, Option.bind_some, entered, Option.map_some]
  intro ok
  exact DirectTransfer.refused (origin s) (.inr rfl) deny (Option.some.inj ok)

variable {q : IteratorExecution.Request} {c : FundedStatement.Census} {w : W}
  {r : Record} {d : Evidence}

/-- The dispatched program runs in the original world. Every satisfying
witness refers to the plan and post-state selected by that same run. -/
def Bound (v : Verifier.Profile Base Extension) (h : StatementVerifier.Program)
    (q : IteratorExecution.Request) (c : FundedStatement.Census) (w : W)
    (r : Record) (d : Evidence) : Prop :=
  let ctx := PlanPayment.context c r
  let entry := r.output.entry
  let stmt := q.candidate.source.fixed.statement
  select q.signedBytes = some (stated d) ∧
  ∀ s, dispatch q.signedBytes s = some (Transfer.exec (LedgerPayment.actor d)
      (LedgerPayment.source d) (LedgerPayment.receiver d) d.action.quantity) ∧
    (dispatch q.signedBytes s).map (fun prog => prog.run w) = some (.ok ((), r.finalWorld)) ∧
    ∀ sheet cols, Witness v h.code sheet stmt cols →
      let trace := LedgerRows.project v stmt cols
      ∃ x y, TransferBridge.Admitted ctx (LedgerPayment.actor d) (LedgerPayment.source d)
          (LedgerPayment.receiver d) d.action.quantity w entry r.plan r.finalWorld x y ∧
        old trace 0 = liftDigest (ctx.hash (ctx.path r.plan.source) entry.first.before) ∧
        fresh trace 0 = liftDigest (ctx.hash (ctx.path r.plan.source) entry.first.afterValue) ∧
        old trace 32768 = liftDigest (ctx.hash (ctx.path r.plan.destination) entry.second.before) ∧
        fresh trace 32768 = liftDigest (ctx.hash (ctx.path r.plan.destination) entry.second.afterValue) ∧
        old trace 32767 = liftDigest stmt.roots.oldRoot ∧
        old trace 65535 = fresh trace 32767 ∧
        fresh trace 65535 = liftDigest stmt.roots.newRoot

theorem bound (v : Verifier.Profile Base Extension) (h : StatementVerifier.Program)
    (made : PlanPayment.Generated q c w r)
    (fit : TransferBridge.fits r.plan.source ∧ TransferBridge.fits r.plan.destination)
    (obs : FundedSelection.Observed (PlanPayment.request q c r) d) :
    Bound v h q c w r d := by
  have read : PaymentInput.extract q.signedBytes = some d.tx := obs.signed
  have replay := PlanPayment.replay made fit obs
  obtain ⟨who, src, dst, qty⟩ := PlanPayment.same_call made obs
  have recorded : (TransferBridge.inspect (LedgerPayment.actor d) (LedgerPayment.source d)
      (LedgerPayment.receiver d) d.action.quantity).run w = .ok (r.plan, r.finalWorld) := by
    rw [who, src, dst, qty]
    exact made.handler
  refine ⟨selected read obs.call, fun s => ⟨exact_program read obs.call s, ?_, ?_⟩⟩
  · rw [exact_program read obs.call s, Option.map_some]
    exact congrArg some ((TransferBridge.faithful ..).mpr ⟨r.plan, recorded⟩)
  · intro sheet cols air
    obtain ⟨plan, post, x, y, admitted, _, leaves⟩ :=
      DirectTransfer.witness (origin s) (.inr rfl) air replay.1
    obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Except.ok.inj (admitted.recorded.symm.trans recorded))
    exact ⟨x, y, admitted, leaves⟩

#print axioms shape
#print axioms selected
#print axioms forwarded
#print axioms entered
#print axioms exact_program
#print axioms denied
#print axioms bound

end Fastpq.Security.TransferDispatch
