import Fastpq.Security.FundedPayment

/-! Block authentication of a funded external transfer. The block reader
supplies the ordered projections of the gated inputs, the committed hash
journal, the two parts of the published membership index and the account
tables from the execution overlay. They are independent of the AIR witness.

Static validation uses the candidate header's time and the committed
parameters. Execution reads its own live policy and per-authority sequence.
A replacement at the tip can reuse a key at that height, but no earlier
committed carrier or signed execution identity. -/

-- Rust: crates/iroha_core/src/block.rs::fn validate_static_state_dependent<'policy, 'block>(
-- Rust: crates/iroha_core/src/block.rs::fn committed_transaction_heights<'b>(
-- Rust: crates/iroha_core/src/block.rs::fn validate_static_with_snapshot(
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn membership_at_cut<Q>(
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::impl TransactionsReadOnly for TransactionsView<'_> {
-- Rust: crates/iroha_core/src/tx.rs::fn from_entrypoint_hash(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn validate_with_now_and_signature_check(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn ensure_admission_limits(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn validate_stateful_admission(
-- Rust: crates/iroha_core/src/tx.rs::fn execute_signed_transaction_in_overlay(
-- Rust: crates/iroha_core/src/smartcontracts/code.rs::pub(crate) fn historical_contract_for_subject(
-- Rust: crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn multisig_account_state_key(
-- Rust: crates/iroha_core/src/smartcontracts/isi/multisig.rs::const MULTISIG_ACCOUNT_STATE:
-- Rust: crates/iroha_data_model/src/id.rs::pub const fn from_genesis_hash(
-- Rust: crates/iroha_data_model/src/block/header.rs::pub const fn is_genesis(
-- Rust: crates/iroha_data_model/src/block/header.rs::pub const fn creation_time(
-- Rust: crates/iroha_crypto/src/hash.rs::fn fmt_hex(
-- Rust: crates/iroha_crypto/src/hash.rs::pub fn try_new(value: &T)

namespace Fastpq.Security.PaymentOrigin
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open TransactionAuth (Account Environment Payload Signed hash external sequence)
open AuthenticatedExecution (Evidence)
open TransferAdmission (Request)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 1800000
set_option maxRecDepth 8192

/-- Tip ownership takes precedence over the underlying historical index.
The latter may already contain entries published after this read's cut. -/
structure Tip where
  height : UInt64
  keys : List Hash

structure Index where
  latest : Option Tip
  history : List (Hash × UInt64)

def membership (index : Index) (undo : Bool) (k : Hash) : Option UInt64 := do
  let tip ← index.latest
  if !undo && tip.keys.contains k then some tip.height
  else (index.history.lookup k).filter (fun h => h < tip.height)

def earlier (index : Index) (candidate : UInt64) (k : Hash) :=
  (membership index false k).any fun h => h < candidate

theorem membership_iff {index k undo h} : membership index undo k = some h ↔
    ∃ tip, index.latest = some tip ∧
      ((undo = false ∧ k ∈ tip.keys ∧ h = tip.height) ∨
       ((undo = true ∨ k ∉ tip.keys) ∧ index.history.lookup k = some h ∧ h < tip.height)) := by
  cases htip : index.latest with
  | none => simp [membership,htip]
  | some tip =>
    cases undo <;> by_cases hkey : k ∈ tip.keys <;>
      simp [membership,htip,hkey,Option.filter_eq_some_iff] <;> grind

theorem earlier_iff (i n k) : earlier i n k = true ↔
    ∃ h, membership i false k = some h ∧ h < n := by
  simp [earlier,Option.any_eq_true]

theorem append_iff {i : Index} {tip n} (ht : i.latest = some tip) (next : tip.height < n)
    (k : Hash) : earlier i n k = false ↔
      k ∉ tip.keys ∧ ∀ h, i.history.lookup k = some h → tip.height ≤ h := by
  rw [← Bool.not_eq_true,earlier_iff]
  simp only [membership_iff,ht,Option.some.injEq,exists_eq_left']
  grind

theorem replace_iff {i : Index} {tip} (ht : i.latest = some tip) (k : Hash) :
    earlier i tip.height k = false ↔
      k ∈ tip.keys ∨ ∀ h, i.history.lookup k = some h → tip.height ≤ h := by
  rw [← Bool.not_eq_true,earlier_iff]
  simp only [membership_iff,ht,Option.some.injEq,exists_eq_left']
  grind

/-- The exact gated block projection. A reveal contributes both its
carrier hash and the inner signed transaction's external identity.
Commitments and anonymous ballots contribute only their carriers. -/
inductive Input where
  | ordinary (wire payload : Bytes) (created : UInt64)
  | reveal (carrier : Hash) (payload : Bytes) (created : UInt64)
  | other (carrier : Hash)
  deriving DecidableEq

def signed (env : Environment) : Input → Option Hash
  | .ordinary _ p _ | .reveal _ p _ => some (hash env (external p))
  | .other _ => none

def carrier (env : Environment) : Input → Hash
  | .ordinary _ p _ => hash env (external p)
  | .reveal k _ _ | .other k => k

def prior (now : UInt64) : Input → Bool
  | .ordinary _ _ t | .reveal _ _ t => decide (t < now)
  | .other _ => true

def distinct : List Hash → Bool
  | [] => true
  | k::ks => !ks.contains k && distinct ks

theorem distinct_iff (ks) : distinct ks = true ↔ ks.Nodup := by
  induction ks with
  | nil => simp [distinct]
  | cons k ks ih => simp [distinct,ih]

structure Flags where
  height : Bool
  seq : Bool

structure Context where
  funded : FundedPayment.Context
  /-- Ordered, committed journal, beginning with the genesis hash. -/
  journal : List Hash
  replacing : Bool
  index : Index
  /-- Successful preparation of the ordered input projection for this block. -/
  inputs : Hash → Option (List Input)
  staticFlags : Flags
  liveFlags : Flags
  driftNanos : Nat
  maxTtlMs : UInt64
  registered : List Account
  contracts : List Account
  statePaths : List Bytes
  sequences : List (Account × UInt64)

def candidate (c : Context) :=
  if c.replacing then c.journal.length else c.journal.length + 1

def hexDigit (n : Nat) : UInt8 :=
  (if n < 10 then n + 48 else n + 87).toUInt8

def multisigPath (env : Environment) (a : Account) : Bytes :=
  "multisig/account/".toUTF8.data.toList ++
    (hash env (TransferWire.account a)).toList.flatMap fun b =>
      [hexDigit (b.toNat / 16),hexDigit (b.toNat % 16)]

def environment (c : Context) (base : Environment) : Environment :=
  { base with
    nowNanos := c.funded.fees.timeMs.toNat * 1000000
    driftNanos := c.driftNanos
    maxTtlMs := c.maxTtlMs
    height := c.funded.fees.height
    requireHeight := c.liveFlags.height
    requireSequence := c.liveFlags.seq
    previous := fun a => c.sequences.lookup a
    seen := earlier c.index c.funded.fees.height
    registered := fun a => c.registered.contains a
    contract := fun a => c.contracts.contains a
    multisigState := fun a => c.statePaths.contains (multisigPath base a) }

def specialize (c : Context) (d : Evidence) : Evidence :=
  { d with env := environment c d.env }

def selected (raw : Bytes) (d : Evidence) :=
  Input.ordinary raw d.tx.payloadBytes d.tx.payload.createdMs

def batch (c : Context) (env : Environment) (inputs : List Input) : Bool :=
  let seen := earlier c.index c.funded.fees.height
  !(inputs.any fun row => seen (carrier env row)) &&
  !((inputs.filterMap (signed env)).any seen) &&
  distinct (inputs.filterMap (signed env)) &&
  inputs.all (prior c.funded.fees.timeMs)

def Batch (c : Context) (env : Environment) (rows : List Input) :=
  (∀ row ∈ rows, earlier c.index c.funded.fees.height (carrier env row) = false) ∧
  (∀ k ∈ rows.filterMap (signed env), earlier c.index c.funded.fees.height k = false) ∧
  (rows.filterMap (signed env)).Nodup ∧
  (∀ row ∈ rows, prior c.funded.fees.timeMs row = true)

theorem batch_iff (c env inputs) : batch c env inputs = true ↔ Batch c env inputs := by
  simp only [batch,Batch,distinct_iff,Bool.and_eq_true,Bool.not_eq_true',
    List.any_eq_false,List.all_eq_true,and_assoc]
  simp only [Bool.not_eq_true]

def required (b : Bool) (p : Payload) (name : String) : Bool :=
  !b || (p.metadata.lookup name).isSome

def check (c : Context) (raw : Bytes) (d : Evidence) : Bool :=
  decide (1 < c.funded.fees.height.toNat) &&
  decide (c.funded.fees.height.toNat = candidate c) &&
  decide (c.journal.head? = some c.funded.fees.network) &&
  c.index.latest.any (fun t => decide (t.height.toNat = c.journal.length)) &&
  required c.staticFlags.height d.tx.payload "expires_at_height" &&
  required c.staticFlags.seq d.tx.payload "tx_sequence" &&
  (c.inputs d.block.hash).any (fun rows =>
    decide (selected raw d ∈ rows) && batch c d.env rows)

def Source (c : Context) (raw : Bytes) (d : Evidence) :=
  1 < c.funded.fees.height.toNat ∧ c.funded.fees.height.toNat = candidate c ∧
  c.journal.head? = some c.funded.fees.network ∧
  (∃ t, c.index.latest = some t ∧ t.height.toNat = c.journal.length) ∧
  (c.staticFlags.height = true → (d.tx.payload.metadata.lookup "expires_at_height").isSome = true) ∧
  (c.staticFlags.seq = true → (d.tx.payload.metadata.lookup "tx_sequence").isSome = true) ∧
  ∃ rows, c.inputs d.block.hash = some rows ∧ selected raw d ∈ rows ∧ Batch c d.env rows

theorem check_iff (c raw d) : check c raw d = true ↔ Source c raw d := by
  have req (b p k) : required b p k = true ↔
      (b = true → (p.metadata.lookup k).isSome = true) := by
    cases b <;> simp [required]
  simp only [check,Source,Bool.and_eq_true,decide_eq_true_eq,Option.any_eq_true,req,batch_iff,and_assoc]


/-- A missing key is distinguishable from a malformed number. -/
def read (p : Payload) (name : String) : Option (Option UInt64) :=
  match p.metadata.lookup name with
  | none => some none
  | some bs => (ReplayFields.unsigned bs).map some

def stage (c : Context) (p : Payload) : Option (Option UInt64) :=
  (read p "tx_sequence").bind (sequence c.liveFlags.seq (c.sequences.lookup p.authority))

def latest : Option UInt64 → Option UInt64 → Option UInt64
  | none,v => v
  | v,none => v
  | some a,some b => some (if b ≤ a then a else b)

/-- If execution reaches the insertion after finalization, it writes exactly
the staged value. With no staged value there is no write at that point. -/
def insert (prior : Account → Option UInt64) (a : Account) (change : Option UInt64) :=
  fun k => if k = a then change.or (prior k) else prior k

theorem insert_other (prior a change k) (diff : k ≠ a) :
    insert prior a change k = prior k := by simp [insert,diff]

theorem latest_eq {must prev offer write} (ok : sequence must prev offer = some write) :
    write.or prev = latest prev offer := by
  cases offer with
  | none =>
    cases must <;> cases prev <;> simp [sequence,latest] at ok ⊢ <;> rw [← ok] <;> rfl
  | some n =>
    cases prev with
    | none =>
      obtain rfl := Option.some.inj ok
      rfl
    | some old =>
      by_cases le : n ≤ old
      · cases must <;> simp [sequence,le] at ok
        simp only [← ok,latest,le,↓reduceIte]
        rfl
      · simp [sequence,le] at ok
        simp only [← ok,latest,le,↓reduceIte]
        rfl

theorem latest_monotone {prev offer : Option UInt64} {old : UInt64} (atStart : old ∈ prev) :
    ∃ n, latest prev offer = some n ∧ old ≤ n := by
  cases prev <;> cases offer <;> simp_all [latest] <;> split <;> grind

theorem no_repeat {prev offer write}
    (accepted : sequence true prev offer = some write) :
    sequence true (write.or prev) offer = none := by
  cases prev <;> cases offer <;> simp [sequence] at accepted
  · rw [← accepted]; simp [sequence]
  · rw [← accepted.2]; simp [sequence]

def Staged (c : Context) (p : Payload) :=
  ∃ offered write, read p "tx_sequence" = some offered ∧ stage c p = some write ∧
    (∀ n, write = some n ↔ offered = some n ∧
      ∀ old ∈ c.sequences.lookup p.authority, old < n) ∧
    insert (fun k => c.sequences.lookup k) p.authority write p.authority =
      latest (c.sequences.lookup p.authority) offered ∧
    (c.liveFlags.seq = true →
      sequence true (write.or (c.sequences.lookup p.authority)) offered = none)

theorem stage_iff (c p) : (stage c p).isSome = true ↔ Staged c p := by
  constructor
  · intro h
    obtain ⟨w,hw⟩ := Option.isSome_iff_exists.mp h
    obtain ⟨o,ho,hwrite⟩ := Option.bind_eq_some_iff.mp hw
    refine ⟨o,w,ho,hw,?_,?_,?_⟩
    · intro n
      rw [← TransactionAuth.sequence_write c.liveFlags.seq,hwrite,Option.some.injEq]
    · simp only [insert,↓reduceIte,latest_eq hwrite]
    · intro must
      rw [must] at hwrite
      exact no_repeat hwrite
  · rintro ⟨_,w,_,ok,_⟩
    exact Option.isSome_iff_exists.mpr ⟨w,ok⟩

def admitted (c : Context) (text : Payment.Text) (raw : Bytes) (d : Evidence) (x : Request)
    (s : StatementBinding.Source) :=
  check c raw d = true ∧ FundedPayment.admitted c.funded text raw (specialize c d) x s

variable {c : Context} {text : Payment.Text} {raw : Bytes} {d : Evidence} {x : Request}
  {v : Verifier.Profile Base Extension} {p : AirEvaluator.Program n}
  {sheet : ConcreteAir.Sheet} {s : StatementBinding.Source} {r : LedgerRows.Columns}

theorem signed_row (g : admitted c text raw d x s) :
    d.tx.payload.createdMs < c.funded.fees.timeMs ∧
      earlier c.index c.funded.fees.height (hash d.env (external d.tx.payloadBytes)) = false := by
  obtain ⟨_,_,_,_,_,_,rows,_,member,bundle⟩ := (check_iff ..).mp g.1
  exact ⟨of_decide_eq_true (bundle.2.2.2 _ member),bundle.1 _ member⟩

/-- In an append, a prior publication at the tip is disqualifying.
A same-height replacement only tests membership strictly before the tip. -/
theorem committed_cut (g : admitted c text raw d x s) :
    let k := hash d.env (external d.tx.payloadBytes)
    ∃ t, c.index.latest = some t ∧
      (if c.replacing then
         k ∈ t.keys ∨ ∀ h, c.index.history.lookup k = some h → t.height ≤ h
       else k ∉ t.keys ∧ ∀ h, c.index.history.lookup k = some h → t.height ≤ h) := by
  obtain ⟨_,candidateHeight,_,⟨t,ht,len⟩,_⟩ := (check_iff ..).mp g.1
  have miss := (signed_row g).2
  refine ⟨t,ht,?_⟩
  unfold candidate at candidateHeight
  split
  · next yes =>
    simp only [yes,↓reduceIte] at candidateHeight
    have same : c.funded.fees.height = t.height := UInt64.toNat_inj.mp (candidateHeight.trans len.symm)
    rw [same] at miss
    exact (replace_iff ht _).mp miss
  · next no =>
    simp [no] at candidateHeight
    have lt : t.height < c.funded.fees.height := by
      rw [UInt64.lt_iff_toNat_lt,len,candidateHeight]; omega
    exact (append_iff ht lt _).mp miss

def Facts (c : Context) (d : Evidence) :=
  let p := d.tx.payload
  p.domain = c.journal.head? ∧ d.block.source.height.toNat = candidate c ∧
  c.funded.blockTime d.block.hash = some c.funded.fees.timeMs ∧
  p.createdMs < c.funded.fees.timeMs ∧
  (∃ ttl, p.ttlMs = some ttl ∧ ttl ≠ 0 ∧ ttl ≤ c.maxTtlMs ∧
    c.funded.fees.timeMs.toNat ≤ p.createdMs.toNat + ttl.toNat) ∧
  p.authority ∈ c.registered ∧ p.authority ∉ c.contracts ∧
  multisigPath d.env p.authority ∉ c.statePaths ∧
  hash d.env (external d.tx.payloadBytes) = d.origin.tape.entry.hash ∧
  (∀ h, membership c.index false d.origin.tape.entry.hash = some h → d.block.source.height ≤ h) ∧
  ((read p "expires_at_height" = some none ∧ c.liveFlags.height = false) ∨
    ∃ h, read p "expires_at_height" = some (some h) ∧ d.block.source.height < h) ∧
  Staged c p

theorem facts (g : admitted c text raw d x s) : Facts c d := by
  obtain ⟨_,candidateHeight,network,_⟩ := (check_iff ..).mp g.1
  obtain ⟨net,ht,clock,_⟩ := (FundedPayment.link_iff ..).mp g.2.2.1
  change c.funded.fees.network = d.block.source.network at net
  change c.funded.fees.height = d.block.source.height at ht
  have prep := ((Bool.and_eq_true ..).mp g.2.1.1.2).1
  obtain ⟨_,_,_,_,_,_,auth,_⟩ := (AuthenticatedExecution.prepared_iff ..).mp prep
  obtain ⟨domain,_,⟨ttl,life,nz,maxT,deadline⟩,_,_,_,_,_,_,_,_,_,_,_,_,registered,contract,multi⟩ := auth
  obtain ⟨_,_,_,_,_,_,_,_,_,_,entry,⟨fresh,expiry,offered⟩,_⟩ :=
    AuthenticatedExecution.authenticated prep
  change d.tx.payload.domain = some d.block.source.network at domain
  change c.funded.fees.timeMs.toNat * 1000000 ≤
    (d.tx.payload.createdMs.toNat + ttl.toNat) * 1000000 at deadline
  change c.registered.contains d.tx.payload.authority = true at registered
  change c.contracts.contains d.tx.payload.authority = false at contract
  change c.statePaths.contains (multisigPath d.env d.tx.payload.authority) = false at multi
  change earlier c.index c.funded.fees.height d.origin.tape.entry.hash = false at fresh
  refine ⟨?_,ht ▸ candidateHeight,clock,(signed_row g).1,⟨ttl,life,nz,maxT,by omega⟩,
    List.contains_iff_mem.mp registered,?_,?_,entry,?_,?_,?_⟩
  · rw [domain,network,net]
  · simpa using contract
  · simpa using multi
  · intro h found
    rw [← ht]
    exact UInt64.not_lt.mp (fun lt => Bool.false_ne_true
      (fresh.symm.trans ((earlier_iff ..).mpr ⟨h,found,lt⟩)))
  · rw [← ht]
    exact expiry
  · obtain ⟨seq,hseq,valid⟩ := offered
    change read d.tx.payload "tx_sequence" = some seq at hseq
    apply (stage_iff ..).mp
    rw [stage,hseq,Option.bind_some,TransactionAuth.sequence_iff]
    exact valid

def Corresponds (c : Context) (text : Payment.Text) (raw : Bytes) (d : Evidence) (x : Request)
    (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n) (sheet : ConcreteAir.Sheet)
    (s : StatementBinding.Source) (r : LedgerRows.Columns) :=
  FundedPayment.Corresponds c.funded text raw (specialize c d) x v p sheet s r ∧
    Source c raw d ∧ Facts c d

theorem every_witness :
    admitted c text raw d x s ∧ LedgerRows.Witness v p sheet s.fixed.statement r ↔
      Corresponds c text raw d x v p sheet s r := by
  constructor
  · rintro ⟨g,w⟩
    exact ⟨FundedPayment.every_witness.mp ⟨g.2,w⟩,(check_iff ..).mp g.1,facts g⟩
  · rintro ⟨funded,source,_⟩
    obtain ⟨h,w⟩ := FundedPayment.every_witness.mpr funded
    exact ⟨⟨(check_iff ..).mpr source,h⟩,w⟩

theorem pointwise (g : admitted c text raw d x s) :
    ConcreteAir.Pointwise v p sheet s.fixed.statement ↔
      ∃ r, Corresponds c text raw d x v p sheet s r := by
  rw [LedgerRows.witness_iff]
  exact exists_congr fun _ => (and_iff_right g).symm.trans every_witness

end Fastpq.Security.PaymentOrigin
