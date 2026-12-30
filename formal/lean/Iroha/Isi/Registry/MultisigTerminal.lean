import Iroha.Isi.Registry.MetadataCommon

/-!
The native multisig terminal tables. Keys and bytes denote canonical encodings. The proposal
namespace is finite and traversed in storage order. Malformed keys and undecodable rows are
representable. Equality of preexisting evidence uses encoded bytes, including when those bytes
cannot be decoded. Terminal records are never overwritten by different bytes. An occurrence that
the Taira checkpoint reserved can be neither read nor stored.
-/

namespace Iroha.Isi.Registry.Multisig
open Metadata (put checks checks_ok checks_within)

abbrev Bytes := List UInt8

structure Proposal where
  network : Nat
  account : AccountId
  nonce : Nat
  id : Nat
  bodyHash : Nat
  ttl : Option UInt64
  body : List Bytes
  proposed : UInt64
  expires : UInt64
  approvals : List AccountId
  deriving Inhabited, DecidableEq

inductive Status where
  | expired | canceled | finalized
  deriving DecidableEq

structure Terminal where
  p : Proposal
  status : Status
  time : UInt64

/-- The optional results are exactly the fallible binary/hash operations in the handler. -/
structure Codec where
  accountHash : AccountId → Nat
  idText : Nat → String
  deriveId : Nat → AccountId → Nat → Nat
  decode : Bytes → Option Proposal
  bodyHash : List Bytes → Option Nat
  terminal : Terminal → Option Bytes
  execution : Terminal → AccountId → UInt64 → Nat → Option Bytes

abbrev LiveKey := Nat × String
abbrev TerminalKey := Nat × String
abbrev ExecutionKey := Nat × Nat × String

def liveKey (c : Codec) (a : AccountId) (i : Nat) : LiveKey := (c.accountHash a, c.idText i)

structure State where
  height : UInt64
  now : UInt64
  network : Nat
  callHash : Option Nat
  /-- In storage iteration order; the pair is the account-prefix hash and the remaining suffix. -/
  live : List (LiveKey × Bytes)
  terminals : TerminalKey → Option Bytes
  executions : ExecutionKey → Option Bytes
  consents : (AccountId × Nat) → Option Bytes
  /-- Occupied `multisig/reservation/{id}` rows, by occurrence spelling. No instruction writes them. -/
  reserved : String → Bool
  services : Option (List (String × Nat))
  consentClosure : Nat

/-- `reservations::ensure_unused`. The row is not decoded: even a malformed one refuses. -/
def unreserved (c : Codec) (s : State) (i : Nat) : Bool := !s.reserved (c.idText i)

def consentEnabled (s : State) : Bool :=
  (s.services.bind (fun entries => entries.lookup "deferred_consent")) == some s.consentClosure

/-- The checked u64 addition is exact only when its mathematical sum equals the u64 deadline. -/
def deadlineOK (p : Proposal) : Bool :=
  p.proposed ≤ p.expires && p.ttl.all (fun ttl => p.proposed.toNat + ttl.toNat == p.expires.toNat)

def rowGuards (c : Codec) (kv : LiveKey × Bytes) : Metadata.Guards :=
  let row := c.decode kv.2
  let p := row.getD default
  [(row.isSome, .malformed), ((c.bodyHash p.body).isSome, .malformed),
   (c.bodyHash p.body == some p.bodyHash, .verification), (deadlineOK p, .policy),
   (p.id == c.deriveId p.network p.account p.nonce, .verification),
   (kv.1 == liveKey c p.account p.id, .verification)]

def terminalKey (c : Codec) (t : Terminal) : TerminalKey := liveKey c t.p.account t.p.id

def executionKey (c : Codec) (h : Nat) (a : AccountId) (t : Terminal) : ExecutionKey :=
  (h, c.accountHash a, c.idText t.p.id)

