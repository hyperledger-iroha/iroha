import Iroha.Isi.Runtime.Threshold

/-! The three certified actions: finalize the global beacon key, install and retire the Parliament
timelock key session. -/

namespace Iroha.Isi.Runtime.Threshold

/-! ## Global beacon -/

/-- `validate_beacon_preparation` without an active session: genesis bootstrap. -/
def bootstrapOk (c : Crypto) (b : Beacon) (a : Authority) (roster : List Nat) : Bool :=
  a.generation == 0 && a.beacon == .bootstrap && b.generation == a.generation && c.seats b roster

/-- `validate_beacon_preparation` with an installed incumbent: a pending successor. -/
def successorOk (c : Crypto) (b : Beacon) (a : Authority) (s : State) : Bool :=
  match a.beacon, s.preparations (a.epoch + 1) with
  | .installed inc tr, some p =>
    (s.beacons inc).any (fun cur => cur.transcript == tr && cur.activated.any (fun h => decide (h ≤ s.height)) &&
      cur.retired.all (fun h => decide (s.height < h))) &&
    s.activeBeacon == some inc && !p.finished && decide (s.height < a.last) &&
    b.session == p.beaconSession && b.attempt == p.transition && b.generation == p.generation &&
    decide (p.selectionHeight < b.startHeight) && decide (b.finalizedAt < p.firstHeight - 1) &&
    c.seats b p.committee
  | _, _ => false

def authorityOk (b : Beacon) (a : Authority) (roster : List Nat) (s : State) : Bool :=
  decide (a.first ≤ s.height) && decide (s.height ≤ a.last) && b.network == a.network &&
    b.activated.isNone && b.retired.isNone && decide (b.finalizedAt ≤ s.height) && a.validators == roster

def beaconGuards (c : Crypto) (cert : Cert) (s : State) : Guards :=
  match c.decodeBeacon cert.publicState with
  | none => [(false, .malformed)]
  | some b =>
    [(c.beaconValid b, .verification),
     (b.activated.isNone && b.retired.isNone && b.session == cert.session && b.transcript == cert.transcript &&
       b.network == cert.network, .policy),
     ((s.beacons cert.session).isNone, .alreadyExists), (s.authority.isSome, .policy),
     (s.authority.any (fun a => a.beacon != .pqV1), .policy),
     (s.authority.any (fun a => authorityOk b a (s.roster.getD []) s), .policy),
     (s.authority.any (fun a => if s.activeBeacon.isNone then bootstrapOk c b a (s.roster.getD [])
        else successorOk c b a s), .policy)]

def beaconAfter (c : Crypto) (cert : Cert) (s : State) : State :=
  match c.decodeBeacon cert.publicState with
  | none => s
  | some b =>
    if s.activeBeacon.isNone then
      { s with beacons := put s.beacons cert.session (some { b with activated := some (s.height + 1) })
               activeBeacon := some cert.session }
    else { s with beacons := put s.beacons cert.session (some b) }

/-! ## Parliament timelock key -/

/-- `TleKeySessionLifecycleV1::validate`. -/
def lifecycleOk (l : Lifecycle) : Bool :=
  l.session != 0 && l.activation != 0 && decide (l.activation ≤ l.expiry) && decide (l.activation ≤ l.through) &&
    decide (l.through ≤ l.expiry) && (match l.closed with
      | none => l.through == l.expiry
      | some h => decide (l.activation ≤ h) && l.through == min l.expiry h) &&
    l.maxUses != 0 && decide (l.uses ≤ l.maxUses)

/-- `cut_over_after`. -/
def cutOver (l : Lifecycle) (h : Nat) : Lifecycle := { l with through := min l.through h, closed := some h }

def cut (k h : Nat) (l : List Interval) : List Interval :=
  l.map fun e => if e.1 = k then (e.1, min e.2.1 h, e.2.2) else e

def intervalAt (l : List Interval) (k : Nat) : Option (Nat × Nat) := (l.find? (fun e => e.1 == k)).map Prod.snd

def newLifecycle (cert : Cert) (s : State) : Lifecycle :=
  ⟨cert.session, s.height + 1, s.height + 1 + (s.lifetime - 1), s.height + 1 + (s.lifetime - 1), none, 0, s.maxBallots⟩

