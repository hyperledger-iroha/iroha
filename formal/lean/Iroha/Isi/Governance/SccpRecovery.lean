import Iroha.Isi.Governance.SccpInit

/-!
# Governed SCCP recovery instructions

The selection predicates include restriction checks at execution. Authentication of the
transaction or multisig authority, canonical exact-amount decoding, consistent materialized
claim totals, and the asset kernel's binding of its principal to the requested accounts are
assumptions. The funding model uses the numerical ledger, including maintenance charges.

For rotation, verification against the selected source light client authenticates the adjacent
checkpoint and rotation in the same transaction at one emitter. The authenticated Global parent
supplies retained generations and the anchor lookup. The latter includes checking the original
parent link, open chunk or completed-chunk membership. Hashes, parsing and verification are
abstract. The model checks their joins and the resulting pin, and grants no hold release.
-/

namespace Iroha.Isi.Governance.Sccp.Closed

/-! The selected implementation fixes one immutable rate per class. This arithmetic assumes
that each face appears at most once in the enrolled population and the limb implementation
returns the exact mathematical floor. It does not assume any particular settlement order. -/

def paid (b d : Nat) (faces : List Nat) : Nat :=
  (faces.map (fun q => q * b / d)).sum

theorem floor_sum (b d : Nat) (faces : List Nat) :
    paid b d faces * d ≤ faces.sum * b := by
  induction faces with
  | nil => simp [paid]
  | cons q qs ih =>
    change (q * b / d + paid b d qs) * d ≤ (q + qs.sum) * b
    rw [Nat.add_mul, Nat.add_mul]
    exact Nat.add_le_add (Nat.div_mul_le_self _ _) ih

theorem bounded (b d : Nat) (faces : List Nat) (hd : 0 < d) (h : faces.sum ≤ d) :
    paid b d faces ≤ b := by
  refine Nat.le_of_mul_le_mul_right (Nat.le_trans (floor_sum b d faces) ?_) hd
  rw [Nat.mul_comm b d]
  exact Nat.mul_le_mul_right b h

/-- A snapshot knows only the amount still pending. Rounding down each earlier
claim cannot spend more than rounding down their aggregate. The untouched
remainder therefore rounds up, even after many separate settlements. -/
theorem reserve (b d pending : Nat) (earlier : List Nat) (hd : 0 < d)
    (h : earlier.sum + pending ≤ d) :
    b - ((d - pending) * b / d) ≤ b - paid b d earlier := by
  apply Nat.sub_le_sub_left
  apply (Nat.le_div_iff_mul_le hd).2
  exact Nat.le_trans (floor_sum b d earlier) (Nat.mul_le_mul_right _ (by omega))

/-- A still-enrolled face fits after any sequence of earlier discharges. -/
theorem residual (b d q : Nat) (earlier : List Nat) (hd : 0 < d)
    (h : q + earlier.sum ≤ d) : q * b / d ≤ b - paid b d earlier := by
  have hb : q * b / d + paid b d earlier ≤ b := bounded b d (q :: earlier) hd h
  omega

/-- Both pools together fit the closed liability, including refund shortfall and empty pools.
The full-refund case uses the equivalent unit rate when the refund face is nonzero. -/
theorem combined (liability refunds burns : Nat) (voids claims : List Nat)
    (hv : voids.sum ≤ refunds) (hc : claims.sum ≤ burns) :
    paid (min liability refunds) (max refunds 1) voids +
      paid (min (liability - refunds) burns) (max burns 1) claims ≤ liability := by
  have hv' := bounded (min liability refunds) (max refunds 1) voids (by omega) (by omega)
  have hc' := bounded (min (liability - refunds) burns) (max burns 1) claims (by omega) (by omega)
  omega

/-! The positioned close checks only the named revision and its route. The candidate is the
transaction overlay after pricing and reserving the residual. Treat it as arbitrary so that
the check also covers a missed booking. The caller must discard a refused overlay. -/

variable {P : Type}

