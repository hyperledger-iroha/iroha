import Iroha.Isi.SorafsMarket.Token.GatewayAdmit

/-! # Stream-token gateway: acknowledgement, lease termination and expiry -/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

def Disp.terminal : Disp → Bool
  | .pending => false
  | _ => true

def Disp.isExcluded : Disp → Bool
  | .excluded => true
  | _ => false

/-- `read::acknowledgement`. -/
def Gw.acknowledged (g : Gw) (a : Adm) (e : Exec) : Option Ack := do
  chk (a.record.seq != 0 && decide (a.record.seq ≤ g.head.acked))
  let k ← g.acks.get a.record.seq
  chk (k.delivery.source != 0 && k.delivery.disp.terminal &&
    (k.delivery.disp.isExcluded != a.record.status.counts) && k.record == a.record && k.rev != 0 &&
    Exec.sees e k.exec && !a.exec.after k.exec && decide (a.exec.at_ ≤ k.exec.at_) &&
    decide (k.exec.at_ ≤ g.head.last))
  some k

/-- `transition::acknowledge`: the next sequence exactly, or an identical replay. -/
def Gw.acknowledge (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (r : Record) (d : DState) :
    Option (Option Gw) := do
  chk (g.prepared o p e)
  chk (d.source != 0 && d.disp.terminal && (d.disp.isExcluded != r.status.counts))
  let a ← g.admission o p e r.seq
  chk (a.record == r)
  if r.seq ≤ g.head.acked then do
    let k ← g.acknowledged a e
    chk (k.delivery == d)
    some none
  else do
    chk (g.head.acked + 1 == r.seq && (g.acks.get r.seq).isNone)
    some (some { g with
      acks := g.acks.put r.seq ⟨r, p.qual.revision, e, d⟩
      head := { g.head with acked := r.seq } })

/-- `read::terminal`: the stored terminal, if any. -/
def Gw.terminal (o : Opaque) (g : Gw) (a : Adm) (e : Exec) (id : Nat) : Option (Option Term) := do
  let l ← g.leases.get id
  let i ← a.request.identity
  chk (l.seq == a.record.seq && a.record.leaseExp == some l.expires && i.scope o == l.scope)
  match g.terminals.get id with
  | none => some none
  | some t =>
    if t.grant == l && t.rev != 0 && Exec.sees e t.exec && !a.exec.after t.exec &&
      decide (a.exec.at_ ≤ t.exec.at_) && decide (t.exec.at_ ≤ g.head.last) &&
      (!t.expired || decide (l.expires ≤ t.exec.at_)) && !g.due.contains ⟨l.expires, .lease id⟩
    then some (some t) else none

/-- Close one live lease: one stream slot returns, nothing else is refunded. -/
def Gw.close (g : Gw) (p : Policy) (e : Exec) (id : Nat) (l : Lease) (q : Quota) (x : Bool) : Gw :=
  { g with
    quotas := g.quotas.put l.scope { q with active := q.active - 1 }
    due := unmark ⟨l.expires, .lease id⟩ g.due
    terminals := g.terminals.put id ⟨p.qual.revision, l, x, e⟩ }

/-- `terminate_lease`: `some none` for an exact replay. -/
def Gw.terminate (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (id : Nat) (x : Bool) :
    Option (Option Gw) := do
  let l ← g.leases.get id
  let a ← g.admission o p e l.seq
  chk (a.record.lease == some id)
  let t ← g.terminal o a e id
  if t.isSome then some none
  else do
    chk (!x || decide (l.expires ≤ e.at_))
    let q ← (← g.quota l.scope e.at_)
    chk (q.gen == l.gen && q.active != 0 && g.due.contains ⟨l.expires, .lease id⟩)
    some (some (g.close p e id l q x))

/-- `transition::release_lease`. -/
def Gw.release (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (r : Record) : Option (Option Gw) := do
  chk (g.prepared o p e)
  let a ← g.admission o p e r.seq
  chk (a.record == r)
  let id ← r.lease
  g.terminate o p e id false

/-! ## Expiry -/

def Target.code : Target → Nat × Nat
  | .lease id => (0, id)
  | .quota s => (1, s)

def Due.le (x y : Due) : Bool :=
  decide (x.at_ < y.at_) || x.at_ == y.at_ && (decide (x.target.code.1 < y.target.code.1) ||
    x.target.code.1 == y.target.code.1 && decide (x.target.code.2 ≤ y.target.code.2))

/-- The due prefix of the ordered expiry index. -/
def Gw.duePrefix (g : Gw) (now n : Nat) : List Due :=
  ((g.due.filter (fun d => decide (d.at_ ≤ now))).mergeSort Due.le).take n

/-- Retire a quota row without leases; its generation stays recorded. -/
def Gw.retire (g : Gw) (d : Due) (scope : Nat) (q : Quota) : Gw :=
  { g with
    due := unmark d g.due
    quotas := g.quotas.del scope
    lifecycles := g.lifecycles.put scope (q.gen, false)
    head := { g.head with live := g.head.live - 1 } }

def Gw.expireOne (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (d : Due) : Option Gw := do
  chk (g.due.contains d && d.at_ != 0)
  match d.target with
  | .lease id => do
    let l ← g.leases.get id
    chk (l.expires == d.at_)
    (← g.terminate o p e id true)
  | .quota scope => do
    let q ← (← g.quota scope e.at_)
    chk (q.retire == d.at_ && q.active == 0 && g.head.live != 0)
    some (g.retire d scope q)

def Gw.expireAll (o : Opaque) (p : Policy) (e : Exec) : Gw → List Due → Option Gw
  | g, [] => some g
  | g, d :: t => do
    let g' ← g.expireOne o p e d
    Gw.expireAll o p e g' t

/-- `transition::expire`: nothing due changes nothing. -/
def Gw.expire (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (n : Nat) : Option (Option Gw) := do
  chk (decide (1 ≤ n) && decide (n ≤ 256) && g.prepared o p e)
  if g.duePrefix e.at_ n = [] then some none
  else (Gw.expireAll o p e g (g.duePrefix e.at_ n)).map some

/-! ## Facts -/

/-- A lease closes once: the terminal row was vacant, the stream slot was in use. -/
theorem terminate_spec {o g p e id x g'} (h : Gw.terminate o g p e id x = some (some g')) :
    ∃ l q, g.leases.get id = some l ∧ g.quota l.scope e.at_ = some (some q) ∧
      g.terminals.get id = none ∧ q.active ≠ 0 ∧ (x = true → l.expires ≤ e.at_) ∧
      g' = g.close p e id l q x := by
  simp only [Gw.terminate, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at h
  obtain ⟨l, hl, a, _, _, _, t, ht, h⟩ := h
  split at h
  · cases h
  · rename_i hns
    simp only [Option.bind_eq_some_iff, chk_some, Option.some.injEq, Bool.and_eq_true, bne_iff_ne,
      ne_eq, Bool.or_eq_true, Bool.not_eq_true', decide_eq_true_eq] at h
    obtain ⟨_, hx, oq, hq, q, rfl, _, ⟨⟨_, ha⟩, _⟩, rfl⟩ := h
    refine ⟨l, q, hl, hq, ?_, ha, fun e1 => ?_, rfl⟩
    · cases ht' : g.terminals.get id with
      | none => rfl
      | some y =>
        simp only [Gw.terminal, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, hl,
          ht'] at ht
        obtain ⟨_, _, _, _, _, _, ht⟩ := ht
        split at ht
        · cases ht; simp at hns
        · cases ht
    · rcases hx with hx | hx
      · rw [e1] at hx; cases hx
      · exact hx

/-- A sequence is acknowledged exactly once, in order, with a terminal disposition. -/
theorem acknowledge_spec {o g p e r d g'} (h : Gw.acknowledge o g p e r d = some (some g')) :
    r.seq = g.head.acked + 1 ∧ g.acks.get r.seq = none ∧ d.disp.terminal = true ∧
      (∃ a, g.admission o p e r.seq = some a ∧ a.record = r) ∧
      g' = { g with
        acks := g.acks.put r.seq ⟨r, p.qual.revision, e, d⟩
        head := { g.head with acked := r.seq } } := by
  simp only [Gw.acknowledge, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at h
  obtain ⟨_, _, _, hd, a, ha, _, hr, h⟩ := h
  simp only [Bool.and_eq_true] at hd
  split at h
  · simp only [Option.bind_eq_some_iff, chk_some] at h
    obtain ⟨_, _, _, _, h⟩ := h
    cases h
  · simp only [Option.bind_eq_some_iff, chk_some, Option.some.injEq, Bool.and_eq_true, beq_iff_eq,
      Option.isNone_iff_eq_none] at h
    obtain ⟨_, ⟨h1, h2⟩, rfl⟩ := h
    exact ⟨h1.symm, h2, hd.1.2, ⟨a, ha, by simpa using hr⟩, rfl⟩

end Iroha.Isi.SorafsMarket.Token.Gateway
