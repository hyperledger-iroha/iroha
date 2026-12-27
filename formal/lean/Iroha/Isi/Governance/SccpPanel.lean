import Iroha.Isi.Governance.Common

/-! The SCCP fast-pause panel covers seat acceptance and endorsements (`fast_pause.rs`).
The model assumes authentic inputs from the retained observation, including the ledger,
citizenship registry, policy floor and decoded restriction cells. Keeper work handles the
draw and certification of a due round. -/

namespace Iroha.Isi.Governance.Sccp.Panel

inductive Role where | primary | backup
  deriving DecidableEq

structure Standing where
  seq : Nat
  seatedAt : Nat
  acceptUntil : Nat
  drawn : List AccountId
  accepted : List AccountId
  primary : Nat
  backup : Nat

structure Round where
  panel : Nat
  seq : Nat
  head : Nat
  opened : Nat
  closes : Nat
  /-- Endorser, incident digest and recording height. -/
  endorsers : Table AccountId (Nat × Nat)
  due : Bool

structure Params where
  seats : Nat
  window : Nat
  renewLead : Nat

/-- The one-use direct signed pause operation of the input. -/
inductive Operation where
  | accept (seq : Nat)
  | endorse (network panel head incident chain : Nat)
  deriving DecidableEq

/-- The owner and amount in the citizenship registry. The amount and policy floor are
expressed in the same exact units. -/
structure Citizen where
  owner : AccountId
  amount : Nat

/-- A missing native cell, a failed full decode, or its decoded u64 deadline. -/
inductive Restriction where
  | absent
  | malformed
  | imposed (deadline : Nat)

def Restriction.expired (now : Nat) : Restriction → Bool
  | .absent => true
  | .malformed => false
  | .imposed deadline => decide (0 < deadline ∧ deadline ≤ u64Max ∧ deadline ≤ now)

structure State where
  height : Nat
  now : Nat
  chain : Nat
  params : Option Params
  panel : Option Standing
  rounds : Nat × Role → Option Round
  /-- The account-signed direct operation still armed for this input. -/
  armed : Option Operation
  /-- A revision of the route is `Bidirectional`, `Paused` or `InboundOnly`. -/
  live : Nat → Bool
  /-- `governance_revision(FastHold(network))`. -/
  head : Nat → Nat
  suspendedUntil : Nat → Option Nat
  pauseUntil : Nat → Option Nat
  minimumBond : Nat
  citizen : AccountId → Option Citizen
  slash : AccountId → Restriction
  suspension : AccountId → Restriction
  /-- The observation was obtained from this exact world, panel and time. -/
  observed : Bool

/-- Each bit of the eligibility mask is computed for the account at that draw index. -/
def eligible (w : World State) (a : AccountId) : Bool :=
  let s := w.fam
  w.ledger.account a &&
    (s.citizen a).any (fun c => c.owner == a && decide (s.minimumBond ≤ c.amount)) &&
    (s.slash a).expired s.now && (s.suspension a).expired s.now

/-- `MAX_DRAW`. -/
def maxDraw : Nat := 27

/-- `panel_fits` bounds the primary, backup and reserve indices in the mask. -/
def seatsOk (k : Nat) (p : Standing) : Bool :=
  (k == 5 || k == 7 || k == 9) && decide (2 * k ≤ p.drawn.length ∧ p.drawn.length ≤ 3 * k)

/-- `seats`: an unaccepted seat passes, in order, to the next eligible accepted reserve. -/
def owners (w : World State) (p : Standing) (k : Nat) : List Nat :=
  let holds := fun i => decide (w.fam.now < p.acceptUntil) || (p.drawn[i]?).any p.accepted.contains
  let reserve := (List.range p.drawn.length).filter fun i =>
    decide (2 * k ≤ i) && (p.drawn[i]?).any (fun a => eligible w a && p.accepted.contains a)
  let open_ := (List.range (2 * k)).filter (fun i => !holds i)
  (List.range (2 * k)).map fun i => if holds i then i else
    (reserve[(open_.findIdx (· == i))]?).getD i

/-- `counts`: the account owns an eligible seat of the role. -/
def counts (w : World State) (p : Standing) (k : Nat) (r : Role) (a : AccountId) : Bool :=
  let mine := match r with
    | .primary => (owners w p k).take k
    | .backup => ((owners w p k).drop k).take k
  eligible w a && mine.any fun i => p.drawn[i]? == some a

