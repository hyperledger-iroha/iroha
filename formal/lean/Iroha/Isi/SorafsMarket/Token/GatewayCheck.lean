import Iroha.Isi.SorafsMarket.Token.GatewayFacts

/-! # Stream-token gateway: the read-only Check -/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

/-- Claimed delivery state of an admission: acknowledged through, or pending after. -/
inductive Delivery where
  | acked (through : Nat)
  | pending (pred : Nat)
  deriving DecidableEq, Repr

inductive Subject where
  | qualification
  | admission (digest : Nat) (record : Record) (d : Delivery)
  | serving (digest : Nat) (record : Record) (d : Delivery)
  | pending (n digest : Nat)
  | acknowledged (record : Record)
  | released (record : Record)

/-- Certified history visible to the executing block. -/
structure Chain where
  committed : Nat → Bool
  hash : Nat → Nat
  context : Nat → Nat
  /-- Digest of a readback under a qualification, and its size bound. -/
  readback : Qual → Nat → List Record → Nat
  fits : List Record → Bool

structure CheckArgs where
  observer : AccountId
  operator : AccountId
  floor : Nat
  floorHash : Nat
  floorCtx : Nat
  subject : Subject
  /-- Self-contained shape of the Check request. -/
  shape : Bool

def Adm.delivery (a : Adm) (g : Gw) : Delivery :=
  if a.record.seq ≤ g.head.acked then .acked g.head.acked else .pending (a.record.seq - 1)

