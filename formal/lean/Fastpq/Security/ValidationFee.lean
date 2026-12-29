import Fastpq.Security.Payment

/-! Stateful fee admission for one ordinary external TransferBox::Asset, paid
by its authenticated Ed25519 authority. The model takes read results from
the same execution overlay and original committed monetary policy as the
executor. In particular, it takes the results of registry decoding, proposal
authentication, catalog reads, custody reserve calculation and JSON decoding.
These are separate queries, never an admission verdict. Rejection of a
transaction and local deferral of the attempt are distinct.

The execution quote precedes retail assessment binding. Collection after
execution, the assessment's intent and amount at finalization, trigger effects,
and sponsorship are outside this admission check. -/

-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn validate_transaction_fee_admission(
-- Rust: crates/iroha_core/src/executor.rs::fn transaction_fee_exemption(
-- Rust: crates/iroha_core/src/executor.rs::fn successful_claim_fee_exempt_instructions(
-- Rust: crates/iroha_core/src/smartcontracts/isi/sccp/admission.rs::pub fn exempt_shape(
-- Rust: crates/iroha_core/src/executor.rs::fn evaluate_nexus_fee_admission_payload<'world>(
-- Rust: crates/iroha_core/src/executor.rs::fn project_fee_admission<'world, R>(
-- Rust: crates/iroha_core/src/executor.rs::fn check_authority_fee_balance<'world>(
-- Rust: crates/iroha_core/src/executor.rs::fn nexus_fee_asset(
-- Rust: crates/iroha_core/src/executor.rs::fn pipeline_gas_component_enabled(
-- Rust: crates/iroha_core/src/executor.rs::fn fixed_nexus_fee(
-- Rust: crates/iroha_core/src/executor.rs::fn fee_bound_for_admission_payload(
-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn compute_nexus_fee_amount(
-- Rust: crates/iroha_core/src/executor.rs::fn validate_signed_charge_limit(
-- Rust: crates/iroha_core/src/executor.rs::fn resolve_pipeline_gas_quote_asset(
-- Rust: crates/iroha_core/src/executor.rs::fn authority_fee_asset_id(
-- Rust: crates/iroha_core/src/smartcontracts/isi/staking_rewards.rs::pub fn public_lane_reserve_floor(
-- Rust: crates/iroha_primitives/src/numeric.rs::fn canonical_decimal_from_unbounded_observed<E, F>(
-- Rust: crates/iroha_core/src/executor/root_fees.rs::pub(super) fn effective<'a, W: WorldReadOnly>(
-- Rust: crates/iroha_core/src/executor/root_fees.rs::pub(super) fn effective_for_input<'a, W: WorldReadOnly>(
-- Rust: crates/iroha_core/src/executor/root_fees.rs::pub(super) fn currency(
-- Rust: crates/iroha_core/src/executor/root_fees.rs::pub(super) fn private_scope(
-- Rust: crates/iroha_core/src/executor/swap_output.rs::pub(super) fn eligible(
-- Rust: crates/iroha_core/src/executor/swap_output.rs::fn qualify(
-- Rust: crates/iroha_core/src/executor/swap_output.rs::fn resolve(
-- Rust: crates/iroha_core/src/executor_controller_record.rs::fn quoted_authority_record_gas(
-- Rust: crates/iroha_core/src/gas.rs::pub(crate) fn account_controller_record_gas(
-- Rust: crates/iroha_core/src/gas.rs::pub fn meter_instruction(
-- Rust: crates/iroha_data_model/src/block/consensus/root_fees.rs::pub const NATIVE_TRANSFER_GAS:
-- Rust: crates/iroha_data_model/src/block/consensus/root_fees.rs::pub fn validate_for_scope(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn fee_metered_draft_bytes(
-- Rust: crates/iroha_data_model/src/account/witness.rs::pub fn try_encoded_len(
-- Rust: crates/iroha_core/src/validation_fee.rs::pub(crate) fn enforce_validation_fee_admission(
-- Rust: crates/iroha_core/src/validation_fee.rs::fn validated_policy_registry_in_world<W: WorldReadOnly + ?Sized>(
-- Rust: crates/iroha_core/src/validation_fee.rs::fn active_policy_from_validated_registry(
-- Rust: crates/iroha_core/src/validation_fee.rs::fn validate_treasury_payout_contract_subject(
-- Rust: crates/iroha_data_model/src/validation_fee.rs::pub fn effective_entry_at(
-- Rust: crates/iroha_core/src/retail_fee.rs::pub(crate) fn admit(
-- Rust: crates/iroha_core/src/retail_fee.rs::pub(crate) fn bind_assessment(
-- Rust: crates/iroha_core/src/retail_fee.rs::pub(crate) fn record_payment(
-- Rust: crates/iroha_data_model/src/validation_fee/retail.rs::pub const RETAIL_FEE_QUOTE_TTL_MS:

namespace Fastpq.Security.ValidationFee
open NoritoProof (Bytes)
open TransactionAuth (Transfer Account Signed Limit actorId)
open TransferPolicy (Asset)
set_option maxHeartbeats 1400000
set_option maxRecDepth 4096

inductive Outcome where
  | accepted
  | rejected
  | deferred
  deriving DecidableEq, Repr

inductive Read (α : Type) where
  | ok (v : α)
  | rejected
  | deferred

def observe (r : Read α) (f : α → Outcome) : Outcome :=
  match r with
  | .ok v => f v
  | .rejected => .rejected
  | .deferred => .deferred

def nextCheck (a b : Outcome) : Outcome := if a = .accepted then b else a
local infixr:34 " ▷ " => nextCheck

def require (p : Prop) [Decidable p] : Outcome :=
  if p then .accepted else .rejected

theorem observe_iff (r : Read α) (f : α → Outcome) :
    observe r f = .accepted ↔ ∃ v, r = .ok v ∧ f v = .accepted := by
  cases r <;> simp [observe]

theorem nextCheck_iff (a b : Outcome) :
    (a ▷ b) = .accepted ↔ a = .accepted ∧ b = .accepted := by
  cases a <;> simp [nextCheck]

theorem require_iff (p : Prop) [Decidable p] : require p = .accepted ↔ p := by
  by_cases h : p <;> simp [require,h]

def every (f : α → Outcome) : List α → Outcome
  | [] => .accepted
  | a::as => f a ▷ every f as

theorem every_iff (f : α → Outcome) (xs : List α) :
    every f xs = .accepted ↔ ∀ x ∈ xs, f x = .accepted := by
  induction xs with
  | nil => simp [every]
  | cons x xs ih => simp [every,nextCheck_iff,ih]

/-- All quantities have the same units as TransferWire.Decimal.units.
A value fits if some scale in 0..28 has a nonnegative signed 512-bit
mantissa. Removing additional trailing zeroes can only shorten it. -/
def fits (n : Nat) : Prop :=
  ∃ d : Fin 29, n % 10^d.val = 0 ∧ n / 10^d.val < 2^511

instance (n) : Decidable (fits n) := by unfold fits; infer_instance

theorem fits_iff (n : Nat) : fits n ↔
    ∃ m k : Nat, m < 2^511 ∧ k ≤ 28 ∧ n = m * 10^k := by
  constructor
  · rintro ⟨k,r,h⟩
    refine ⟨_,k.val,h,by omega,?_⟩
    exact (Nat.div_mul_cancel (Nat.dvd_of_mod_eq_zero r)).symm
  · rintro ⟨m,k,h,le,rfl⟩
    exact ⟨⟨k,by omega⟩,Nat.mul_mod_left _ _,by
      change m * 10^k / 10^k < _
      rwa [Nat.mul_div_cancel _ (Nat.pow_pos (by decide : 0 < 10))]⟩

structure Policy where
  base : Nat
  perByte : Nat
  perInstruction : Nat
  perGas : Nat
  currency : Nat
  custody : Nat
  claimAuthorities : List Nat

/-- The execution fee uses the payload frame plus a bare Ed25519 witness.
The block size check Payment.frame separately counts the signed envelope. -/
def metered (tx : Signed) := 40 + tx.payloadBytes.length + 50

theorem metered_wire {env raw tx} (h : SignedWire.read env raw = some tx) :
    ∃ e, SignedWire.Valid e ∧ raw = SignedWire.encode e ∧ metered tx = e.payload.length + 90 := by
  obtain ⟨e,ok,eq,_,bytes,_⟩ := SignedWire.read_iff.mp h
  exact ⟨e,ok,eq,by unfold metered; rw [bytes]; omega⟩

/-- Each product and every partial sum must fit the decimal domain in
the fallback calculation. If aligned terms fit u128 all tests hold. -/
def price (p : Policy) (n g : Nat) :=
  p.base + p.perByte*n + p.perInstruction + p.perGas*g

def arithmetic (p : Policy) (n g : Nat) :=
  n < 2^64 ∧ fits (p.perByte*n) ∧ fits (p.base + p.perByte*n) ∧
    fits (p.base + p.perByte*n + p.perInstruction) ∧ fits (p.perGas*g) ∧
    fits (price p n g)

instance (p n g) : Decidable (arithmetic p n g) := by unfold arithmetic; infer_instance

def quote (p : Policy) (n g : Nat) : Option Nat := do
  guard (n < 2^64)
  let b := p.perByte*n
  guard (fits b)
  let x := p.base + b
  guard (fits x)
  let y := x + p.perInstruction
  guard (fits y)
  let z := p.perGas*g
  guard (fits z)
  guard (fits (y + z))
  return y + z

theorem guard_some (p : Prop) [Decidable p] (f : Unit → Option Nat) (v : Nat) :
    ((guard p : Option Unit).bind f = some v) ↔ p ∧ f () = some v := by
  by_cases h : p <;> simp [guard,h]
  exact fun h => nomatch h

theorem quote_iff {p n g a} :
    quote p n g = some a ↔ arithmetic p n g ∧ price p n g = a := by
  simp only [quote,bind,guard_some,pure,Option.some.injEq,arithmetic,price,and_assoc]

set_option exponentiation.threshold 512 in
/-- Borrowing a canonical base on a fixed schedule preserves the result
of the four-term calculation, including the count conversion failure. -/
theorem fixed_schedule (p : Policy) (n g : Nat) (valid : fits p.base)
    (b : p.perByte = 0) (i : p.perInstruction = 0) (r : p.perGas = 0) :
    quote p n g = if n < 2^64 then some p.base else none := by
  split
  · next small =>
    have zero : fits 0 := (fits_iff 0).mpr ⟨0,0,Nat.pow_pos (by decide),by decide,rfl⟩
    apply quote_iff.mpr
    simp only [arithmetic,price,b,i,r,small,zero,valid,Nat.zero_mul,Nat.add_zero,and_self]
  · next large =>
    cases h : quote p n g with
    | none => rfl
    | some v => exact False.elim (large (quote_iff.mp h).1.1)

structure AssetInfo where
  restricted : Bool
  /-- Some only when the owning domain exists and its alias resolves. -/
  owner : Option UInt64
  scale : Option Nat

structure Custody where
  address : Nat
  treasury : Nat
  asset : Nat
  xorAsset : Nat

structure Entry where
  enacted : UInt64
  starts : UInt64
  network : SourceAdmission.Hash
  treasury : Nat
  asset : Nat
  scale : Nat
  custody : Custody
  governance : Outcome
  invariant : Bool

structure Registry where
  valid : Bool
  policies : List Entry
  /-- Each payout entry checks its XOR identity before its proposal. -/
  payouts : List (Nat × Outcome)

structure Context where
  network : SourceAdmission.Hash
  height : UInt64
  timeMs : UInt64
  route : Option UInt64
  captured : Option Policy
  livePolicyPresent : Bool
  /-- Successful none denotes the global root. Missing scope is a rejection. -/
  root : Read (Option UInt64)
  /-- The same immutable routing scope may require a second and third
  decode under a resource budget. Cache hits count as completed reads. -/
  exemptionScopeRead : Bool
  quoteScopeRead : Bool
  privateSponsorship : Bool
  info : Nat → Option AssetInfo
  pinnedXor : Read (Option Nat)
  acceptedGasAssets : List Nat
  rates : List (Nat × UInt64)
  hasController : Account → Bool
  carrierCatalogOK : Bool
  recordCatalogOK : Bool
  meterOK : Bool
  balance : Asset → Option Nat
  reservedFee : Asset → Read Nat
  stake : Asset → Option Nat
  /-- The trimmed nonempty metadata string. Invalid JSON or empty text
  means none in the claim helper. A local refusal is deferred. -/
  claimString : Bytes → Read (Option Bytes)
  recipient : Bytes → Read (Option Nat)
  resolveClaimXor : Nat → Read (Option Nat)
  /-- Absent parameter, or its identifier check and JSON decode attempt. -/
  registry : Option (Bool × Read Registry)
  validateXor : Nat → Outcome
  /-- Contract subject and address read at the named custody address. -/
  contract : Nat → Read (Option (Nat × Nat))
  /-- Projection of a complete RetailFeeAssessmentV1 decoder to expires_at_ms. -/
  assessmentExpiry : Bytes → Read UInt64
  boundAssessment : Bool
  /-- The later instruction reads the registry again in its own codec scope. -/
  recordRegistry : Read (Option Registry)

/-- On the authenticated single-key path a new controller encodes the
four-byte variant, one-byte length, eight-byte count and 33 framed bytes. -/
def gas (c : Context) (tx : Signed) : Nat :=
  180 + if c.hasController tx.payload.authority then 0 else 64 + 79

theorem gas_cases (c tx) : gas c tx = 180 ∨ gas c tx = 323 := by
  unfold gas
  split <;> decide

def current (c : Context) (r : Registry) :=
  r.policies.reverse.find? fun e => e.enacted < c.height && e.starts ≤ c.timeMs

def treasury (c : Context) (e : Entry) :=
  let t := e.custody
  c.validateXor t.xorAsset ▷
    observe (c.contract t.address) fun subject =>
      require (subject = some (t.treasury,t.address) ∧ t.treasury = e.treasury ∧
        t.asset = e.asset ∧ (c.info t.asset).bind AssetInfo.scale = some e.scale)

def active (c : Context) (r : Registry) : Outcome :=
  match current c r with
  | none => .accepted
  | some e => require (e.invariant = true ∧ e.network = c.network) ▷ treasury c e

def validate (c : Context) (r : Registry) : Outcome :=
  require (r.valid = true) ▷ every Entry.governance r.policies ▷
    every (fun p => c.validateXor p.1 ▷ p.2) r.payouts ▷ active c r

def parliament (c : Context) : Outcome :=
  match c.registry with
  | none => .accepted
  | some (id,r) => require (id = true) ▷ observe r (validate c)

def Live (c : Context) (e : Entry) :=
  let t := e.custody
  e.invariant = true ∧ e.network = c.network ∧ c.validateXor t.xorAsset = .accepted ∧
    c.contract t.address = .ok (some (t.treasury,t.address)) ∧ t.treasury = e.treasury ∧
    t.asset = e.asset ∧ (c.info t.asset).bind AssetInfo.scale = some e.scale

def Governed (c : Context) :=
  c.registry = none ∨ ∃ r, c.registry = some (true,.ok r) ∧ r.valid = true ∧
    (∀ e ∈ r.policies, e.governance = .accepted) ∧
    (∀ p ∈ r.payouts, c.validateXor p.1 = .accepted ∧ p.2 = .accepted) ∧
    (∀ e, current c r = some e → Live c e)

theorem active_iff (c r) : active c r = .accepted ↔
    ∀ e, current c r = some e → Live c e := by
  cases h : current c r <;>
    simp [active,h,Live,treasury,nextCheck_iff,observe_iff,require_iff,and_assoc] <;> grind

theorem parliament_iff (c) : parliament c = .accepted ↔ Governed c := by
  cases hr : c.registry with
  | none => simp [parliament,Governed,hr]
  | some pair =>
    obtain ⟨id,v⟩ := pair
    cases v <;>
      simp [parliament,Governed,hr,validate,nextCheck_iff,observe_iff,require_iff,every_iff,
        active_iff,and_assoc]

def assessment (c : Context) (tx : Signed) : Outcome :=
  match tx.payload.metadata.lookup "validation_fee_assessment" with
  | none => .accepted
  | some bs => observe (c.assessmentExpiry bs) fun expiry =>
      require (c.timeMs < expiry ∧ expiry.toNat ≤ min (2^64-1) (c.timeMs.toNat + 60000) ∧
        c.boundAssessment = false)

def Timely (c : Context) (tx : Signed) :=
  ∀ bs, tx.payload.metadata.lookup "validation_fee_assessment" = some bs →
    ∃ t, c.assessmentExpiry bs = .ok t ∧ c.timeMs < t ∧
      t.toNat ≤ c.timeMs.toNat + 60000 ∧ c.boundAssessment = false

theorem assessment_iff (c tx) : assessment c tx = .accepted ↔ Timely c tx := by
  unfold assessment Timely
  cases tx.payload.metadata.lookup "validation_fee_assessment" with
  | none => simp
  | some bs =>
    simp only [Option.some.injEq,forall_eq',observe_iff,require_iff]
    refine exists_congr fun t => ?_
    have h : t.toNat ≤ min (2^64-1) (c.timeMs.toNat + 60000) ↔
        t.toNat ≤ c.timeMs.toNat + 60000 := by have := t.toNat_lt; omega
    rw [h]


/-- A singleton Transfer is neither an exempt mint nor an SCCP instruction.
On a public root its claim metadata can nevertheless cause a local refusal
before the executor reaches the MintBox downcast. -/
def claimHash (bs : Bytes) : Bool :=
  let hex := match bs with | 48::120::xs => xs | xs => xs
  hex.length == 64 && hex.all (fun b =>
    (48 ≤ b && b ≤ 57) || (65 ≤ b && b ≤ 70) || (97 ≤ b && b ≤ 102))

def optionalRead (r : Read (Option α)) (f : α → Outcome) : Outcome :=
  observe r fun value => match value with
    | none => .accepted
    | some v => f v

def claimField (c : Context) (tx : Signed) (k : String) :=
  match tx.payload.metadata.lookup k with
  | none => Read.ok none
  | some raw => c.claimString raw

def claim (c : Context) (tx : Signed) (p : Policy) (scope : Option UInt64) : Outcome :=
  if scope = none ∧ actorId tx.payload.authority ∈ p.claimAuthorities then
    optionalRead (claimField c tx "sora_v2_claim_tx_hash") fun hash =>
      if !claimHash hash then .accepted else
        optionalRead (claimField c tx "sora_nexus_claim_recipient") fun v =>
          optionalRead (c.recipient v) fun _ =>
            observe (c.resolveClaimXor p.currency) fun _ => .accepted
  else .accepted

theorem no_claim (c tx p scope)
    (h : tx.payload.metadata.lookup "sora_v2_claim_tx_hash" = none) :
    claim c tx p scope = .accepted := by
  simp [claim,claimField,h,optionalRead,observe]

def schedule (c : Context) (p : Policy) : Option UInt64 → Prop
  | none => True
  | some ds => 0 < p.base ∧ 0 < p.perGas ∧ p.claimAuthorities = [] ∧
      (c.info p.currency).map AssetInfo.restricted = some true ∧
      (c.info p.currency).bind AssetInfo.owner = some ds

instance (c p scope) : Decidable (schedule c p scope) := by
  cases scope <;> simp only [schedule] <;> infer_instance

def payer (c : Context) (actor : Nat) (p : Policy) : Option UInt64 → Prop
  | none => True
  | some ds => c.route = some ds ∧ (actor ≠ p.custody ∨ c.privateSponsorship = false)

instance (c actor p scope) : Decidable (payer c actor p scope) := by
  cases scope <;> simp only [payer] <;> infer_instance

def currency (c : Context) (p : Policy) : Option UInt64 → Outcome
  | some _ => .accepted
  | none => observe c.pinnedXor fun pin => require (pin = some p.currency)

theorem currency_iff (c p scope) : currency c p scope = .accepted ↔
    scope = none → c.pinnedXor = .ok (some p.currency) := by
  cases scope <;> simp [currency,observe_iff,require_iff]

structure Debit where
  key : Asset
  units : Nat
  deriving DecidableEq

def cap (tx : Signed) (kind : Fin 2) :=
  tx.payload.charges.find? (fun l => l.kind == kind)

def signedLimit (tx : Signed) (kind : Fin 2) (d : Debit) : Bool :=
  (cap tx kind).any fun l => l.asset == d.key.definition && d.units ≤ l.amount

def Covered (tx : Signed) (kind : Fin 2) (d : Debit) :=
  ∃ l, cap tx kind = some l ∧ l.asset = d.key.definition ∧ d.units ≤ l.amount

theorem signedLimit_iff (tx k d) : signedLimit tx k d = true ↔ Covered tx k d := by
  simp [signedLimit,Covered,Option.any_eq_true]

def nexus (tx : Signed) (p : Policy) (scope : Option UInt64) (amount : Nat) :=
  Debit.mk ⟨actorId tx.payload.authority,p.currency,scope⟩ amount

def pipeline (c : Context) (tx : Signed) (p : Policy) : Option (Option Debit) :=
  if c.acceptedGasAssets.isEmpty || p.perGas != 0 then some none else do
    let l ← cap tx 1
    if l.asset ∉ c.acceptedGasAssets then none else
      let rate ← c.rates.lookup l.asset
      if rate = 0 then none else
        let i ← c.info l.asset
        let scope := if i.restricted then some (c.route.getD 0) else none
        return some ⟨⟨actorId tx.payload.authority,l.asset,scope⟩,gas c tx * rate.toNat * 10^28⟩

theorem pipeline_iff {c tx p d} :
    pipeline c tx p = some (some d) ↔
    c.acceptedGasAssets ≠ [] ∧ p.perGas = 0 ∧ ∃ l r i, cap tx 1 = some l ∧
      l.asset ∈ c.acceptedGasAssets ∧ c.rates.lookup l.asset = some r ∧ r ≠ 0 ∧
      c.info l.asset = some i ∧
      d.key = ⟨actorId tx.payload.authority,l.asset,
        if i.restricted then some (c.route.getD 0) else none⟩ ∧
      d.units = gas c tx * r.toNat * 10^28 := by
  cases d
  simp only [pipeline,bind,pure,Bool.or_eq_true,List.isEmpty_iff,bne_iff_ne]
  split
  · next h => simp; grind
  · next h =>
    have assets : c.acceptedGasAssets ≠ [] := fun x => h (.inl x)
    have rate : p.perGas = 0 := by grind
    simp only [and_iff_right assets,rate,true_and,Option.bind_eq_some_iff]
    refine exists_congr fun l => ?_
    by_cases yes : l.asset ∈ c.acceptedGasAssets
    · cases hr : c.rates.lookup l.asset with
      | none => simp [yes]
      | some v =>
        by_cases zero : v = 0
        · simp [yes,zero]
        · cases hi : c.info l.asset <;> simp [yes,zero,Debit.mk.injEq] <;> grind
    · simp [yes]

theorem pipeline_none (c tx p) :
    pipeline c tx p = some none ↔ c.acceptedGasAssets = [] ∨ p.perGas ≠ 0 := by
  simp [pipeline,Option.bind_eq_some_iff]
  grind

/-- Ordering of two keys for the same authority. The UUID is the first
16 little-endian digits after removing the offset in StatementBinding.name.
Global sorts before restricted when the definitions coincide. -/
def uuidDigits (n : Nat) : List Nat :=
  (List.range 16).map fun k => (n - (256^16 - 1)/255) / 256^k % 256

def before (a b : Asset) : Bool :=
  if a.definition != b.definition then decide (uuidDigits a.definition < uuidDigits b.definition)
  else match a.scope,b.scope with
    | none,some _ => true
    | some x,some y => decide (x < y)
    | _,_ => false

def buckets (n : Debit) (g : Option Debit) : Option (List Debit) :=
  match g with
  | none => some (if n.units = 0 then [] else [n])
  | some d =>
    if n.units = 0 then some [d]
    else if n.key = d.key then
      if fits (n.units+d.units) then some [⟨n.key,n.units+d.units⟩] else none
    else some (if before n.key d.key then [n,d] else [d,n])

def balance (c : Context) (k : Asset) := (c.balance k).getD 0

def Context.reserve (c : Context) (k : Asset) : Read Nat :=
  match c.reservedFee k with
  | .deferred => .deferred
  | .rejected => .rejected
  | .ok f => match c.stake k with
    | none => .ok f
    | some s => if fits (s+f) then .ok (s+f) else .rejected

theorem reserve_iff {c : Context} {k r} : c.reserve k = .ok r ↔
    ∃ f, c.reservedFee k = .ok f ∧ r = (c.stake k).getD 0 + f ∧
      ((c.stake k).isSome = true → fits r) := by
  cases h : c.reservedFee k with
  | ok f =>
    cases s : c.stake k with
    | none => simp [Context.reserve,h,s,eq_comm]
    | some a =>
      by_cases yes : fits (a+f) <;> simp [Context.reserve,h,s,yes] <;> grind
  | _ => simp [Context.reserve,h]

def funded (c : Context) (d : Debit) : Outcome :=
  observe (c.reserve d.key) fun r =>
    let b := balance c d.key
    require (r ≤ b ∧ (r = 0 ∨ fits (b-r)) ∧ d.units ≤ b-r)

def Funded (c : Context) (d : Debit) :=
  ∃ r, c.reserve d.key = .ok r ∧ (r = 0 ∨ fits (balance c d.key-r)) ∧
    r + d.units ≤ balance c d.key

theorem funded_iff (c d) : funded c d = .accepted ↔ Funded c d := by
  unfold funded Funded
  simp only [observe_iff,require_iff]
  refine exists_congr fun r => ?_
  have h : r ≤ balance c d.key ∧ d.units ≤ balance c d.key-r ↔
      r + d.units ≤ balance c d.key := by omega
  rw [← h]; grind

theorem shared (c n g) (hn : n.units ≠ 0) (same : n.key = g.key) :
    (∃ bs, buckets n (some g) = some bs ∧ every (funded c) bs = .accepted) ↔
      fits (n.units + g.units) ∧ ∃ r, c.reserve n.key = .ok r ∧
        (r = 0 ∨ fits (balance c n.key-r)) ∧ r + (n.units+g.units) ≤ balance c n.key := by
  by_cases h : fits (n.units+g.units) <;>
    simp [buckets,hn,same,h,every,nextCheck_iff,funded_iff,Funded]

theorem insufficient (c d) (r : Nat) (found : c.reserve d.key = .ok r)
    (short : balance c d.key < r + d.units) :
    funded c d = .rejected := by
  simp only [funded,found,observe,require]
  split <;> first | rfl | omega


def withValue (v : Option α) (f : α → Outcome) : Outcome :=
  match v with
  | some a => f a
  | none => .rejected

theorem withValue_iff (v : Option α) (f : α → Outcome) :
    withValue v f = .accepted ↔ ∃ x, v = some x ∧ f x = .accepted := by
  cases v <;> simp [withValue]

def signedGas (tx : Signed) (g : Option Debit) : Bool :=
  g.all (signedLimit tx 1)

theorem signedGas_iff (tx g) : signedGas tx g = true ↔
    ∀ d, g = some d → Covered tx 1 d := by
  cases g <;> simp [signedGas,signedLimit_iff]

def checkFunds (c : Context) (tx : Signed) (n : Debit) (g : Option Debit) : Outcome :=
  require ((n.units = 0 ∨ signedLimit tx 0 n = true) ∧ signedGas tx g = true) ▷
    withValue (buckets n g) (every (funded c))

def Funding (c : Context) (tx : Signed) (n : Debit) (g : Option Debit) :=
  (n.units = 0 ∨ Covered tx 0 n) ∧ (∀ d, g = some d → Covered tx 1 d) ∧
    ∃ bs, buckets n g = some bs ∧ ∀ b ∈ bs, Funded c b

theorem checkFunds_iff (c tx n g) : checkFunds c tx n g = .accepted ↔ Funding c tx n g := by
  simp only [checkFunds,Funding,nextCheck_iff,require_iff,signedLimit_iff,signedGas_iff,
    withValue_iff,every_iff,funded_iff,and_assoc]

/-- A single nonzero Nexus debit has exactly one balance bucket. The
direct executor path can omit the quote object while preserving every
outcome, including deferral of the live reserve read. -/
theorem direct_component (c tx n) (positive : n.units ≠ 0) :
    checkFunds c tx n none =
      (require (signedLimit tx 0 n = true) ▷ funded c n) := by
  cases h : funded c n <;>
    simp [checkFunds,signedGas,buckets,positive,withValue,every,h,nextCheck]

def reread (completed : Bool) : Outcome :=
  if completed then .accepted else .deferred

theorem reread_iff (b) : reread b = .accepted ↔ b = true := by cases b <;> decide

/-- Reading the currency pin remains mandatory on the global root at a
zero price. If the global XOR balance is short, the executor can try
`swap_output::eligible`. A singleton transfer cannot use swap proceeds.
After checking the fee intent and gas limit, `qualify` calls `resolve`,
which requires a `ContractCall` before reading swap-specific State.
For a transfer, `eligible` maps the rejection to no reservation, so the
ordinary insufficient-balance result still applies. -/
def evaluate (c : Context) (tx : Signed) (p : Policy) (scope : Option UInt64) : Outcome :=
  require (schedule c p scope) ▷ reread c.exemptionScopeRead ▷ claim c tx p scope ▷
  reread c.quoteScopeRead ▷
  require (payer c (actorId tx.payload.authority) p scope) ▷
  require (c.carrierCatalogOK = true ∧ c.meterOK = true ∧ c.recordCatalogOK = true) ▷
    withValue (quote p (metered tx) (gas c tx)) fun a =>
      currency c p scope ▷ withValue (pipeline c tx p) (checkFunds c tx (nexus tx p scope a))

def Priced (c : Context) (tx : Signed) (p : Policy) (scope : Option UInt64) :=
  schedule c p scope ∧ c.exemptionScopeRead = true ∧ claim c tx p scope = .accepted ∧
  c.quoteScopeRead = true ∧
  payer c (actorId tx.payload.authority) p scope ∧
  c.carrierCatalogOK = true ∧ c.meterOK = true ∧ c.recordCatalogOK = true ∧
  arithmetic p (metered tx) (gas c tx) ∧ (scope = none → c.pinnedXor = .ok (some p.currency)) ∧
  ∃ g, pipeline c tx p = some g ∧
    Funding c tx (nexus tx p scope (price p (metered tx) (gas c tx))) g

theorem evaluate_iff (c tx p scope) : evaluate c tx p scope = .accepted ↔ Priced c tx p scope := by
  simp only [evaluate,Priced,nextCheck_iff,require_iff,reread_iff,withValue_iff,quote_iff,
    checkFunds_iff,currency_iff,and_assoc]
  grind

def ordinary (c : Context) (tx : Signed) : Bool :=
  match tx.payload.instructions, tx.witness with
  | [.transfer _], .ed25519 k =>
    tx.payload.domain == some c.network && k.length == 32 && tx.bundle.isNone
  | _,_ => false

def admit (c : Context) (tx : Signed) : Outcome :=
  require (ordinary c tx = true) ▷
    withValue c.captured fun p =>
      require (c.livePolicyPresent = true) ▷ observe c.root fun scope =>
        evaluate c tx p scope ▷ parliament c ▷ assessment c tx

def Admitted (c : Context) (tx : Signed) : Prop :=
  ordinary c tx = true ∧
    (∃ p, c.captured = some p ∧ c.livePolicyPresent = true ∧
      ∃ scope, c.root = .ok scope ∧ Priced c tx p scope) ∧ Governed c ∧ Timely c tx

theorem admit_iff (c tx) : admit c tx = .accepted ↔ Admitted c tx := by
  simp only [admit,Admitted,require_iff,nextCheck_iff,withValue_iff,observe_iff,
    evaluate_iff,parliament_iff,assessment_iff]
  grind

theorem defer_registry {c tx p scope}
    (h : ordinary c tx = true) (prior : c.captured = some p) (live : c.livePolicyPresent = true)
    (root : c.root = .ok scope) (ready : Priced c tx p scope)
    (refused : c.registry = some (true,.deferred)) : admit c tx = .deferred := by
  simp [admit,h,prior,live,root,(evaluate_iff ..).mpr ready,parliament,refused,observe,
    nextCheck,require,withValue]

/-- At instruction time only. This specialization has no bound assessment
and no outstanding protocol conversion exemption. A fresh policy decode
can defer the attempt even after successful transaction admission. -/
def record (c : Context) (t : Transfer) : Outcome :=
  optionalRead c.recordRegistry fun r =>
    require (r.valid = true) ▷
      match current c r with
      | none => .accepted
      | some p => require (t.source.definition ≠ p.asset ∨ t.quantity = 0 ∨
          t.source.account = t.destination)

theorem record_iff (c t) : record c t = .accepted ↔
    c.recordRegistry = .ok none ∨ ∃ r, c.recordRegistry = .ok (some r) ∧ r.valid = true ∧
      (∀ p, current c r = some p → t.source.definition = p.asset → 0 < t.quantity →
        t.source.account = t.destination) := by
  cases h : c.recordRegistry with
  | ok r =>
    cases r with
    | none => simp [record,optionalRead,h,observe]
    | some r =>
      cases hp : current c r <;>
        simp [record,optionalRead,h,observe,hp,nextCheck_iff,require_iff] <;> grind
  | _ => simp [record,optionalRead,h,observe]

end Fastpq.Security.ValidationFee
