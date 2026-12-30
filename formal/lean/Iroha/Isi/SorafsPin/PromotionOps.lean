import Iroha.Isi.SorafsPin.AccountCustody

/-!
# Final-promotion operations

The exclusive reservation, completion and expiration journal of `MutateSorafsFinalPromotionAuthority`
(`sorafs_final_promotion_authority::operation`, `query::final_promotion_authority::operation`).
Operation digests and the reservation identity are opaque; fences, capacity, audit sequence, times,
exclusivity and origins are concrete.
-/

namespace Iroha.Isi.SorafsPin.Promotion
open _root_.Iroha.Isi.SorafsPin.Control

structure Audit where
  seq : Nat
  digest : Nat
  deriving DecidableEq

structure Intent where
  id : Nat
  /-- The signer action is `Sign`. -/
  sign : Bool
  /-- `intent.digest()` is defined. -/
  digestOk : Bool
  previousAudit : Audit
  requestDigest : Nat
  deriving DecidableEq

structure CustodyRef where
  record : Nat
  control : Nat
  deriving DecidableEq

structure Reservation where
  id : Nat
  fence : Nat
  expires : Nat
  deriving DecidableEq

structure Completed where
  audit : Audit
  response : Nat
  signatures : Nat
  deriving DecidableEq

inductive Outcome where
  | reserved
  | completed (c : Completed)
  | expired
  | invalidated
  deriving DecidableEq

def Outcome.isCompleted : Outcome → Bool
  | .completed _ => true
  | _ => false

/-- `FinalPromotionOperationOriginV1`: the sole direct instruction of one signed entry. -/
structure Origin where
  entry : Nat
  index : Nat
  deriving DecidableEq

structure Op where
  deployment : Nat
  rev : Nat
  pred : Nat
  request : Nat
  exec : Exec
  origin : Option Origin
  intent : Intent
  custody : CustodyRef
  reservation : Reservation
  reserved : Exec
  reservedOrigin : Origin
  outcome : Outcome
  deriving DecidableEq

structure OpHead where
  rev : Nat := 0
  digest : Nat := 0
  active : Option Nat := none
  audit : Audit := ⟨0, 0⟩
  fence : Nat := 0
  admissions : Nat := 0
  deriving DecidableEq

structure State where
  ctx : Ctx
  receipt : Journal
  account : Journal
  heads : Nat → OpHead
  /-- Operation rows by revision; also the height-indexed committed heads. -/
  ops : Nat → Nat → Option Op
  /-- The latest row of one operation identity with the head it published. -/
  slots : Nat → Nat → Option (OpHead × Op)
  /-- Operation head committed by the parent block. -/
  committedHead : Nat → OpHead
  /-- The one-use direct signed source of this instruction, already matched to its entry. -/
  origin : Option Origin
  /-- The account custody's key algorithm is Ed25519 for its role. -/
  accountRole : Binding → Bool

structure OpEnv where
  receipt : Env
  account : Env
  opHash : Op → Nat
  reservationId : Nat → Intent → CustodyRef → Nat → Nat → Exec → Nat

def maxOperations : Nat := 65536
def reservationMs : Nat := 60000

/-- The operation row preceding the next one. -/
def lastOp (s : State) (d : Nat) : Option Op :=
  if (s.heads d).rev = 0 then none else s.ops d (s.heads d).rev

/-- `execution` against the last operation; `none` when the head row is missing. -/
def opExec (s : State) (d : Nat) (a : AccountId) : Option Exec :=
  if (s.heads d).rev = 0 then execution s.ctx a none
  else (s.ops d (s.heads d).rev).bind (fun o => execution s.ctx a (some o.exec))

/-- `successor_head` for a reservation. -/
def reservedHead (env : OpEnv) (h : OpHead) (o : Op) : OpHead :=
  { h with rev := o.rev, digest := env.opHash o, active := some o.intent.id,
           fence := o.reservation.fence, admissions := h.admissions + 1 }

