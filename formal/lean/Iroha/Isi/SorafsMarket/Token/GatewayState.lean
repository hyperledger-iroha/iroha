import Iroha.Isi.SorafsMarket.Token.GatewayLease

/-!
# Stream-token gateway: native reputation delivery, policy configuration and the mutation chain

The reputation journal and recorder policies belong to the reputation family. This family reads them
through `active`, `policyAt`, `journal` and the delivery predicates, and writes only delivery sources,
delivery states and the source-time watermark.
-/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

structure RPolicy where
  digest : Nat
  recorder : AccountId
  deriving DecidableEq, Repr

/-- Permanent source of one native delivery; `intent` says whether an append was derived. -/
structure Source where
  record : Record
  request : Nat
  exec : Exec
  policy : RPolicy
  intent : Bool
  deriving DecidableEq, Repr

structure State where
  op : Opaque
  network : Nat
  gws : Table Nat Gw
  sources : Table (Nat × Nat) Source
  dstates : Table (Nat × Nat) DState
  watermark : Option Nat
  /-- Record shape under its own qualification. -/
  shapeOk : Record → Bool
  sourceDigest : Source → Nat
  /-- Active recorder policy, and the policy governing one source time. -/
  active : Option RPolicy
  policyAt : Nat → Option RPolicy
  /-- Capacity declaration, owner binding and registered owner of a provider. -/
  providerOk : Nat → Bool
  /-- The delivery recipe derives and fits its frame. -/
  intentOk : Record → RPolicy → Bool
  /-- Journal sequence of the derived append, if it was applied. -/
  journal : Source → Option Nat
  /-- A delivered, expired or cancelled disposition agrees with journal and policy history. -/
  delivered : Source → Disp → Bool
  /-- `Intent::expired_at` at a height and time. -/
  expiredAt : Source → Nat → Nat → Bool
  cancelled : Source → Disp → Bool

def Record.slot (r : Record) : Nat × Nat := (r.admitted.gateway, r.seq)

/-- The disposition is consistent with its source and the journal. -/
def State.disposed (s : State) (x : Source) (d : Disp) : Bool :=
  match d with
  | .pending => x.intent && (s.journal x).isNone
  | .excluded => !x.intent && (s.journal x).isNone
  | .delivered .. => x.intent && s.delivered x d
  | .expired e => x.intent && (s.journal x).isNone && !x.exec.after e &&
      decide (x.exec.at_ ≤ e.at_) && s.expiredAt x e.height e.at_
  | .cancelled .. => x.intent && (s.journal x).isNone && s.cancelled x d

/-- `stream_token_delivery::read`. -/
def State.delivery (s : State) (g : Gw) (r : Record) : Option (Source × DState) := do
  let a ← g.admissions.get r.seq
  chk (a.record == r)
  let x ← s.sources.get r.slot
  chk (x.record == a.record && x.exec == a.exec && x.request == s.op.requestDigest a.request &&
    x.intent == r.status.counts)
  chk (s.active.isSome && s.policyAt r.validated == some x.policy &&
    s.watermark.any (fun m => decide (r.validated ≤ m)))
  let d ← s.dstates.get r.slot
  chk (d.source == s.sourceDigest x && s.disposed x d.disp)
  some (x, d)

def Record.source (r : Record) (s : State) (q : Request) (e : Exec) (p : RPolicy) : Source :=
  ⟨r, s.op.requestDigest q, e, p, r.status.counts⟩

/-- `prepare_admission`: the permanent source, its initial disposition and the watermark. -/
def State.deliver (s : State) (may : AccountId → Bool) (e : Exec) (q : Request) (r : Record) :
    Option State := do
  chk ((s.sources.get r.slot).isNone && (s.dstates.get r.slot).isNone)
  chk s.active.isSome
  let p ← s.policyAt r.validated
  chk (!r.status.counts || s.providerOk r.provider && may p.recorder && s.intentOk r p)
  some { s with
    sources := s.sources.put r.slot (r.source s q e p)
    dstates := s.dstates.put r.slot ⟨s.sourceDigest (r.source s q e p),
      if r.status.counts then .pending else .excluded⟩
    watermark := some (max (s.watermark.getD 0) r.validated) }

/-- `prepare_acknowledgement`: a live pending delivery cannot be acknowledged; an expired one becomes
terminal. -/
def State.ackState (s : State) (g : Gw) (e : Exec) (r : Record) : Option (State × DState) := do
  let x ← s.delivery g r
  if x.2.disp = .pending then do
    chk (s.expiredAt x.1 e.height e.at_)
    some ({ s with dstates := s.dstates.put r.slot ⟨x.2.source, .expired e⟩ }, ⟨x.2.source, .expired e⟩)
  else some (s, x.2)

