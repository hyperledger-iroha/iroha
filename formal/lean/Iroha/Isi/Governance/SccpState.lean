import Iroha.Isi.Governance.Movement

/-!
# SCCP routes, messages and escrow positions

Amounts are Taira units; one unit is `unit` ledger units of the route's own asset
(`SCCP_ASSET_SCALE`, `escrow::route_asset`). Proof
verification against the light clients is the opaque `event` of the state: the normalized event a
source proof authenticates now, or nothing. The model assumes consistent materialized
pending counts and face totals, monotone liability time, selected risk accounting and
valid stored counters. At the transaction boundary the caller supplies the current
source cutoff, collateral and verifier support, and the release counters rotated to
the liability day. Unavailable execution prerequisites defer before a committed step.
-/

namespace Iroha.Isi.Governance.Sccp

/-- `10^(28-9)`: ledger units per Taira unit. -/
def unit : Nat := 10 ^ 19

/-- `SccpNetworkV1::is_attested`: Taira's own validators attest the events of Solana (domain 8). -/
def attested (network : Nat) : Bool := network == 8

/-- `solana_limits::RELEASE_DELAY_MS`: one liability day. -/
def attestedDelay : Nat := 86400000

inductive Activation where | staged | bidirectional | paused | inboundOnly | retired
  deriving DecidableEq

def Activation.settles : Activation → Bool
  | .bidirectional | .inboundOnly => true
  | _ => false

def Activation.live : Activation → Bool
  | .bidirectional | .paused => true
  | _ => false

/-- `SccpRouteRevisionV1`, the fields transactions read. -/
structure Rev where
  activation : Activation
  liability : Nat
  cap : Nat
  nonce : Nat
  destinationPaused : Bool
  destinationFrozen : Bool
  quarantine : Bool
  /-- `forgery_held(store::forgery_max_generation)`. -/
  forged : Bool
  deployment : Nat
  deriving DecidableEq

structure Route where
  escrow : AccountId
  stranded : Nat
  revs : Table Nat Rev

inductive Reason where
  | disabled | notSettleable | held | shortfall | creditRefused | feeSink | leavesFull | refundDeferred
  deriving DecidableEq

inductive InStatus where
  | pending (r : Reason)
  | released (payout : Nat)
  | bounced (message payout : Nat)
  | stranded (payout : Nat)
  deriving DecidableEq

def InStatus.isPending : InStatus → Bool
  | .pending _ => true
  | _ => false

/-- A proven inbound burn. `recipient` and `sender` are opaque remote or Taira addresses. -/
structure InRec where
  network : Nat
  revision : Nat
  amount : Nat
  recipient : Nat
  sender : Nat
  fee : Nat
  status : InStatus
  deriving DecidableEq

inductive OutStatus where
  | recorded
  | voided (refund : Option Reason)
  | refunded
  | stranded
  deriving DecidableEq

structure OutRec where
  network : Nat
  revision : Nat
  nonce : Nat
  amount : Nat
  sender : AccountId
  recipient : Nat
  deadline : Nat
  status : OutStatus
  deriving DecidableEq

/-- `SccpReconciliationStateV1`. -/
structure Recon where
  closesAt : Nat
  forged : Nat
  rate : Option (Nat × Nat)
  settled : Nat
  deriving DecidableEq

/-- A normalized source event. -/
inductive Event where
  | transfer (deployment message : Nat)
  | void (deployment : Nat) (frozen : Bool) (first count : Nat) (message : Option Nat)
  | finalized (deployment message nonce : Nat) (amount : Option Nat)
  deriving DecidableEq

structure Params where
  enabled : Bool
  minOutbound : Nat
  ttl : Nat
  selfClaimFee : Nat

/-- Light-client subject revision, installed status (`none` when absent), and first
height of the newest recorded profile (zero for the genesis profile). -/
structure ProgressClient where
  revision : Nat
  frozen : Option Bool
  activationHeight : Nat

