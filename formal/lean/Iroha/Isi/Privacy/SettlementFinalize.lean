import Iroha.Isi.Privacy.SettlementPrepare

/-! Global settlement publishes every checked leg atomically. Each leg's outputs append to the
current pool in block order. Its anchor must still be retained, however far the head has moved
since registration. Nullifier, root and recipient references include the exact receipt digest,
ordinal and consensus height. A bridge bundle's Finalize also redeems its ordinary-account plan
in the same transaction. Each funding lock pays its whole amount from custody to its credit and
is closed. Finalize releases the bundle's pins with its other staged rows and redeems exactly
the locks it pinned. -/
namespace Iroha.Isi.Privacy.Settlement

def Receipt.shape (c : Material) (r : Receipt) : Bool :=
  let b := r.material.barrier
  let m := b.manifest
  b.version == 1 && m.valid c.toWire && decide (m.context ≤ r.height ∧ r.height ≤ m.expiry) &&
  b.deltas.length == m.legs.length && b.prepares.length == m.legs.length &&
  r.material.commits.length == m.legs.length && b.catalog.valid c.toWire m &&
  (r.material.commits.head?.map (fun q => q.body.prepared)) == some b.prepared &&
  decide ((b.deltas.flatMap (fun d => d.encrypted.map Encrypted.recipient)).Nodup) &&
  m.legs.zipIdx.all (fun (l,i) => (do
    let d ← b.deltas[i]?
    let p ← b.prepares[i]?
    let q ← r.material.commits[i]?
    let roster ← b.catalog.atLeg i
    let pb ← phaseBody c.toWire m roster l d false 1
    let cb ← phaseBody c.toWire m roster l d true b.prepared
    return d.valid && p.shape i pb && q.shape i cb &&
      roster.suite c.toWire == some p.signature.suite &&
      roster.suite c.toWire == some q.signature.suite).getD false) &&
  (c.receiptLength r).any (fun n => decide (n ≤ 4*1024*1024))

def Receipt.verified (c : Material) (r : Receipt) : Bool :=
  let b := r.material.barrier
  b.valid c.toWire && b.manifest.legs.zipIdx.all (fun (l,i) => (do
    let roster ← b.catalog.atLeg i
    let d ← b.deltas[i]?
    let q ← r.material.commits[i]?
    let cb ← phaseBody c.toWire b.manifest roster l d true b.prepared
    return q.verify c.toWire roster i cb).getD false)

structure Planned where
  delta : Delta
  pool : Pool
  ref : Ref

structure FinalPlan where
  binding : Binding
  receipt : Receipt
  keys : List Resource
  /-- The funding locks the bundle row pins, read before the rows are released. -/
  pins : List Nat
  legs : List Planned

/-- A bridge bundle's ordinary-account plan with the digest its certified deltas bind. -/
def accountOf (c : Material) (v : Commit) (plan : Option AccountPlan) : Option (AccountPlan × Nat) :=
  (accountAuthorization c v.barrier.manifest v.barrier.deltas plan).bind (withDigest plan)

theorem accountOf_none (c : Material) (v : Commit) : accountOf c v none = none := by
  unfold accountOf; cases accountAuthorization c v.barrier.manifest v.barrier.deltas none <;> rfl

def finalizePlan (c : Material) (s : CarrierState) (a : AccountId) (v : Commit)
    (plan : Option AccountPlan) : Option FinalPlan := do
  let b := v.barrier
  let m := b.manifest
  if a != m.sponsor then none else
  let hash ← c.commitPayloadHash v
  let instruction ← c.commitInstructionHash v plan
  let binding ← consume c s hash instruction
  let _ ← accountAuthorization c m b.deltas plan
  let r := Receipt.mk v s.ctx.height
  guard (continuation c s && m.network == s.network && r.shape c && continuedAuthorities c s b)
  guard (r.verified c && s.ctx.height != 0 && (s.receipts m.bundle).isNone && (s.aborts m.bundle).isNone)
  let ks ← exactLocks c.toWire s.staged b
  let digest ← c.receiptHash r
  guard (decide ((b.deltas.map Delta.key).Nodup))
  let plans ← b.deltas.zipIdx.mapM fun (d,i) => do
    let p ← nextPool c.hashes s.toState m.context m.expiry s.ctx.height d
    guard (fresh s d p)
    return Planned.mk d p ⟨m.bundle,digest,i,s.ctx.height⟩
  return ⟨binding,r,ks,pinsOf s.staged m.bundle,plans⟩