/-- `successor_head` for a terminal row. -/
def closedHead (env : OpEnv) (h : OpHead) (o : Op) : OpHead :=
  { h with rev := o.rev, digest := env.opHash o, active := none,
           audit := match o.outcome with | .completed c => c.audit | _ => h.audit }

/-- `direct_operation_source`: the account custody of the deployment is the submitting account's, is
usable now, and the one-use origin is present. -/
def source (env : OpEnv) (s : State) (a : AccountId) (d : Nat) : Option Origin :=
  match s.origin, s.account.current d with
  | some o, some r =>
    if o.entry ≠ 0 ∧ r.ctl.policy.binding.scope = env.account.scope d ∧
        s.accountRole r.ctl.policy.binding = true ∧ (⟨r.ctl.policy.binding.key⟩ : AccountId) = a ∧
        (useNow env.account s.ctx r).isSome = true then some o else none
  | _, _ => none

/-- `use_current`: the receipt custody named by the request is the usable one. -/
def custodyNow (env : OpEnv) (s : State) (r : Row) (c : CustodyRef) : Option Enrollment :=
  match useNow env.receipt s.ctx r with
  | some (e, h) => if c.record = h.record ∧ c.control = env.receipt.hash r then some e else none
  | none => none

structure ReserveReq where
  intent : Intent
  custody : CustodyRef

/-- Reservation expiry: one minute, capped by the enrollment and the policy window. -/
def expiry (s : State) (r : Row) (e : Enrollment) : Nat :=
  min (min (s.ctx.nowMs + reservationMs) e.expires) r.ctl.policy.activeUntil

def reserveOp (env : OpEnv) (s : State) (d request : Nat) (q : ReserveReq) (x : Exec) (o : Origin)
    (r : Row) (e : Enrollment) : Op :=
  let h := s.heads d
  { deployment := d, rev := h.rev + 1, pred := h.digest, request := request, exec := x,
    origin := some o, intent := q.intent, custody := q.custody,
    reservation := ⟨env.reservationId d q.intent q.custody (h.fence + 1) (expiry s r e) x,
      h.fence + 1, expiry s r e⟩,
    reserved := x, reservedOrigin := o, outcome := .reserved }

/-- A new reservation: exclusive, at the committed audit head, within capacity and time. -/
def reserveNew (env : OpEnv) (s : State) (d request : Nat) (q : ReserveReq) (x : Exec) (o : Origin)
    (r : Row) (e : Enrollment) : Option Op :=
  let h := s.heads d
  if h.active = none ∧ q.intent.previousAudit = h.audit ∧ h.admissions < maxOperations ∧
      h.rev + 2 ≤ maxOperations * 2 ∧ h.fence + 1 ≤ u64Max ∧ s.ctx.nowMs + reservationMs ≤ u64Max ∧
      s.ctx.nowMs < expiry s r e ∧ expiry s r e ≠ u64Max ∧ s.ops d (h.rev + 1) = none then
    some (reserveOp env s d request q x o r e)
  else none

/-- `Reserve`: an exact unexpired replay is effect-free (`some none`). -/
def reserve (env : OpEnv) (s : State) (a : AccountId) (d request : Nat) (r : Row) (q : ReserveReq) :
    Option (Option Op) :=
  match opExec s d a, source env s a d, custodyNow env s r q.custody with
  | some x, some o, some e =>
    if q.intent.sign = false ∨ q.intent.digestOk = false ∨
        (s.committedHead d).audit ≠ q.intent.previousAudit then none else
    match s.slots d q.intent.id with
    | some (h, old) =>
      if old.outcome = .reserved ∧ h = s.heads d ∧ old.request = request ∧ old.reserved.by_ = a ∧
          old.reservedOrigin = o ∧ x.at_ < old.reservation.expires then some none else none
    | none => (reserveNew env s d request q x o r e).map some
  | _, _, _ => none

structure CompleteReq where
  intent : Intent
  custody : CustodyRef
  reservation : Reservation
  completed : Completed

def completeOp (h : OpHead) (old : Op) (request : Nat) (x : Exec) (o : Origin) (c : Completed) : Op :=
  { old with rev := h.rev + 1, pred := h.digest, request := request, exec := x, origin := some o,
             outcome := .completed c }