structure Position where
  escrow : AccountId
  balance : Nat
  stranded : Nat
  liability : Nat
  deriving DecidableEq

def capture (e : Env P) (w : World (State P)) (k : Nat × Nat) : Option Position := do
  let t ← w.fam.routes.get k.1
  let x ← t.revs.get k.2
  let b ← units e w.ledger k.1 t
  return ⟨t.escrow, b, t.stranded, x.liability⟩

/-- `CloseGuard::verify` uses original positive face totals independently of the counts
that `reserveResidual` reads. No claim may spend another class's prior reserve. -/
def verify (p q : Position) (refunds burns : Nat) : Bool :=
  if refunds = 0 ∧ burns = 0 then
    decide (p.stranded + p.liability ≤ u128Max ∧
      q = { p with liability := 0, stranded := p.stranded + p.liability })
  else decide (q = p)

def publish (e : Env P) (k : Nat × Nat) (w candidate : World (State P)) :
    Option (World (State P)) :=
  match capture e w k, capture e candidate k with
  | some p, some q =>
    if verify p q (w.fam.refunds k) (w.fam.pendingFace k) then some candidate else none
  | _, _ => none

/-- A successful close preserves the escrow identity, its canonical balance, and the sum of
this revision's liability and the route's stranded reserve. Only an empty close can move it. -/
theorem close_balanced {e : Env P} {k w candidate w'}
    (h : publish e k w candidate = some w') :
    ∃ p q, capture e w k = some p ∧ capture e w' k = some q ∧
      q.escrow = p.escrow ∧ q.balance = p.balance ∧
      q.stranded + q.liability = p.stranded + p.liability ∧
      (if w.fam.refunds k = 0 ∧ w.fam.pendingFace k = 0 then
        q.liability = 0 ∧ q.stranded ≤ u128Max else q = p) := by
  unfold publish at h
  cases hp : capture e w k <;> cases hq : capture e candidate k <;>
    simp only [hp, hq] at h <;> try contradiction
  rename_i p q
  split at h <;> try contradiction
  rename_i hv
  cases h
  refine ⟨p, q, rfl, hq, ?_⟩
  unfold verify at hv
  split at hv <;> rename_i hempty <;> simp only [decide_eq_true_eq] at hv
  · obtain ⟨hb, rfl⟩ := hv
    simp [hempty, hb]
  · simp [hempty, hv]

/-- A stale positive count would leave nonzero backing untouched on an empty close. -/
theorem missed_residual {e : Env P} {k w candidate p}
    (hp : capture e w k = some p) (hq : capture e candidate k = some p)
    (hl : 0 < p.liability) (hr : w.fam.refunds k = 0) (hb : w.fam.pendingFace k = 0) :
    publish e k w candidate = none := by
  have hne : p ≠ { p with liability := 0, stranded := p.stranded + p.liability } :=
    fun h => Nat.ne_of_gt hl (congrArg Position.liability h)
  simp [publish, hp, hq, verify, hr, hb, hne]

end Iroha.Isi.Governance.Sccp.Closed

namespace Iroha.Isi.Governance.Sccp.Fund
variable {P : Type}

/-- Read-only projection of the selected root and the extra fields of each retained window. -/
structure Cut where
  selected : Bool
  certificate : Nat × Nat → Option Nat
  openedAt : Nat × Nat → Option Nat
  pendingFace : Nat × Nat → Nat

/-- Signed preconditions and a positive contribution in exact Taira units. -/
structure Quote where
  n : Nat
  r : Nat
  certificate : Nat
  openedAt : Nat
  liability : Nat
  amount : Nat

def eligible (c : Cut) (q : Quote) (s : State P) (x : Rev) : Bool :=
  x.activation.settles && x.quarantine &&
  decide (x.liability = q.liability ∧ 0 < q.amount ∧ x.liability + q.amount ≤ x.cap ∧
    x.liability + q.amount ≤ s.refunds (q.n, q.r) + c.pendingFace (q.n, q.r))

def checks (c : Cut) (a : AccountId) (q : Quote) (w : World (State P)) : List (Bool × Err) :=
  let k := (q.n, q.r)
  let s := w.fam
  [(c.selected, .policy), (enabled s, .policy), (s.degraded == 0, .policy),
   (!s.fastTaira q.n, .policy), (s.routes.all (fun t => t.2.escrow != a), .policy),
   (c.certificate k == some q.certificate, .policy), (c.openedAt k == some q.openedAt, .policy),
   ((s.recon k).any (fun t => t.rate.isNone &&
      decide (q.liability + q.amount + t.forged ≤ u128Max)), .policy),
   ((rev s q.n q.r).any (eligible c q s), .policy)]

def body (e : Env P) (c : Cut) (a : AccountId) (q : Quote) : Prog (State P) Unit := do
  let w ← view
  checkAll (checks c a q w)
  let t ← expect (w.fam.routes.get q.n) .notFound
  transfer e.kernel slot .sccpLock a ⟨a, e.asset q.n, .global⟩ (escrowKey e q.n t) (q.amount * unit)
  modifyFam (fun s => credit s q.n q.r q.amount)

def exec (e : Env P) (c : Cut) (a : AccountId) (q : Quote) : Prog (State P) Unit :=
  guarded e (body e c a q)

theorem ok_iff (e : Env P) (c : Cut) (a : AccountId) (q : Quote) (w w' : World (State P)) :
    (exec e c a q).run w = .ok ((), w') ↔
      captured e w.ledger w.fam = true ∧
      ((∀ g ∈ checks c a q w, g.1 = true) ∧ ∃ t p l, w.fam.routes.get q.n = some t ∧
        Paid e.kernel w.authz .sccpLock a ⟨a, e.asset q.n, .global⟩ (escrowKey e q.n t) (q.amount * unit)
          w.fam.pol w.ledger p l ∧
        w' = ⟨l, w.authz, credit { w.fam with pol := p } q.n q.r q.amount⟩) ∧
      balanced e w.ledger w.fam w'.ledger w'.fam = true := by
  unfold exec
  rw [guarded_ok]
  refine and_congr_right fun _ => and_congr_left fun _ => ?_
  unfold body
  simp only [bind_ok_iff, view_ok_iff, checkAll_ok, expect_ok_iff, transfer_ok, modifyFam_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hc, rfl⟩, t, _, ⟨ht, rfl⟩, _, _, ⟨p, l, hp, rfl⟩, rfl⟩
    exact ⟨hc, t, p, l, ht, hp, rfl⟩
  · rintro ⟨hc, t, p, l, ht, hp, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hc, rfl⟩, t, _, ⟨ht, rfl⟩, (), _, ⟨p, l, hp, rfl⟩, rfl⟩

theorem within (e : Env P) (c : Cut) (a : AccountId) (q : Quote) :
    (exec e c a q).Within { fam := true, moves := true } := by
  refine guarded_within ?_
  unfold body
  effects [checkAll_within, transfer_within _ rfl rfl]

/-- The selected wire debits the authority's holding of the route's asset for the designated escrow. -/
theorem payer {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w')) :
    c.selected = true ∧ ∃ t p, w.fam.routes.get q.n = some t ∧ t.escrow ≠ a ∧
      Paid e.kernel w.authz .sccpLock a ⟨a, e.asset q.n, .global⟩ (escrowKey e q.n t) (q.amount * unit)
        w.fam.pol w.ledger p w'.ledger := by
  obtain ⟨_, ⟨hc, t, p, l, ht, hp, rfl⟩, _⟩ := (ok_iff ..).1 h
  have ha := hc (w.fam.routes.all (fun t => t.2.escrow != a), .policy) (by simp [checks])
  exact ⟨hc (c.selected, .policy) (by simp [checks]), t, p, ht,
    by simpa using (List.all_eq_true.mp ha _ (get_mem ht)), hp⟩

theorem limits {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w')) :
    ∃ x, rev w.fam q.n q.r = some x ∧ x.quarantine = true ∧ x.liability = q.liability ∧
      0 < q.amount ∧ x.liability + q.amount ≤ x.cap ∧
      x.liability + q.amount ≤ w.fam.refunds (q.n, q.r) + c.pendingFace (q.n, q.r) := by
  obtain ⟨_, ⟨hc, _⟩, _⟩ := (ok_iff ..).1 h
  have hv := hc ((rev w.fam q.n q.r).any (eligible c q w.fam), .policy) (by simp [checks])
  obtain ⟨x, hx, hv⟩ := (Option.any_eq_true ..).1 hv
  simp only [eligible, Bool.and_eq_true, decide_eq_true_eq] at hv
  exact ⟨x, hx, hv.1.2, hv.2⟩

/-- The original quote cannot debit again even if the second invocation has a new payer. -/
theorem once {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w'))
    (c' : Cut) (a' : AccountId) (w'' : World (State P)) :
    (exec e c' a' q).run w' ≠ .ok ((), w'') := by
  intro h'
  obtain ⟨x, hx, _, hxq, hq, _⟩ := limits h
  obtain ⟨y, hy, _, hyq, _⟩ := limits h'
  obtain ⟨_, ⟨_, t, p, l, ht, _, rfl⟩, _⟩ := (ok_iff ..).1 h
  simp only [rev, ht, Option.bind_some] at hx
  simp [credit, setRev, rev, ht, hx, Table.get_set] at hy
  subst y
  simp only at hyq
  omega

theorem no_claim {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w')) :
    w'.fam.inbound = w.fam.inbound ∧ w'.fam.outbound = w.fam.outbound ∧
      w'.fam.refunds = w.fam.refunds ∧ w'.fam.leaves = w.fam.leaves := by
  obtain ⟨_, ⟨_, _, _, _, _, _, rfl⟩, _⟩ := (ok_iff ..).1 h
  simp only [credit, setRev]
  split
  · simp
  · split <;> simp

theorem conserved {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w')) :
    w'.ledger.supply = w.ledger.supply := (within e c a q).supply_eq rfl rfl rfl h

theorem solvent {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w'))
    (hs : Solvent e w) : Solvent e w' := guarded_solvent h hs

theorem credited {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w')) :
    ∃ x, rev w'.fam q.n q.r = some x ∧ x.liability = q.liability + q.amount := by
  obtain ⟨x, hx, _, hxq, _⟩ := limits h
  obtain ⟨_, ⟨_, t, p, l, ht, _, rfl⟩, _⟩ := (ok_iff ..).1 h
  simp only [rev, ht, Option.bind_some] at hx
  refine ⟨{ x with liability := x.liability + q.amount }, ?_, congrArg (· + q.amount) hxq⟩
  simp [credit, setRev, rev, ht, hx, Table.get_set]

/-- If this is the closing population, its two distributions fit the updated revision
liability. This does not assume that funding itself closes a window. -/
theorem funded_pools {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w'))
    (voids claims : List Nat) (hv : voids.sum ≤ w.fam.refunds (q.n, q.r))
    (hc : claims.sum ≤ c.pendingFace (q.n, q.r)) :
    let refunds := w.fam.refunds (q.n, q.r)
    let burns := c.pendingFace (q.n, q.r)
    ∃ x, rev w'.fam q.n q.r = some x ∧ x.liability = q.liability + q.amount ∧
      Closed.paid (min x.liability refunds) (max refunds 1) voids +
        Closed.paid (min (x.liability - refunds) burns) (max burns 1) claims ≤ x.liability := by
  obtain ⟨x, hx, hxq⟩ := credited h
  exact ⟨x, hx, hxq, Closed.combined _ _ _ _ _ hv hc⟩

/-- The burn reserve checked on restore fits the remaining funded pool after
any partition of the settled face. Funding and face are measured at the cut. -/
theorem funded_reserve {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w'))
    (earlier : List Nat) (pending : Nat)
    (he : earlier.sum + pending ≤ c.pendingFace (q.n, q.r)) :
    let face := c.pendingFace (q.n, q.r)
    let d := max face 1
    ∃ x, rev w'.fam q.n q.r = some x ∧ x.liability = q.liability + q.amount ∧
      let b := min (x.liability - w.fam.refunds (q.n, q.r)) face
      b - ((d - pending) * b / d) ≤ b - Closed.paid b d earlier := by
  obtain ⟨x, hx, hxq⟩ := credited h
  exact ⟨x, hx, hxq, Closed.reserve _ _ _ _ (by omega) (Nat.le_trans he (Nat.le_max_left _ _))⟩

/-- If the funded revision is still the one presented at close, its increased backing
survives the positioned booking. The guard cannot debit the route escrow. -/
theorem funded_close {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w'))
    {due candidate closed : World (State P)}
    (same : rev due.fam q.n q.r = rev w'.fam q.n q.r)
    (hc : Closed.publish e (q.n, q.r) due candidate = some closed) :
    ∃ p z, Closed.capture e due (q.n, q.r) = some p ∧
      Closed.capture e closed (q.n, q.r) = some z ∧
      z.escrow = p.escrow ∧ z.balance = p.balance ∧
      z.stranded + z.liability = p.stranded + (q.liability + q.amount) := by
  obtain ⟨x, hx, hxq⟩ := credited h
  obtain ⟨p, z, hp, hz, he, hb, hsum, _⟩ := Closed.close_balanced hc
  refine ⟨p, z, hp, hz, he, hb, ?_⟩
  rw [hsum, ← hxq]
  rw [← same] at hx
  cases ht : due.fam.routes.get q.n with
  | none => simp [rev, ht] at hx
  | some t =>
    simp only [rev, ht, Option.bind_some] at hx
    cases hu : units e due.ledger q.n t <;> simp [Closed.capture, ht, hx, hu] at hp
    subst p
    rfl

isi "iroha.sccp.fund_reconciliation.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::FundSccpReconciliationV1 => reconciliation::execute_fund,",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn execute_fund(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn require_funding_selected(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::fn require_recovery_wire(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk/continuity.rs::pub(in crate::smartcontracts::isi::sccp) fn executable(",
    "crates/iroha_core/src/runtime.rs::pub(crate) fn blocking_restriction(",
    "crates/iroha_core/src/state/sccp_snapshot_state.rs::fn minimum_reserve(",
    "crates/iroha_core/src/state/sccp_snapshot_state.rs::fn validate_risk_windows(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub fn lock(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub fn open(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk/continuity.rs::pub(in crate::smartcontracts::isi::sccp) fn permits_reconciliation(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk/continuity.rs::fn governance_supported(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub fn end_one(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn reserve_residual(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/conservation.rs::impl CloseGuard {",
    "crates/iroha_core/src/smartcontracts/isi/sccp/conservation.rs::fn escrow_units(",
    "crates/iroha_sccp/src/v1/reconciliation.rs::pub fn payout("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [payer]
  conservation := [conserved, solvent]
  invariant := [limits, once, no_claim, funded_pools, funded_reserve, funded_close]

end Iroha.Isi.Governance.Sccp.Fund

namespace Iroha.Isi.Governance.Sccp.Rotation

abbrev Key := Nat × Nat

/-- A parsed active or inactive header. The abstract hashes consume the entire canonical
header, including the fields not otherwise read by the transition. -/
structure Header where
  network : Nat
  height : Nat
  generation : Nat
  root : Nat
  nextRoot : Nat
  timestamp : Nat
  validity : Nat
  active : Bool
  rotation : Bool
  rest : Nat

structure Proof where
  key : Key
  x : Header
  body : Nat
  witnessPath : Option Nat
  source : Nat

inductive Cause where
  | heartbeat | keyChange | resync | genesis
  deriving DecidableEq

structure Successor where
  generation : Nat
  startHeight : Nat
  root : Nat
  timestamp : Nat
  validity : Nat
  /-- Only a heartbeat or a key change can be the successor of a rotation. -/
  cause : Cause
  deriving DecidableEq

structure Pin where
  generation : Nat
  startHeight : Nat
  root : Nat
  deadline : Nat
  deriving DecidableEq

structure Installation where
  emitter : Nat
  checkpoint : Nat
  sourceTime : Nat
  pin : Pin
  learned : Nat

structure Deployment where
  initial : Pin
  floor : Nat
  rev : Rev

structure Store where
  selected : Bool
  globalParent : Bool
  network : Nat
  current : Nat
  route : Key → Option Deployment
  height : Nat
  /-- The light client of the route's source chain (`SccpNetworkV1::source_chain`). -/
  client : (route : Nat) → ProgressClient
  proven : Key → Option (Nat × Pin)
  lc : Nat
  /-- Returns a well-formed retained successor from the original parent only. -/
  generation : Nat → Option Successor
  anchor : (height : Nat) → Option Nat → Option Nat
  result : Header → Nat → Nat
  checkpoint : Header → Nat
  /-- Only verified rotation events are projected here. -/
  verified : (lc network revision proof : Nat) → Option Installation

def successor (x : Header) : Successor :=
  ⟨x.generation + 1, x.height + 1, x.nextRoot, x.timestamp, x.validity,
    if x.root = x.nextRoot then .heartbeat else .keyChange⟩

def boundPin (x : Header) (source : Nat) : Pin :=
  ⟨x.generation + 1, x.height + 1, x.nextRoot, min u64Max (min source x.timestamp + x.validity)⟩

def previous (s : Store) (k : Key) (d : Deployment) : Pin :=
  match s.proven k with
  | some (v, pin) => if v = (s.client k.1).revision then pin else d.initial
  | none => d.initial

def source (s : Store) (p : Proof) : Option Installation :=
  s.verified s.lc p.key.1 (s.client p.key.1).revision p.source

def original (s : Store) (p : Proof) : Bool :=
  let x := p.x
  decide (s.globalParent = true ∧ x.network = s.network ∧ x.active = true ∧ x.rotation = true ∧
    x.height < u64Max ∧ x.generation < u64Max ∧ x.generation + 1 ≤ s.current ∧
    s.anchor x.height p.witnessPath = some (s.result x p.body) ∧
    s.generation (x.generation + 1) = some (successor x))

def allowed (s : Store) (p : Proof) (d : Deployment) : Bool :=
  let prior := previous s p.key d
  let c := s.client p.key.1
  decide (d.rev.destinationFrozen = false ∧ c.progressRevision s.height = some c.revision ∧
    d.rev.activation ≠ .retired ∧
    d.floor ≤ p.x.generation + 1 ∧ prior.generation ≤ p.x.generation ∧ prior.startHeight ≤ p.x.height)

def installed (s : Store) (p : Proof) (d : Deployment) (i : Installation) : Bool :=
  let prior := previous s p.key d
  decide (i.emitter = d.rev.deployment ∧ i.checkpoint = s.checkpoint p.x ∧
    i.pin = boundPin p.x i.sourceTime ∧ i.sourceTime ≤ i.pin.deadline ∧
    (p.x.generation = prior.generation → p.x.root = prior.root ∧ i.sourceTime ≤ prior.deadline) ∧
    i.pin.deadline ≠ 0 ∧ i.pin.root ≠ 0)

def checks (p : Proof) (w : World Store) : List (Bool × Err) :=
  let s := w.fam
  [(s.selected, .policy), (original s p, .verification),
   ((s.route p.key).any (allowed s p), .policy),
   ((s.route p.key).any fun d =>
      (source s p).any (installed s p d), .verification)]

def after (p : Proof) (s : Store) : Store :=
  match source s p with
  | none => s
  | some i =>
    { s with lc := i.learned, proven := put s.proven p.key (some ((s.client p.key.1).revision, i.pin)) }

def exec (_a : AccountId) (p : Proof) : Prog Store Unit :=
  writes (checks p) (fun w => after p w.fam)

theorem ok_iff (a : AccountId) (p : Proof) (w w' : World Store) :
    (exec a p).run w = .ok ((), w') ↔
    (∀ g ∈ checks p w, g.1 = true) ∧ w' = { w with fam := after p w.fam } := writes_ok ..

theorem within (a : AccountId) (p : Proof) :
    (exec a p).Within Effects.tables := writes_within _ _

/-- Success authenticates the same original header via both the Global result and the
source emitter. No signature by the submitting account can replace either fact. -/
theorem authenticated {a p w w'} (h : (exec a p).run w = .ok ((), w')) :
    let s := w.fam
    s.selected = true ∧ s.globalParent = true ∧
    s.anchor p.x.height p.witnessPath = some (s.result p.x p.body) ∧
    s.generation (p.x.generation + 1) = some (successor p.x) ∧
    ∃ d i, s.route p.key = some d ∧ allowed s p d = true ∧
      source s p = some i ∧ i.emitter = d.rev.deployment ∧
      i.checkpoint = s.checkpoint p.x ∧ i.pin = boundPin p.x i.sourceTime ∧
      i.sourceTime ≤ i.pin.deadline ∧
      (p.x.generation = (previous s p.key d).generation →
        p.x.root = (previous s p.key d).root ∧ i.sourceTime ≤ (previous s p.key d).deadline) ∧
      w'.fam.proven p.key = some ((s.client p.key.1).revision, i.pin) := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have ho := hc (original w.fam p, .verification) (by simp [checks])
  have hd := hc ((w.fam.route p.key).any (allowed w.fam p), .policy) (by simp [checks])
  have hi := hc ((w.fam.route p.key).any (fun d =>
    (source w.fam p).any (installed w.fam p d)), .verification)
      (by simp [checks])
  obtain ⟨d, hr, hd⟩ := (Option.any_eq_true ..).1 hd
  simp only [hr, Option.any_some] at hi
  obtain ⟨i, hv, hi⟩ := (Option.any_eq_true ..).1 hi
  simp only [original, installed, decide_eq_true_eq] at ho hi
  obtain ⟨hp, _, _, _, _, _, _, ha, hs⟩ := ho
  obtain ⟨he, hcpt, hi, ht, prior, _⟩ := hi
  exact ⟨hc (w.fam.selected, .policy) (by simp [checks]), hp, ha, hs, d, i, hr, hd, hv, he, hcpt,
    hi, ht, prior, by simp [after, hv]⟩

/-- A successful rotation cannot use a missing or frozen client, an ungoverned
revision or a profile whose verifier does not take effect until a later block. -/
theorem current_client {a p w w'} (h : (exec a p).run w = .ok ((), w')) :
    let c := w.fam.client p.key.1
    c.frozen = some false ∧ c.activationHeight ≤ w.fam.height ∧ 0 < c.revision := by
  obtain ⟨_, _, _, _, _, _, _, hd, _⟩ := authenticated h
  simp only [allowed, decide_eq_true_eq] at hd
  obtain ⟨unfrozen, active, governed, _⟩ := ProgressClient.current hd.2.1
  exact ⟨unfrozen, active, governed⟩

/-- Even after a verifier change the installation cannot regress below the reviewed floor. -/
theorem reviewed_floor {a p w w'} (h : (exec a p).run w = .ok ((), w')) :
    ∃ d pin, w.fam.route p.key = some d ∧
      w'.fam.proven p.key = some ((w.fam.client p.key.1).revision, pin) ∧
      d.floor ≤ pin.generation := by
  obtain ⟨_, _, _, _, d, i, hr, hd, _, _, _, hi, _, _, hp⟩ := authenticated h
  simp only [allowed, decide_eq_true_eq] at hd
  refine ⟨d, i.pin, hr, hp, ?_⟩
  rw [hi]
  exact hd.2.2.2.1

/-- Strict progress compares only pins authenticated by the same nonzero client revision.
After replacement, progress restarts from the deployment's original pin. -/
theorem strictly_newer {a p w w'} (h : (exec a p).run w = .ok ((), w')) :
    0 < (w.fam.client p.key.1).revision ∧ ∃ d pin, w.fam.route p.key = some d ∧
      w'.fam.proven p.key = some ((w.fam.client p.key.1).revision, pin) ∧
      (previous w.fam p.key d).generation < pin.generation ∧
      (previous w.fam p.key d).startHeight < pin.startHeight ∧ pin.generation = p.x.generation + 1 := by
  obtain ⟨_, _, _, _, d, i, hr, hd, _, _, _, hi, _, _, hp⟩ := authenticated h
  simp only [allowed, decide_eq_true_eq] at hd
  obtain ⟨_, _, _, _, hg, hh⟩ := hd
  refine ⟨(current_client h).2.2, d, i.pin, hr, hp, ?_⟩
  rw [hi]
  exact ⟨Nat.lt_succ_of_le hg, Nat.lt_succ_of_le hh, rfl⟩

theorem no_replay {a p w w'} (h : (exec a p).run w = .ok ((), w'))
    (b : AccountId) (later w'' : World Store)
    (same : (later.fam.client p.key.1).revision = (w.fam.client p.key.1).revision)
    (held : later.fam.proven p.key = w'.fam.proven p.key) :
    (exec b p).run later ≠ .ok ((), w'') := by
  intro h'
  obtain ⟨_, _, pin, _, hp, _, _, he⟩ := strictly_newer h
  obtain ⟨_, _, pin', _, _, hg, _, he'⟩ := strictly_newer h'
  simp [previous, held, hp, same, he, he'] at hg

/-- A replaced client cannot supply a prior pin to the new verification. -/
theorem replacement {a p w w'} (h : (exec a p).run w = .ok ((), w'))
    (later : Store) (d : Deployment)
    (changed : (later.client p.key.1).revision ≠ (w.fam.client p.key.1).revision)
    (held : later.proven p.key = w'.fam.proven p.key) :
    previous later p.key d = d.initial := by
  obtain ⟨_, _, _, _, hp, _⟩ := strictly_newer h
  simp [previous, held, hp, Ne.symm changed]

/-- No release, quarantine lift, forgery-floor change or change of another pin. -/
theorem preserves {a p w w'} (h : (exec a p).run w = .ok ((), w')) :
    w'.ledger = w.ledger ∧ w'.fam.route = w.fam.route ∧
      ∀ k, k ≠ p.key → w'.fam.proven k = w.fam.proven k := by
  obtain ⟨_, _, _, _, _, _, _, _, hv, _⟩ := authenticated h
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  simp only [after, hv]
  exact ⟨trivial, trivial, fun k hk => put_ne _ _ hk⟩

isi "iroha.sccp.prove_rotation.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::iroha_data_model::isi::sccp::ProveSccpRotationV1 =>", "crates/iroha_core/src/smartcontracts/isi/sccp/rotation.rs::pub(super) fn execute(", "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::pub(super) fn progress_revision(", "crates/iroha_core/src/smartcontracts/isi/sccp/light_clients.rs::fn profile_pending(", "crates/iroha_core/src/smartcontracts/isi/sccp/rotation.rs::fn original_handoff(",
    "crates/iroha_sccp/src/v1/finality.rs::pub fn rotation_cause(",
    "crates/iroha_sccp/src/v1/finality.rs::pub fn rotation_advances(", "crates/iroha_core/src/smartcontracts/isi/sccp/rotation.rs::fn check_result(", "crates/iroha_core/src/smartcontracts/isi/sccp/rotation.rs::fn bind_installation<", "crates/iroha_sccp/src/light_client/proof.rs::pub fn rotation_installation(",
    "crates/iroha_sccp/src/light_client/proof.rs::pub fn matches_handoff(",
    "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn require_rotation_selected(", "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::fn require_recovery_wire("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authenticated, current_client]
  invariant := [reviewed_floor, strictly_newer, no_replay, replacement, preserves]

end Iroha.Isi.Governance.Sccp.Rotation
