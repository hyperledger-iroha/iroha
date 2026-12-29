import FastpqTransferDispatch

/-! Borrowing a signed instruction on the ordinary Initial route.

Project the caller at the point where the host has selected Initial and
the preceding admission and metering checks allow the loop to run. Places
are relative to one invocation. The admitted owner provides the shared
payload fields. Only the executor is cloned. A state loan records the
callback that may currently use the overlay. Intervening writes and the numerical addresses of
allocations are outside this identity model.

TODO: derive this projection from the compiled caller, including borrow
validity, library calls, unwind cleanup and the executor selection. -/

-- Rust: crates/iroha_core/src/tx.rs::fn execute_signed_transaction_in_overlay(
-- Rust: crates/iroha_core/src/tx.rs::fn validate_transaction_with_runtime_executor(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_transaction_body(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_metered_instructions(
-- Rust: crates/iroha_core/src/executor/executable_source.rs::pub(super) fn original(
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
-- Rust: crates/iroha_core/src/runtime/generic_carriers/admission.rs::pub(crate) fn original_candidate
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn instructions(&self)
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn authority(&self)
-- Rust: crates/iroha_primitives/src/const_vec.rs::impl<T> AsRef<[T]> for ConstVec<T>
namespace Fastpq.Security.DispatchBorrow
open NoritoProof (Bytes)
open TransactionAuth (Instruction Signed)
open AuthenticatedExecution (Evidence)
open TransferDispatch (Call Ref stated)
set_option maxHeartbeats 400000
set_option maxRecDepth 6144

/-- The external transaction borrowed at bb26 is the sole owner behind
the fee input shared by admission (bb46) and runtime validation (bb127). -/
structure FeeInput where
  transaction : Signed

/-- The first two references name the local clone and mutable overlay.
The latter two select subobjects of the original signed transaction. -/
inductive Place where
  | executor
  | overlay (state : Nat)
  | authority
  | item (index : Nat)
  deriving DecidableEq

/-- Enumerating a borrowed slice yields a position and a reference to
that position. A failed read is exhaustion, not a synthesized value. -/
def next (xs : List Instruction) (cursor : Nat) : Option (Nat × Place × Nat) :=
  if cursor < xs.length then some (cursor, .item cursor, cursor + 1) else none

theorem singleton (x : Instruction) :
    next [x] 0 = some (0, .item 0, 1) ∧ next [x] 1 = none := by
  constructor <;> rfl

/-- A matching catalog profile can select only an opaque singleton.
The transfer variant has a different concrete type. Other instruction
encodings and present attachment actions use partial classifiers. -/
abbrev Classifier := Bytes → Option Bool

def carrier (profile : Bool) (opaqueBox : Classifier) (xs : List Instruction) : Option Bool :=
  match profile, xs with
  | true, [.other bytes] => opaqueBox bytes
  | _, _ => some false

def custody (nativeAction : Classifier) (attachments : Option Bytes) : Option Bool :=
  match attachments with
  | none => some false
  | some bytes => nativeAction bytes

theorem ordinary (profile : Bool) (opaqueBox nativeAction : Classifier)
    (a : TransactionAuth.Transfer) :
    carrier profile opaqueBox [.transfer a] = some false ∧
    custody nativeAction none = some false := by
  cases profile <;> constructor <;> rfl

inductive Loan where
  | caller | lifecycle | instruction
  deriving DecidableEq

structure State where
  id : Nat
  loan : Loan

/-- A wrapped lifecycle callback borrows the same state through the
catch-unwind closure. The fast path passes the original reborrow. -/
def State.lend (s : State) (owner borrower : Loan) : Option State := do
  guard (s.loan = owner)
  return {s with loan := borrower}

def reborrow (wrapped : Bool) (s : State) : Option State := do
  if wrapped then
    let saved ← s.lend .caller .lifecycle
    saved.lend .lifecycle .instruction
  else s.lend .caller .instruction

theorem lifecycle (wrapped : Bool) (state : Nat) :
    reborrow wrapped ⟨state,.caller⟩ = some ⟨state,.instruction⟩ := by
  cases wrapped <;> rfl

/-- While the closure holds this loan, enclosing code has no second
mutable borrow to transfer, with or without a lifecycle scope. -/
theorem exclusive (wrapped again : Bool) (state : Nat) :
    (reborrow wrapped ⟨state,.caller⟩).bind (reborrow again) = none := by
  rw [lifecycle]
  cases again <;> rfl

/-- Captures of execute_metered_instructions closure 2. The index is
borrowed from local 82, the item from the signed slice through local 83. -/
structure Captures where
  custody : Bool
  executor : Place
  authority : Place
  item : Place
  index : Nat

structure Frame where
  input : FeeInput
  localExecutor : Option Ref
  state : State
  captures : Captures

/-- Read only the references visible to execute_instruction. The
authority and instruction are projected separately from the same owner.
The state loan is unavailable outside the metered callback. -/
def Frame.load (f : Frame) : Place → Option Ref
  | .executor => f.localExecutor
  | .overlay id =>
    if id = f.state.id ∧ f.state.loan = .instruction then some .transaction else none
  | .authority => some (.authority ⟨TransactionAuth.actorId f.input.transaction.payload.authority⟩)
  | .item i => do
    let .transfer a ← f.input.transaction.payload.instructions[i]? | none
    return .transfer (TransferBridge.decode a.source) ⟨a.destination⟩ a.quantity

/-- The initial executor copied into local 8 is borrowed at bb4. In
the body, bb349 excludes the generic carrier, bb351 takes the optional
custody borrow and metered bb86 builds the closure. Only the empty
custody branch (closure bb4) reaches the ordinary instruction adapter. -/
def prepareWith (opaqueBox nativeAction : Classifier) (raw : Bytes) (state : Nat)
    (wrapped profile : Bool) : Option Frame := do
  let input := FeeInput.mk (← PaymentInput.extract raw)
  let localExecutor := some Ref.initial
  let tx := input.transaction
  let xs := tx.payload.instructions
  let generic ← carrier profile opaqueBox xs
  let held ← custody nativeAction tx.payload.attachments
  guard (!generic)
  let (index, item, cursor) ← next xs 0
  guard ((next xs cursor).isNone)
  let closure : Captures := ⟨held, .executor, .authority, item, index⟩
  let loan ← reborrow wrapped ⟨state,.caller⟩
  guard (!closure.custody)
  return ⟨input, localExecutor, loan, closure⟩

/-- Undefined classifiers stop this projection if invoked. The selected
transaction takes neither branch, for any classifier implementations. -/
def prepare := prepareWith (fun _ => none) (fun _ => none)

def active (tx : Signed) (state : Nat) : Frame :=
  ⟨⟨tx⟩, some .initial, ⟨state,.instruction⟩, ⟨false,.executor,.authority,.item 0,0⟩⟩

variable {raw : Bytes} {d : Evidence}

theorem prepared (opaqueBox nativeAction : Classifier)
    (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (state : Nat) (wrapped profile : Bool) :
    prepareWith opaqueBox nativeAction raw state wrapped profile = some (active d.tx state) := by
  obtain ⟨x,payload,_⟩ := TransferDispatch.shape signed
  have empty : d.tx.payload.attachments = none := by rw [payload]; rfl
  obtain ⟨generic,held⟩ := ordinary profile opaqueBox nativeAction d.action
  obtain ⟨first,last⟩ := singleton (.transfer d.action)
  simp [prepareWith, signed, single, empty, generic, held, lifecycle, guard, first, last, active]

theorem frame (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (state : Nat) (wrapped profile : Bool) :
    prepare raw state wrapped profile = some (active d.tx state) :=
  prepared _ _ signed single state wrapped profile

theorem loads (single : d.tx.payload.instructions = [.transfer d.action]) (state : Nat) :
    let r := (active d.tx state).load
    r .executor = some .initial ∧ r (.overlay state) = some .transaction ∧
    r .authority = some (.authority (stated d).actor) ∧
    r (.item 0) = some (.transfer (stated d).source (stated d).receiver (stated d).quantity) := by
  refine ⟨rfl, ?_, rfl, ?_⟩
  · simp [Frame.load, active]
  · simp only [Frame.load, active, single]
    rfl

/-- The load function on this frame recognizes exactly one place for
each reference. The item is identified by its signed slot, independently
of whether two instruction values could compare equal. -/
theorem origins (single : d.tx.payload.instructions = [.transfer d.action])
    (state : Nat) (p : Place) :
    let r := (active d.tx state).load
    (r p = some .initial ↔ p = .executor) ∧
    (r p = some .transaction ↔ p = .overlay state) ∧
    (r p = some (.authority (stated d).actor) ↔ p = .authority) ∧
    (r p = some (.transfer (stated d).source (stated d).receiver (stated d).quantity) ↔
      p = .item 0) := by
  obtain ⟨e,w,a,i⟩ := loads single state
  cases p with
  | executor => simp [e]
  | overlay k =>
    by_cases h : k = state
    · subst k; simp [w]
    · simp [Frame.load, active, h]
  | authority => simp [a]
  | item k =>
    cases k with
    | zero => simp [i]
    | succ k => simp [Frame.load, active, single]

/-- Reconstruct the four arguments from the closure captures and the
state supplied by the lifecycle callback. -/
def Frame.call (f : Frame) : Option Call := do
  let .initial ← f.load f.captures.executor | none
  let .transaction ← f.load (.overlay f.state.id) | none
  let .authority a ← f.load f.captures.authority | none
  let .transfer s t q ← f.load f.captures.item | none
  return ⟨a,s,t,q⟩

theorem call_eq (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (state : Nat) (wrapped profile : Bool) :
    (prepare raw state wrapped profile).bind Frame.call = some (stated d) := by
  rw [frame signed single, Option.bind_some]
  obtain ⟨e,w,a,i⟩ := loads single state
  simp only [Frame.call, show (active d.tx state).captures =
    ⟨false,.executor,.authority,.item 0,0⟩ from rfl,
    show (active d.tx state).state.id = state from rfl, e,w,a,i]
  rfl

/-- Erase the state identity and callback branch when only the call
matters. The preceding theorem covers every choice of those inputs. -/
def read (raw : Bytes) : Option Call := (prepare raw 0 false false).bind Frame.call

theorem borrowed (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action]) :
    read raw = some (stated d) :=
  call_eq signed single 0 false false

variable {β : Type}

def invoke (raw : Bytes) (k : Call → Option β) := (read raw).bind k

theorem invoke_eq (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action]) (k : Call → Option β) :
    invoke raw k = k (stated d) := by
  rw [invoke, borrowed signed single, Option.bind_some]

/-- The return payload may itself be a refusal. Unwinding transfers
control to the cleanup block instead of the normal drop. -/
inductive Exit (β : Type) where
  | returned (value : β)
  | unwind

def release (f : Frame) : Frame :=
  {f with localExecutor := none, state := {f.state with loan := .caller}}

def finish (f : Frame) (exit : Exit β) : Nat × Frame × Exit β :=
  match exit with
  | .returned value => (6, release f, .returned value)
  | .unwind => (8, release f, .unwind)

/-- At either drop of local 8, end the callback loan and invalidate the
clone. The signed owner outlives both. The result models the drop step
on the two MIR edges, without a second panic in a destructor. -/
theorem released (f : Frame) (exit : Exit β) :
    let (block, after, outcome) := finish f exit
    (block = 6 ∨ block = 8) ∧ outcome = exit ∧
      after.load .executor = none ∧ (∀ id, after.load (.overlay id) = none) ∧
      after.state.id = f.state.id ∧ after.state.loan = .caller ∧
      after.input = f.input ∧ after.call = none := by
  cases exit <;> simp [finish, release, Frame.call, Frame.load]
  all_goals intro a _; cases a <;> rfl

/-- Track the lifetime through the whole callback. Its exit includes the
outer validation code up to the selected normal or cleanup drop edge. -/
def run (raw : Bytes) (state : Nat) (wrapped profile : Bool) (k : Frame → Call → Exit β) :
    Option (Nat × Frame × Exit β) := do
  let f ← prepare raw state wrapped profile
  let x ← f.call
  return finish f (k f x)

theorem completed (signed : PaymentInput.extract raw = some d.tx)
    (single : d.tx.payload.instructions = [.transfer d.action])
    (state : Nat) (wrapped profile : Bool) (k : Frame → Call → Exit β) :
    ∃ block after, run raw state wrapped profile k =
        some (block, after, k (active d.tx state) (stated d)) ∧
      (block = 6 ∨ block = 8) ∧ after.load .executor = none ∧
      (∀ id, after.load (.overlay id) = none) ∧ after.state.id = state ∧
      after.state.loan = .caller ∧ after.input.transaction = d.tx ∧ after.call = none := by
  have preparedFrame := frame signed single state wrapped profile
  have called := call_eq signed single state wrapped profile
  rw [preparedFrame, Option.bind_some] at called
  let f := active d.tx state
  let exit := k f (stated d)
  obtain ⟨block, after, outcome, result⟩ :
      ∃ b t e, finish f exit = (b,t,e) := ⟨_,_,_,rfl⟩
  have post := released f exit
  rw [result] at post
  obtain ⟨edge,same,dead,done,id,loan,input,closed⟩ := post
  refine ⟨block,after,?_,edge,dead,done,id,loan,congrArg FeeInput.transaction input,closed⟩
  rw [same] at result
  simp only [run, preparedFrame, Bind.bind, Option.bind, called]
  exact congrArg some result

#print axioms singleton
#print axioms ordinary
#print axioms exclusive
#print axioms prepared
#print axioms origins
#print axioms completed
#print axioms lifecycle
#print axioms frame
#print axioms loads
#print axioms call_eq
#print axioms borrowed
#print axioms invoke_eq
#print axioms released

end Fastpq.Security.DispatchBorrow
