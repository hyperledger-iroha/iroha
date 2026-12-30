import Iroha.Isi.Governance.Economic

/-! Pinned order transitions and their ordered cash instructions, before publication. -/

namespace Iroha.Isi.Governance.Economic

/-- Expiry and recovery need no role. Recovery still debits its signer. -/
def role (r : Request) (m : Terms) (l : Loan) : Bool :=
  let a := r.signer
  match r.action with
  | .quote _ | .refuse _ => l.c.providers.contains a
  | .decline | .choose _ | .payFee => a == l.c.producer
  | .approve .. => (l.approvers m).contains a
  | .subscribe => l.selected == some a
  | .reserve | .start | .release _ | .workout _ => a == m.manager
  | .deposit | .repay _ => a == l.c.producer || a == l.c.buyer
  | .inspect _ => a == l.c.inspector
  | .dispute .. => [l.c.producer, l.c.supplier, l.c.buyer].contains a || l.selected == some a
  | .resolve _ => a == m.appeal
  | .reconcile .. => a == m.custodian
  | .writeOff .. => a == m.auditor
  | .expire | .recover .. => true
  | _ => false

def newRisk : Action → Bool
  | .quote _ | .choose _ | .approve .. | .subscribe | .reserve => true
  | _ => false

def Loan.edit (l : Loan) (id : Nat) (f : Row → Option Row) : Option Loan := do
  guard (l.stage == .working)
  let old ← l.rows.find? (·.claim.id == id)
  guard old.open_
  let next ← f old
  return { l with rows := l.rows.map (fun r => if r.claim.id == id then next else r) }

def inspect (l : Loan) (h : Nat) (p : Inspection) (resolve : Bool) : Option Loan :=
  l.edit p.claim fun r => do
    guard (p.evidence != 0 && p.condition == r.claim.condition && h ≥ r.claim.earliest)
    guard r.resolution.isNone
    if resolve then
      guard r.objection.isSome
      return { r with resolution := some p }
    guard r.inspection.isNone
    return { r with inspection := some p }

def firstDeadline (l : Loan) := l.c.schedule.head?.map (·.deadline)

def collect (m : Terms) (l : Loan) (n : Nat) : Option (List Cash) := do
  if n == 0 then return []
  if m.funding == .productive then return [.retire n]
  return [.pay (← l.selected) n]

def pool (m : Terms) (l : Loan) := if m.funding == .subscribed then l.c.principal else 0

/-- Subscription and reservation share the last height at which the order can be reserved. -/
def reserveUntil (m : Terms) (l : Loan) : Option Nat := do
  let first ← l.c.schedule.head?
  let limit := min m.review (min l.c.titleUntil first.earliest)
  if l.stage == .selected then
    return min limit (← l.offer).validUntil
  return limit

def expire (b : Book) (m : Terms) (l : Loan) (h : Nat) : Option (Loan × List Cash) := do
  if l.stage == .quoting || l.stage == .selected then
    guard (b.withdrawn m || b.current != m || h > (← reserveUntil m l))
    let n := pool m l + l.protection
    let refund ← if l.subscribed && n > 0 then
        l.selected.map (fun p => [Cash.pay p n])
      else some []
    return ({ l with stage := .closed, protection := 0 }, refund)
  guard (l.stage == .reserved || l.stage == .working)
  let startLapsed := l.stage == .reserved && h > (← firstDeadline l)
  let cancel := fun r : Row => r.open_ && (b.withdrawn m || startLapsed || h > r.claim.deadline) &&
    (r.objection.isNone || r.resolution.isSome) && !r.settlement.any (·.1 == .pending)
  let n := ((l.rows.filter cancel).map (·.claim.amount)).sum
  guard (0 < n && n ≤ l.undrawn)
  let rows := l.rows.map fun r => if cancel r then {r with cancelled := true} else r
  let done := n == l.undrawn
  let refund ← if m.funding == .productive then some []
    else l.selected.map (fun p => [Cash.pay p n])
  let deposits := if done && l.stage == .reserved then
      (if l.ownerPaid then [Cash.pay l.c.producer l.c.own] else []) ++
      (if l.buyerPaid then [Cash.pay l.c.buyer l.c.deposits] else [])
    else []
  return ({ l with rows, undrawn := l.undrawn - n, stage := if done then .current else l.stage },
    refund ++ deposits)

/-- A release is bounded by the claim, even after an appeal. -/
def release (b : Book) (m : Terms) (l : Loan) (h id : Nat) : Option (Loan × List Cash) := do
  guard (!b.withdrawn m && !b.suspended && h ≤ m.expires && h ≤ l.c.titleUntil)
  let row ← l.rows.find? (·.claim.id == id)
  let n := row.claim.amount
  guard (row.claim.earliest ≤ h && h ≤ row.claim.deadline && n ≤ l.undrawn && row.releasable)
  let next ← l.edit id (fun r => some { r with paid := true })
  let leg := if m.funding == .productive then Cash.issue l.c.supplier n else .pay l.c.supplier n
  return ({ next with
    undrawn := l.undrawn - n, outstanding := l.outstanding + n
    stage := if n == l.undrawn then .current else .working }, [leg])