/-- What a cancellation may do: terminalize Pending, or nothing. -/
def Disp.cancel (d : Disp) (pol : Nat) (q : Qual) (reason : Nat) (e : Exec) : Option (Option Disp) :=
  match d with
  | .pending => some (some (.cancelled pol q reason e))
  | .delivered .. => some none
  | .cancelled p _ y _ => if p = pol ∧ y = reason then some none else none
  | _ => none

/-- `prepare_cancellation`. -/
def State.cancel (s : State) (g : Gw) (e : Exec) (q : Qual) (r : Record) (pol reason : Nat) :
    Option State := do
  let p ← s.active
  chk (p.digest == pol)
  let x ← s.delivery g r
  let d ← x.2.disp.cancel pol q reason e
  some (match d with
    | none => s
    | some y => { s with dstates := s.dstates.put r.slot ⟨x.2.source, y⟩ })

/-! ## Configuration -/

/-- A first policy opens the namespace. -/
def Gw.create (o : Opaque) (r : PolicyRec) : Gw :=
  ⟨[(1, r)], 1, r.policy.qual.digest, o.policyRec r, {}, 0, [], [], [], [], [], [], [], [], [], []⟩

def Gw.replace (o : Opaque) (g : Gw) (r : PolicyRec) : Gw :=
  { g with
    policies := g.policies.put r.policy.qual.revision r
    prev := r.policy.qual.revision
    pdig := r.policy.qual.digest
    precDig := o.policyRec r }

/-- The retained successor of an older revision is this very request by this account. -/
def Gw.reconfigured (o : Opaque) (g : Gw) (p : Policy) (rev dig instr : Nat) (a : AccountId) : Bool :=
  decide (rev < g.prev) && (g.policyRec o (rev + 1)).any (fun r =>
    (if rev = 0 then dig == 0 else (g.policyRec o rev).any (fun x => x.policy.qual.digest == dig)) &&
    r.policy == p && r.instr == instr && r.exec.by_ == a)

/-- `storage::configure`. -/
def configure (o : Opaque) (g : Option Gw) (p : Policy) (rev dig instr : Nat) (e : Exec) :
    Option Gw :=
  match g with
  | none =>
    if rev = 0 ∧ dig = 0 ∧ p.qual.revision = 1 ∧ instr ≠ 0 then
      some (Gw.create o ⟨p, 0, instr, e⟩) else none
  | some g => do
    chk (instr != 0)
    let r ← g.current o
    chk (g.precedes r e)
    if g.prev = rev ∧ g.pdig = dig then do
      chk (p.replaces o r.policy && (g.policies.get p.qual.revision).isNone)
      some (g.replace o ⟨p, g.precDig, instr, e⟩)
    else do
      chk (g.reconfigured o p rev dig instr e.by_)
      some g

/-! ## The mutation chain -/

/-- The mutation record of one transition. -/
def Gw.mutation (g0 : Gw) (e : Exec) (instr : Nat) (h : Head) : Mut :=
  ⟨g0.mdig, g0.prev, g0.pdig, g0.precDig, instr, e, g0.head, h⟩

def Gw.stamp (g0 g : Gw) (e : Exec) : Head :=
  { g.head with revision := g0.head.revision + 1, last := e.at_ }

/-- `prepare_delta`: one adjacent head revision, or nothing for a replay. -/
def Gw.settle (o : Opaque) (g0 : Gw) (r : PolicyRec) (e : Exec) (instr : Nat) (g : Option Gw) :
    Option Gw := do
  chk (instr != 0 && (r.policy.operators.map Prod.fst).contains e.by_ && g0.precedes r e)
  match g with
  | none => some g0
  | some g => do
    chk (decide (g0.head.revision + 1 ≤ u64Max) && (g0.stamp g e).valid &&
      decide (g0.head.high ≤ g.head.high) && decide (g0.head.acked ≤ g.head.acked))
    chk (g0.mutations.get (g0.head.revision + 1)).isNone
    some { g with
      head := g0.stamp g e
      mdig := o.mutRec (g0.mutation e instr (g0.stamp g e))
      mutations := g0.mutations.put (g0.head.revision + 1) (g0.mutation e instr (g0.stamp g e)) }

end Iroha.Isi.SorafsMarket.Token.Gateway