def roleOf (p : Standing) (id : Nat) : Option Role :=
  if id = p.primary then some .primary else if id = p.backup then some .backup else none

namespace Accept

def checks (a : AccountId) (seq : Nat) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  [(s.armed == some (.accept seq), .unauthorized), (s.params.isSome, .notFound), (s.panel.isSome, .notFound),
   (s.panel.any (fun p => p.seq == seq && p.drawn.contains a), .unauthorized),
   (s.panel.all (fun p => !p.accepted.contains a), .alreadyExists),
   (s.panel.all (fun p => decide (p.drawn.length ≤ maxDraw ∧ p.accepted.length < maxDraw)), .policy)]

def after (a : AccountId) (s : State) : State :=
  { s with armed := none, panel := s.panel.map (fun p => { p with accepted := a :: p.accepted }) }

def exec (a : AccountId) (seq : Nat) : Prog State Unit :=
  writes (checks a seq) (fun w => after a w.fam)

theorem ok_iff (a : AccountId) (seq : Nat) (w w' : World State) :
    (exec a seq).run w = .ok ((), w') ↔
      (∀ g ∈ checks a seq w, g.1 = true) ∧ w' = { w with fam := after a w.fam } := writes_ok ..

theorem within (a : AccountId) (seq : Nat) : (exec a seq).Within Effects.tables := writes_within _ _

/-- A drawn member accepts its own seat, under its own direct signature. -/
theorem authority {a seq w w'} (h : (exec a seq).run w = .ok ((), w')) :
    w.fam.armed = some (.accept seq) ∧ ∃ p, w.fam.panel = some p ∧ p.seq = seq ∧ a ∈ p.drawn := by
  have hc := ((ok_iff ..).1 h).1
  have h₁ := hc (w.fam.armed == some (.accept seq), .unauthorized) (by simp [checks])
  have h₂ := hc (w.fam.panel.any (fun p => p.seq == seq && p.drawn.contains a), .unauthorized) (by simp [checks])
  obtain ⟨p, hp, hb⟩ := (Option.any_eq_true ..).1 h₂
  simp only [Bool.and_eq_true, beq_iff_eq, List.contains_iff_mem] at hb
  exact ⟨by simpa using h₁, p, hp, hb.1, hb.2⟩

/-- A seat is accepted once and nothing else of the panel changes. -/
theorem once {a seq w w'} (h : (exec a seq).run w = .ok ((), w')) : ∃ p, w.fam.panel = some p ∧ a ∉ p.accepted ∧
    w'.fam.panel = some { p with accepted := a :: p.accepted } ∧ w'.fam.armed = none ∧
    ∀ s v, (exec a s).run w' ≠ .ok ((), v) := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc (w.fam.panel.isSome, .notFound) (by simp [checks])
  have h₂ := hc (w.fam.panel.all (fun p => !p.accepted.contains a), .alreadyExists) (by simp [checks])
  obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h₁
  refine ⟨p, hp, by simpa [hp] using h₂, by simp [after, hp], rfl, fun s v hv => ?_⟩
  have := ((ok_iff ..).1 hv).1 ((after a w.fam).armed == some (.accept s), .unauthorized) (by simp [checks])
  simp [after] at this

isi "iroha.instruction.v1::sccp::AcceptSccpPausePanelSeatV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    AcceptSccpPausePanelSeatV1 => fast_pause::execute_accept,", "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::pub(super) fn execute_accept(", "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::fn check_accept(", "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::fn accepted_panel(", "crates/iroha_core/src/state/sccp_pause_entrypoint.rs::pub(crate) fn consume_direct_sccp_pause("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once]

end Accept

namespace Endorse

structure Input where
  network : Nat
  panel : Nat
  head : Nat
  incident : Nat
  chain : Nat

/-- The current round this endorsement joins. -/
def prior (s : State) (i : Input) (r : Role) : Option Round :=
  (s.rounds (i.network, r)).filter fun x => x.panel == i.panel && x.head == i.head && decide (s.now < x.closes)

