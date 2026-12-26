import Iroha.Isi.SorafsMarket.Token.GatewayState

/-! # Stream-token gateway: the seven actions -/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

/-- A registered account holding the token, directly or through a role. -/
def has (w : World State) (a : AccountId) (p : Perm) : Bool := w.ledger.account a && w.authz.holds a p

def manageGateway : Perm := unit "CanManageSorafsStreamTokenGateway"
def manageJournal : Perm := unit "CanManageSorafsReputationJournalPolicy"
def recordJournal : Perm := unit "CanRecordSorafsReputationJournal"
def operate (g : Nat) : Perm := ⟨"CanOperateSorafsStreamTokenGateway", [g]⟩
def checkGateway (g : Nat) : Perm := ⟨"CanCheckSorafsStreamTokenGateway", [g]⟩

/-- `StreamTokenGatewayRequestV1` without its action. -/
structure Req where
  network : Nat
  gateway : Nat
  rev : Nat
  dig : Nat
  /-- Commitment to the whole signed instruction. -/
  instr : Nat

def Req.bound (q : Req) (s : State) : Bool :=
  q.network == s.network && q.network != 0 && q.gateway != 0 && ((q.rev == 0) == (q.dig == 0))

/-- A submitted record addresses this gateway under a current or earlier policy. -/
def Req.names (q : Req) (s : State) (r : Record) : Bool :=
  s.shapeOk r && r.admitted.gateway == q.gateway && decide (r.admitted.revision ≤ q.rev) &&
  (r.admitted.revision != q.rev || r.admitted.digest == q.dig)

/-- The current gateway under the exact expected policy. -/
def Req.current (q : Req) (s : State) : Option (Gw × PolicyRec) := do
  let g ← s.gws.get q.gateway
  let r ← g.current s.op
  chk (q.rev != 0 && r.policy.qual.revision == q.rev && r.policy.qual.digest == q.dig)
  some (g, r)

def State.putGw (s : State) (k : Nat) (g : Gw) : State := { s with gws := s.gws.put k g }

/-! ## Configure -/

def configureOk (q : Req) (p : Policy) (s : State) (l : Ledger) : Bool :=
  q.bound s && p.valid s.op && p.network == q.network && p.qual.gateway == q.gateway &&
  q.rev + 1 == p.qual.revision && (p.operators ++ p.observers).all (fun a => l.account a.1)

def Configure.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (p : Policy) :
    Prog State Unit := do
  let e ← expect (c.exec b a) .policy
  let w ← view
  require (has w a manageGateway) .unauthorized
  require (configureOk q p w.fam w.ledger) .policy
  let g ← expect (configure w.fam.op (w.fam.gws.get q.gateway) p q.rev q.dig q.instr e) .policy
  setFam (w.fam.putGw q.gateway g)

