import Iroha.Isi.SorafsMarket.Token.CustodyTypes

/-!
# Stream-token operation authority: the journal and its reader

Digests and the canonical intent are opaque. Fences, reservations, the single active operation, audit
succession, custody eligibility and every index are exact.
-/

namespace Iroha.Isi.SorafsMarket.Token.Authority

structure Audit where
  seq : Nat
  digest : Nat
  deriving DecidableEq, Repr

/-- `StreamTokenReviewedV1`: the reviewed signing request and its intent. -/
structure Reviewed where
  id : Nat
  binding : Nat
  /-- Enrollment record digest and control digest the request was reviewed against. -/
  custody : Nat
  control : Nat
  issued : Nat
  expires : Nat
  prev : Audit
  deriving DecidableEq, Repr

structure Reservation where
  id : Nat
  fence : Nat
  expires : Nat
  deriving DecidableEq, Repr

inductive Outcome where
  | reserved
  | completed (audit : Audit) (response sigs at_ : Nat)
  | expired
  deriving DecidableEq, Repr

/-- `StreamTokenExecutionV1`. -/
structure Exec where
  height : Nat
  tx : Nat
  entry : Nat
  index : Nat
  at_ : Nat
  by_ : AccountId
  deriving DecidableEq, Repr

/-- `StreamTokenNativeOperationV1`. -/
structure Row where
  provider : Nat
  crev : Nat
  cdig : Nat
  reviewed : Reviewed
  reservation : Reservation
  outcome : Outcome
  reserved : Exec
  terminal : Option Exec
  deriving DecidableEq, Repr

structure Rec where
  revision : Nat
  pred : Nat
  req : Nat
  row : Row
  deriving DecidableEq, Repr

/-- `OperationHeadV1`. -/
structure Head where
  revision : Nat
  digest : Nat
  fence : Nat
  audit : Audit
  active : Option Nat
  total : Nat
  deriving DecidableEq, Repr

def Head.empty : Head := ⟨0, 0, 0, ⟨0, 0⟩, none, 0⟩

structure Opaque where
  /-- Intent action, digests, payload size of one reviewed request. -/
  intent : Reviewed → Bool
  digest : Rec → Nat
  /-- Attestation window of a governed policy. -/
  from_ : Custody.Policy → Nat
  until_ : Custody.Policy → Nat
  /-- `stream_token_binding_digest_v1`. -/
  binding : Custody.Policy → Nat
  /-- The single-key account of a public key. -/
  keyAccount : Nat → AccountId
  /-- Reservation identifier. -/
  reservation : Nat → Reviewed → Nat → Nat → Nat → Exec → Nat
  /-- The committed block at this height has its certified identity. -/
  committed : Nat → Bool
  /-- Certified context of a committed block. -/
  context : Nat → Nat

structure State where
  op : Opaque
  network : Nat
  custody : Custody.State
  heads : Table Nat Head
  recs : Table (Nat × Nat) Rec
  admissions : Table (Nat × Nat) Nat
  slots : Table (Nat × Nat) Nat

/-- `validate_stream_token_reviewed_claim_v1`. -/
def Reviewed.valid (r : Reviewed) (o : Opaque) (audit : Audit) : Bool :=
  r.id != 0 && r.binding != 0 && r.custody != 0 && r.control != 0 && r.issued != 0 &&
  decide (r.issued < r.expires) && o.intent r && r.prev == audit

/-- Strictly later position. -/
def Exec.after (x y : Exec) : Bool :=
  decide (y.height < x.height) || x.height == y.height && (decide (y.entry < x.entry) ||
    x.entry == y.entry && decide (y.index < x.index))

/-- `validate_stream_token_complete_claim_v1`. -/
def completeOk (r : Reviewed) (s : Reservation) (a : Audit) (response sigs at_ : Nat) : Bool :=
  s.id != 0 && s.fence != 0 && s.expires != 0 && decide (r.issued ≤ at_) && decide (at_ < s.expires) &&
  decide (at_ < r.expires) && a.seq == r.prev.seq + 1 && a.digest != 0 && response != 0 && sigs != 0

/-- A terminal execution after the reservation. -/
def Exec.closes (t e : Exec) : Bool :=
  t.after e && t.tx != 0 && t.tx != e.tx && decide (e.at_ ≤ t.at_)