/-- `light_clients::progress_revision` of the route's source chain. The subject advances at
enactment, but the
old verifier cannot establish progress for the new profile until activation. -/
def ProgressClient.progressRevision (c : ProgressClient) (height : Nat) : Option Nat :=
  if c.frozen = some false ∧ c.activationHeight ≤ height ∧ 0 < c.revision then
    some c.revision
  else none

theorem ProgressClient.current {c : ProgressClient} {height revision : Nat}
    (h : c.progressRevision height = some revision) :
    c.frozen = some false ∧ c.activationHeight ≤ height ∧ 0 < c.revision ∧ revision = c.revision := by
  unfold progressRevision at h
  split at h
  · rename_i ready
    exact ⟨ready.1, ready.2.1, ready.2.2, (Option.some.inj h).symm⟩
  · contradiction

/-- Authenticated source block. TON uses the registering masterchain block. -/
structure SourcePoint where
  height : Nat
  hash : Nat
  time : Nat
  deriving DecidableEq

def SourcePoint.atOrBefore (a b : SourcePoint) : Bool :=
  decide (a = b ∨ (a.height < b.height ∧ a.time ≤ b.time))

structure State (P : Type) where
  height : Nat
  now : Nat
  params : Option Params
  /-- Degraded finality run of the committed parent. -/
  degraded : Nat
  routes : Table Nat Route
  inbound : Nat → Option InRec
  outbound : Nat → Option OutRec
  byNonce : Nat × Nat × Nat → Option Nat
  /-- Pending inbound and refund counts. -/
  pendingIn : Nat × Nat → Nat
  pendingOut : Nat × Nat → Nat
  /-- Pending refund amount per revision. -/
  refunds : Nat × Nat → Nat
  /-- Immutable backing and denominator when even the priority refund pool is short. -/
  refundShortfall : Nat × Nat → Option (Nat × Nat)
  /-- Admissible source height from the finalized cut or the two-clock catch-up check. -/
  cutoff : Nat × Nat → Option Nat
  finality : (network proof : Nat) → SourcePoint
  pinned : Nat × Nat → Option SourcePoint
  /-- Project the verified overlay of the route's source chain, including bundled advances.
  Routes that share a source chain read the same client, sets and checkpoints. -/
  sourceHead : (network proof : Nat) → Option SourcePoint
  checkpoint : (network proof height : Nat) → Option SourcePoint
  /-- `risk::check_new_exposure` projects executable completion paths, a fresh client
  with verifier support through the horizon and self-bond net of prior pending penalties.
  TON freshness requires the selected profile and current signing epoch. Original
  resource refusal defers execution outside this committed-state projection. -/
  exposure : Nat × Nat → Bool
  latestDeadline : Nat × Nat → Nat
  /-- Liability clock, grace, enrollment and total released over this day and the last.
  Refunds of an attested network are enrolled under their outbound message. -/
  clock : Nat
  grace : Nat
  unlock : Nat → Option Nat
  released : Nat × Nat → Nat
  pendingFace : Nat × Nat → Nat
  /-- The light client of the route's source chain (`SccpNetworkV1::source_chain`). -/
  client : (route : Nat) → ProgressClient
  frozenAt : Nat × Nat → Nat
  recon : Nat × Nat → Option Recon
  forgedMints : Nat × Nat × Nat → Bool
  /-- Leaves of the executing block. -/
  leaves : Nat
  /-- Active fast pauses at the block time. -/
  fastTaira : Nat → Bool
  fastDestination : Nat × Nat → Bool
  /-- `verify_source_proof` of a route against its source chain's accepted light client. -/
  event : (network proof : Nat) → Option Event
  /-- The light-client tables, and what they become when a proof's checkpoints are recorded. -/
  lc : Nat
  learned : (network proof : Nat) → Nat
  feeSink : Option AccountId
  /-- `executes_exempt_self_claim` for the transaction's authority. -/
  selfClaim : Bool
  pol : P