/-- One redemption: the funding lock's escrow id and row, and its exact movement. -/
structure Payout where
  id : Nat
  lock : AccountLock
  source : AssetKey
  target : AssetKey
  quantity : Nat
  deriving DecidableEq

/-- A credit takes its asset's lock and exactly its whole remaining amount. -/
def creditPayout (sources : List (Nat × AccountLock × AssetKey)) (cr : AccountRow) :
    Option Payout :=
  match sources.find? (fun x => x.2.1.asset == cr.bucket.definition) with
  | none => none
  | some x =>
    if cr.quantity = x.2.1.remaining ∧ cr.quantity ≠ 0 then
      some ⟨x.1,x.2.1,x.2.2,cr.bucket,cr.quantity⟩ else none

/-- `escrow::account_settlement::redeem`: the locks Finalize released are exactly the plan's
funding locks in debit order; one lock per asset, and one credit per lock. A bundle without a plan
pinned nothing. The bucket resolution and atomic-scale check of `validate_bucket` are not modelled;
the ledger's numeric spec admission in `Ledger.move` stands in for them. Escrow events and
`closed_at_ms` are omitted. -/
def payouts (c : Material) (s : CarrierState) (l : Ledger) (pins : List Nat) :
    Option (AccountPlan × Nat) → Option (List Payout)
  | none => if pins = [] then some [] else none
  | some (p,digest) =>
    if p.network ≠ s.network ∨ p.debits.map (fun d => c.lockId p.network d.ticket) ≠ pins then none else
    match p.debits.mapM (debitLock c s l p (c.lockEvidence p.network digest)) with
    | none => none
    | some sources =>
      if (sources.map (·.2.1.asset)).Nodup ∧ (p.credits.map (·.bucket.definition)).Nodup ∧
          p.credits.length = sources.length
      then p.credits.mapM (creditPayout sources) else none

/-- The verified escrow movements, in credit order. -/
def pay : List Payout → Prog CarrierState Unit
  | [] => pure ()
  | x :: xs => move x.source x.target x.quantity >>= fun _ => pay xs

def payLedger (l : Ledger) : List Payout → Except Err Ledger
  | [] => .ok l
  | x :: xs => match l.move x.source x.target x.quantity with
    | .error e => .error e
    | .ok l' => payLedger l' xs