/-- The live reservation is completed exactly, by its owner, in time and in a later block. -/
def completeNow (s : State) (a : AccountId) (d : Nat) (q : CompleteReq) (x : Exec) (h : OpHead)
    (old : Op) : Bool :=
  decide (h = s.heads d) && decide ((s.heads d).active = some q.intent.id) &&
  decide (old.outcome = .reserved) && decide (old.intent = q.intent) &&
  decide (old.custody = q.custody) && decide (old.reservation = q.reservation) &&
  decide (old.reserved.by_ = a) && decide (q.intent.previousAudit = (s.heads d).audit) &&
  decide (old.reserved.height < x.height) && decide (x.at_ < q.reservation.expires) &&
  decide ((s.heads d).audit.seq + 1 = q.completed.audit.seq) && decide (q.completed.audit.digest ≠ 0) &&
  decide (q.completed.audit.digest ≠ (s.heads d).audit.digest) && decide (q.completed.response ≠ 0) &&
  decide (q.completed.signatures ≠ 0) && (s.ops d ((s.heads d).rev + 1)).isNone

/-- `Complete`: an already committed identical completion is effect-free. -/
def complete (env : OpEnv) (s : State) (a : AccountId) (d request : Nat) (r : Row)
    (q : CompleteReq) : Option (Option Op) :=
  match opExec s d a, source env s a d, s.slots d q.intent.id with
  | some x, some o, some (h, old) =>
    if old.outcome.isCompleted = true ∧ old.request = request ∧
        old.reserved.by_ = a ∧ old.origin = some o then some none else
    match custodyNow env s r q.custody with
    | none => none
    | some _ =>
      if completeNow s a d q x h old then
        some (some (completeOp (s.heads d) old request x o q.completed)) else none
  | _, _, _ => none

/-- A terminal row without an origin. -/
def closeOp (h : OpHead) (old : Op) (request : Nat) (x : Exec) (out : Outcome) : Op :=
  { old with rev := h.rev + 1, pred := h.digest, request := request, exec := x, origin := none,
             outcome := out }

/-- `Expire`: after the reservation's time, by any operator. -/
def expire (s : State) (a : AccountId) (d request id : Nat) (res : Reservation) : Option (Option Op) :=
  match opExec s d a, s.slots d id with
  | some x, some (h, old) =>
    if old.outcome = .expired ∧ old.request = request ∧ old.exec.by_ = a then some none else
    if h = s.heads d ∧ (s.heads d).active = some id ∧ old.outcome = .reserved ∧
        old.reservation = res ∧ res.expires ≤ x.at_ ∧ s.ops d ((s.heads d).rev + 1) = none then
      some (some (closeOp (s.heads d) old request x .expired))
    else none
  | _, _ => none

/-- The active operation a control change invalidates. -/
def invalidate (s : State) (a : AccountId) (d request : Nat) : Option (Option Op) :=
  match (s.heads d).active with
  | none => some none
  | some id =>
    match s.slots d id with
    | none => none
    | some (h, old) =>
      if h = s.heads d ∧ old.outcome = .reserved ∧ s.ops d ((s.heads d).rev + 1) = none then
        (execution s.ctx a (some old.exec)).map
          (fun x => some (closeOp (s.heads d) old request x .invalidated))
      else none

def upd2 {α : Type} (f : Nat → Nat → Option α) (d n : Nat) (v : α) : Nat → Nat → Option α :=
  fun d' n' => if d' = d ∧ n' = n then some v else f d' n'

/-- `stage_operation`: publish one row, its slot and the new head. -/
def staged (env : OpEnv) (s : State) (d : Nat) : Option Op → State
  | none => s
  | some o =>
    let h := if o.outcome = .reserved then reservedHead env (s.heads d) o
      else closedHead env (s.heads d) o
    { s with
      heads := fun d' => if d' = d then h else s.heads d'
      ops := upd2 s.ops d o.rev o
      slots := upd2 s.slots d o.intent.id (h, o) }

end Iroha.Isi.SorafsPin.Promotion