variable {P : Type}

/-- `verify_source_proof` records the checkpoints a verified proof authenticates. -/
def learn (n proof : Nat) (s : State P) : State P := { s with lc := s.learned n proof }

def slot : Slot (State P) P := ⟨State.pol, fun s p => { s with pol := p }⟩

/-- Recipient classification (`recipients::classify_*`). -/
inductive Class where
  | creditable (a : AccountId) (registered : Bool)
  | uncreditable
  deriving DecidableEq

structure Env (P : Type) where
  kernel : Kernel P
  /-- `sccp_route_asset_definition_id`: the asset a route escrows and pays. Two routes may share
  one or use different ones; nothing below assumes either. -/
  asset : (network : Nat) → AssetDefId
  /-- `SCCP_MESSAGES_MAX_PER_BLOCK_V1`. -/
  maxLeaves : Nat
  /-- Canonical payload and message identifier of an outbound record. -/
  messageId : (network nonce revision deadline amount : Nat) → AccountId → (recipient : Nat) → Nat
  classify : P → Ledger → (recipient : Nat) → Option Class
  /-- `recipients::classify_refund_sender`: a voided message's sender as its refund recipient.
  An absent multisig sender is classified as the registration of the controller record it kept
  (its binding, validation, algorithm and implementation checks); every other sender as
  `classify_account`: a single-key sender by its clear curve, an absent multisig or protocol
  sender by the registration precheck, which refuses it. -/
  classifyRefundSender : P → Ledger → AccountId → Option Class
  /-- `PreparedReleases::check`: the index of the first refused credit. -/
  refused : P → Ledger → (escrow : AccountId) → List (AccountId × Nat) → Option Nat
  /-- The escrow account's address as a remote recipient never appears: sender codec checks. -/
  validRecipient : (network deployment recipient : Nat) → Bool
  validSender : AccountId → Bool
  laneAmount : (amount network : Nat) → Bool

def rev (s : State P) (n r : Nat) : Option Rev := (s.routes.get n).bind (·.revs.get r)

def enabled (s : State P) : Bool := s.params.any Params.enabled

/-- `forgery_or_quarantine`. -/
def Rev.heldByForgery (r : Rev) : Bool := r.forged || r.quarantine

def reconciled (s : State P) (n r : Nat) : Bool := (s.recon (n, r)).any (·.rate.isSome)

/-- Claims close on retirement or a fixed rate. The catch-up bound and any
pinned prefix remain binding even after the earliest local closing time. -/
def admitsProof (s : State P) (n r proof : Nat) : Bool :=
  !reconciled s n r && (rev s n r).any (fun x => x.activation != .retired) &&
  (s.cutoff (n, r)).all (fun h => decide ((s.finality n proof).height ≤ h)) &&
  (s.pinned (n, r)).all (fun cut =>
    (s.finality n proof).atOrBefore cut &&
    (s.sourceHead n proof).all (fun tip => cut.atOrBefore tip || tip.atOrBefore cut) &&
    (s.checkpoint n proof cut.height).all (· == cut))

/-- `hold::taira`. -/
def tairaHold (s : State P) (n r : Nat) : Bool :=
  (rev s n r).any (fun x => !reconciled s n r && x.heldByForgery) || !enabled s ||
  (rev s n r).all (fun x => x.activation == .paused) || s.fastTaira n

/-- The hold a settlement decides before any effect. -/
def earlyHold (s : State P) (n r : Nat) (x : Rev) : Option Reason :=
  if !enabled s then some .disabled
  else if !x.activation.settles then some .notSettleable
  else if tairaHold s n r then some .held else none

/-! ## Writes -/