theorem pay_ok (ps : List Payout) (w w' : World CarrierState) {u : Unit} :
    (pay ps).run w = .ok (u,w') ↔ ∃ l, payLedger w.ledger ps = .ok l ∧ w' = {w with ledger := l} := by
  induction ps generalizing w with
  | nil => cases u; simp [pay,payLedger,eq_comm]
  | cons x xs ih =>
    simp only [pay,payLedger,bind_ok_iff,move_ok_iff]
    constructor
    · rintro ⟨_,_,⟨l,hl,rfl⟩,hr⟩
      rw [hl]
      exact (ih _).1 hr
    · intro ⟨l,hl,hw⟩
      cases hm : w.ledger.move x.source x.target x.quantity with
      | error e => rw [hm] at hl; cases hl
      | ok l' =>
        rw [hm] at hl
        exact ⟨(),_,⟨l',rfl,rfl⟩,(ih _).2 ⟨l,hl,hw⟩⟩

theorem pay_within (ps : List Payout) : (pay ps).Within Effects.transfers := by
  induction ps with
  | nil => exact Prog.Within.pure _
  | cons x xs ih => exact Prog.Within.bind (Prog.Within.move _ _ _ rfl) (fun _ => ih)

/-- A paid lock is drawn down to zero and closed; every other escrow row is unchanged. -/
def closeLocks (rows : Nat → Option AccountLock) (ps : List Payout) : Nat → Option AccountLock :=
  fun id => match ps.find? (·.id == id) with
    | some x => some {x.lock with remaining := 0, locked := false}
    | none => rows id

/-- Preflight requires every publication key to be vacant. Expressing the insertion as
left-biased union also exposes permanence directly to the reachable-state proof. -/
def fill {α : Type} (row : Option α) (v : Option α) : Option α :=
  match row with | some a => some a | none => v

def publish (c : Material) (s : CarrierState) (l : Planned) : CarrierState :=
  let d := l.delta
  let p := l.pool
  {s with
    pools := putRow s.pools d.key (some p)
    origins := putRow s.origins (d.key,p.epoch,p.root) (some (.settlement (c.referenceEncoding l.ref)))
    nullifiers := fun k => fill (s.nullifiers k)
      (if k.1 == d.key && d.nullifiers.contains k.2 then some l.ref else none)
    outputs := fun k => fill (s.outputs k)
      (if k.1 == d.key then (d.encrypted.find? (fun o => o.commitment == k.2)).map (l.ref,·) else none)
    recipients := fun k => fill (s.recipients k)
      (if (d.encrypted.map Encrypted.recipient).contains k then some l.ref else none)}

def finalizeAfter (c : Material) (s : CarrierState) (p : FinalPlan) (ps : List Payout) : CarrierState :=
  let installed := p.legs.foldl (publish c) s
  let cleared := removeLocks installed p.keys
  let m := p.receipt.material.barrier.manifest
  {cleared with
    binding := some p.binding
    receipts := putRow s.receipts m.bundle (some p.receipt)
    receiptLegs := (p.receipt.height,m.legs.map Leg.key) :: s.receiptLegs
    escrows := closeLocks s.escrows ps}

def finalize (c : Material) (a : AccountId) (v : Commit) (plan : Option AccountPlan) :
    Prog CarrierState Unit := do
  let w ← view
  let p ← expect (finalizePlan c w.fam a v plan) .policy
  let ps ← expect (payouts c w.fam w.ledger p.pins (accountOf c v plan)) .policy
  pay ps
  setFam (finalizeAfter c w.fam p ps)

theorem finalize_ok (c : Material) (a : AccountId) (v : Commit) (plan : Option AccountPlan)
    (w w' : World CarrierState) :
    (finalize c a v plan).run w = .ok ((),w') ↔
    ∃ p ps l, finalizePlan c w.fam a v plan = some p ∧
      payouts c w.fam w.ledger p.pins (accountOf c v plan) = some ps ∧
      payLedger w.ledger ps = .ok l ∧
      w' = {w with ledger := l, fam := finalizeAfter c w.fam p ps} := by
  simp only [finalize,bind_ok_iff,view_ok_iff,expect_ok_iff,pay_ok,setFam_ok_iff]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,p,_,⟨hp,rfl⟩,ps,_,⟨hps,rfl⟩,_,_,⟨l,hl,rfl⟩,rfl⟩
    exact ⟨p,ps,l,hp,hps,hl,rfl⟩
  · rintro ⟨p,ps,l,hp,hps,hl,rfl⟩
    exact ⟨w,w,⟨rfl,rfl⟩,p,w,⟨hp,rfl⟩,ps,w,⟨hps,rfl⟩,(),_,⟨l,hl,rfl⟩,rfl⟩

theorem finalize_effects (c : Material) (a : AccountId) (v : Commit) (plan : Option AccountPlan) :
    (finalize c a v plan).Within Effects.transfers := by
  unfold finalize; effects [pay_within]

theorem finalize_sponsor {c a v plan w w'} (h : (finalize c a v plan).run w = .ok ((),w')) :
    a = v.barrier.manifest.sponsor := by
  obtain ⟨p,_,_,hp,_⟩ := (finalize_ok ..).1 h
  by_cases he : a = v.barrier.manifest.sponsor
  · exact he
  · simp [finalizePlan,he] at hp

/-- Finalize only moves value: no asset's total changes, and over any complete key set every
asset's balances sum to the same total. -/
theorem finalize_conserves {c a v plan w w'} (h : (finalize c a v plan).run w = .ok ((),w')) :
    w'.ledger.supply = w.ledger.supply :=
  (finalize_effects c a v plan).supply_eq rfl rfl rfl h

theorem mapM_mem {α β : Type} {f : α → Option β} :
    ∀ {xs : List α} {ys : List β}, xs.mapM f = some ys → ∀ y ∈ ys, ∃ x ∈ xs, f x = some y
  | [], ys, h => by simp at h; subst h; simp
  | x :: xs, ys, h => by
    simp only [List.mapM_cons] at h
    cases hb : f x with
    | none => simp [hb] at h
    | some b =>
      cases hbs : xs.mapM f with
      | none => simp [hb,hbs] at h
      | some bs =>
        simp [hb,hbs] at h
        subst h
        intro y hy
        rcases List.mem_cons.1 hy with rfl | hy
        · exact ⟨x,List.mem_cons_self,hb⟩
        · obtain ⟨x',hx',e⟩ := mapM_mem hbs y hy
          exact ⟨x',List.mem_cons_of_mem _ hx',e⟩

theorem debitLock_some {c s l p ev d y} (h : debitLock c s l p ev d = some y) :
    s.escrows y.1 = some y.2.1 ∧ y.2.1.locked = true ∧ y.2.1.amount = d.quantity ∧
      y.2.1.remaining = y.2.1.amount ∧ y.2.2 = ⟨y.2.1.custody, y.2.1.asset, d.bucket.scope⟩ ∧
      y.2.1.asset = d.bucket.definition := by
  unfold debitLock at h
  split at h
  · cases h
  · rename_i r hr
    split at h
    · rename_i hc
      cases h
      exact ⟨hr, hc.1, hc.2.2.2.2.2.1, hc.2.2.2.2.2.2.1, rfl, hc.2.2.1⟩
    · cases h

theorem creditPayout_some {sources cr x} (h : creditPayout sources cr = some x) :
    ∃ y ∈ sources, y.2.1.asset = cr.bucket.definition ∧ cr.quantity = y.2.1.remaining ∧
      cr.quantity ≠ 0 ∧ x = ⟨y.1, y.2.1, y.2.2, cr.bucket, cr.quantity⟩ := by
  unfold creditPayout at h
  split at h
  · cases h
  · rename_i y hf
    split at h
    · rename_i hc
      cases h
      exact ⟨y, List.mem_of_find?_eq_some hf, by simpa using List.find?_some hf, hc.1, hc.2, rfl⟩
    · cases h

/-- Every payout draws its lock's whole recorded amount from the lock's own custody balance to
an account of the lock's asset; the lock was live and unspent. -/
theorem payout_exact {c s l pins acc ps} (h : payouts c s l pins acc = some ps) :
    ∀ x ∈ ps, s.escrows x.id = some x.lock ∧ x.lock.locked = true ∧
      x.quantity = x.lock.amount ∧ x.lock.remaining = x.lock.amount ∧ x.quantity ≠ 0 ∧
      x.source = ⟨x.lock.custody, x.lock.asset, x.source.scope⟩ ∧
      x.target.definition = x.lock.asset := by
  intro x hx
  unfold payouts at h
  split at h
  · split at h
    · cases h; cases hx
    · cases h
  · split at h
    · cases h
    · split at h
      · cases h
      · rename_i sources hsrc
        split at h
        · obtain ⟨cr,_,hcr⟩ := mapM_mem h x hx
          obtain ⟨y,hy,ha,hq,hz,rfl⟩ := creditPayout_some hcr
          obtain ⟨d,_,hd⟩ := mapM_mem hsrc y hy
          obtain ⟨he,hl,_,hrem,hsy,_⟩ := debitLock_some hd
          refine ⟨he,hl,hq.trans hrem,hrem,hz,?_,ha.symm⟩
          show y.2.2 = ⟨y.2.1.custody, y.2.1.asset, y.2.2.scope⟩
          rw [hsy]
        · cases h

/-- Finalize redeems exactly its authorized plan: every payout pays a live, unspent lock's whole
recorded amount from that lock's own custody balance to an account of the lock's asset, and the
ledger afterwards is exactly those movements applied in order. -/
theorem finalize_pays_locks {c a v plan w w'} (h : (finalize c a v plan).run w = .ok ((),w')) :
    ∃ pins ps, payouts c w.fam w.ledger pins (accountOf c v plan) = some ps ∧
      payLedger w.ledger ps = .ok w'.ledger ∧
      ∀ x ∈ ps, w.fam.escrows x.id = some x.lock ∧ x.lock.locked = true ∧
        x.quantity = x.lock.amount ∧ x.lock.remaining = x.lock.amount ∧ x.quantity ≠ 0 ∧
        x.source = ⟨x.lock.custody, x.lock.asset, x.source.scope⟩ ∧
        x.target.definition = x.lock.asset := by
  obtain ⟨p,ps,l,_,hps,hl,rfl⟩ := (finalize_ok ..).1 h
  exact ⟨p.pins,ps,hps,hl,payout_exact hps⟩

theorem mapM_length {α β : Type} {f : α → Option β} :
    ∀ {xs : List α} {ys : List β}, xs.mapM f = some ys → ys.length = xs.length
  | [], ys, h => by simp at h; subst h; rfl
  | x :: xs, ys, h => by
    simp only [List.mapM_cons] at h
    cases hb : f x with
    | none => simp [hb] at h
    | some b =>
      cases hbs : xs.mapM f with
      | none => simp [hb,hbs] at h
      | some bs =>
        simp [hb,hbs] at h
        subst h
        simp [mapM_length hbs]

theorem mapM_cover {α β : Type} {f : α → Option β} :
    ∀ {xs : List α} {ys : List β}, xs.mapM f = some ys → ∀ x ∈ xs, ∃ y ∈ ys, f x = some y
  | [], _, _ => by intro x hx; cases hx
  | x :: xs, ys, h => by
    simp only [List.mapM_cons] at h
    cases hb : f x with
    | none => simp [hb] at h
    | some b =>
      cases hbs : xs.mapM f with
      | none => simp [hb,hbs] at h
      | some bs =>
        simp [hb,hbs] at h
        subst h
        intro z hz
        rcases List.mem_cons.1 hz with rfl | hz
        · exact ⟨b,List.mem_cons_self,hb⟩
        · obtain ⟨y,hy,e⟩ := mapM_cover hbs z hz
          exact ⟨y,List.mem_cons_of_mem _ hy,e⟩

/-- A plan's redemption pays every credit exactly once: one payout per credit, each to the
credit's own bucket in the credit's own quantity. -/
theorem payouts_credits {c s l pins p d ps} (h : payouts c s l pins (some (p,d)) = some ps) :
    ps.length = p.credits.length ∧
      ∀ cr ∈ p.credits, ∃ x ∈ ps, x.target = cr.bucket ∧ x.quantity = cr.quantity := by
  simp only [payouts] at h
  by_cases hn : p.network ≠ s.network ∨ p.debits.map (fun d => c.lockId p.network d.ticket) ≠ pins
  · rw [if_pos hn] at h; cases h
  · rw [if_neg hn] at h
    cases hsrc : p.debits.mapM (debitLock c s l p (c.lockEvidence p.network d)) with
    | none => rw [hsrc] at h; cases h
    | some sources =>
      rw [hsrc] at h
      by_cases hc : (sources.map (·.2.1.asset)).Nodup ∧ (p.credits.map (·.bucket.definition)).Nodup ∧
          p.credits.length = sources.length
      · simp only [if_pos hc] at h
        refine ⟨mapM_length h,fun cr hcr => ?_⟩
        obtain ⟨x,hx,hcx⟩ := mapM_cover h cr hcr
        obtain ⟨_,_,_,_,_,rfl⟩ := creditPayout_some hcx
        exact ⟨_,hx,rfl,rfl⟩
      · simp only [if_neg hc] at h; cases h

theorem guard_bind_some {α : Type} {p : Prop} [Decidable p] {f : Unit → Option α} {r : α}
    (h : (guard p : Option Unit).bind f = some r) : p ∧ f () = some r := by
  by_cases hp : p
  · simp [hp] at h ⊢; exact h
  · simp [hp,guard] at h
    cases h

/-- With a plan, an authorized bundle redeems that very plan. -/
theorem accountOf_plan {c v p r}
    (h : accountAuthorization c v.barrier.manifest v.barrier.deltas (some p) = some r) :
    ∃ d, accountOf c v (some p) = some (p,d) := by
  have hr : ∃ d, r = some d := by
    have h' := h
    unfold accountAuthorization at h'
    cases hd : c.planDigest p (v.barrier.manifest.legs.map Leg.key) with
    | none => simp [hd] at h'
    | some d =>
      refine ⟨d,?_⟩
      simp only [hd] at h'
      have h₂ := (guard_bind_some (guard_bind_some h').2).2
      simp at h₂
      exact h₂.symm
  obtain ⟨d,rfl⟩ := hr
  exact ⟨d,by simp [accountOf,h,withDigest]⟩

/-- The finalized plan is the one every certified delta binds: a bridge bundle cannot finalize
without its plan, and no plan rides on a bundle whose deltas bind none. -/
theorem finalize_authorized {c a v plan w w'} (h : (finalize c a v plan).run w = .ok ((),w')) :
    (accountAuthorization c v.barrier.manifest v.barrier.deltas plan).isSome := by
  obtain ⟨p,_,_,hp,_⟩ := (finalize_ok ..).1 h
  cases ha : accountAuthorization c v.barrier.manifest v.barrier.deltas plan with
  | some _ => rfl
  | none =>
    by_cases he : a = v.barrier.manifest.sponsor
    · simp [finalizePlan,he,ha] at hp
    · simp [finalizePlan,he] at hp

/-- Finalize credits every row of its plan: the ledger afterwards is exactly one payout per
credit applied in order, and each credit's payout goes to the credit's own bucket in the credit's
own quantity. -/
theorem finalize_pays_credits {c a v p w w'} (h : (finalize c a v (some p)).run w = .ok ((),w')) :
    ∃ ps, payLedger w.ledger ps = .ok w'.ledger ∧ ps.length = p.credits.length ∧
      ∀ cr ∈ p.credits, ∃ x ∈ ps, x.target = cr.bucket ∧ x.quantity = cr.quantity := by
  obtain ⟨_,ps,l,_,hps,hl,rfl⟩ := (finalize_ok ..).1 h
  obtain ⟨r,hr⟩ := Option.isSome_iff_exists.1 (finalize_authorized h)
  obtain ⟨d,hd⟩ := accountOf_plan hr
  rw [hd] at hps
  exact ⟨ps,hl,payouts_credits hps⟩

/-- A plain bundle's Finalize moves no value and touches no escrow row. -/
theorem finalize_plain {c a v w w'} (h : (finalize c a v none).run w = .ok ((),w')) :
    w'.ledger = w.ledger ∧ w'.fam.escrows = w.fam.escrows := by
  obtain ⟨p,ps,l,hp,hps,hl,rfl⟩ := (finalize_ok ..).1 h
  rw [accountOf_none] at hps
  have hps' : ps = [] := by
    simp only [payouts] at hps
    split at hps
    · exact (Option.some.inj hps).symm
    · cases hps
  subst hps'
  simp [payLedger] at hl
  subst hl
  exact ⟨rfl,funext fun _ => by simp [finalizeAfter,closeLocks]⟩

