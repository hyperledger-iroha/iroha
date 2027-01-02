import Iroha.Isi.Governance.SccpGuard

/-!
# Settling proven inbound messages (`settle.rs`)

`decideInbound` is the pure decision of `settle_inbound` over the current state; `settleInbound`
applies it. The registration of a new recipient is the ledger's account event; the other tables an
ordinary `Register<Account>` writes belong to the account family.
-/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

/-- What a settlement attempt does. -/
inductive Decision where
  | refuse (e : Err)
  /-- Keep the record pending with this reason; `new` was registered by the attempt. -/
  | hold (r : Reason) (new : Option AccountId)
  /-- A reconciled claim worth nothing. -/
  | zero
  | release (new : Option AccountId) (payout : Nat) (credits : List (AccountId × Nat))
  | strand (payout : Nat)
  | bounce (target payout : Nat)
  deriving DecidableEq

/-- `claim_payout`: `none` is an invalid stored rate. -/
def reconPayout (s : State P) (n r face liability : Nat) : Option (Option Nat) :=
  match (s.recon (n, r)).bind Recon.rate with
  | none => some none
  | some (b, d) => (payout b d face (liability - s.refunds (n, r))).map some

/-- `bounce_target`. -/
def bounceTarget (s : State P) (n r q : Nat) : Nat :=
  let live := ((s.routes.get n).map (fun t => t.revs.filter (fun e => e.2.activation == .bidirectional))).getD []
  match live.head? with
  | some (i, x) => if !x.quarantine && !tairaHold s n i && decide (x.liability + q ≤ x.cap) then i else r
  | none => r

/-- `release_credits`: net to the recipient, fee to the sink, one credit when they coincide. -/
def credits (a : AccountId) (net : Nat) (sink : Option AccountId) (fee : Nat) : List (AccountId × Nat) :=
  if sink = some a then [(a, net + fee)] else
    (if 0 < net then [(a, net)] else []) ++
    (match sink with | some k => if 0 < fee then [(k, fee)] else [] | none => [])

/-- The release branch: fee sink, registration, credit precheck. -/
def decideRelease (e : Env P) (s : State P) (l : Ledger) (m : InRec) (t : Route) (q : Nat) (a : AccountId)
    (registered : Bool) : Decision :=
  let fee := min m.fee q
  let net := q - fee
  if fee ≠ 0 ∧ s.feeSink = none then .refuse .policy
  else if fee ≠ 0 ∧ (s.feeSink.any l.account) = false then .hold .feeSink none
  else
    let sink := if fee = 0 then none else s.feeSink
    let cs := credits a net sink fee
    let new := if 0 < net ∧ registered = false then some a else none
    match e.refused s.pol l t.escrow cs with
    | some i => .hold (if i = 0 ∧ (0 < net ∨ sink = some a) then .creditRefused else .feeSink) new
    | none => .release new q cs

/-- The bounce branch: leaf capacity, quarantined fallback, or a new outbound message. The locked
value is already counted on the revision it leaves, so its move adds no exposure of its own. -/
def decideBounce (e : Env P) (s : State P) (n r q : Nat) : Decision :=
  let candidate := bounceTarget s n r q
  let t := if candidate != r && !s.exposure (n, candidate) 0 then r else candidate
  if e.maxLeaves ≤ s.leaves then .hold .leavesFull none
  else if (rev s n t).any Rev.quarantine then .strand q
  else if (rev s n t).any Rev.forged then .refuse .policy
  else .bounce t q

/-- `MIN_RELEASE_BACKING`: ten thousand whole units. -/
def minReleaseBacking : Nat := 10000 * 1000000000

/-- `ReleaseBacking::units`: what the revision had locked when the paced days began, never less
than the floor and never more than the deployment's cap. -/
def releaseBacking (liability cap released : Nat) : Nat :=
  min (max (liability + released) minReleaseBacking) cap

/-- The first tenth of the backing is available before the liability-clock grace expires. -/
def releaseAllowed (s : State P) (i n r liability cap q : Nat) : Bool :=
  (s.unlock i).any fun unlock =>
    let whole := releaseBacking liability cap (s.released (n, r))
    decide (s.released (n, r) + q ≤ if unlock ≤ s.clock then whole else whole / 10)

