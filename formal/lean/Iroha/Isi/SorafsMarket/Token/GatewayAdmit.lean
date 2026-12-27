import Iroha.Isi.SorafsMarket.Token.GatewayTypes

/-! # Stream-token gateway: admission, quotas and leases -/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

/-- `Prepared::new`. -/
def Gw.prepared (o : Opaque) (g : Gw) (p : Policy) (e : Exec) : Bool :=
  p.valid o && (p.operators.map Prod.fst).contains e.by_ && Exec.ok e && decide (g.head.last ≤ e.at_) &&
  decide (g.head.acked ≤ g.head.high) && (g.head.revision != 0 || g.head == {}) &&
  (g.head.revision == 0 || g.head.last != 0) && decide (g.head.high ≤ g.head.revision) &&
  decide (g.head.live ≤ g.head.high)

/-- `read::live_lease` on an admitted record. -/
def Gw.liveLease (o : Opaque) (g : Gw) (a : Adm) (now : Nat) : Bool :=
  a.record.lease.any (fun id => (g.terminals.get id).isNone && a.record.leaseExp.any (fun x => decide (now < x)) &&
    (g.leases.get id).any (fun l => a.request.identity.any (fun i =>
      ((g.quota (i.scope o) now).bind id').any (fun q =>
        l.seq == a.record.seq && some l.expires == a.record.leaseExp && l.scope == i.scope o &&
        l.gen == q.gen && q.active != 0 && decide (now < q.retire) && decide (now < i.expires) &&
        g.identities.get (i.scope o) == some i && g.due.contains ⟨l.expires, .lease id⟩))))
where id' (x : Option Quota) : Option Quota := x

/-- Reset the elapsed windows. -/
def Quota.roll (q : Quota) (now : Nat) : Quota :=
  { q with
    reqStart := if 60000 ≤ now - q.reqStart then now else q.reqStart
    requests := if 60000 ≤ now - q.reqStart then 0 else q.requests
    byteStart := if 1000 ≤ now - q.byteStart then now else q.byteStart
    bytes := if 1000 ≤ now - q.byteStart then 0 else q.bytes }

def retryAfter (start dur now : Nat) : Nat := (start + dur - now + 999) / 1000

/-- The limit a request would exceed, in the fixed order. -/
def Quota.violation (q : Quota) (i : Identity) (req now : Nat) : Option (Violation × Option Nat) :=
  if i.streams ≤ q.active then some (.concurrency, none)
  else if i.rpm ≤ q.requests then some (.requests, some (retryAfter q.reqStart 60000 now))
  else if i.rate < q.bytes + req then some (.bytes, some (retryAfter q.byteStart 1000 now))
  else none

/-- One more lease, request and byte charge; the row retires after every window and lease. -/
def Quota.charge (q : Quota) (i : Identity) (req expiry : Nat) : Quota :=
  { q with
    requests := q.requests + 1
    bytes := q.bytes + req
    active := q.active + 1
    retire := min (max (max (max q.retire expiry) (q.reqStart + 60000)) (q.byteStart + 1000)) i.expires }

def Quota.bounded (q : Quota) (i : Identity) : Bool :=
  decide (q.active ≤ i.streams) && decide (q.requests ≤ i.rpm) && decide (q.bytes ≤ i.rate)

/-- The permanent identity of a token, claimed at its first accepted use. -/
def Gw.claim (g : Gw) (scope : Nat) (i : Identity) : Option Gw :=
  match g.identities.get scope with
  | some _ => some g
  | none =>
    if (g.lifecycles.get scope).isNone then
      some { g with
        identities := g.identities.put scope i
        lifecycles := g.lifecycles.put scope (0, false) }
    else none

def unmark (d : Due) (l : List Due) : List Due := l.filter (· != d)

