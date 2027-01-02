import Iroha.Isi.Runtime.AttestSupport

/-! Certified Time/Ironwood, scoped-read, keyed State and Parliament bootstrap schedules. The signed admission boundary arms a
one-transaction token from the certificate; the handler accepts only that token, enacts the change
set and retains the certificate as the once-only receipt. -/

namespace Iroha.Isi.Runtime.ChangeSets

/-- A recorded Parliament decision is spent on the first schedule. The operator rule and the other authorities allow a
new certificate after lapse. -/
def reusable (c : Crypto) (kind : Activation) (cert : Certificate) (s : State) : Bool :=
  if kind = .parliamentBootstrap ∧ cert.authorization ≠ c.operatorRule then (s.receipts kind).isNone else
  (s.receipts kind).all fun old => (s.records old.changeSet.id).any fun r =>
    match r.status with
    | .lapsed _ => true
    | _ => false

/-- Notice rule of each activation: the first saturates the sum, the second checks the distance. -/
def noticed (kind : Activation) (cert : Certificate) (s : State) : Bool :=
  match kind with
  | .timeIronwood | .kernelAdoption | .profileCutover => decide (satAdd s.height cert.notice.blocks ≤ cert.changeSet.effective)
  | .readScope | .parliamentBootstrap => decide (s.height ≤ cert.changeSet.effective) &&
      decide (cert.notice.blocks ≤ cert.changeSet.effective - s.height)

/-- `Decision::names` of this deployment: its recorded decision, or its genesis operator. -/
def decides (c : Crypto) (s : State) (cert : Certificate) : Bool :=
  if cert.authorization = c.operatorRule then s.operator == some cert.runtimeProposer else s.taira

/-- `may_schedule` for Parliament. The other kinds need a named deployment and no certain sender. -/
def deploys (c : Crypto) (kind : Activation) (who : AccountId) (cert : Certificate) (s : State) : Bool :=
  if kind = .parliamentBootstrap then
    decides c s cert && (cert.authorization != c.operatorRule || who == cert.runtimeProposer)
  else s.taira

/-- `validate_boundary` / `validate_context`. -/
def boundaryOk (c : Crypto) (kind : Activation) (who : AccountId) (cert : Certificate) (s : State) : Bool :=
  s.globalScope && deploys c kind who cert s && c.certified kind cert &&
    (kind != .timeIronwood || cert.authorization == c.ownerDigest) &&
    (kind != .parliamentBootstrap || s.registeredAccount cert.runtimeProposer) &&
    cert.chain == s.chain && cert.network == s.network && cert.committee == s.roster &&
    s.nowMs != 0 && decide (s.nowMs ≤ cert.expiresMs) && noticed kind cert s &&
    reusable c kind cert s && c.authorized kind s cert.changeSet

/-- Successful World projection of `prepare_signed_boundary` for the sole signed instruction. -/
def arm (c : Crypto) (kind : Activation) (who : AccountId) (cert : Certificate) (s : State) : State :=
  if s.boundary.isNone && boundaryOk c kind who cert s then { s with boundary := some (kind, cert.plan) }
  else s

/-- A new local codec/storage refusal discards this transaction. A semantic refusal leaves
the marker absent. An already prepared transaction keeps the original marker. -/
def prepareBoundary (localRefusal : Bool) (c : Crypto) (kind : Activation) (who : AccountId)
    (cert : Certificate) (s : State) : Option State :=
  if s.boundary.isSome then some s else if localRefusal then none else some (arm c kind who cert s)

theorem deferred_cannot_arm {s : State} (fresh : s.boundary = none) (c kind who cert) :
    prepareBoundary true c kind who cert s = none := by simp [prepareBoundary, fresh]

def tairaGuards (c : Crypto) (index : List Nat) (kind : Activation) (cert : Certificate) (s : State) :
    Guards :=
  let gate := (s.boundary == some (kind, cert.plan), Err.unauthorized)
  let frame := (c.framed cert, Err.malformed)
  let admission := enactGuards c index cert.changeSet s
  if kind = .parliamentBootstrap then gate :: frame :: admission
  else [gate] ++ admission ++ [frame]

def tairaAfter (kind : Activation) (cert : Certificate) (s : State) : State :=
  { enactAfter cert.changeSet cert.notice s with receipts := put s.receipts kind (some cert) }

def taira (c : Crypto) (index : List Nat) (kind : Activation) (_ : AccountId) (cert : Certificate) :
    Prog State Unit :=
  update (fun w => tairaGuards c index kind cert w.fam) (fun w => tairaAfter kind cert w.fam)