/-- Paced releases of the last two days never pass the deployment's cap. -/
theorem releaseAllowed_cap {s : State P} {i n r liability cap q : Nat}
    (h : releaseAllowed s i n r liability cap q = true) : s.released (n, r) + q ≤ cap := by
  unfold releaseAllowed at h
  obtain ⟨unlock, _, hle⟩ := (Option.any_eq_true ..).1 h
  have hw : releaseBacking liability cap (s.released (n, r)) ≤ cap := Nat.min_le_right _ _
  have := of_decide_eq_true hle
  split at this
  · exact Nat.le_trans this hw
  · exact Nat.le_trans this (Nat.le_trans (Nat.div_le_self _ _) hw)

/-- `settle_inbound` up to its effect. -/
def decideInbound (e : Env P) (s : State P) (l : Ledger) (i : Nat) : Decision :=
  match s.inbound i with
  | none => .refuse .notFound
  | some m =>
    if !m.status.isPending then .refuse .policy else
    match s.routes.get m.network, rev s m.network m.revision with
    | some t, some x =>
      match earlyHold s m.network m.revision x with
      | some r => .hold r none
      | none =>
        match reconPayout s m.network m.revision m.amount x.liability with
        | none => .refuse .malformed
        | some p =>
          let q := p.getD m.amount
          if p = some 0 then .zero
          else if x.liability < q then .hold .shortfall none
          else if !releaseAllowed s i m.network m.revision x.liability x.cap q then .hold .held none
          else match e.classify s.pol l m.recipient with
            | none => .refuse .policy
            | some (.creditable a reg) => decideRelease e s l m t q a reg
            | some .uncreditable => decideBounce e s m.network m.revision q
    | _, _ => .refuse .notFound

/-! ## Effects -/

def setIn (s : State P) (i : Nat) (m : InRec) (st : InStatus) : State P :=
  let k := (m.network, m.revision)
  let q := match st with
    | .released q | .bounced _ q | .stranded q => q
    | .pending _ => 0
  { s with inbound := put s.inbound i (some { m with status := st })
           unlock := if st.isPending then s.unlock else put s.unlock i none
           pendingFace := if st.isPending then s.pendingFace else put s.pendingFace k (s.pendingFace k - m.amount)
           released := put s.released k (s.released k + q) }

def decPending (s : State P) (n r : Nat) : State P :=
  { s with pendingIn := put s.pendingIn (n, r) (s.pendingIn (n, r) - 1) }