theorem Configure.ok_iff (b c a q p w w') : (Configure.exec b c a q p).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ has w a manageGateway = true ∧
      configureOk q p w.fam w.ledger = true ∧
      ∃ g, configure w.fam.op (w.fam.gws.get q.gateway) p q.rev q.dig q.instr e = some g ∧
        w' = { w with fam := w.fam.putGw q.gateway g } := by
  isi_ok [Configure.exec]

theorem Configure.within (b c a q p) : (Configure.exec b c a q p).Within Effects.tables := by
  unfold Configure.exec; effects

/-! ## Operator actions -/

/-- One operator action over the current gateway. -/
def operated (b : Block) (c : Ctx) (a : AccountId) (q : Req) (ok : State → Bool)
    (f : World State → Exec → Gw → PolicyRec → Option State) : Prog State Unit := do
  let e ← expect (c.exec b a) .policy
  let w ← view
  require (q.bound w.fam && ok w.fam) .malformed
  require (has w a (operate q.gateway)) .unauthorized
  let x ← expect (q.current w.fam) .policy
  let s ← expect (f w e x.1 x.2) .policy
  setFam s

theorem operated_ok (b c a q ok f w w') : (operated b c a q ok f).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ q.bound w.fam = true ∧ ok w.fam = true ∧
      has w a (operate q.gateway) = true ∧ ∃ x, q.current w.fam = some x ∧
      ∃ s, f w e x.1 x.2 = some s ∧ w' = { w with fam := s } := by
  isi_ok [operated]

theorem operated_within (b c a q ok f) : (operated b c a q ok f).Within Effects.tables := by
  unfold operated; effects

/-- Admission: replay needs its retained delivery, a new record writes its own. -/
def admitState (q : Req) (r : Request) (w : World State) (e : Exec) (g : Gw) (p : PolicyRec) :
    Option State := do
  let x ← g.admit w.fam.op p.policy e r
  let g' ← g.settle w.fam.op p e q.instr x.1
  if x.1.isNone then (w.fam.delivery g x.2).map (fun _ => w.fam.putGw q.gateway g')
  else (w.fam.deliver (fun a => has w a recordJournal) e r x.2).map (fun s => s.putGw q.gateway g')

def Admit.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (r : Request) : Prog State Unit :=
  operated b c a q (fun s => s.op.request r) (admitState q r)

def ackedState (q : Req) (r : Record) (w : World State) (e : Exec) (g : Gw) (p : PolicyRec) :
    Option State := do
  let d ← w.fam.ackState g e r
  let x ← g.acknowledge w.fam.op p.policy e r d.2
  let g' ← g.settle w.fam.op p e q.instr x
  some (d.1.putGw q.gateway g')

def Acknowledge.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (r : Record) : Prog State Unit :=
  operated b c a q (fun s => q.names s r) (ackedState q r)

def releasedState (q : Req) (r : Record) (w : World State) (e : Exec) (g : Gw) (p : PolicyRec) :
    Option State := do
  let x ← g.release w.fam.op p.policy e r
  let g' ← g.settle w.fam.op p e q.instr x
  some (w.fam.putGw q.gateway g')

def ReleaseLease.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (r : Record) :
    Prog State Unit :=
  operated b c a q (fun s => q.names s r && r.status == .accepted) (releasedState q r)

def expiredState (q : Req) (n : Nat) (w : World State) (e : Exec) (g : Gw) (p : PolicyRec) :
    Option State := do
  let x ← g.expire w.fam.op p.policy e n
  let g' ← g.settle w.fam.op p e q.instr x
  some (w.fam.putGw q.gateway g')

def Expire.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (n : Nat) : Prog State Unit :=
  operated b c a q (fun _ => decide (1 ≤ n ∧ n ≤ 256)) (expiredState q n)

/-! ## Cancellation -/

def CancelDelivery.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (r : Record)
    (pol reason : Nat) : Prog State Unit := do
  let e ← expect (c.exec b a) .policy
  let w ← view
  require (q.bound w.fam && q.names w.fam r && pol != 0 && r.status.counts) .malformed
  require (has w a manageJournal) .unauthorized
  let x ← expect (q.current w.fam) .policy
  let s ← expect (w.fam.cancel x.1 e x.2.policy.qual r pol reason) .policy
  setFam s

theorem CancelDelivery.ok_iff (b c a q r pol reason w w') :
    (CancelDelivery.exec b c a q r pol reason).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ q.bound w.fam = true ∧ q.names w.fam r = true ∧ (pol != 0) = true ∧
      r.status.counts = true ∧ has w a manageJournal = true ∧ ∃ x, q.current w.fam = some x ∧
      ∃ s, w.fam.cancel x.1 e x.2.policy.qual r pol reason = some s ∧ w' = { w with fam := s } := by
  isi_ok [CancelDelivery.exec]

theorem CancelDelivery.within (b c a q r pol reason) :
    (CancelDelivery.exec b c a q r pol reason).Within Effects.tables := by
  unfold CancelDelivery.exec; effects

/-! ## Characterizations -/

theorem Admit.ok_iff (b c a q r w w') : (Admit.exec b c a q r).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ q.bound w.fam = true ∧ w.fam.op.request r = true ∧
      has w a (operate q.gateway) = true ∧ ∃ x, q.current w.fam = some x ∧
      ∃ s, admitState q r w e x.1 x.2 = some s ∧ w' = { w with fam := s } := operated_ok ..

theorem Acknowledge.ok_iff (b c a q r w w') : (Acknowledge.exec b c a q r).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ q.bound w.fam = true ∧ q.names w.fam r = true ∧
      has w a (operate q.gateway) = true ∧ ∃ x, q.current w.fam = some x ∧
      ∃ s, ackedState q r w e x.1 x.2 = some s ∧ w' = { w with fam := s } := operated_ok ..

theorem ReleaseLease.ok_iff (b c a q r w w') : (ReleaseLease.exec b c a q r).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ q.bound w.fam = true ∧
      (q.names w.fam r && r.status == .accepted) = true ∧
      has w a (operate q.gateway) = true ∧ ∃ x, q.current w.fam = some x ∧
      ∃ s, releasedState q r w e x.1 x.2 = some s ∧ w' = { w with fam := s } := operated_ok ..

theorem Expire.ok_iff (b c a q n w w') : (Expire.exec b c a q n).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ q.bound w.fam = true ∧ decide (1 ≤ n ∧ n ≤ 256) = true ∧
      has w a (operate q.gateway) = true ∧ ∃ x, q.current w.fam = some x ∧
      ∃ s, expiredState q n w e x.1 x.2 = some s ∧ w' = { w with fam := s } := operated_ok ..

theorem Admit.within (b c a q r) : (Admit.exec b c a q r).Within Effects.tables :=
  operated_within _ _ _ _ _ _
theorem Acknowledge.within (b c a q r) : (Acknowledge.exec b c a q r).Within Effects.tables :=
  operated_within _ _ _ _ _ _
theorem ReleaseLease.within (b c a q r) : (ReleaseLease.exec b c a q r).Within Effects.tables :=
  operated_within _ _ _ _ _ _
theorem Expire.within (b c a q n) : (Expire.exec b c a q n).Within Effects.tables :=
  operated_within _ _ _ _ _ _

/-! ## Authority -/

theorem has_iff {w : World State} {a p} : has w a p = true ↔
    w.ledger.account a = true ∧ w.authz.holds a p = true := by simp [has]

theorem settle_operator {o g0 r e i g g'} (h : Gw.settle o g0 r e i g = some g') :
    (r.policy.operators.map Prod.fst).contains e.by_ = true := by
  simp only [Gw.settle, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Bool.and_eq_true] at h
  obtain ⟨_, h, _⟩ := h
  exact h.1.2

theorem ctx_by {c : Ctx} {b a e} (h : c.exec b a = some e) : e.by_ = a ∧ e.at_ = b.nowMs := by
  simp only [Ctx.exec, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := h
  exact ⟨rfl, rfl⟩

theorem Configure.authority {b c a q p w w'}
    (h : (Configure.exec b c a q p).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a manageGateway = true := by
  obtain ⟨_, _, ha, _⟩ := (Configure.ok_iff ..).1 h
  exact has_iff.1 ha

theorem CancelDelivery.authority {b c a q r pol reason w w'}
    (h : (CancelDelivery.exec b c a q r pol reason).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a manageJournal = true ∧
      w.fam.active.any (fun p => p.digest == pol) = true := by
  obtain ⟨_, _, _, _, _, _, ha, x, _, s, hs, _⟩ := (CancelDelivery.ok_iff ..).1 h
  simp only [State.cancel, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at hs
  obtain ⟨p, hp, _, hd, _⟩ := hs
  exact ⟨(has_iff.1 ha).1, (has_iff.1 ha).2, by rw [hp]; exact hd⟩

/-- The account holds the gateway permission and is an operator of the current policy. -/
def Operator (w : World State) (a : AccountId) (q : Req) : Prop :=
  w.authz.holds a (operate q.gateway) = true ∧
  ∃ g r, q.current w.fam = some (g, r) ∧ (r.policy.operators.map Prod.fst).contains a = true

theorem Admit.authority {b c a q r w w'} (h : (Admit.exec b c a q r).run w = .ok ((), w')) :
    Operator w a q := by
  obtain ⟨e, he, _, _, ha, ⟨g, p⟩, hx, s, hs, _⟩ := (Admit.ok_iff ..).1 h
  simp only [admitState, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
  obtain ⟨_, _, _, hg, _⟩ := hs
  exact ⟨(has_iff.1 ha).2, g, p, hx, by rw [← (ctx_by he).1]; exact settle_operator hg⟩

theorem Acknowledge.authority {b c a q r w w'}
    (h : (Acknowledge.exec b c a q r).run w = .ok ((), w')) : Operator w a q := by
  obtain ⟨e, he, _, _, ha, ⟨g, p⟩, hx, s, hs, _⟩ := (Acknowledge.ok_iff ..).1 h
  simp only [ackedState, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
  obtain ⟨_, _, _, _, _, hg, _⟩ := hs
  exact ⟨(has_iff.1 ha).2, g, p, hx, by rw [← (ctx_by he).1]; exact settle_operator hg⟩

theorem ReleaseLease.authority {b c a q r w w'}
    (h : (ReleaseLease.exec b c a q r).run w = .ok ((), w')) : Operator w a q := by
  obtain ⟨e, he, _, _, ha, ⟨g, p⟩, hx, s, hs, _⟩ := (ReleaseLease.ok_iff ..).1 h
  simp only [releasedState, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
  obtain ⟨_, _, _, hg, _⟩ := hs
  exact ⟨(has_iff.1 ha).2, g, p, hx, by rw [← (ctx_by he).1]; exact settle_operator hg⟩

theorem Expire.authority {b c a q n w w'}
    (h : (Expire.exec b c a q n).run w = .ok ((), w')) : Operator w a q := by
  obtain ⟨e, he, _, _, ha, ⟨g, p⟩, hx, s, hs, _⟩ := (Expire.ok_iff ..).1 h
  simp only [expiredState, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
  obtain ⟨_, _, _, hg, _⟩ := hs
  exact ⟨(has_iff.1 ha).2, g, p, hx, by rw [← (ctx_by he).1]; exact settle_operator hg⟩

end Iroha.Isi.SorafsMarket.Token.Gateway