/-- Every redeemed lock is closed with nothing remaining, and every other escrow row is unchanged. -/
theorem finalize_closes_locks {c a v plan w w'} (h : (finalize c a v plan).run w = .ok ((),w')) :
    ∃ pins ps, payouts c w.fam w.ledger pins (accountOf c v plan) = some ps ∧
      (∀ x ∈ ps, ∃ r, w'.fam.escrows x.id = some r ∧ r.locked = false ∧ r.remaining = 0) ∧
      (∀ id, ps.all (·.id != id) → w'.fam.escrows id = w.fam.escrows id) := by
  obtain ⟨p,ps,l,hp,hps,hl,rfl⟩ := (finalize_ok ..).1 h
  refine ⟨p.pins,ps,hps,fun x hx => ?_,fun id hid => ?_⟩
  · cases hf : ps.find? (·.id == x.id) with
    | none => exact absurd (List.find?_eq_none.1 hf x hx) (by simp)
    | some y => exact ⟨{y.lock with remaining := 0, locked := false},
        by simp [finalizeAfter,closeLocks,hf],rfl,rfl⟩
  · have : ps.find? (·.id == id) = none := by
      rw [List.find?_eq_none]; intro y hy; simpa using List.all_eq_true.1 hid y hy
    simp [finalizeAfter,closeLocks,this]

theorem published_spend_persists {c : Material} {k : PoolKey × Nat} {r : Ref}
    (legs : List Planned) (s : CarrierState) (h : s.nullifiers k = some r) :
    (legs.foldl (publish c) s).nullifiers k = some r := by
  induction legs generalizing s with
  | nil => exact h
  | cons l ls ih => exact ih _ (by simp [publish,fill,h])

inductive CarrierReachable (c : Material) (start : World CarrierState) : World CarrierState → Prop
  | initial : CarrierReachable c start start
  | prepareStep : CarrierReachable c start w → (prepare c a b plan).run w = .ok ((),w') → CarrierReachable c start w'
  | abortStep : CarrierReachable c start w → (abort c a m r).run w = .ok ((),w') → CarrierReachable c start w'
  | commitStep : CarrierReachable c start w → (finalize c a v plan).run w = .ok ((),w') → CarrierReachable c start w'

theorem reachable_spend_persists {c start w k r} (h : CarrierReachable c start w)
    (spent : start.fam.nullifiers k = some r) : w.fam.nullifiers k = some r := by
  induction h with
  | initial => exact spent
  | prepareStep _ he hi => rw [(prepare_no_finalization he).2.2.2.1]; exact hi
  | abortStep _ he hi => rw [(abort_preserves_funds he).2.2]; exact hi
  | commitStep _ he hi =>
    obtain ⟨p,_,_,_,_,_,rfl⟩ := (finalize_ok ..).1 he
    exact published_spend_persists p.legs _ hi

theorem finalized_spend_persists {c a v plan w w' k r}
    (h : (finalize c a v plan).run w = .ok ((),w')) (spent : w.fam.nullifiers k = some r) :
    w'.fam.nullifiers k = some r :=
  reachable_spend_persists (.commitStep .initial h) spent

isi "iroha.private_settlement.finalize_atomic_bundle.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::impl Execute for FinalizeAtomicPrivateSettlementV1",
    "crates/iroha_core/src/state.rs::pub(crate) fn apply_private_settlement_receipt_v1(",
    "crates/iroha_core/src/state.rs::fn release_private_settlement_lock_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn plan_private_settlement_receipt_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::fn exact_staged_lock_keys_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub(crate) fn rebuild_private_settlement_lock_indexes_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::fn prepare_barrier_from_receipt_v1(",
    "crates/iroha_core/src/private_settlement/protocol.rs::pub fn verify_private_settlement_receipt_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement.rs::impl PrivateSettlementReceiptV1",
    "crates/iroha_data_model/src/nexus/private_settlement/committee_signature.rs::impl PrivateSettlementCommitteeSuiteV1 {",
    "crates/iroha_data_model/src/nexus/private_settlement/committee_signature.rs::impl PrivateSettlementQuorumSignatureV1 {",
    "crates/iroha_data_model/src/nexus/private_settlement/context/authority.rs::pub fn validate_private_settlement_authority_cryptography_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement/context/authority.rs::pub fn validate_private_settlement_committee_assignment_v1(",
    "crates/iroha_data_model/src/nexus/private_settlement.rs::pub fn private_settlement_encrypted_output_has_codec_shape_v1(",
    "crates/iroha_core/src/private_settlement/state.rs::impl PrivateSettlementPoolStateExtV1 for PrivateSettlementPoolStateV1",
    "crates/iroha_data_model/src/isi/private_settlement.rs::fn private_settlement_account_authorization_v1<",
    "crates/iroha_core/src/smartcontracts/isi/private_settlement.rs::fn finalize_account_redemption_v1(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/account_settlement.rs::pub(in crate::smartcontracts::isi) fn redeem(",
    "crates/iroha_core/src/smartcontracts/isi/escrow/account_settlement.rs::fn funding_locks(",
    "crates/iroha_core/src/private_settlement/global_state.rs::fn exact_staged_lock_keys_v1(",
    "crates/iroha_core/src/private_settlement/global_state.rs::pub fn private_settlement_pinned_locks_v1(",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_native_escrow_movement("]
  model := finalize
  characterization := [finalize_ok]
  effects := [finalize_effects]
  authority := [finalize_sponsor]
  conservation := [finalize_conserves]
  invariant := [finalized_spend_persists, finalize_closes_locks, finalize_plain]
  property := [finalize_pays_locks, finalize_pays_credits, finalize_authorized]

end Iroha.Isi.Privacy.Settlement