/-- `conditions`: a live revision, the compared governance head, no suspension, renewal window. -/
def conditionChecks (s : State) (i : Input) (p : Params) : List (Bool × Err) :=
  [(s.live i.network, .policy), (s.head i.network == i.head, .policy),
   ((s.suspendedUntil i.network).all (fun u => decide (u ≤ s.now)), .policy),
   ((s.pauseUntil i.network).all (fun u => decide (u - p.renewLead ≤ s.now)), .policy)]

def panelChecks (a : AccountId) (w : World State) (i : Input) (p : Params) (q : Standing) (r : Role) :
    List (Bool × Err) :=
  let s := w.fam
  let x := prior s i r
  [(s.observed, .policy), (decide (q.seatedAt ≤ s.now), .policy), (seatsOk p.seats q, .policy),
   (counts w q p.seats r a, .unauthorized),
   (x.all (fun x => (x.endorsers.get a).isNone), .alreadyExists),
   (q.accepted.contains a || decide (q.drawn.length ≤ maxDraw ∧ q.accepted.length < maxDraw), .policy),
   (x.all (fun x => decide (x.endorsers.length < maxDraw)), .policy),
   (x.isSome || decide (s.now + p.window ≤ u64Max), .arithmetic)]

def checks (a : AccountId) (i : Input) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  [(s.armed == some (.endorse i.network i.panel i.head i.incident i.chain), .unauthorized),
   (i.chain == s.chain && i.incident != 0, .malformed), (s.params.isSome, .notFound)] ++
  (s.params.map (conditionChecks s i)).getD [] ++
  [(s.panel.isSome, .notFound), (s.panel.any (fun q => (roleOf q i.panel).isSome), .policy)] ++
  (match s.params, s.panel, s.panel.bind (roleOf · i.panel) with
   | some p, some q, some r => panelChecks a w i p q r
   | _, _, _ => [])

def joined (a : AccountId) (q : Standing) : Standing :=
  if q.accepted.contains a then q else { q with accepted := a :: q.accepted }

/-- The round after this endorsement; it is due once the counted endorsements reach the panel
quorum (`parliament_quorum_seats_v1` of the panel seats). -/
def nextRound (a : AccountId) (w : World State) (i : Input) (p : Params) (q : Standing) (r : Role) : Round :=
  let s := w.fam
  let x := prior s i r
  let es := ((x.map Round.endorsers).getD []).set a (i.incident, s.height)
  let n := (es.filter (fun e => counts w (joined a q) p.seats r e.1)).length
  ⟨i.panel, q.seq, i.head, (x.map Round.opened).getD s.now, (x.map Round.closes).getD (s.now + p.window), es,
    (x.map Round.due).getD false || decide (p.seats / 3 * 2 + p.seats % 3 ≤ n)⟩

def after (a : AccountId) (i : Input) (w : World State) : State :=
  let s := w.fam
  match s.params, s.panel, s.panel.bind (roleOf · i.panel) with
  | some p, some q, some r =>
    { s with armed := none, panel := some (joined a q),
             rounds := put s.rounds (i.network, r) (some (nextRound a w i p q r)) }
  | _, _, _ => { s with armed := none }

def exec (a : AccountId) (i : Input) : Prog State Unit := writes (checks a i) (after a i)

