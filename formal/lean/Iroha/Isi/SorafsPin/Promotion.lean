import Iroha.Isi.SorafsPin.PromotionOps

/-!
# Final-promotion authority: handlers

`MutateSorafsFinalPromotionAuthority`: receipt-custody control with invalidation of the live
operation, the three operation actions, and the read-only check.
-/

namespace Iroha.Isi.SorafsPin.Promotion
open _root_.Iroha.Isi.SorafsPin.Control

def managePerm (d : Nat) : Perm := ⟨"CanManageSorafsFinalPromotionCustody", [d]⟩
def checkPerm (d : Nat) : Perm := ⟨"CanCheckSorafsFinalPromotion", [d]⟩

/-- The expected receipt-control head, and no operation history without control. -/
def headOk (env : OpEnv) (s : State) (q : Request) : Bool :=
  casOk env.receipt s.receipt q &&
  ((s.receipt.current q.deployment).isSome || decide ((s.heads q.deployment).rev = 0))

/-- Configure, enroll and revoke: the journal step and the invalidated operation. -/
def control (env : OpEnv) (s : State) (act : Action) (a : AccountId) (q : Request) :
    Option (Row × Option Op) :=
  match step env.receipt s.ctx a s.receipt q.deployment q.digest act with
  | none => none
  | some r => (invalidate s a q.deployment q.digest).map (fun o => (r, o))

def Control.after (env : OpEnv) (s : State) (act : Action) (q : Request) (x : Row × Option Op) :
    State :=
  staged env { s with receipt := s.receipt.put q.deployment x.1 act } q.deployment x.2

def Control.exec (env : OpEnv) (act : Action) (a : AccountId) (q : Request) : Prog State Unit := do
  require (env.receipt.validDeployment q.deployment) .malformed
  requirePerm a (managePerm q.deployment)
  let w ← view
  require (headOk env w.fam q) .policy
  let x ← expect (control env w.fam act a q) .policy
  setFam (Control.after env w.fam act q x)