/-- A retained admission, its exact request and its current delivery state. -/
def Gw.checked (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (dig : Nat) (r : Record) (d : Delivery) :
    Option Adm := do
  let a ← g.admission o p e r.seq
  chk (o.requestDigest a.request == dig && a.record == r)
  chk (decide (g.head.acked < a.record.seq) || (g.acknowledged a e).isSome)
  chk (d == a.delivery g)
  some a

def Disp.isDelivered : Disp → Bool
  | .delivered .. => true
  | _ => false

/-- Serving needs an accepted, acknowledged and delivered admission with a live lease. -/
def Gw.serving (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (a : Adm) : Bool :=
  (g.acknowledged a e).any (fun k => k.delivery.disp.isDelivered) && a.record.status == .accepted &&
  p.allows e.at_ && decide (a.record.seq ≤ g.head.acked) && g.liveLease o a e.at_

/-- The oldest pending prefix. -/
def Gw.readback (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (n : Nat) : Option (List Record) :=
  ((List.range (min (g.head.high - g.head.acked) n)).mapM
    (fun i => (g.admission o p e (g.head.acked + i + 1)).map (·.record)))

def Gw.subject (o : Opaque) (h : Chain) (g : Gw) (p : Policy) (e : Exec) : Subject → Bool
  | .qualification => true
  | .admission dig r d => (g.checked o p e dig r d).isSome
  | .serving dig r d => (g.checked o p e dig r d).any (fun a => g.serving o p e a)
  | .pending n dig => decide (1 ≤ n ∧ n ≤ 1024) && (g.readback o p e n).any (fun l =>
      h.fits l && h.readback p.qual n l == dig)
  | .acknowledged r => (g.admission o p e r.seq).any (fun a => a.record == r &&
      (g.acknowledged a e).isSome)
  | .released r => (g.admission o p e r.seq).any (fun a => a.record == r &&
      r.lease.any (fun id => (g.terminal o a e id).any (·.isSome)))

/-- `current_at_cut`. -/
def Gw.visible (g : Gw) (r : PolicyRec) (e : Exec) : Bool :=
  Exec.sees e r.exec && decide (g.head.last ≤ e.at_) && (g.head.revision == 0 ||
    (g.mutations.get g.head.revision).any (fun m => Exec.sees e m.exec))

/-- `roles`. -/
def CheckArgs.roles (k : CheckArgs) (w : World State) (q : Req) (p : Policy) : Bool :=
  (p.observers.map Prod.fst).contains k.observer && (p.operators.map Prod.fst).contains k.operator &&
  has w k.observer (checkGateway q.gateway) && has w k.operator (operate q.gateway)

/-- `floor` and the execution binding. -/
def CheckArgs.bound (k : CheckArgs) (h : Chain) (b : Block) (a : AccountId) (e : Exec) : Bool :=
  k.shape && a == k.observer && e.tx != 0 && decide (k.floor < b.height) && h.committed k.floor &&
  h.hash k.floor == k.floorHash && h.context k.floor == k.floorCtx

def CheckArgs.holds (k : CheckArgs) (h : Chain) (w : World State) (q : Req) (e : Exec) : Option Unit := do
  let x ← q.current w.fam
  chk (x.1.visible x.2 e)
  chk (k.roles w q x.2.policy)
  chk (x.1.subject w.fam.op h x.2.policy e k.subject)

def Check.exec (h : Chain) (b : Block) (c : Ctx) (a : AccountId) (q : Req) (k : CheckArgs) :
    Prog State Unit := do
  let e ← expect (c.exec b a) .policy
  let w ← view
  require (q.bound w.fam && k.bound h b a e) .malformed
  let _ ← expect (k.holds h w q e) .policy

theorem any_unit {P : Unit → Prop} : (∃ u, P u) ↔ P () := ⟨fun ⟨_, h⟩ => h, fun h => ⟨(), h⟩⟩

theorem Check.ok_iff (h b c a q k w w') : (Check.exec h b c a q k).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ q.bound w.fam = true ∧ k.bound h b a e = true ∧
      k.holds h w q e = some () ∧ w' = w := by
  isi_ok [Check.exec, any_unit]

theorem Check.within (h b c a q k) : (Check.exec h b c a q k).Within Effects.none := by
  unfold Check.exec; effects

theorem Check.readonly {h b c a q k w w'} (x : (Check.exec h b c a q k).run w = .ok ((), w')) :
    w' = w := by
  obtain ⟨_, _, _, _, _, rfl⟩ := (Check.ok_iff ..).1 x
  rfl

theorem Check.spec {h b c a q k w w'} (x : (Check.exec h b c a q k).run w = .ok ((), w')) :
    ∃ e g r, c.exec b a = some e ∧ q.current w.fam = some (g, r) ∧ a = k.observer ∧
      k.roles w q r.policy = true ∧ g.subject w.fam.op h r.policy e k.subject = true := by
  obtain ⟨e, he, _, hb, hh, _⟩ := (Check.ok_iff ..).1 x
  simp only [CheckArgs.holds, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at hh
  obtain ⟨⟨g, r⟩, hg, _, _, _, hr, hs⟩ := hh
  simp only [CheckArgs.bound, Bool.and_eq_true, beq_iff_eq] at hb
  exact ⟨e, g, r, he, hg, hb.1.1.1.1.1.2, hr, hs⟩

/-- The signer is an observer of the current policy holding the Check permission; the named operator
is an operator holding the operate permission. -/
theorem Check.authority {h b c a q k w w'} (x : (Check.exec h b c a q k).run w = .ok ((), w')) :
    ∃ g r, q.current w.fam = some (g, r) ∧ (r.policy.observers.map Prod.fst).contains a = true ∧
      w.authz.holds a (checkGateway q.gateway) = true ∧
      (r.policy.operators.map Prod.fst).contains k.operator = true ∧
      w.authz.holds k.operator (operate q.gateway) = true := by
  obtain ⟨e, g, r, _, hg, rfl, hr, _⟩ := Check.spec x
  simp only [CheckArgs.roles, has, Bool.and_eq_true] at hr
  exact ⟨g, r, hg, hr.1.1.1, hr.1.2.2, hr.1.1.2, hr.2.2⟩

/-- A successful serving Check proves an accepted admission with a live lease, acknowledged and
delivered to the reputation journal. -/
theorem Check.serving {h b c a q k w w' dig rec d} (hk : k.subject = .serving dig rec d)
    (x : (Check.exec h b c a q k).run w = .ok ((), w')) :
    ∃ e g r adm, q.current w.fam = some (g, r) ∧ g.admissions.get rec.seq = some adm ∧
      adm.record = rec ∧ rec.status = .accepted ∧ rec.seq ≤ g.head.acked ∧
      r.policy.allows b.nowMs = true ∧ g.liveLease w.fam.op adm e = true ∧ e = b.nowMs := by
  obtain ⟨e, g, r, he, hg, _, _, hs⟩ := Check.spec x
  rw [hk] at hs
  simp only [Gw.subject, Option.any_eq_true] at hs
  obtain ⟨adm, ha, hv⟩ := hs
  simp only [Gw.checked, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Option.some.injEq,
    Bool.and_eq_true, beq_iff_eq] at ha
  obtain ⟨a0, hadm, _, ⟨_, h1⟩, _, _, _, _, rfl⟩ := ha
  simp only [Gw.serving, Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq] at hv
  have hget : g.admissions.get rec.seq = some a0 := by
    simp only [Gw.admission, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hadm
    obtain ⟨y, hy, _, _, _, _, _, _, rfl⟩ := hadm
    exact hy
  have ht := (ctx_by he).2
  refine ⟨e.at_, g, r, a0, hg, hget, h1, by rw [← h1]; exact hv.1.1.1.2, by rw [← h1]; exact hv.1.2,
    by rw [← ht]; exact hv.1.1.2, hv.2, ht⟩

end Iroha.Isi.SorafsMarket.Token.Gateway