/-- `put_tle_key_session` of a session that has no record. -/
def persistGuards (c : Crypto) (t : Tle) (roster : List Nat) (s : State) : Guards :=
  [(c.tleValid t, .verification),
   (!roster.isEmpty && roster.eraseDups.length == roster.length && t.committeeSize == roster.length &&
     t.rosterHash == c.hash roster, .policy), ((s.rosters t.session).isNone, .policy)]

/-- `activate_tle_key_session` around the open predecessor, or after a closed one. -/
def predecessorOk (s : State) : Bool :=
  match s.activeTle with
  | some p => (s.lifecycles p).any fun l => lifecycleOk l && l.session == p &&
      decide (l.activation ≤ s.height) && s.intervals.getLast? == some (l.activation, l.through, p) &&
      intervalAt s.intervals l.activation == some (l.through, p) && l.closed.isNone
  | none => s.intervals.getLast?.all fun e => (s.lifecycles e.2.2).any fun l => lifecycleOk l &&
      l.session == e.2.2 && l.activation == e.1 && l.through == e.2.1 && l.closed.isSome &&
      decide (e.2.1 < s.height + 1)

def installGuards (c : Crypto) (cert : Cert) (s : State) : Guards :=
  match c.decodeTle cert.publicState with
  | none => [(false, .malformed)]
  | some t =>
    [(c.tleValid t, .verification),
     (t.session == cert.session && t.transcript == cert.transcript && t.network == cert.network &&
       t.rosterHash == cert.rosterHash && t.committeeSize == cert.committeeSize, .policy),
     ((s.tles t.session).isNone, .alreadyExists)] ++ persistGuards c t (s.roster.getD []) s ++
    [((s.lifecycles t.session).isNone, .policy),
     (s.lifetime != 0 && s.maxBallots != 0 && decide (s.height + 1 + (s.lifetime - 1) ≤ u64Max), .arithmetic),
     (s.intervals.all (fun e => decide (e.1 < s.height + 1)), .policy), (predecessorOk s, .policy)]

def installAfter (c : Crypto) (cert : Cert) (s : State) : State :=
  match c.decodeTle cert.publicState with
  | none => s
  | some t =>
    let lifecycles := match s.activeTle with
      | some p => put s.lifecycles p ((s.lifecycles p).map (cutOver · s.height))
      | none => s.lifecycles
    let intervals := match s.activeTle.bind s.lifecycles with
      | some l => cut l.activation s.height s.intervals
      | none => s.intervals
    { s with
      tles := put s.tles cert.session (some t)
      rosters := put s.rosters cert.session s.roster
      lifecycles := put lifecycles cert.session (some (newLifecycle cert s))
      intervals := intervals ++ [(s.height + 1, (newLifecycle cert s).through, cert.session)]
      activeTle := some cert.session }

def retireGuards (cert : Cert) (s : State) : Guards :=
  [((s.tles cert.session).isSome, .notFound),
   ((s.tles cert.session).all (fun t => t.transcript == cert.transcript), .policy),
   ((s.retention cert.session).all (fun d => decide (d < s.height)), .policy),
   (s.activeTle == some cert.session, .policy), ((s.lifecycles cert.session).isSome, .policy),
   ((s.lifecycles cert.session).all (fun l => lifecycleOk l && decide (l.activation ≤ s.height) &&
      intervalAt s.intervals l.activation == some (l.through, cert.session) && l.closed.isNone), .policy)]

def retireAfter (cert : Cert) (s : State) : State :=
  { s with
    lifecycles := put s.lifecycles cert.session ((s.lifecycles cert.session).map (cutOver · s.height))
    intervals := match s.lifecycles cert.session with
      | some l => cut l.activation s.height s.intervals
      | none => s.intervals
    activeTle := none }

/-! ## Handler -/

def actionGuards (c : Crypto) (cert : Cert) (s : State) : Guards :=
  match cert.action with
  | .finalizeBeacon => beaconGuards c cert s
  | .installTle => installGuards c cert s
  | .retireTle => retireGuards cert s

