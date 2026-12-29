import FastpqIteratorAdmission

/-! Admission of a sealed reveal into the replay index for the covered V1
transfer type. The commitment covers the canonical signed frame. Its
alias covers only the tagged external payload. The signed transaction
still passes the separate signature and authority gate at payment time.

TODO: obtain the pending record from the native pre-block read view,
prove the outer carrier encoding, and refine allocation and IO failures. -/
-- Rust: crates/iroha_core/src/tx.rs::fn validate_sealed_reveal_authentication(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn authenticated_signed_replay_alias(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn try_compute_sealed_transaction_commitment(
namespace Fastpq.Security.LedgerReveal
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open TransactionAuth (Account)
open LedgerHistory (Carrier signed aliasKey)
open DecoderRefinement (writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

def networkSchema : Bytes := [176,53,74,247,110,195,132,19,238,54,137,157,209,65,40,156]
def signedSchema : Bytes := [122,181,255,156,87,46,251,49,109,234,196,120,241,146,9,197]

/-- NetworkId is a fixed 32-byte field. Its header has no compact flag. -/
def networkFrame (k : Hash) : Bytes :=
  [78,82,84,48,0,0] ++ networkSchema ++ [0] ++ writeLE 8 32 ++
    writeLE 8 (Sumeragi.NoritoChecksum.crc64 k.toList).toNat ++ [0] ++ k.toList

def signedFrame (wire : Bytes) := StatementBinding.frame signedSchema (wire.drop 1)

def digest (bs : Bytes) := HashWriter.new PaymentDigest.payment bs

def preimage (network : Hash) (wire : Bytes) (salt : Hash) (deadline : UInt64) :=
  "iroha.sealed_tx.v1".toUTF8.data.toList ++ networkFrame network ++
  (digest (signedFrame wire)).toList ++ salt.toList ++ writeLE 8 deadline.toNat

def compute (network : Hash) (wire : Bytes) (salt : Hash) (deadline : UInt64) :=
  digest (preimage network wire salt deadline)

theorem lengths (network salt : Hash) (wire : Bytes) (deadline : UInt64) :
    (networkFrame network).length = 72 ∧
    (signedFrame wire).length = 40 + (wire.length - 1) ∧
    (preimage network wire salt deadline).length = 162 := by
  have width (n x : Nat) : (writeLE n x).length = n := by
    induction n generalizing x <;> simp [writeLE, *]
  have net : (networkFrame network).length = 72 := by
    simp only [networkFrame,List.length_append,width,Vector.length_toList];rfl
  refine ⟨net,?_,?_⟩
  · simp only [signedFrame,StatementBinding.frame,StatementBinding.header,
      List.length_append,width,List.length_drop];rfl
  · simp only [preimage,List.length_append,net,width,Vector.length_toList];rfl

structure Record where
  network : Hash
  authority : Account
  afterHeight : UInt64
  deadline : UInt64
  commitment : Hash

structure Input where
  outer : Hash
  wire : Bytes
  salt : Hash
  commitment : Hash

/-- Separate a missing record, a normal rejection and a local refusal.
An encoding refusal matters only once all four cheap checks have passed. -/
inductive Encoding where
  | ready | noncanonical | deferred
  deriving DecidableEq

inductive Lookup where
  | missing | found (r : Record) (encoding : Encoding) | deferred

def eligible (height : UInt64) (r : Record) (p : PayloadWire.Fields) :=
  r.afterHeight ≤ height ∧ height ≤ r.deadline ∧ p.network = r.network ∧
    p.authority = r.authority

instance (height r p) : Decidable (eligible height r p) := by unfold eligible; infer_instance

def validate (x : Input) (height : UInt64) (p : PayloadWire.Fields) (read : Lookup) :
    Option Bool :=
  match read with
  | .missing => some false
  | .deferred => none
  | .found r mode =>
    if height < r.afterHeight then some false
    else if r.deadline < height then some false
    else if p.network ≠ r.network then some false
    else if p.authority ≠ r.authority then some false
    else match mode with
      | .deferred => none
      | .noncanonical => some false
      | .ready =>
        let c := compute r.network x.wire x.salt r.deadline
        some (decide (c = r.commitment ∧ c = x.commitment))

theorem result (x : Input) (height : UInt64) (p : PayloadWire.Fields) (r : Record)
    (mode : Encoding) :
    validate x height p (.found r mode) =
      if eligible height r p then
        match mode with
        | .deferred => none
        | .noncanonical => some false
        | .ready =>
          let c := compute r.network x.wire x.salt r.deadline
          some (decide (c = r.commitment ∧ c = x.commitment))
      else some false := by
  by_cases a : height < r.afterHeight
  · simp [validate,a,eligible,UInt64.not_le.mpr a]
  by_cases b : r.deadline < height
  · simp [validate,a,b,eligible,UInt64.not_le.mpr b]
  by_cases n : p.network = r.network
  · by_cases k : p.authority = r.authority
    · simp [validate,a,b,n,k,eligible,UInt64.not_lt.mp a,UInt64.not_lt.mp b]
    · simp [validate,a,b,n,k,eligible]
  · simp [validate,a,b,n,eligible]

theorem accepted (x : Input) (height : UInt64) (p : PayloadWire.Fields) (read : Lookup) :
    validate x height p read = some true ↔
    ∃ r, read = .found r .ready ∧ eligible height r p ∧
      compute r.network x.wire x.salt r.deadline = r.commitment ∧
      r.commitment = x.commitment := by
  cases read with
  | missing | deferred => simp [validate]
  | found r mode =>
    rw [result]
    cases mode <;> simp only [Lookup.found.injEq] <;> split <;> simp_all <;> grind

theorem deferred (x : Input) (height : UInt64) (p : PayloadWire.Fields) (read : Lookup) :
    validate x height p read = none ↔
    read = .deferred ∨ ∃ r, read = .found r .deferred ∧ eligible height r p := by
  cases read with
  | missing | deferred => simp [validate]
  | found r mode =>
    rw [result]
    cases mode <;> split <;> simp_all

def project (x : Input) (height : UInt64) (read : Lookup) : Option Carrier := do
  let e ← SignedWire.decode x.wire
  let p ← PayloadWire.parse e.payload
  let ok ← validate x height p read
  return .reveal x.outer e.payload ok

theorem alias_iff (x : Input) (height : UInt64) (read : Lookup) (k : Hash) :
    (project x height read).bind aliasKey = some k ↔
    ∃ e p r, SignedWire.decode x.wire = some e ∧ PayloadWire.parse e.payload = some p ∧
      read = .found r .ready ∧ eligible height r p ∧
      compute r.network x.wire x.salt r.deadline = r.commitment ∧
      r.commitment = x.commitment ∧ signed e.payload = k := by
  constructor
  · intro ok
    obtain ⟨y,step,hit⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨e,wire,rest⟩ := Option.bind_eq_some_iff.mp step
    obtain ⟨p,payload,tail⟩ := Option.bind_eq_some_iff.mp rest
    obtain ⟨b,valid,eq⟩ := Option.bind_eq_some_iff.mp tail
    cases eq
    cases b
    · cases hit
    · obtain ⟨r,found,ready,matchC,both⟩ := (accepted ..).mp valid
      exact ⟨e,p,r,wire,payload,found,ready,matchC,both,Option.some.inj hit⟩
  · rintro ⟨e,p,r,wire,payload,found,ready,matchC,both,rfl⟩
    have gate := (accepted x height p read).mpr ⟨r,found,ready,matchC,both⟩
    simp only [project,wire,payload,gate,bind,Option.bind_some]
    rfl

/-- Every retained authenticated reveal counts as a previous use, even
when its alias equals its outer identity and staging deduplicates them. -/
theorem excluded {u t d} (bound : IteratorAdmission.Bound u t d)
    {b : LedgerHistory.Block} (prior : b ∈ LedgerHistory.retained t.blocks u.ctx.origin.origin.replacing)
    {x height read y} (stage : project x height read = some y) (mem : y ∈ b.entries)
    (hit : (project x height read).bind aliasKey = some (signed d.tx.payloadBytes)) : False := by
  rw [stage,Option.bind_some] at hit
  apply bound.unused _ prior
  apply (LedgerHistory.staged ..).mpr
  exact ⟨y,mem,.inr hit⟩

end Fastpq.Security.LedgerReveal