theorem taira_ok (c index kind who cert) (w w' : World State) :
    (taira c index kind who cert).run w = .ok ((), w') ↔
      w.fam.boundary = some (kind, cert.plan) ∧ Enactable c index cert.changeSet w.fam ∧
      c.framed cert = true ∧ w' = { w with fam := tairaAfter kind cert w.fam } := by
  rw [taira, update_ok]
  by_cases hk : kind = .parliamentBootstrap <;>
    simp only [tairaGuards, hk, if_true, if_false, List.forall_mem_append, enactGuards_ok, List.forall_mem_cons,
    List.not_mem_nil, false_implies, implies_true, and_true, beq_iff_eq, and_assoc] <;> grind

theorem taira_within (c index kind who cert) : (taira c index kind who cert).Within Effects.tables :=
  update_within _ _

/-- The plan of a successful schedule is the one the boundary certified in this transaction. -/
theorem taira_authority {c index kind who cert} {w w' : World State}
    (h : (taira c index kind who cert).run w = .ok ((), w')) :
    w.fam.boundary = some (kind, cert.plan) := ((taira_ok ..).1 h).1

/-- A token exists only behind a complete certificate check in the same overlay. -/
theorem arm_authority {c kind who cert} {s : State} (hb : s.boundary = none)
    (h : (arm c kind who cert s).boundary ≠ none) :
    boundaryOk c kind who cert s = true ∧
      (arm c kind who cert s).boundary = some (kind, cert.plan) := by
  unfold arm at *
  cases hk : boundaryOk c kind who cert s
  · simp [hb, hk] at h
  · simp [hb]

/-- The change set is recorded once and the certificate is retained. -/
theorem taira_records {c index kind who cert} {w w' : World State}
    (h : (taira c index kind who cert).run w = .ok ((), w')) :
    w.fam.records cert.changeSet.id = none ∧ w'.fam.receipts kind = some cert ∧
      ∃ r, w'.fam.records cert.changeSet.id = some r ∧ r.status = .scheduled ∧ r.changeSet = cert.changeSet := by
  obtain ⟨_, e, _, rfl⟩ := (taira_ok ..).1 h
  exact ⟨e.fresh, by simp [tairaAfter],
    ⟨cert.changeSet, .scheduled, w.fam.nowMs, w.fam.height, w.fam.nowMs, cert.notice, 1, []⟩,
    by simp [tairaAfter, enactAfter], rfl, rfl⟩

/-- Once-only: while the retained attempt has not lapsed, no certificate of the same kind arms a
later transaction, so none can schedule. -/
theorem taira_once {c : Crypto} {kind : Activation} {who} {old cert : Certificate} {s : State}
    (kept : s.receipts kind = some old) {r : Record} (hr : s.records old.changeSet.id = some r)
    (live : ∀ h, r.status ≠ .lapsed h) : arm c kind who cert s = s := by
  have : reusable c kind cert s = false := by
    unfold reusable
    split
    · simp [kept]
    cases hs : r.status with
    | lapsed h => exact absurd hs (live h)
    | scheduled => simp [kept, hr, hs]
    | cancelled h => simp [kept, hr, hs]
    | activated h => simp [kept, hr, hs]
  unfold arm boundaryOk
  simp [this]

/-! ## Variants -/

def scheduleIronwood (c : Crypto) (index : List Nat) (who : AccountId) (cert : Certificate) :
    Prog State Unit := taira c index .timeIronwood who cert
def scheduleReadScope (c : Crypto) (index : List Nat) (who : AccountId) (cert : Certificate) :
    Prog State Unit := taira c index .readScope who cert

theorem ironwood_ok (c index who cert) (w w' : World State) :
    (scheduleIronwood c index who cert).run w = .ok ((), w') ↔
      w.fam.boundary = some (.timeIronwood, cert.plan) ∧ Enactable c index cert.changeSet w.fam ∧
      c.framed cert = true ∧ w' = { w with fam := tairaAfter .timeIronwood cert w.fam } := by
  unfold scheduleIronwood; exact taira_ok ..
theorem readScope_ok (c index who cert) (w w' : World State) :
    (scheduleReadScope c index who cert).run w = .ok ((), w') ↔
      w.fam.boundary = some (.readScope, cert.plan) ∧ Enactable c index cert.changeSet w.fam ∧
      c.framed cert = true ∧ w' = { w with fam := tairaAfter .readScope cert w.fam } := by
  unfold scheduleReadScope; exact taira_ok ..
theorem ironwood_within (c index who cert) :
    (scheduleIronwood c index who cert).Within Effects.tables := by
  unfold scheduleIronwood; exact taira_within _ _ _ _ _
theorem readScope_within (c index who cert) :
    (scheduleReadScope c index who cert).Within Effects.tables := by
  unfold scheduleReadScope; exact taira_within _ _ _ _ _
theorem ironwood_authority {c index who cert} {w w' : World State}
    (h : (scheduleIronwood c index who cert).run w = .ok ((), w')) :
    w.fam.boundary = some (.timeIronwood, cert.plan) := ((ironwood_ok ..).1 h).1
theorem readScope_authority {c index who cert} {w w' : World State}
    (h : (scheduleReadScope c index who cert).run w = .ok ((), w')) :
    w.fam.boundary = some (.readScope, cert.plan) := ((readScope_ok ..).1 h).1
theorem ironwood_records {c index who cert} {w w' : World State}
    (h : (scheduleIronwood c index who cert).run w = .ok ((), w')) :
    w.fam.records cert.changeSet.id = none ∧ w'.fam.receipts .timeIronwood = some cert ∧
      ∃ r, w'.fam.records cert.changeSet.id = some r ∧ r.status = .scheduled ∧ r.changeSet = cert.changeSet := by
  unfold scheduleIronwood at h; exact taira_records h
theorem readScope_records {c index who cert} {w w' : World State}
    (h : (scheduleReadScope c index who cert).run w = .ok ((), w')) :
    w.fam.records cert.changeSet.id = none ∧ w'.fam.receipts .readScope = some cert ∧
      ∃ r, w'.fam.records cert.changeSet.id = some r ∧ r.status = .scheduled ∧ r.changeSet = cert.changeSet := by
  unfold scheduleReadScope at h; exact taira_records h

/-- A successful schedule leaves a receipt that blocks every later certificate until it lapses. -/
theorem ironwood_once {c index who cert} {w w' : World State}
    (h : (scheduleIronwood c index who cert).run w = .ok ((), w')) (sender) (next : Certificate) :
    arm c .timeIronwood sender next { w'.fam with boundary := none } = { w'.fam with boundary := none } := by
  obtain ⟨_, a, r, hr, hs, _⟩ := ironwood_records h
  exact taira_once a hr (fun h => by rw [hs]; nofun)
theorem readScope_once {c index who cert} {w w' : World State}
    (h : (scheduleReadScope c index who cert).run w = .ok ((), w')) (sender) (next : Certificate) :
    arm c .readScope sender next { w'.fam with boundary := none } = { w'.fam with boundary := none } := by
  obtain ⟨_, a, r, hr, hs, _⟩ := readScope_records h
  exact taira_once a hr (fun h => by rw [hs]; nofun)

/-- A keyed schedule has one wire ID. Its receipt slot comes from the certified predecessor. -/
inductive KeyedStep | kernel | profile deriving DecidableEq

def KeyedStep.slot : KeyedStep → Activation
  | .kernel => .kernelAdoption
  | .profile => .profileCutover

def scheduleKeyed (c : Crypto) (index : List Nat) (step : KeyedStep) (who : AccountId)
    (cert : Certificate) : Prog State Unit := taira c index step.slot who cert

theorem keyed_ok (c index step who cert) (w w' : World State) :
    (scheduleKeyed c index step who cert).run w = .ok ((), w') ↔
      w.fam.boundary = some (step.slot, cert.plan) ∧ Enactable c index cert.changeSet w.fam ∧
      c.framed cert = true ∧ w' = { w with fam := tairaAfter step.slot cert w.fam } :=
  taira_ok ..

theorem keyed_within (c index step who cert) :
    (scheduleKeyed c index step who cert).Within Effects.tables := taira_within _ _ _ _ _

theorem keyed_authority {c index step who cert} {w w' : World State}
    (h : (scheduleKeyed c index step who cert).run w = .ok ((), w')) :
    w.fam.boundary = some (step.slot, cert.plan) := ((keyed_ok ..).1 h).1

/-- A newly prepared keyed schedule requires the signed transaction's universal execution scope. -/
theorem keyed_global_scope {s : State} {c : Crypto} {step : KeyedStep} {who} {cert : Certificate}
    (fresh : s.boundary = none) (prepared : (arm c step.slot who cert s).boundary ≠ none) :
    s.globalScope = true := by
  have admitted := (arm_authority fresh prepared).1
  cases hg : s.globalScope <;> simp_all [boundaryOk]

theorem keyed_receipt {c index step who cert} {w w' : World State}
    (h : (scheduleKeyed c index step who cert).run w = .ok ((), w')) :
    w'.fam.receipts step.slot = some cert := (taira_records h).2.1

theorem keyed_preserves_other_receipts {c index step who cert} {w w' : World State}
    (h : (scheduleKeyed c index step who cert).run w = .ok ((), w')) (other : Activation)
    (different : other ≠ step.slot) : w'.fam.receipts other = w.fam.receipts other := by
  obtain ⟨_, _, _, rfl⟩ := (keyed_ok ..).1 h
  simp [tairaAfter, put, different, enactAfter]

end Iroha.Isi.Runtime.ChangeSets