def setRev (s : State P) (n r : Nat) (f : Rev → Rev) : State P :=
  match s.routes.get n with
  | none => s
  | some t => match t.revs.get r with
    | none => s
    | some x => { s with routes := s.routes.set n { t with revs := t.revs.set r (f x) } }

def strand (s : State P) (n q : Nat) : State P :=
  match s.routes.get n with
  | none => s
  | some t => { s with routes := s.routes.set n { t with stranded := t.stranded + q } }

def debit (s : State P) (n r q : Nat) : State P := setRev s n r fun x => { x with liability := x.liability - q }
def credit (s : State P) (n r q : Nat) : State P := setRev s n r fun x => { x with liability := x.liability + q }

/-- Once both populations drain, move the rounding remainder to the stranded reserve.
Only route balances change. The value guard checks the aggregate bound. -/
def reserveResidual (s : State P) (n r : Nat) : State P :=
  let k := (n, r)
  let q := if reconciled s n r && s.pendingIn k == 0 && s.pendingOut k == 0 &&
      s.pendingFace k == 0 && s.refunds k == 0 then ((rev s n r).map Rev.liability).getD 0 else 0
  { s with routes := if q == 0 then s.routes else (debit (strand s n q) n r q).routes }

/-! ## Escrow positions and the value guard -/

/-- The balance of route `n`'s own asset held by its escrow. -/
def escrowKey (e : Env P) (n : Nat) (t : Route) : AssetKey := ⟨t.escrow, e.asset n, .global⟩

def liabilities (t : Route) : Nat := t.revs.sum (fun _ r => r.liability)

/-- `Σ liability + stranded`. -/
def backing (t : Route) : Nat := liabilities t + t.stranded

/-- `escrow_units`: whole Taira units of the route's asset in the `u128` domain. -/
def units (e : Env P) (l : Ledger) (n : Nat) (t : Route) : Option Nat :=
  let b := l.amount (escrowKey e n t)
  if b % unit = 0 ∧ b / unit ≤ u128Max then some (b / unit) else none

/-- `ValueGuard::capture`. -/
def captured (e : Env P) (l : Ledger) (s : State P) : Bool :=
  s.routes.all fun x => (units e l x.1 x.2).isSome && decide (backing x.2 ≤ u128Max)

/-- `ValueGuard::verify`: each route's escrow moved exactly with its backing, and no liability
grew past its cap. -/
def balanced (e : Env P) (l : Ledger) (s : State P) (l' : Ledger) (s' : State P) : Bool :=
  captured e l' s' && s.routes.all (fun x => (s'.routes.get x.1).isSome) &&
  s'.routes.all fun x =>
    let b := s.routes.get x.1
    let esc := (b.bind (units e l x.1)).getD 0
    let back := (b.map backing).getD 0
    decide ((units e l' x.1 x.2).getD 0 + back = esc + backing x.2) &&
    x.2.revs.all fun y =>
      let old := ((b.bind (·.revs.get y.1)).map Rev.liability).getD 0
      decide (y.2.liability ≤ old ∨ y.2.liability ≤ y.2.cap)

/-- A route whose escrow holds exactly its backing, in the route's own asset. -/
def covered (e : Env P) (l : Ledger) (n : Nat) (t : Route) : Prop := l.amount (escrowKey e n t) = backing t * unit

def Solvent (e : Env P) (w : World (State P)) : Prop :=
  ∀ n t, w.fam.routes.get n = some t → covered e w.ledger n t

theorem units_covered {e : Env P} {l : Ledger} {n : Nat} {t : Route} {q : Nat} (h : units e l n t = some q) :
    l.amount (escrowKey e n t) = q * unit := by
  unfold units at h
  simp only at h
  split at h
  · rename_i hc
    cases h
    have := Nat.div_add_mod (l.amount (escrowKey e n t)) unit
    rw [hc.1, Nat.add_zero, Nat.mul_comm] at this
    exact this.symm
  · cases h

end Iroha.Isi.Governance.Sccp