def decideOrder (e : Env) (r : Request) (b : Book) (m : Terms) (l : Loan) :
    Option (Loan × List Cash) := do
  let a := r.signer
  let h := e.height
  let c := l.c
  let quoting := l.stage == .quoting && h ≤ c.quoteUntil &&
    (l.quotes.lookup a).isNone && (l.refusals.lookup a).isNone
  guard (r.business == c.order && r.mandate == c.mandate && r.prior == l.revision)
  guard (!newRisk r.action || (b.current == m && b.admits h))
  if r.action == .deposit || r.action == .start then
    guard (!b.withdrawn m && !b.suspended && h ≤ m.expires)
  guard (role r m l)
  match r.action with
  | .quote q =>
    guard (quoting && q.application == c.id && q.rights == c.rights && q.group != 0)
    guard (!c.groups.contains q.group && !l.quotes.any (·.2.group == q.group))
    guard (q.evidence != 0 && q.fx != some 0 && q.dealer ≥ c.dealer && q.fee ≤ m.feeCap)
    guard (q.validUntil ≥ c.quoteUntil && q.protection ≤ c.principal)
    return ({ l with quotes := (a, q) :: l.quotes }, [])
  | .refuse reason =>
    guard (quoting && reason != 0)
    return ({ l with refusals := (a, reason) :: l.refusals }, [])
  | .decline =>
    guard (l.stage == .quoting || (l.stage == .selected && !l.subscribed))
    return ({ l with stage := .closed }, [])
  | .choose p =>
    guard (l.stage == .quoting && h > c.quoteUntil && l.quotes.length + l.refusals.length ≥ 2)
    let q ← l.quotes.lookup p
    guard (h ≤ q.validUntil && h ≤ (← reserveUntil m l))
    return ({ l with selected := some p, stage := .selected }, [])
  | .approve selection evidence =>
    guard (l.stage == .selected && evidence != 0 && (l.approvals.lookup a).isNone)
    guard (selection == e.selection c (← l.selected) (← l.offer))
    return ({ l with approvals := (a, evidence) :: l.approvals }, [])
  | .subscribe =>
    guard (l.stage == .selected && !l.subscribed && h ≤ (← reserveUntil m l))
    guard ((l.approvers m).all fun p => (l.approvals.lookup p).isSome)
    let stake := (← l.offer).protection
    let n := pool m l + stake
    return ({l with subscribed := true, protection := stake}, if n == 0 then [] else [.lock n])
  | .reserve =>
    guard (l.stage == .selected && l.subscribed && h ≤ (← reserveUntil m l))
    guard (m.funding == .productive || m.funding == .subscribed)
    return ({ l with undrawn := c.principal, stage := .reserved }, [])
  | .deposit =>
    guard (l.stage == .reserved && h ≤ (← firstDeadline l))
    if a == c.producer then
      guard (!l.ownerPaid && c.own > 0)
      return ({ l with ownerPaid := true }, [.lock c.own])
    guard (!l.buyerPaid && c.deposits > 0)
    return ({ l with buyerPaid := true }, [.lock c.deposits])
  | .start =>
    guard (l.stage == .reserved && h ≤ (← firstDeadline l))
    guard ((l.ownerPaid || c.own == 0) && (l.buyerPaid || c.deposits == 0))
    let n := c.own + c.deposits
    return ({ l with stage := .working }, if n == 0 then [] else [.pay c.supplier n])
  | .inspect p => return (← inspect l h p false, [])
  | .resolve p => return (← inspect l h p true, [])
  | .dispute id objection =>
    guard (l.selected.isSome && objection != 0)
    let next ← l.edit id fun row => do
      guard row.objection.isNone
      return { row with objection := some objection }
    return (next, [])
  | .reconcile id status evidence =>
    guard (evidence != 0)
    let next ← l.edit id fun row => do
      guard (row.settlement.all (·.1 == .pending))
      guard (status != .expired || h > row.claim.deadline)
      return { row with settlement := some (status, evidence) }
    return (next, [])
  | .release id => release b m l h id
  | .expire => expire b m l h
  | .repay n =>
    guard ([Stage.current, .workout, .working].contains l.stage && n > 0 && n ≤ l.outstanding)
    return ({ l with outstanding := l.outstanding - n }, .lock n :: (← collect m l n))
  | .payFee =>
    guard (l.stage == .current && l.outstanding == 0)
    let fee := (← l.offer).fee
    guard (fee > 0)
    return ({ l with stage := .closed }, [.lock fee, .pay (← l.selected) fee])
  | .workout evidence =>
    guard (l.stage == .current && l.outstanding > 0 && h > c.due && evidence != 0)
    return ({ l with stage := .workout, workout := some evidence }, [])
  | .writeOff valuation n amount =>
    guard (l.stage == .workout && valuation != 0 && n == l.outstanding && amount == min n l.protection)
    return ({ l with
      stage := .impaired, lost := n - amount, loss := some r.operation
      outstanding := 0, protection := l.protection - amount }, ← collect m l amount)
  | .recover loss n =>
    guard (l.stage == .impaired && l.loss == some loss && n > 0 && n ≤ l.lost - l.recovered)
    return ({l with recovered := l.recovered + n}, .lock n :: (← collect m l n))
  | _ => none

def finish (l : Loan) (legs : List Cash) : Option (Loan × List Cash) := do
  if l.outstanding != 0 || l.undrawn != 0 ||
      ![Stage.current, .workout, .impaired].contains l.stage then return (l, legs)
  let refund ← if l.protection > 0 then l.selected.map (fun p => [Cash.pay p l.protection])
    else some []
  let mut stage := l.stage
  if stage == .impaired then
    if l.recovered == l.lost then stage := .closed
  else
    stage := if (← l.offer).fee == 0 || l.rows.any (·.cancelled) then .closed else .current
  return ({ l with protection := 0, stage }, legs ++ refund)

end Iroha.Isi.Governance.Economic