theorem ok_iff (a : AccountId) (i : Input) (w w' : World State) :
    (exec a i).run w = .ok ((), w') ↔
      (∀ g ∈ checks a i w, g.1 = true) ∧ w' = { w with fam := after a i w } := writes_ok ..

theorem within (a : AccountId) (i : Input) : (exec a i).Within Effects.tables := writes_within _ _

/-- What a successful endorsement established. -/
theorem context {a i w w'} (h : (exec a i).run w = .ok ((), w')) : ∃ p q r, w.fam.params = some p ∧
    w.fam.panel = some q ∧ roleOf q i.panel = some r ∧ (∀ g ∈ panelChecks a w i p q r, g.1 = true) ∧
    w'.fam = after a i w := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc (w.fam.params.isSome, .notFound) (by simp [checks])
  have h₂ := hc (w.fam.panel.any (fun q => (roleOf q i.panel).isSome), .policy) (by simp [checks])
  obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h₁
  obtain ⟨q, hq, hr⟩ := (Option.any_eq_true ..).1 h₂
  obtain ⟨r, hr⟩ := Option.isSome_iff_exists.1 hr
  refine ⟨p, q, r, hp, hq, hr, fun g hg => hc g ?_, rfl⟩
  simp [checks, hp, hq, hr, hg]

/-- The endorser owns a currently eligible seat of the named panel and signed this exact
operation directly. -/
theorem authority {a i w w'} (h : (exec a i).run w = .ok ((), w')) :
    w.fam.armed = some (.endorse i.network i.panel i.head i.incident i.chain) ∧
    w.fam.observed = true ∧ w.ledger.account a = true ∧
    (∃ c, w.fam.citizen a = some c ∧ c.owner = a ∧ w.fam.minimumBond ≤ c.amount) ∧
    (w.fam.slash a).expired w.fam.now = true ∧ (w.fam.suspension a).expired w.fam.now = true ∧
    ∃ p q r, w.fam.params = some p ∧ w.fam.panel = some q ∧ q.seatedAt ≤ w.fam.now ∧ roleOf q i.panel = some r ∧
      counts w q p.seats r a = true := by
  have h₁ := ((ok_iff ..).1 h).1 (w.fam.armed == some (.endorse i.network i.panel i.head i.incident i.chain),
    .unauthorized) (by simp [checks])
  obtain ⟨p, q, r, hp, hq, hr, hc, _⟩ := context h
  have ho := hc (w.fam.observed, .policy) (by simp [panelChecks])
  have ht := hc (decide (q.seatedAt ≤ w.fam.now), .policy) (by simp [panelChecks])
  have hm := hc (counts w q p.seats r a, .unauthorized) (by simp [panelChecks])
  have he : eligible w a = true := by
    simp only [counts, Bool.and_eq_true] at hm
    exact hm.1
  simp [eligible, Option.any_eq_true] at he
  obtain ⟨⟨⟨ha, hb⟩, hs⟩, hu⟩ := he
  exact ⟨by simpa using h₁, ho, ha, hb, hs, hu, p, q, r, hp, hq, by simpa using ht, hr, hm⟩

/-- One endorsement per member and round, and the round's deadline never moves. -/
theorem once {a i w w'} (h : (exec a i).run w = .ok ((), w')) : ∃ r y, w'.fam.rounds (i.network, r) = some y ∧
    (y.endorsers.get a).isSome = true ∧ ∀ x, prior w.fam i r = some x → x.endorsers.get a = none ∧ y.closes = x.closes ∧
      y.opened = x.opened := by
  obtain ⟨p, q, r, hp, hq, hr, hc, hw⟩ := context h
  have hn := hc ((prior w.fam i r).all (fun x => (x.endorsers.get a).isNone), .alreadyExists) (by simp [panelChecks])
  refine ⟨r, nextRound a w i p q r, ?_, ?_, fun x hx => ⟨by simpa [hx] using hn, by simp [nextRound, hx], by simp [nextRound, hx]⟩⟩
  · rw [hw]; simp [after, hp, hq, hr]
  · simp [nextRound, Table.get_set]

isi "iroha.instruction.v1::sccp::EndorseSccpFastPauseV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sccp/mod.rs::    EndorseSccpFastPauseV1 => fast_pause::execute_endorse,",
           "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::pub(super) fn execute_endorse(",
           "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::fn check_endorse(",
           "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::fn check_current_endorsement(",
           "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::fn conditions(",
           "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::fn seats(",
           "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::pub(super) fn panel_fits(",
           "crates/iroha_core/src/smartcontracts/isi/sccp/fast_pause.rs::fn counts(",
           "crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs::pub(super) fn pause_eligibility",
           "crates/iroha_core/src/smartcontracts/isi/sccp/parliament_iface.rs::pub(super) fn for_original(",
           "crates/iroha_core/src/governance/pause_panel.rs::pub(crate) fn eligible_now(",
           "crates/iroha_core/src/governance/pause_panel.rs::fn eligible<'a>(",
           "crates/iroha_core/src/governance/pause_panel.rs::fn expired<'a>(",
           "crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn meets_citizenship_bond(",
           "crates/iroha_core/src/state/sccp_pause_entrypoint.rs::pub(crate) fn consume_direct_sccp_pause("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [once]

end Endorse
end Iroha.Isi.Governance.Sccp.Panel