/-- The live quota row before this request, and the gateway without its retirement marker; a new row
takes the next generation and one tracked-token slot. -/
def Gw.opened (g : Gw) (p : Policy) (scope : Nat) (prev : Option Quota) : Option (Gw × Nat) :=
  match prev with
  | some q => some ({ g with due := unmark ⟨q.retire, .quota scope⟩ g.due }, q.gen)
  | none => do
    chk (decide (g.head.live < p.qual.maxTokens))
    let l ← g.lifecycles.get scope
    let n ← addMax u64Max l.1 1
    some ({ g with
      lifecycles := g.lifecycles.put scope (n, true)
      head := { g.head with live := g.head.live + 1 } }, n)

/-- Store the charged row, its marker, the lease and the lease marker. -/
def Gw.granted (g : Gw) (scope id : Nat) (q : Quota) (l : Lease) : Option Gw := do
  chk (!g.due.contains ⟨q.retire, .quota scope⟩)
  chk (g.leases.get id).isNone
  chk (!g.due.contains ⟨l.expires, .lease id⟩)
  some { g with
    quotas := g.quotas.put scope q
    leases := g.leases.put id l
    due := ⟨l.expires, .lease id⟩ :: ⟨q.retire, .quota scope⟩ :: g.due }

/-- The row before this request. -/
def basis (prev : Option Quota) (now : Nat) : Quota := prev.getD ⟨0, now, 0, now, 0, 0, 0⟩