/-- `claim_settled`: face accounting advances only when a reconciled claim leaves `Pending`. -/
def claim (s : State P) (n r face : Nat) : State P :=
  match s.recon (n, r) with
  | some c => if c.rate.isSome then
      let c' := { c with settled := c.settled + face }
      reserveResidual { s with recon := put s.recon (n, r) (some c') } n r else s
  | none => s

/-- Credits out of route `n`'s escrow, each in the route's asset. -/
def payAll (e : Env P) (n : Nat) (esc : AccountId) : List (AccountId × Nat) → Prog (State P) Unit
  | [] => pure ()
  | c :: cs => do
    transfer e.kernel slot .sccpRelease esc ⟨esc, e.asset n, .global⟩ ⟨c.1, e.asset n, .global⟩ (c.2 * unit)
    payAll e n esc cs

/-- `plan` and `write_planned` of an outbound record. -/
def outboundOk (e : Env P) (s : State P) (n r q : Nat) (sender : AccountId) (recipient : Nat) : Bool :=
  (rev s n r).any (fun x => !x.heldByForgery && decide (x.nonce + 1 ≤ u64Max)) && s.params.isSome &&
  s.params.all (fun p => decide (s.now + p.ttl ≤ u64Max)) && e.validSender sender &&
  decide (s.leaves < e.maxLeaves) &&
  (s.outbound (e.messageId n (((rev s n r).map Rev.nonce).getD 0) r
    (s.now + (s.params.map Params.ttl).getD 0) q sender recipient)).isNone

def outId (e : Env P) (s : State P) (n r q : Nat) (sender : AccountId) (recipient : Nat) : Nat :=
  e.messageId n (((rev s n r).map Rev.nonce).getD 0) r (s.now + (s.params.map Params.ttl).getD 0) q
    sender recipient

def writeOutbound (e : Env P) (n r q : Nat) (sender : AccountId) (recipient : Nat) (s : State P) : State P :=
  let nonce := ((rev s n r).map Rev.nonce).getD 0
  let i := outId e s n r q sender recipient
  let o : OutRec := ⟨n, r, nonce, q, sender, recipient, s.now + (s.params.map Params.ttl).getD 0, .recorded⟩
  let s := setRev s n r fun x => { x with nonce := x.nonce + 1 }
  { s with
    leaves := s.leaves + 1
    latestDeadline := put s.latestDeadline (n, r) (max (s.latestDeadline (n, r)) o.deadline)
    byNonce := put s.byNonce (n, r, nonce) (some i)
    outbound := put s.outbound i (some o) }

/-- The table effect of a decision on message `i = m`. -/
def inboundAfter (e : Env P) (i : Nat) (m : InRec) (d : Decision) (s : State P) : State P :=
  let n := m.network
  let r := m.revision
  match d with
  | .refuse _ => s
  | .hold x _ => setIn s i m (.pending x)
  | .zero => claim (setIn (decPending s n r) i m (.released 0)) n r m.amount
  | .release _ q _ => claim (setIn (decPending (debit s n r q) n r) i m (.released q)) n r m.amount
  | .strand q => claim (setIn (decPending (debit (strand s n q) n r q) n r) i m (.stranded q)) n r m.amount
  | .bounce t q =>
    let esc := ((s.routes.get n).map Route.escrow).getD ⟨0⟩
    let s' := writeOutbound e n t q esc m.sender (credit (debit s n r q) n t q)
    claim (setIn (decPending s' n r) i m (.bounced (outId e s n t q esc m.sender) q)) n r m.amount

/-- Checks an effect needs beyond its decision (counters and the bounce plan). -/
def effectChecks (e : Env P) (m : InRec) (d : Decision) (s : State P) : List (Bool × Err) :=
  let n := m.network
  let r := m.revision
  match d with
  | .refuse x => [(false, x)]
  | .hold .. => []
  | .zero | .release .. => [(decide (1 ≤ s.pendingIn (n, r)), .arithmetic)]
  | .strand q => [(decide (1 ≤ s.pendingIn (n, r)), .arithmetic),
      ((s.routes.get n).any (fun t => decide (t.stranded + q ≤ u128Max)), .arithmetic)]
  | .bounce t q => [(outboundOk e s n t q (((s.routes.get n).map Route.escrow).getD ⟨0⟩) m.sender, .policy),
      (decide (1 ≤ s.pendingIn (n, r)), .arithmetic),
      ((rev (debit s n r q) n t).any (fun x => decide (x.liability + q ≤ u128Max)), .arithmetic)]

def newAccount : Decision → List AccountId
  | .hold _ (some a) => [a]
  | .release (some a) _ _ => [a]
  | _ => []

def register : List AccountId → Prog (State P) Unit
  | [] => pure ()
  | a :: as => do
    ledger (.account a true)
    register as

def payouts : Decision → List (AccountId × Nat)
  | .release _ _ cs => cs
  | _ => []

/-- `settle_inbound`; the returned flag is whether the record or its recipient changed. -/
def settleInbound (e : Env P) (i : Nat) : Prog (State P) Bool := do
  let w ← view
  let m ← expect (w.fam.inbound i) .notFound
  let d := decideInbound e w.fam w.ledger i
  checkAll (effectChecks e m d w.fam)
  register (newAccount d)
  payAll e m.network (((w.fam.routes.get m.network).map Route.escrow).getD ⟨0⟩) (payouts d)
  modifyFam (inboundAfter e i m d)
  pure (match d with
    | .hold r new => m.status != .pending r || new.isSome
    | _ => true)

end Iroha.Isi.Governance.Sccp
