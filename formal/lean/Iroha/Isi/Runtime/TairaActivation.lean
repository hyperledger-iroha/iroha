import Iroha.Isi.Runtime.AttestSupport

/-! Certified Time/Ironwood, scoped-read, keyed State and Parliament bootstrap schedules. The signed admission boundary arms a
one-transaction token from the certificate; the handler accepts only that token, enacts the change
set and retains the certificate as the once-only receipt. -/

namespace Iroha.Isi.Runtime.ChangeSets

/-- The Parliament authority is spent on the first schedule. The other authorities allow a new certificate after lapse. -/
def reusable (kind : Activation) (s : State) : Bool :=
  if kind = .parliamentBootstrap then (s.receipts kind).isNone else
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

/-- The consumed 2536 authorization and its canonical plan. Digest identities in this
projection read the original 32 bytes in big-endian order. -/
def committedAuthorization2536 : Nat :=
  0x1905168a84688aab19aabdc64edc9bb965674cfbf9e5c3e3cec20e30636b8840

def committedPlan2536 : Nat :=
  0x4b517b5da45f210ceaef63cba0b16e0f97bdc9740957714bf65c9f253392d25b

/-- The four digests in `committed_parliament::matches_history`. -/
def committedOrigin2536 : SignedOrigin where
  parent := 0x37b0e1c65efe496f21d0b4efc7e969018b9d1179152bbe1cd3e743982ea206d1
  block := 0xaf01d33df4446516efbd1eea985f14073525a3e42bceeea604209d6f47695b1f
  intent := 0x54aaac223e34f99a4a01186ef6905efcaf32925eeca8641a29242e19c5f7b9fb
  instruction := 0x6e9dae8b5d709e24165d93b28b386157be99585508545c20995a9e1e96519c18

/-- The queue excludes the consumed Parliament authorization before checking a new schedule. -/
def queueOriginAllowed (kind : Activation) (cert : Certificate) : Bool :=
  kind != .parliamentBootstrap || cert.authorization != committedAuthorization2536

/-- Only signed execution at the original location can consume the historical plan.
Later reads of the retained certificate still verify the plan and signatures. -/
def signedOriginOk (kind : Activation) (cert : Certificate) (s : State) : Bool :=
  queueOriginAllowed kind cert ||
    decide (cert.plan = committedPlan2536 ∧ s.height = 2282 ∧ s.signedOrigin = some committedOrigin2536)

/-- `prepare_signed_boundary` including `validate_boundary` / `validate_context`. -/
def boundaryOk (c : Crypto) (kind : Activation) (cert : Certificate) (s : State) : Bool :=
  s.globalScope && s.taira && c.certified kind cert &&
    (kind != .timeIronwood || cert.authorization == c.ownerDigest) &&
    (kind != .parliamentBootstrap || s.registeredAccount cert.runtimeProposer) &&
    cert.chain == s.chain && cert.network == s.network && cert.committee == s.roster &&
    s.nowMs != 0 && decide (s.nowMs ≤ cert.expiresMs) && noticed kind cert s &&
    reusable kind s && c.authorized kind s cert.changeSet && signedOriginOk kind cert s

/-- Successful World projection of `prepare_signed_boundary` for the sole signed instruction. -/
def arm (c : Crypto) (kind : Activation) (cert : Certificate) (s : State) : State :=
  if s.boundary.isNone && boundaryOk c kind cert s then { s with boundary := some (kind, cert.plan) }
  else s

/-- A new local codec/storage refusal discards this transaction. A semantic refusal leaves
the marker absent. An already prepared transaction keeps the original marker. -/
def prepareBoundary (localRefusal : Bool) (c : Crypto) (kind : Activation) (cert : Certificate)
    (s : State) : Option State :=
  if s.boundary.isSome then some s else if localRefusal then none else some (arm c kind cert s)

theorem deferred_cannot_arm {s : State} (fresh : s.boundary = none) (c kind cert) :
    prepareBoundary true c kind cert s = none := by simp [prepareBoundary, fresh]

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
theorem arm_authority {c kind cert} {s : State} (hb : s.boundary = none)
    (h : (arm c kind cert s).boundary ≠ none) :
    boundaryOk c kind cert s = true ∧ (arm c kind cert s).boundary = some (kind, cert.plan) := by
  unfold arm at *
  cases hk : boundaryOk c kind cert s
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
theorem taira_once {c : Crypto} {kind : Activation} {old cert : Certificate} {s : State}
    (kept : s.receipts kind = some old) {r : Record} (hr : s.records old.changeSet.id = some r)
    (live : ∀ h, r.status ≠ .lapsed h) : arm c kind cert s = s := by
  have : reusable kind s = false := by
    by_cases kindIsBootstrap : kind = .parliamentBootstrap
    · simp [reusable, kindIsBootstrap, kindIsBootstrap ▸ kept]
    cases hs : r.status with
    | lapsed h => exact absurd hs (live h)
    | scheduled => simp [reusable, kindIsBootstrap, kept, hr, hs]
    | cancelled h => simp [reusable, kindIsBootstrap, kept, hr, hs]
    | activated h => simp [reusable, kindIsBootstrap, kept, hr, hs]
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
    (h : (scheduleIronwood c index who cert).run w = .ok ((), w')) (next : Certificate) :
    arm c .timeIronwood next { w'.fam with boundary := none } = { w'.fam with boundary := none } := by
  obtain ⟨_, a, r, hr, hs, _⟩ := ironwood_records h
  exact taira_once a hr (fun h => by rw [hs]; nofun)
theorem readScope_once {c index who cert} {w w' : World State}
    (h : (scheduleReadScope c index who cert).run w = .ok ((), w')) (next : Certificate) :
    arm c .readScope next { w'.fam with boundary := none } = { w'.fam with boundary := none } := by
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
theorem keyed_global_scope {s : State} {c : Crypto} {step : KeyedStep} {cert : Certificate}
    (fresh : s.boundary = none) (prepared : (arm c step.slot cert s).boundary ≠ none) :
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