/-- Refuse a reserved occurrence, then check the execution receipt and the terminal evidence. Absent
call hashes skip only the receipt. The ID and hash carried by the terminal constructor are taken from the row. -/
def storeGuards (c : Codec) (a : AccountId) (t : Terminal) (s : State) : Metadata.Guards :=
  let p := t.p
  let evidence := c.terminal t
  let receiptGuards := match s.callHash with
    | none => []
    | some h =>
      let receipt := c.execution t a s.height h
      [(receipt.isSome, Err.malformed),
       ((s.executions (executionKey c h a t)).all (fun old => receipt == some old), .policy)]
  [(unreserved c s p.id, .verification)] ++ receiptGuards ++
    [((c.bodyHash p.body).isSome, .malformed),
     (p.id == c.deriveId p.network p.account p.nonce, .verification),
     (c.bodyHash p.body == some p.bodyHash, .verification), (deadlineOK p, .policy),
     (evidence.isSome, .malformed),
     ((s.terminals (terminalKey c t)).all (fun old => evidence == some old), .policy)]

/-- Write only to an absent slot. Existing bytes survive even if the supplied world is malformed. -/
def fill [DecidableEq α] (f : α → Option Bytes) (k : α) (v : Option Bytes) : α → Option Bytes :=
  if (f k).isSome then f else put f k v

theorem fill_preserves [DecidableEq α] {f : α → Option Bytes} {k j : α} {v b}
    (h : f j = some b) : fill f k v j = some b := by
  by_cases hj : j = k
  · subst j; simp [fill, h]
  · unfold fill; split <;> simp [put, hj, h]

def finish (c : Codec) (a : AccountId) (t : Terminal) (s : State) : State :=
  let k := terminalKey c t
  {s with
    terminals := fill s.terminals k (c.terminal t)
    executions := match s.callHash with
      | none => s.executions
      | some h => fill s.executions (executionKey c h a t) (c.execution t a s.height h)
    consents := if consentEnabled s then put s.consents (t.p.account,t.p.id) none else s.consents
    live := s.live.filter (fun kv => kv.1 != k)}

def terminalFor (s : State) (p : Proposal) : Terminal :=
  ⟨p, if s.now ≥ p.expires then .expired else .canceled, s.now⟩

/-- The scan completes before writes. The second pass orders decoded rows by their occurrence ID. -/
def candidates (c : Codec) (a : AccountId) (s : State) :=
  s.live.filter (fun kv => kv.1.1 == c.accountHash a)

def proposals (c : Codec) (a : AccountId) (s : State) : List Proposal :=
  ((candidates c a s).filterMap (fun kv => c.decode kv.2)).mergeSort (fun x y => x.id ≤ y.id)

def batch (c : Codec) (a : AccountId) : List Proposal → Prog State Unit
  | [] => pure ()
  | p :: ps => do
    let w ← view
    let t := terminalFor w.fam p
    checks (storeGuards c a t w.fam)
    setFam (finish c a t w.fam)
    batch c a ps

def BatchOK (c : Codec) (a : AccountId) : List Proposal → State → Prop
  | [], _ => True
  | p :: ps, s =>
    let t := terminalFor s p
    (∀ g ∈ storeGuards c a t s, g.1 = true) ∧ BatchOK c a ps (finish c a t s)

def batchAfter (c : Codec) (a : AccountId) (ps : List Proposal) (s : State) : State :=
  ps.foldl (fun acc p => finish c a (terminalFor acc p) acc) s

