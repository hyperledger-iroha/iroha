import Iroha.Isi.SorafsPin.CustodyTypes

/-!
# Governed signer-custody journal transitions
-/

namespace Iroha.Isi.SorafsPin.Control

/-- Where and when a transition executed. -/
structure Exec where
  height : Nat
  ordinal : Nat
  at_ : Nat
  by_ : AccountId
  deriving DecidableEq

/-- One immutable control record. -/
structure Row where
  deployment : Nat
  rev : Nat
  pred : Nat
  request : Nat
  exec : Exec
  ctl : Ctl
  enrollment : Option Enrollment
  deriving DecidableEq

/-- Committed block context. -/
structure Ctx where
  height : Nat
  /-- `block_hashes().len()`. -/
  parents : Nat
  nowMs : Nat
  /-- Hash of the committed block at one height. -/
  blockHash : Nat → Option Nat
  /-- This network's identity. -/
  network : Nat

/-- The control journal of one purpose. -/
structure Journal where
  current : Nat → Option Row
  rows : Nat → Nat → Option Row
  /-- First use of one signer (`true`) or attester key. -/
  used : Nat → Bool → Nat → Option Nat

structure Env where
  hash : Row → Nat
  /-- The scope a purpose requires of one deployment. -/
  scope : Nat → Nat
  /-- Deployment identifiers and instruction sizes admitted by the codec. -/
  validDeployment : Nat → Bool

/-- `execution`: the next journal coordinate. -/
def execution (x : Ctx) (a : AccountId) (prev : Option Exec) : Option Exec :=
  if x.parents + 1 = x.height ∧ x.nowMs ≠ 0 ∧ x.nowMs ≠ u64Max then
    match prev with
    | none => some ⟨x.height, 0, x.nowMs, a⟩
    | some o =>
      if o.height = x.height then
        (if o.at_ = x.nowMs ∧ o.ordinal + 1 ≤ u32Max then some ⟨x.height, o.ordinal + 1, x.nowMs, a⟩ else none)
      else if o.height < x.height ∧ o.at_ ≤ x.nowMs then some ⟨x.height, 0, x.nowMs, a⟩ else none
  else none

/-- `committed_control`: the current row was already committed by the parent block. -/
def anchorOf (env : Env) (x : Ctx) (r : Row) : Option Anchor :=
  if r.exec.height ≤ x.parents ∧ r.ctl.policy.binding.scope = env.scope r.deployment ∧ x.parents ≠ 0 then
    (x.blockHash x.parents).map (fun h => ⟨x.parents, h, env.hash r⟩)
  else none

/-- `use_current` / account use: the enrolled record is usable now under committed control. -/
def useNow (env : Env) (x : Ctx) (r : Row) : Option (Enrollment × Head) :=
  match anchorOf env x r, r.ctl.head, r.enrollment with
  | some anchor, some h, some e =>
    if usable e r.ctl h anchor x.nowMs then some (e, h) else none
  | _, _, _ => none

inductive Action where
  | configure (p : Policy)
  | enroll (e : Enrollment)
  | revoke (signer attester : Bool)

def Action.isRevoke : Action → Bool
  | .revoke .. => true
  | _ => false

def maxRevisions : Nat := 8194
def normalRevisions : Nat := 8192

/-- `control_revision`. -/
def revision (rev : Nat) (act : Action) : Option Nat :=
  let n := rev + 1
  if n ≤ maxRevisions ∧ (act.isRevoke = true ∨ n ≤ normalRevisions) then some n else none

/-- `prepare_keys`: every changed key must never have been used by the deployment. -/
def keysOk (j : Journal) (d : Nat) (cur : Option Row) (p : Policy) : Bool :=
  let chk (signer : Bool) (key : Nat) (old : Option Nat) : Bool :=
    if old = some key then (j.used d signer key).any (fun r => decide (r ≠ 0) &&
      cur.any (fun c => decide (r ≤ c.rev)))
    else (j.used d signer key).isNone
  chk true p.binding.key (cur.map (fun r => r.ctl.policy.binding.key)) &&
  chk false p.attKey (cur.map (fun r => r.ctl.policy.attKey))

/-- The next control state and its retained enrollment. -/
def next (env : Env) (x : Ctx) (j : Journal) (d : Nat) (cur : Option Row) :
    Action → Option (Ctl × Option Enrollment)
  | .configure p =>
    if p.binding.scope ≠ env.scope d then none else
    (configure (cur.map Row.ctl) p).bind (fun c => if keysOk j d cur p then some (c, none) else none)
  | .enroll e =>
    match cur with
    | none => none
    | some r =>
      (anchorOf env x r).bind (fun anchor =>
        if enrolls e r.ctl anchor x.nowMs = true ∧ r.ctl.nextSeq + 1 ≤ u64Max then
          some ({ r.ctl with
            nextSeq := r.ctl.nextSeq + 1
            pred := e.record
            head := some ⟨e.record, e.seq, anchor, r.ctl.policy.binding.keyRev,
              r.ctl.policy.binding.polRev, r.ctl.policy.binding.polDigest⟩ }, some e)
        else none)
  | .revoke s t =>
    match cur with
    | none => none
    | some r =>
      if (r.ctl.attesterRevoked || !t) && (r.ctl.signerRevoked || !s) then none else
      some ({ r.ctl with
        signerRevoked := r.ctl.signerRevoked || s
        attesterRevoked := r.ctl.attesterRevoked || t }, r.enrollment)

/-- The complete transition: capacity, coordinate, state rule, validation and the new row. -/
def step (env : Env) (x : Ctx) (a : AccountId) (j : Journal) (d request : Nat) (act : Action) :
    Option Row :=
  let cur := j.current d
  let rev := (cur.map Row.rev).getD 0
  match revision rev act, execution x a (cur.map Row.exec), next env x j d cur act with
  | some n, some ex, some (c, e) =>
    if request ≠ 0 ∧ c.valid = true ∧ c.policy.binding.scope = env.scope d ∧ j.rows d n = none then
      some ⟨d, n, (cur.map env.hash).getD 0, request, ex, c, e⟩
    else none
  | _, _, _ => none

def upd2 (f : Nat → Nat → Option Row) (d n : Nat) (r : Row) : Nat → Nat → Option Row :=
  fun d' n' => if d' = d ∧ n' = n then some r else f d' n'

/-- Publish one row. -/
def Journal.put (j : Journal) (d : Nat) (r : Row) (act : Action) : Journal :=
  { current := fun d' => if d' = d then some r else j.current d'
    rows := upd2 j.rows d r.rev r
    used := match act with
      | .configure p => fun d' s k =>
        if d' = d ∧ j.used d s k = none ∧ k = (if s then p.binding.key else p.attKey) then some r.rev
        else j.used d' s k
      | _ => j.used }

end Iroha.Isi.SorafsPin.Control