/-- `validate_stream_token_native_operation_claim_v1`. -/
def Row.valid (o : Opaque) (p : Nat) (x : Row) : Bool :=
  p != 0 && x.provider == p && x.crev != 0 && x.cdig != 0 && x.reserved.height != 0 &&
  x.reserved.tx != 0 && decide (x.reviewed.issued ≤ x.reserved.at_) &&
  decide (x.reserved.at_ < x.reservation.expires) && decide (x.reserved.at_ < x.reviewed.expires) &&
  x.reservation.id != 0 && x.reservation.fence != 0 && x.reviewed.valid o x.reviewed.prev &&
  (match x.outcome, x.terminal with
   | .reserved, none => true
   | .completed a r s t, some e => completeOk x.reviewed x.reservation a r s t &&
     e.closes x.reserved && e.by_ == x.reserved.by_ && e.at_ == t
   | .expired, some e => e.closes x.reserved
   | _, _ => false)

/-- `audit_after`. -/
def Rec.audit (r : Rec) : Audit :=
  match r.row.outcome with
  | .completed a _ _ _ => a
  | _ => r.row.reviewed.prev

def Rec.active (r : Rec) : Option Nat :=
  if r.row.outcome = .reserved then some r.row.reviewed.id else none

/-- `read_record`. -/
def State.record (s : State) (p rev : Nat) : Option Rec := do
  chk (rev != 0 && decide (rev ≤ 131072))
  let r ← s.recs.get (p, rev)
  chk (r.revision == rev && r.req != 0 && ((rev == 1) == (r.pred == 0)) && r.row.valid s.op p)
  some r

/-- Adjacent journal rows. -/
def follows (o : Opaque) (x y : Rec) : Bool :=
  y.pred == o.digest x &&
  (if y.row.outcome = .reserved then
    x.row.outcome != .reserved && y.row.reservation.fence == x.row.reservation.fence + 1 &&
      y.row.reviewed.prev == x.audit
   else x.row.outcome == .reserved && y.row.reviewed == x.row.reviewed &&
      y.row.reservation == x.row.reservation && y.row.reserved == x.row.reserved &&
      y.row.crev == x.row.crev && y.row.cdig == x.row.cdig)

def Head.valid (h : Head) : Bool :=
  h.revision != 0 && decide (h.revision ≤ 131072) && h.digest != 0 && h.fence != 0 &&
  h.fence == h.total && decide (h.total ≤ 65536) && decide (h.audit.seq ≤ h.total) &&
  ((h.audit.seq == 0) == (h.audit.digest == 0))

def State.vacant (s : State) (p : Nat) : Bool :=
  s.recs.all (·.1.1 != p) && s.slots.all (·.1.1 != p) && s.admissions.all (·.1.1 != p)

def State.first (s : State) (p : Nat) (r : Rec) : Bool :=
  if r.revision = 1 then r.row.outcome == .reserved && r.row.reservation.fence == 1
  else (s.record p (r.revision - 1)).any (fun x => follows s.op x r)

/-- `read_head`. -/
def State.head (s : State) (p : Nat) : Option Head :=
  match s.heads.get p with
  | none => if s.vacant p then some Head.empty else none
  | some h => do
    chk h.valid
    let r ← s.record p h.revision
    chk (s.op.digest r == h.digest && h.audit == r.audit && h.fence == r.row.reservation.fence &&
      h.active == r.active)
    chk (s.recs.all (fun e => e.1.1 != p || decide (e.1.2 ≤ h.revision)))
    chk (s.slots.get (p, r.row.reviewed.id) == some h.revision &&
      (s.admissions.get (p, r.row.reviewed.id)).isSome)
    chk (s.first p r)
    some h

/-- The current row is the original, or its immediate terminal successor. -/
def paired (o : Opaque) (id : Nat) (x y : Rec) : Bool :=
  y.row.reviewed.id == id && x.row.reviewed.id == id && x.row.outcome == .reserved &&
  (if x.revision = y.revision then y == x
   else x.revision + 1 == y.revision && y.pred == o.digest x && y.row.outcome != .reserved) &&
  y.row.reviewed == x.row.reviewed && y.row.reservation == x.row.reservation &&
  y.row.crev == x.row.crev && y.row.cdig == x.row.cdig && y.row.reserved == x.row.reserved

/-- `read_history` for an admitted operation: original and current row. -/
def State.history (s : State) (p id rev : Nat) : Option (Rec × Rec) := do
  let h ← s.head p
  chk (rev != 0 && decide (rev ≤ h.revision))
  let y ← s.record p rev
  let n ← s.admissions.get (p, id)
  let x ← s.record p n
  chk (paired s.op id x y)
  some (x, y)

/-- `read_slot`: refuses an admission without a slot. -/
def State.slot (s : State) (p id : Nat) : Option (Option (Rec × Rec)) :=
  match s.slots.get (p, id) with
  | none => if (s.admissions.get (p, id)).isNone then some none else none
  | some rev => (s.history p id rev).map some

end Iroha.Isi.SorafsMarket.Token.Authority