theorem batch_ok (c : Codec) (a : AccountId) (ps : List Proposal) (w w' : World State) {u : Unit} :
    (batch c a ps).run w = .ok (u,w') ↔ BatchOK c a ps w.fam ∧ w' = {w with fam := batchAfter c a ps w.fam} := by
  cases u
  induction ps generalizing w with
  | nil => isi_ok [batch, BatchOK, batchAfter, List.foldl]
  | cons p ps ih => isi_ok [batch, BatchOK, batchAfter, List.foldl, checks_ok, ih]

theorem batch_within (c : Codec) (a : AccountId) (ps : List Proposal) :
    (batch c a ps).Within Effects.tables := by
  induction ps with
  | nil => exact Prog.Within.pure _
  | cons p ps ih => unfold batch; effects [checks_within, ih]

def invalidate (c : Codec) (signer account : AccountId) : Prog State Unit := do
  let w ← view
  require (w.ledger.account account) .notFound
  require (signer == account) .unauthorized
  checks ((candidates c account w.fam).flatMap (rowGuards c))
  batch c account (proposals c account w.fam)

theorem invalidate_ok (c : Codec) (signer account : AccountId) (w w' : World State) :
    (invalidate c signer account).run w = .ok ((), w') ↔
      w.ledger.account account = true ∧ signer = account ∧
      (∀ g ∈ (candidates c account w.fam).flatMap (rowGuards c), g.1 = true) ∧
      BatchOK c account (proposals c account w.fam) w.fam ∧
      w' = {w with fam := batchAfter c account (proposals c account w.fam) w.fam} := by
  isi_ok [invalidate, checks_ok, batch_ok]

theorem invalidate_within (c : Codec) (signer account : AccountId) :
    (invalidate c signer account).Within Effects.tables := by
  unfold invalidate
  effects [checks_within, batch_within]

theorem invalidate_authority {c signer account w w'} (h : (invalidate c signer account).run w = .ok ((),w')) :
    signer = account := ((invalidate_ok ..).1 h).2.1

theorem immutableBatch (c : Codec) (a : AccountId) (ps : List Proposal) (s : State) (k : TerminalKey)
    (b : Bytes) (h : s.terminals k = some b) : (batchAfter c a ps s).terminals k = some b := by
  induction ps generalizing s with
  | nil => exact h
  | cons p ps ih => exact ih _ (fill_preserves h)

theorem invalidate_immutable {c signer account w w'} (h : (invalidate c signer account).run w = .ok ((), w'))
    {k b} (old : w.fam.terminals k = some b) : w'.fam.terminals k = some b := by
  obtain ⟨_, _, _, _, rfl⟩ := (invalidate_ok ..).1 h
  exact immutableBatch _ _ _ _ _ _ old

/-- Every retired occurrence was free of a checkpoint reservation. -/
theorem invalidate_unreserved {c signer account w w'}
    (h : (invalidate c signer account).run w = .ok ((), w')) :
    ∀ p ∈ proposals c account w.fam, unreserved c w.fam p.id = true := by
  obtain ⟨_, _, _, hb, _⟩ := (invalidate_ok ..).1 h
  generalize proposals c account w.fam = ps at hb
  have key : ∀ (ps : List Proposal) (s : State), BatchOK c account ps s →
      ∀ p ∈ ps, unreserved c s p.id = true := by
    intro ps
    induction ps with
    | nil => intro s _ p hp; cases hp
    | cons q qs ih =>
      intro s ⟨hg, rest⟩ p hp
      rcases List.mem_cons.1 hp with rfl | hp
      · exact hg (unreserved c s p.id, .verification) (by simp [storeGuards, terminalFor])
      · exact ih _ rest p hp
  exact key ps w.fam hb

inductive Step : World State → World State → Prop where
  | invalidate {c a target w w'} : (invalidate c a target).run w = .ok ((), w') → Step w w'

theorem reachable_immutable {w w' : World State} (h : Metadata.Reach Step w w') {k b}
    (old : w.fam.terminals k = some b) : w'.fam.terminals k = some b := by
  induction h with
  | refl => exact old
  | next _ step ih => cases step with | invalidate h => exact invalidate_immutable h ih

isi "iroha.custom" / "InvalidateOutstanding" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn execute_invalidate_outstanding(",
    "crates/iroha_core/src/runtime/ironwood/admission.rs::pub(crate) fn multisig_instruction(",
    "crates/iroha_core/src/runtime/ironwood/admission.rs::pub(crate) fn multisig_for_selection(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub fn execute_multisig_instruction(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn canceler_is_authorized(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn resolve_signatory_account(",
    "crates/iroha_core/src/state.rs::fn account<'a>(&'a self, id:",
    "crates/iroha_data_model/src/account.rs::pub fn subject_id(&self)",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn invalidate_outstanding_proposals(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn decode_proposal_state_at_key(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn proposal_state_value(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_proposal_state_prefix(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_proposal_state_key(",
    "crates/iroha_core/src/smartcontracts/isi/multisig/reservations.rs::pub(super) fn ensure_unused(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn store_multisig_proposal_terminal_execution_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub fn multisig_proposal_terminal_execution_state_key(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn store_multisig_proposal_terminal_state(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn multisig_proposal_terminal_state_key(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn validate_terminal_occurrence(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::fn prune_down(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn remove(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn enabled(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled("]
  model := invalidate
  characterization := [invalidate_ok]
  effects := [invalidate_within]
  authority := [invalidate_authority]
  invariant := [invalidate_immutable, invalidate_unreserved]

end Iroha.Isi.Registry.Multisig