theorem Control.exec_ok_iff (env : OpEnv) (act : Action) (a : AccountId) (q : Request)
    (w w' : World State) :
    (Control.exec env act a q).run w = .ok ((), w') ↔
      env.receipt.validDeployment q.deployment = true ∧
      w.authz.holds a (managePerm q.deployment) = true ∧ headOk env w.fam q = true ∧
      ∃ x, control env w.fam act a q = some x ∧
        w' = { w with fam := Control.after env w.fam act q x } := by
  isi_ok [Control.exec]

theorem Control.exec_within (env : OpEnv) (act : Action) (a : AccountId) (q : Request) :
    (Control.exec env act a q).Within Effects.tables := by
  unfold Control.exec; effects

/-- The operation a request asks for. -/
inductive OpAction where
  | reserve (q : ReserveReq)
  | complete (q : CompleteReq)
  | expire (id : Nat) (r : Reservation)

def operation (env : OpEnv) (s : State) (act : OpAction) (a : AccountId) (q : Request) (r : Row) :
    Option (Option Op) :=
  match act with
  | .reserve x => reserve env s a q.deployment q.digest r x
  | .complete x => complete env s a q.deployment q.digest r x
  | .expire id res => expire s a q.deployment q.digest id res

/-- Whether the action consumes the one-use direct signed source. -/
def OpAction.takesOrigin : OpAction → Bool
  | .expire .. => false
  | _ => true

def Operate.after (env : OpEnv) (s : State) (act : OpAction) (q : Request) (o : Option Op) : State :=
  staged env { s with origin := if act.takesOrigin then none else s.origin } q.deployment o

def Operate.exec (env : OpEnv) (act : OpAction) (a : AccountId) (q : Request) : Prog State Unit := do
  require (env.receipt.validDeployment q.deployment) .malformed
  requirePerm a (operate q.deployment)
  let w ← view
  require (headOk env w.fam q) .policy
  let r ← expect (w.fam.receipt.current q.deployment) .policy
  let o ← expect (operation env w.fam act a q r) .policy
  setFam (Operate.after env w.fam act q o)

structure Operate.Guards (env : OpEnv) (act : OpAction) (a : AccountId) (q : Request)
    (w : World State) (r : Row) (o : Option Op) : Prop where
  deployment : env.receipt.validDeployment q.deployment = true
  permitted : w.authz.holds a (operate q.deployment) = true
  head : headOk env w.fam q = true
  current : w.fam.receipt.current q.deployment = some r
  planned : operation env w.fam act a q r = some o

theorem Operate.exec_ok_iff (env : OpEnv) (act : OpAction) (a : AccountId) (q : Request)
    (w w' : World State) :
    (Operate.exec env act a q).run w = .ok ((), w') ↔ ∃ r o, Operate.Guards env act a q w r o ∧
      w' = { w with fam := Operate.after env w.fam act q o } := by
  isi_ok [Operate.exec]
  constructor
  · rintro ⟨h1, h2, h3, r, h4, o, h5, h⟩; exact ⟨r, o, ⟨h1, h2, h3, h4, h5⟩, h⟩
  · rintro ⟨r, o, ⟨h1, h2, h3, h4, h5⟩, h⟩; exact ⟨h1, h2, h3, r, h4, o, h5, h⟩

theorem Operate.exec_within (env : OpEnv) (act : OpAction) (a : AccountId) (q : Request) :
    (Operate.exec env act a q).Within Effects.tables := by
  unfold Operate.exec; effects

/-! ## Check -/

inductive Subject where
  | current (audit : Audit)
  | reserved (row : Op)
  | committed (row : Op)

structure Check where
  challenge : Nat
  network : Nat
  minimumHeight : Nat
  minimumHash : Nat
  expectedOperator : AccountId
  opId : Nat
  custody : CustodyRef
  requestDigest : Nat
  /-- `request.validate_custody` and the request digest are defined. -/
  requestOk : Bool
  subject : Subject

def Check.floor (c : Check) (x : Ctx) : Bool :=
  decide (c.challenge ≠ 0) && decide (c.network ≠ 0) && decide (c.minimumHash ≠ 0) &&
  c.network == x.network && decide (c.minimumHeight < x.height) &&
  decide (c.minimumHeight ≠ 0) && x.blockHash c.minimumHeight == some c.minimumHash

/-- The live slot, if any, is coherent with the head and the current custody. -/
def activeOk (env : OpEnv) (s : State) (d : Nat) (r : Row) : Bool :=
  match (s.heads d).active with
  | none => true
  | some id =>
    match s.slots d id with
    | none => false
    | some (h, o) => decide (h = s.heads d) && decide (o.outcome = .reserved) &&
        o.custody.control == env.receipt.hash r &&
        r.ctl.head.any (fun x => x.record == o.custody.record)

/-- `check_subject` for a named row. -/
def rowOk (env : OpEnv) (s : State) (d : Nat) (c : Check) (row : Op) (live : Bool) : Bool :=
  (s.slots d c.opId).any (fun x => decide (x.2 = row)) && row.intent.id == c.opId &&
  row.intent.requestDigest == c.requestDigest && row.intent.sign &&
  decide (row.custody = c.custody) && decide (row.reserved.by_ = c.expectedOperator) &&
  decide (row.exec.by_ = c.expectedOperator) && decide (row.exec.at_ ≤ s.ctx.nowMs) &&
  (if live then decide (row.outcome = .reserved) && decide ((s.heads d).active = some row.intent.id) &&
      row.rev == (s.heads d).rev && env.opHash row == (s.heads d).digest &&
      decide (row.intent.previousAudit = (s.heads d).audit) &&
      decide (s.ctx.nowMs < row.reservation.expires)
    else (match row.outcome with | .completed _ => true | _ => false))

def subjectOk (env : OpEnv) (s : State) (d : Nat) (c : Check) : Bool :=
  match c.subject with
  | .current audit => decide (audit = (s.heads d).audit)
  | .reserved row => rowOk env s d c row true
  | .committed row => rowOk env s d c row false

def Check.exec (env : OpEnv) (c : Check) (a : AccountId) (q : Request) : Prog State Unit := do
  require (env.receipt.validDeployment q.deployment) .malformed
  require (decide (a ≠ c.expectedOperator)) .unauthorized
  requirePerm c.expectedOperator (operate q.deployment)
  requirePerm a (checkPerm q.deployment)
  let w ← view
  require (headOk env w.fam q) .policy
  let r ← expect (w.fam.receipt.current q.deployment) .policy
  require (decide (w.fam.ctx.parents + 1 = w.fam.ctx.height)) .policy
  require (c.floor w.fam.ctx) .policy
  let _ ← expect (custodyNow env w.fam r c.custody) .verification
  require (activeOk env w.fam q.deployment r) .policy
  require (c.requestOk && decide (w.fam.ctx.nowMs ≠ 0) && decide (w.fam.ctx.nowMs ≠ u64Max)) .policy
  require (subjectOk env w.fam q.deployment c) .policy

structure Check.Guards (env : OpEnv) (c : Check) (a : AccountId) (q : Request) (w : World State)
    (r : Row) : Prop where
  deployment : env.receipt.validDeployment q.deployment = true
  distinct : a ≠ c.expectedOperator
  operator : w.authz.holds c.expectedOperator (operate q.deployment) = true
  permitted : w.authz.holds a (checkPerm q.deployment) = true
  head : headOk env w.fam q = true
  current : w.fam.receipt.current q.deployment = some r
  height : w.fam.ctx.parents + 1 = w.fam.ctx.height
  floor : c.floor w.fam.ctx = true
  custody : ∃ e, custodyNow env w.fam r c.custody = some e
  active : activeOk env w.fam q.deployment r = true
  request : c.requestOk = true ∧ w.fam.ctx.nowMs ≠ 0 ∧ w.fam.ctx.nowMs ≠ u64Max
  subject : subjectOk env w.fam q.deployment c = true

theorem Check.exec_ok_iff (env : OpEnv) (c : Check) (a : AccountId) (q : Request)
    (w w' : World State) : (Check.exec env c a q).run w = .ok ((), w') ↔
      (∃ r, Check.Guards env c a q w r) ∧ w' = w := by
  isi_ok [Check.exec]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, r, h6, h7, h8, h9, h10, h11, h12, h13, h14, h⟩
    exact ⟨⟨r, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, ⟨h11, h12, h13⟩, h14⟩⟩, h⟩
  · rintro ⟨⟨r, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, ⟨h11, h12, h13⟩, h14⟩⟩, h⟩
    exact ⟨h1, h2, h3, h4, h5, r, h6, h7, h8, h9, h10, h11, h12, h13, h14, h⟩

theorem Check.exec_within (env : OpEnv) (c : Check) (a : AccountId) (q : Request) :
    (Check.exec env c a q).Within Effects.none := by
  unfold Check.exec; effects

theorem Check.readonly {env c a q} {w w' : World State}
    (h : (Check.exec env c a q).run w = .ok ((), w')) : w' = w := ((Check.exec_ok_iff ..).1 h).2

/-- The observer differs from the operator, both hold their scoped permissions, and the receipt
custody named by the check is live. -/
theorem Check.authority {env c a q} {w w' : World State}
    (h : (Check.exec env c a q).run w = .ok ((), w')) :
    a ≠ c.expectedOperator ∧ w.authz.holds a (checkPerm q.deployment) = true ∧
    w.authz.holds c.expectedOperator (operate q.deployment) = true ∧
    ∃ r e, w.fam.receipt.current q.deployment = some r ∧
      custodyNow env w.fam r c.custody = some e ∧ r.ctl.signerRevoked = false ∧
      r.ctl.attesterRevoked = false ∧ w.fam.ctx.nowMs < e.expires := by
  obtain ⟨⟨r, g⟩, _⟩ := (Check.exec_ok_iff ..).1 h
  obtain ⟨e, he⟩ := g.custody
  refine ⟨g.distinct, g.permitted, g.operator, r, e, g.current, he, ?_⟩
  unfold custodyNow at he
  split at he
  · rename_i e' h' hu
    split at he
    · cases he
      obtain ⟨_, _, _, h4, h5, h6, _, _⟩ := useNow_facts hu
      exact ⟨h4, h5, h6⟩
    · cases he
  · cases he

end Iroha.Isi.SorafsPin.Promotion
