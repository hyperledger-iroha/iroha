import FastpqDispatchValidation
import FastpqDispatchFreeze
import FastpqDispatchOrder

/-! Specialize the successor Network executor to one authenticated
External slot. At that slot the validator reads the submitted bytes.
It gets the receipt by signed ordinal and the clock from the same
block as the AIR statement. Worker completion order, the reveal sort,
two-pass windowing and the option take determine the actual borrow.

TODO: derive the physical policy, carrier, other slots, successful
allocation, codec and scheduling observations from the running host.
The result concerns the admitted reference before quarantine and
business execution. -/

-- Rust: crates/iroha_core/src/state/output_network.rs::fn freeze_network_sources(
-- Rust: crates/iroha_core/src/state/output_network.rs::pub(super) fn execute_network_source(
-- Rust: crates/iroha_core/src/tx.rs::fn validate_entrypoint_with_signature_check(
namespace Fastpq.Security.DispatchAdmission
open DispatchReceipt (Refusal)
open DispatchValidation (Mode Decision Approved check policy passed)
open DispatchFreeze (Context Check receipt freeze verdict pending)
open DispatchNetwork (Borrow attempt consume)
open DispatchOrder (Config orderFor schedule isReveal reveals execute)
open BlockReader (Block Slot ordinal)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192
noncomputable section

def classify : Decision → Check
  | .reused | .verified => .accepted
  | .deferred => .deferred
  | .rejected => .rejected

theorem accepted (v : Decision) : classify v = .accepted ↔ passed v = true := by
  cases v <;> simp [classify,passed]

/-- Bare Network input has no prepared metadata. In the selected row
the only source of the envelope and payload is the original slot. -/
def validate (c : PaymentInput.Context) (d : Evidence) (mode : Mode) (s : Slot)
    (ticket : Option Hash) : Check :=
  match s.input with
  | .external _ raw =>
    match SignedWire.decode raw, PaymentInput.extract raw with
    | some e, some tx =>
      classify (check (policy c raw d) tx d.block.source.network e mode ticket)
    | _, _ => .rejected
  | _ => .rejected

def creation (s : Slot) : UInt64 :=
  match s.input with
  | .external _ raw => ((PaymentInput.extract raw).map (·.payload.createdMs)).getD 0
  | _ => 0

/-- The surrounding runner supplies the other inputs' observations.
The selected validator and its timestamp do not consult those results. -/
def context (base : Context) (c : PaymentInput.Context) (d : Evidence) (mode : Mode) : Context :=
  { base with
    now := (BlockReader.specialize c.origin).funded.fees.timeMs
    created := fun i s => if i = d.origin.leaf.entryIndex.toNat then creation s else base.created i s
    validate := fun i s t => if i = d.origin.leaf.entryIndex.toNat then validate c d mode s t
      else base.validate i s t }

variable {c : PaymentInput.Context} {d : Evidence} {raw : Bytes} {x : Borrow}
  {b : Block} {base : Context} {mode : Mode} {workers : List Nat} {rows : List DispatchFreeze.Row}

def position (d : Evidence) := d.origin.leaf.entryIndex.toNat
def slot (x : Borrow) (raw : Bytes) : Slot := ⟨.external x.ptr raw,x.lane,x.space⟩
def ticketAt (base : Context) (b : Block) (d : Evidence) :=
  base.receipts[ordinal b (position d)]?

def result (base : Context) (b : Block) (c : PaymentInput.Context) (d : Evidence)
    (mode : Mode) (raw : Bytes) (x : Borrow) :=
  check (policy c raw d) d.tx d.block.source.network x.envelope mode (ticketAt base b d)

theorem atSlot (base : Context) (b : Block) (c : PaymentInput.Context) (mode : Mode)
    (signed : PaymentInput.extract raw = some d.tx)
    (wire : SignedWire.decode raw = some x.envelope) :
    let ctx := context base c d mode
    let i := position d
    let s := slot x raw
    receipt ctx b i s = ticketAt base b d ∧
    ctx.created i s = d.tx.payload.createdMs ∧
    ctx.validate i s (receipt ctx b i s) = classify (result base b c d mode raw x) := by
  refine ⟨rfl,?_,?_⟩
  · change (if position d = position d then creation (slot x raw) else _) = _
    simp [creation,slot,signed]
  · change (if position d = position d then validate c d mode (slot x raw) (ticketAt base b d)
        else _) = _
    simp only [↓reduceIte,validate,slot,wire,signed,result]

def admissible (base : Context) (b : Block) (d : Evidence) (raw : Bytes) (mode : Mode) (x : Borrow) :=
  DispatchValidation.ready mode raw (ticketAt base b d) ∧
    (base.physical (position d) = true → base.fraud (position d) (slot x raw) = .accepted)

/-- The original decision is recovered even for mismatched, absent or
unencodable receipts. A local refusal cannot publish a completed vector. -/
theorem gate (ready : Approved c raw d x.envelope)
    (signed : PaymentInput.extract raw = some d.tx)
    (wire : SignedWire.decode raw = some x.envelope)
    (found : b.slots[position d]? = some (slot x raw))
    (ok : freeze (context base c d mode) b workers = .ok rows) :
    (verdict rows (position d) = true ↔ admissible base b d raw mode x) ∧
    result base b c d mode raw x ≠ .deferred := by
  obtain ⟨_,created,checked⟩ := atSlot base b c mode signed wire
  have early : (context base c d mode).created (position d) (slot x raw) <
      (context base c d mode).now := by rw [created]; exact ready.2.2.1
  obtain ⟨row,_,done⟩ := DispatchFreeze.finished ok found
  rw [checked] at done
  constructor
  · rw [DispatchFreeze.accepted ok found,checked,accepted]
    have call : passed (result base b c d mode raw x) = true ↔
        DispatchValidation.ready mode raw (ticketAt base b d) :=
      (ready.2.2.2.2 mode (ticketAt base b d)).1
    rw [call]
    exact and_congr_right fun _ => ⟨fun h => (h rfl).2,fun h _ => ⟨early,h⟩⟩
  · intro refusal
    rw [refusal] at done
    contradiction

/-- Report exactly the traversal that refused. A matching ticket
bypasses the payload traversal even if its budget would be exhausted. -/
def refused (mode : Mode) (raw : Bytes) (ticket : Option Hash) (err : Refusal) :=
  (∃ h, ticket = some h ∧ DispatchReceipt.fits mode.receipt raw = false ∧
    mode.receipt.stream = .error err) ∨
  (DispatchValidation.readable mode raw ticket ∧ ticket ≠ some (DispatchReceipt.key raw) ∧
    mode.payload = .error err)

theorem localAbort (ready : Approved c raw d x.envelope)
    (signed : PaymentInput.extract raw = some d.tx)
    (wire : SignedWire.decode raw = some x.envelope)
    (found : b.slots[position d]? = some (slot x raw))
    (failure : refused mode raw (ticketAt base b d) .local) :
    ∃ err, freeze (context base c d mode) b workers = .error err := by
  cases ok : freeze (context base c d mode) b workers with
  | error err => exact ⟨err,rfl⟩
  | ok rows =>
    have no := (gate ready signed wire found ok).2
    have facts := ready.2.2.2.2 mode (ticketAt base b d)
    apply False.elim
    apply no
    rcases failure with ⟨h,ticket,miss,err⟩ | ⟨can,miss,err⟩
    · exact facts.2.2.2 h .local ticket miss err
    · exact facts.2.2.1 .local can miss err

def visits (cfg : Config) (b : Block) (sorted : List Nat) :=
  schedule cfg (orderFor b.slots.length (isReveal b) sorted)

/-- The prefix comes from the actual window scheduler and includes
unsigned inputs. Consuming the slot twice cannot produce another borrow. -/
def Reached (b : Block) (x : Borrow) (index : UInt32) (rows : List DispatchFreeze.Row) (run : List Nat) :=
  let i := index.toNat
  let before := consume (pending rows) (run.take i)
  run = run.take i ++ i :: run.drop (i+1) ∧ i ∉ run.take i ∧ i ∉ run.drop (i+1) ∧
  attempt b before index = some x ∧ attempt b (DispatchNetwork.take before i) index = none ∧
  (∀ {σ ε : Type} (step : σ → Nat → Except ε σ) (s t : σ),
    execute step s run = .done t →
    ∃ a z, execute step s (run.take i) = .done a ∧ step a i = .ok z ∧
      execute step z (run.drop (i+1)) = .done t)

theorem reached {index : UInt32} {sorted : List Nat} (cfg : Config)
    (ok : freeze (context base c d mode) b workers = .ok rows)
    (perm : sorted.Perm (reveals b))
    (found : b.slots[index.toNat]? = some (slot x raw))
    (yes : verdict rows index.toNat = true)
    (available : ∀ v earlier, v index.toNat = true → index.toNat ∉ earlier →
      attempt b (consume (DispatchNetwork.freeze b v) earlier) index = some x) :
    Reached b x index rows (visits cfg b sorted) := by
  obtain ⟨split,first,last,call,_⟩ := DispatchOrder.external cfg perm found yes available
  rw [← (DispatchFreeze.projected ok).2] at call
  refine ⟨split,first,last,call,DispatchNetwork.once ..,?_⟩
  intro σ ε step s t done
  unfold visits at done
  rw [split,DispatchOrder.done_append] at done
  obtain ⟨before,pre,next⟩ := done
  obtain ⟨after,mid,tail⟩ := DispatchOrder.done_cons.mp next
  exact ⟨before,after,pre,mid,tail⟩

/-- A completed freeze rules out the local-error branch. The remaining
codec condition concerns malformed serialization alone. -/
theorem enabled (approved : Approved c raw d x.envelope)
    (signed : PaymentInput.extract raw = some d.tx)
    (wire : SignedWire.decode raw = some x.envelope)
    (found : b.slots[position d]? = some (slot x raw))
    (ok : freeze (context base c d mode) b workers = .ok rows)
    (valid : ¬ refused mode raw (ticketAt base b d) .invalid) :
    DispatchValidation.ready mode raw (ticketAt base b d) := by
  have clear : ∀ err, ¬ refused mode raw (ticketAt base b d) err := by
    intro err fail
    cases err with
    | invalid => exact valid fail
    | «local» =>
      obtain ⟨_,no⟩ := localAbort (workers := workers) approved signed wire found fail
      rw [ok] at no
      contradiction
  have can : DispatchValidation.readable mode raw (ticketAt base b d) := by
    cases tk : ticketAt base b d with
    | none => exact .inl rfl
    | some hash =>
      cases fit : DispatchReceipt.fits mode.receipt raw with
      | true => exact .inr (.inl fit)
      | false =>
        cases status : mode.receipt.stream with
        | ok u => cases u; exact .inr (.inr status)
        | error err => exact False.elim (clear err (.inl ⟨hash,tk,fit,status⟩))
  refine ⟨can,?_⟩
  by_cases hit : ticketAt base b d = some (DispatchReceipt.key raw)
  · exact .inl hit
  · cases status : mode.payload with
    | ok u => cases u; exact .inr rfl
    | error err => exact False.elim (clear err (.inr ⟨can,hit,status⟩))

/-- At the original source position only an admitted, unconsumed
reference can be returned. This also identifies the exact negative
cases for an arbitrary earlier sequence. -/
theorem available (approved : Approved c raw d x.envelope)
    (signed : PaymentInput.extract raw = some d.tx)
    (wire : SignedWire.decode raw = some x.envelope)
    (found : b.slots[position d]? = some (slot x raw))
    (idx : x.index = d.origin.leaf.entryIndex.toUInt64) (same : x.wire = raw)
    (ok : freeze (context base c d mode) b workers = .ok rows)
    (prior : List Nat) :
    attempt b (consume (pending rows) prior) d.origin.leaf.entryIndex = some x ↔
      admissible base b d raw mode x ∧ position d ∉ prior := by
  have replace : x = ⟨x.ptr,raw,x.envelope,x.lane,x.space,d.origin.leaf.entryIndex.toUInt64⟩ := by
    cases x
    simp only [Borrow.mk.injEq] at *
    exact ⟨trivial,same,trivial,trivial,trivial,idx⟩
  rw [← (gate approved signed wire found ok).1]
  have iff := DispatchFreeze.entered (index := d.origin.leaf.entryIndex)
    (earlier := prior) ok found wire
  rw [← replace] at iff
  exact iff

def Selected (c : PaymentInput.Context) (d : Evidence) (raw : Bytes) (b : Block) (x : Borrow) :=
  Approved c raw d x.envelope ∧
  ∀ (base : Context) (mode : Mode) (workers : List Nat),
    let ctx := context base c d mode
    let i := position d
    (refused mode raw (ticketAt base b d) .local →
      ∃ failure, freeze ctx b workers = .error failure) ∧
    ∀ rows, freeze ctx b workers = .ok rows →
      rows.length = b.slots.length ∧
      (∀ other, workers.Perm other → freeze ctx b other = .ok rows) ∧
      (∀ prior, attempt b (consume (pending rows) prior) d.origin.leaf.entryIndex = some x ↔
          admissible base b d raw mode x ∧ i ∉ prior) ∧
      (∀ sorted, sorted.Perm (reveals b) → ∀ cfg,
        ¬ refused mode raw (ticketAt base b d) .invalid →
        (base.physical i = true → base.fraud i (slot x raw) = .accepted) →
        Reached b x d.origin.leaf.entryIndex rows (visits cfg b sorted))

theorem selected {r src}
    (admission : BlockReader.admitted c.origin c.text raw d c.request src)
    (charged : ChargedPayment.Authenticated r c raw d)
    (signed : PaymentInput.extract raw = some d.tx)
    (wire : SignedWire.decode raw = some x.envelope)
    (found : b.slots[position d]? = some (slot x raw))
    (idx : x.index = d.origin.leaf.entryIndex.toUInt64) (same : x.wire = raw)
    (usable : ∀ v earlier, v (position d) = true → position d ∉ earlier →
      attempt b (consume (DispatchNetwork.freeze b v) earlier) d.origin.leaf.entryIndex = some x) :
    Selected c d raw b x := by
  have good := DispatchValidation.approved admission charged wire
  refine ⟨good,?_⟩
  intro base mode workers ctx i
  refine ⟨localAbort good signed wire found,?_⟩
  intro rows ok
  refine ⟨(DispatchFreeze.projected ok).1,?_,available good signed wire found idx same ok,?_⟩
  · intro other perm
    rw [← DispatchFreeze.permuted perm]
    exact ok
  · intro sorted perm cfg normal fraud
    have active := enabled good signed wire found ok normal
    have yes := (gate good signed wire found ok).1.mpr ⟨active,fraud⟩
    exact reached cfg ok perm found yes usable

#print axioms enabled
#print axioms available
#print axioms selected
#print axioms accepted
#print axioms atSlot
#print axioms gate
#print axioms localAbort
#print axioms reached
end
end Fastpq.Security.DispatchAdmission
