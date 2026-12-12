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
  transfer e.kernel slot .sccpLock a ⟨a, e.xor, .global⟩ (escrowKey e t) (q.amount * unit)
  modifyFam (fun s => credit s q.n q.r q.amount)

def exec (e : Env P) (c : Cut) (a : AccountId) (q : Quote) : Prog (State P) Unit :=
  guarded e (body e c a q)

theorem ok_iff (e : Env P) (c : Cut) (a : AccountId) (q : Quote) (w w' : World (State P)) :
    (exec e c a q).run w = .ok ((), w') ↔
      captured e w.ledger w.fam = true ∧
      ((∀ g ∈ checks c a q w, g.1 = true) ∧ ∃ t p l, w.fam.routes.get q.n = some t ∧
        Paid e.kernel w.authz .sccpLock a ⟨a, e.xor, .global⟩ (escrowKey e t) (q.amount * unit)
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

/-- The selected wire debits the authority's XOR for the designated escrow. -/
theorem payer {e : Env P} {c a q w w'} (h : (exec e c a q).run w = .ok ((), w')) :
    c.selected = true ∧ ∃ t p, w.fam.routes.get q.n = some t ∧ t.escrow ≠ a ∧
      Paid e.kernel w.authz .sccpLock a ⟨a, e.xor, .global⟩ (escrowKey e t) (q.amount * unit)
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
  obtain ⟨x, hx, _, hxq, _⟩ := limits h
  obtain ⟨_, ⟨_, t, p, l, ht, _, rfl⟩, _⟩ := (ok_iff ..).1 h
  simp only [rev, ht, Option.bind_some] at hx
  refine ⟨{ x with liability := x.liability + q.amount }, ?_, ?_, Closed.combined _ _ _ _ _ hv hc⟩
  · simp [credit, setRev, rev, ht, hx, Table.get_set]
  · exact congrArg (· + q.amount) hxq

isi "iroha.sccp.fund_reconciliation.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::FundSccpReconciliationV1 => reconciliation::execute_fund,", "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub(super) fn execute_fund(", "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn require_funding_selected(", "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::fn require_recovery_wire(", "crates/iroha_core/src/smartcontracts/isi/sccp/escrow.rs::pub fn lock(", "crates/iroha_core/src/smartcontracts/isi/sccp/reconciliation.rs::pub fn end_one(", "crates/iroha_sccp/src/v1/reconciliation.rs::pub fn payout("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [payer]
  conservation := [conserved, solvent]
  invariant := [limits, once, no_claim, funded_pools]

end Iroha.Isi.Governance.Sccp.Fund

namespace Iroha.Isi.Governance.Sccp.Rotation

abbrev Key := Nat × Nat

/-- A parsed active or inactive header. The abstract hashes consume the entire canonical
header, including the fields not otherwise read by the transition. -/
structure Header where
  network : Nat
  height : Nat
  generation : Nat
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

structure Successor where
  generation : Nat
  startHeight : Nat
  root : Nat
  timestamp : Nat
  validity : Nat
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
  clientRevision : Nat → Nat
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
  ⟨x.generation + 1, x.height + 1, x.nextRoot, x.timestamp, x.validity⟩

def boundPin (x : Header) (source : Nat) : Pin :=
  ⟨x.generation + 1, x.height + 1, x.nextRoot, min u64Max (min source x.timestamp + x.validity)⟩

def previous (s : Store) (k : Key) (d : Deployment) : Pin :=
  match s.proven k with
  | some (v, pin) => if v = s.clientRevision k.1 then pin else d.initial
  | none => d.initial

def source (s : Store) (p : Proof) : Option Installation :=
  s.verified s.lc p.key.1 (s.clientRevision p.key.1) p.source

def original (s : Store) (p : Proof) : Bool :=
  let x := p.x
  decide (s.globalParent = true ∧ x.network = s.network ∧ x.active = true ∧ x.rotation = true ∧
    x.height < u64Max ∧ x.generation < u64Max ∧ x.generation + 1 ≤ s.current ∧
    s.anchor x.height p.witnessPath = some (s.result x p.body) ∧
    s.generation (x.generation + 1) = some (successor x))

def allowed (s : Store) (p : Proof) (d : Deployment) : Bool :=
  let prior := previous s p.key d
  decide (d.rev.destinationFrozen = false ∧ 0 < s.clientRevision p.key.1 ∧ d.rev.activation ≠ .retired ∧
    d.floor ≤ p.x.generation ∧ prior.generation ≤ p.x.generation ∧ prior.startHeight ≤ p.x.height)

def installed (s : Store) (p : Proof) (d : Deployment) (i : Installation) : Bool :=
  decide (i.emitter = d.rev.deployment ∧ i.checkpoint = s.checkpoint p.x ∧
    i.pin = boundPin p.x i.sourceTime ∧ i.sourceTime ≤ i.pin.deadline ∧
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
    { s with lc := i.learned, proven := put s.proven p.key (some (s.clientRevision p.key.1, i.pin)) }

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
      w'.fam.proven p.key = some (s.clientRevision p.key.1, i.pin) := by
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
  obtain ⟨he, hcpt, hi, ht, _⟩ := hi
  exact ⟨hc (w.fam.selected, .policy) (by simp [checks]), hp, ha, hs, d, i, hr, hd, hv, he, hcpt,
    hi, ht, by simp [after, hv]⟩

/-- Strict progress compares only pins authenticated by the same nonzero client revision.
After replacement, progress restarts from the deployment's original pin. -/
theorem strictly_newer {a p w w'} (h : (exec a p).run w = .ok ((), w')) :
    0 < w.fam.clientRevision p.key.1 ∧ ∃ d pin, w.fam.route p.key = some d ∧
      w'.fam.proven p.key = some (w.fam.clientRevision p.key.1, pin) ∧
      (previous w.fam p.key d).generation < pin.generation ∧
      (previous w.fam p.key d).startHeight < pin.startHeight ∧ pin.generation = p.x.generation + 1 := by
  obtain ⟨_, _, _, _, d, i, hr, hd, _, _, _, hi, _, hp⟩ := authenticated h
  simp only [allowed, decide_eq_true_eq] at hd
  obtain ⟨_, hv, _, _, hg, hh⟩ := hd
  refine ⟨hv, d, i.pin, hr, hp, ?_⟩
  rw [hi]
  exact ⟨Nat.lt_succ_of_le hg, Nat.lt_succ_of_le hh, rfl⟩

theorem no_replay {a p w w'} (h : (exec a p).run w = .ok ((), w'))
    (b : AccountId) (later w'' : World Store)
    (same : later.fam.clientRevision p.key.1 = w.fam.clientRevision p.key.1)
    (held : later.fam.proven p.key = w'.fam.proven p.key) :
    (exec b p).run later ≠ .ok ((), w'') := by
  intro h'
  obtain ⟨_, _, pin, _, hp, _, _, he⟩ := strictly_newer h
  obtain ⟨_, _, pin', _, _, hg, _, he'⟩ := strictly_newer h'
  simp [previous, held, hp, same, he, he'] at hg

/-- A replaced client cannot supply a prior pin to the new verification. -/
theorem replacement {a p w w'} (h : (exec a p).run w = .ok ((), w'))
    (later : Store) (d : Deployment)
    (changed : later.clientRevision p.key.1 ≠ w.fam.clientRevision p.key.1)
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
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::iroha_data_model::isi::sccp::ProveSccpRotationV1 =>", "crates/iroha_core/src/smartcontracts/isi/sccp/rotation.rs::pub(super) fn execute(", "crates/iroha_core/src/smartcontracts/isi/sccp/rotation.rs::fn original_handoff(", "crates/iroha_core/src/smartcontracts/isi/sccp/rotation.rs::fn check_result(", "crates/iroha_core/src/smartcontracts/isi/sccp/rotation.rs::fn bind_installation<", "crates/iroha_sccp/src/light_client/proof.rs::pub fn rotation_installation(", "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::pub(super) fn require_rotation_selected(", "crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs::fn require_recovery_wire("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authenticated]
  invariant := [strictly_newer, no_replay, replacement, preserves]

end Iroha.Isi.Governance.Sccp.Rotation