/-- Grant a lease, or classify the request as a violation. -/
def Gw.lease (o : Opaque) (g : Gw) (p : Policy) (i : Identity) (rec : Record) (req expiry now : Nat) :
    Option (Gw × Record) := do
  chk (g.due.all (fun d => decide (now < d.at_)))
  let prev ← g.quota (i.scope o) now
  chk ((basis prev now).bounded i && decide ((basis prev now).reqStart ≤ now) &&
    decide ((basis prev now).byteStart ≤ now))
  chk (decide ((((basis prev now).roll now).bytes + req) ≤ u64Max))
  match ((basis prev now).roll now).violation i req now with
  | some v => some (g, { rec with status := .violation v.1, retry := v.2 })
  | none => do
    let x ← g.opened p (i.scope o) prev
    let id := o.leaseId p.qual.gateway rec.seq rec.context
    let q := { ((basis prev now).roll now).charge i req expiry with gen := x.2 }
    let g' ← x.1.granted (i.scope o) id q ⟨rec.seq, i.scope o, x.2, expiry⟩
    some (g', { rec with lease := some id, leaseExp := some expiry, tokenExp := some (i.expires / 1000) })

/-- `admit_quota`. -/
def Gw.admitQuota (o : Opaque) (g : Gw) (p : Policy) (r : Request) (rec : Record) (now : Nat) :
    Option (Gw × Record) := do
  let i ← r.identity
  let q ← r.quota
  chk (decide (r.validated < i.expires) && decide (r.validated + p.qual.ttl ≤ u64Max))
  chk (decide (now < min (r.validated + p.qual.ttl) i.expires))
  if (g.identities.get (i.scope o)).any (· != i) then
    some (g, { rec with status := .violation .identity })
  else do
    let g1 ← g.claim (i.scope o) i
    g1.lease o p i rec q.requested (min (r.validated + p.qual.ttl) i.expires) now

/-- The quota part runs only for accepted requests. -/
def Gw.classify (o : Opaque) (g : Gw) (p : Policy) (r : Request) (rec : Record) (now : Nat) :
    Option (Gw × Record) :=
  if r.status = .accepted then g.admitQuota o p r rec now else some (g, rec)

def Request.record (r : Request) (p : Policy) (seq : Nat) : Record :=
  ⟨r.attempt, p.qual, r.provider, seq, r.context, r.body, r.key, r.validated, r.status, none, none,
    none, none⟩

/-- A new admission: freshness, pending capacity, classification, permanent rows. -/
def Gw.admitNew (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (r : Request) :
    Option (Gw × Record) := do
  chk (decide (r.validated ≤ e.at_) && decide (e.at_ - r.validated ≤ p.maxAge))
  chk (decide (g.head.high - g.head.acked < p.qual.maxPending))
  let n ← addMax u64Max g.head.high 1
  let x ← g.classify o p r (r.record p n) e.at_
  chk (o.shape x.2 r && p.qual.admits x.2)
  chk ((x.1.contexts.get r.context).isNone && (x.1.admissions.get n).isNone)
  some ({ x.1 with
    contexts := x.1.contexts.put r.context (n, o.requestDigest r)
    admissions := x.1.admissions.put n ⟨r, x.2, e⟩
    head := { x.1.head with high := n } }, x.2)

/-- An exact replay of a retained request, with a live lease when one was granted. -/
def Gw.replayed (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (r : Request) (c : Nat × Nat) :
    Option Record := do
  let a ← g.admission o p e c.1
  chk (c.2 == o.requestDigest r && a.request == r)
  chk (a.record.lease.isNone || g.liveLease o a e.at_)
  some a.record

/-- `transition::admit`: the record, and the changed gateway unless this is a replay. -/
def Gw.admit (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (r : Request) :
    Option (Option Gw × Record) := do
  chk (g.prepared o p e && o.request r && p.allows e.at_)
  match g.contexts.get r.context with
  | some c => (g.replayed o p e r c).map (fun x => (none, x))
  | none => (g.admitNew o p e r).map (fun x => (some x.1, x.2))

/-! ## Bounds -/

theorem violation_none {q : Quota} {i req now} (h : q.violation i req now = none) :
    q.active < i.streams ∧ q.requests < i.rpm ∧ q.bytes + req ≤ i.rate := by
  unfold Quota.violation at h
  split at h
  · cases h
  · split at h
    · cases h
    · split at h
      · cases h
      · omega

theorem charge_bounded {q : Quota} {i req expiry now} (h : q.violation i req now = none) :
    (q.charge i req expiry).bounded i = true := by
  obtain ⟨h1, h2, h3⟩ := violation_none h
  simp only [Quota.bounded, Quota.charge, Bool.and_eq_true, decide_eq_true_eq]
  omega

/-- A granted lease keeps its scope within the signed stream, request and byte limits, and the quota
row outlives the lease. -/
theorem lease_bounded {o g p i rec req expiry now g' rec' id}
    (h : Gw.lease o g p i rec req expiry now = some (g', rec')) (hl : rec.lease = none)
    (hg : rec'.lease = some id) (hx : expiry ≤ i.expires) :
    ∃ q, g'.quotas.get (i.scope o) = some q ∧ q.active ≤ i.streams ∧ q.requests ≤ i.rpm ∧
      q.bytes ≤ i.rate ∧ expiry ≤ q.retire ∧ 0 < q.active := by
  simp only [Gw.lease, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at h
  obtain ⟨_, _, prev, _, _, _, _, _, h⟩ := h
  cases hv : ((basis prev now).roll now).violation i req now with
  | some v =>
    simp only [hv, Option.some.injEq, Prod.mk.injEq] at h
    obtain ⟨_, rfl⟩ := h
    have : rec.lease = some id := hg
    rw [hl] at this; cases this
  | none =>
    simp only [hv, Option.bind_eq_some_iff, Option.some.injEq, Prod.mk.injEq, Gw.granted,
      Option.bind_eq_bind, chk_some] at h
    obtain ⟨x, _, g2, ⟨_, _, _, _, _, _, rfl⟩, rfl, _⟩ := h
    have hb := charge_bounded (expiry := expiry) hv
    simp only [Quota.bounded, Bool.and_eq_true, decide_eq_true_eq] at hb
    refine ⟨_, Table.get_put_same _ _ _, hb.1.1, hb.1.2, hb.2, ?_, Nat.succ_pos _⟩
    show expiry ≤ min (max (max (max _ expiry) _) _) i.expires
    omega

end Iroha.Isi.SorafsMarket.Token.Gateway