def actionAfter (c : Crypto) (cert : Cert) (s : State) : State :=
  match cert.action with
  | .finalizeBeacon => beaconAfter c cert s
  | .installTle => installAfter c cert s
  | .retireTle => retireAfter cert s

def apply (c : Crypto) (_ : AccountId) (cert : Cert) : Prog State Unit :=
  update (fun w => commonGuards c cert w.fam ++ actionGuards c cert w.fam) (fun w => actionAfter c cert w.fam)

theorem apply_ok (c a cert) (w w' : World State) :
    (apply c a cert).run w = .ok ((), w') ↔
      (∃ r, Certified c cert r w.fam) ∧ (∀ g ∈ actionGuards c cert w.fam, g.1 = true) ∧
      w' = { w with fam := actionAfter c cert w.fam } := by
  rw [apply, update_ok]
  simp only [List.forall_mem_append, commonGuards_ok, and_assoc]

theorem apply_within (c a cert) : (apply c a cert).Within Effects.tables := update_within _ _

theorem apply_authority {c a cert} {w w' : World State} (h : (apply c a cert).run w = .ok ((), w')) :
    ∃ r, w.fam.roster = some r ∧ cert.effective = w.fam.height ∧ cert.network = w.fam.network ∧
      cert.sigs.length = 2 * ((r.length - 1) / 3) + 1 ∧ (cert.sigs.map Prod.fst).Nodup ∧
      ∀ x ∈ cert.sigs, ∃ peer, r[x.1]? = some peer ∧ c.verify cert peer x.2 = true := by
  obtain ⟨⟨r, k⟩, _, _⟩ := (apply_ok ..).1 h
  exact ⟨r, k.roster, certified_quorum k⟩

def asAction (cert : Cert) (a : Action) : Cert := { cert with action := a }

def finalizeBeacon (c : Crypto) (a : AccountId) (cert : Cert) : Prog State Unit :=
  apply c a (asAction cert .finalizeBeacon)
def installTle (c : Crypto) (a : AccountId) (cert : Cert) : Prog State Unit :=
  apply c a (asAction cert .installTle)
def retireTle (c : Crypto) (a : AccountId) (cert : Cert) : Prog State Unit :=
  apply c a (asAction cert .retireTle)

theorem finalizeBeacon_ok (c a cert) (w w' : World State) :
    (finalizeBeacon c a cert).run w = .ok ((), w') ↔
      (∃ r, Certified c (asAction cert .finalizeBeacon) r w.fam) ∧
      (∀ g ∈ beaconGuards c (asAction cert .finalizeBeacon) w.fam, g.1 = true) ∧
      w' = { w with fam := beaconAfter c (asAction cert .finalizeBeacon) w.fam } := by
  unfold finalizeBeacon; exact apply_ok ..
theorem installTle_ok (c a cert) (w w' : World State) :
    (installTle c a cert).run w = .ok ((), w') ↔
      (∃ r, Certified c (asAction cert .installTle) r w.fam) ∧
      (∀ g ∈ installGuards c (asAction cert .installTle) w.fam, g.1 = true) ∧
      w' = { w with fam := installAfter c (asAction cert .installTle) w.fam } := by
  unfold installTle; exact apply_ok ..
theorem retireTle_ok (c a cert) (w w' : World State) :
    (retireTle c a cert).run w = .ok ((), w') ↔
      (∃ r, Certified c (asAction cert .retireTle) r w.fam) ∧
      (∀ g ∈ retireGuards (asAction cert .retireTle) w.fam, g.1 = true) ∧
      w' = { w with fam := retireAfter (asAction cert .retireTle) w.fam } := by
  unfold retireTle; exact apply_ok ..

theorem finalizeBeacon_within (c a cert) : (finalizeBeacon c a cert).Within Effects.tables := by
  unfold finalizeBeacon; exact apply_within _ _ _
theorem installTle_within (c a cert) : (installTle c a cert).Within Effects.tables := by
  unfold installTle; exact apply_within _ _ _
theorem retireTle_within (c a cert) : (retireTle c a cert).Within Effects.tables := by
  unfold retireTle; exact apply_within _ _ _

end Iroha.Isi.Runtime.Threshold
