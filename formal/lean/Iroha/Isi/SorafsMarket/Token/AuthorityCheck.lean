import Iroha.Isi.SorafsMarket.Token.AuthorityFacts

/-! # Stream-token operation authority: Check, reachable states and catalog entries -/

namespace Iroha.Isi.SorafsMarket.Token.Authority

/-- `StreamTokenCheckPhaseV1`; the three reserved phases and the two completed phases share their
State predicate. -/
inductive Phase where
  | current (a : Audit)
  | reserved (row : Row)
  | completed (row : Row)

structure CheckArgs where
  observer : AccountId
  operator : AccountId
  challenge : Nat
  floor : Nat
  floorHash : Nat
  floorCtx : Nat
  reviewed : Reviewed
  phase : Phase

/-- `check_floor`. -/
def CheckArgs.floorOk (k : CheckArgs) (s : State) (b : Block) : Bool :=
  k.challenge != 0 && k.floor != 0 && decide (k.floor < b.height) && k.floorHash != 0 &&
  k.floorCtx != 0 && decide (k.floor ≤ b.parents) && s.custody.op.hash k.floor == k.floorHash &&
  s.op.committed k.floor && s.op.context k.floor == k.floorCtx

/-- `check_live_custody`. -/
def CheckArgs.live (k : CheckArgs) (s : State) (c : Custody.Rec) (a : AccountId) (now : Nat) : Bool :=
  eligible s.op c k.reviewed.custody now && k.observer == a && a != k.operator &&
  a != s.op.keyAccount c.state.policy.key && k.reviewed.control == s.custody.op.digest c &&
  k.reviewed.binding == s.op.binding c.state.policy && decide (k.reviewed.issued ≤ now) &&
  decide (now < k.reviewed.expires)

/-- A submitted row is the retained one, reserved by the operator below the floor. -/
def CheckArgs.rowOk (k : CheckArgs) (s : State) (q : Req) (c : Custody.Rec) (row : Row) (x y : Rec) :
    Bool :=
  row == y.row && k.reviewed == x.row.reviewed && row.reviewed == k.reviewed &&
  row.valid s.op q.provider && row.crev == c.revision && row.cdig == s.custody.op.digest c &&
  row.reserved.by_ == k.operator && decide (row.reserved.height ≤ k.floor)

/-- `checked_phase` and `validate_stream_token_check_claim_v1`. -/
def CheckArgs.phaseOk (k : CheckArgs) (s : State) (q : Req) (c : Custody.Rec) (h : Head) (now : Nat) :
    Bool :=
  match k.phase with
  | .current a => h.active.isNone && s.slot q.provider k.reviewed.id == some none &&
      k.reviewed.prev == h.audit && a == h.audit
  | .reserved row => (s.slot q.provider k.reviewed.id).any (fun o => o.any (fun x =>
      x.2.row.outcome == .reserved && h.active == some k.reviewed.id && h.revision == x.2.revision &&
      h.digest == s.op.digest x.2 && h.audit == x.2.row.reviewed.prev &&
      decide (x.2.row.reserved.at_ ≤ now) && decide (now < x.2.row.reservation.expires) &&
      k.rowOk s q c row x.1 x.2))
  | .completed row => (s.slot q.provider k.reviewed.id).any (fun o => o.any (fun x =>
      x.2.row.outcome != .reserved && x.2.row.outcome != .expired &&
      x.2.row.terminal.any (fun t => decide (t.at_ ≤ now) && decide (t.height ≤ k.floor)) &&
      k.rowOk s q c row x.1 x.2))

/-- Every condition of a Check, read against one State. -/
def CheckArgs.holds (k : CheckArgs) (s : State) (b : Block) (q : Req) (a : AccountId) (now : Nat) :
    Option Unit := do
  chk (q.bound s && k.floorOk s b)
  let c ← q.custody s b
  chk (k.live s c a now)
  let h ← s.head q.provider
  chk (k.phaseOk s q c h now && k.reviewed.valid s.op k.reviewed.prev)

def CheckArgs.auth (k : CheckArgs) (w : World State) (a : AccountId) (p : Nat) : Bool :=
  a == k.observer && a != k.operator && owns w k.operator p && has w k.operator (operate p) &&
  has w a (check_ p)

def Check.exec (b : Block) (c : Ctx) (a : AccountId) (q : Req) (k : CheckArgs) : Prog State Unit := do
  let e ← expect (c.exec b a) .policy
  let w ← view
  require (k.auth w a q.provider) .unauthorized
  let _ ← expect (k.holds w.fam b q a e.at_) .policy

theorem exists_unit_iff {P : Unit → Prop} : (∃ u, P u) ↔ P () :=
  ⟨fun ⟨_, h⟩ => h, fun h => ⟨(), h⟩⟩

theorem Check.ok_iff (b c a q k w w') : (Check.exec b c a q k).run w = .ok ((), w') ↔
    ∃ e, c.exec b a = some e ∧ k.auth w a q.provider = true ∧
      k.holds w.fam b q a e.at_ = some () ∧ w' = w := by
  isi_ok [Check.exec, exists_unit_iff]

theorem Check.within (b c a q k) : (Check.exec b c a q k).Within Effects.none := by
  unfold Check.exec; effects

/-- The observer is neither the operator nor the signing key, and both hold their scoped permission. -/
theorem Check.authority {b c a q k w w'} (h : (Check.exec b c a q k).run w = .ok ((), w')) :
    a = k.observer ∧ a ≠ k.operator ∧ w.fam.custody.owners.get q.provider = some k.operator ∧
      w.authz.holds k.operator (operate q.provider) = true ∧
      w.authz.holds a (check_ q.provider) = true := by
  obtain ⟨_, _, ha, _⟩ := (Check.ok_iff ..).1 h
  simp only [CheckArgs.auth, owns, has, Bool.and_eq_true, beq_iff_eq, bne_iff_ne, ne_eq] at ha
  exact ⟨ha.1.1.1.1, ha.1.1.1.2, ha.1.1.2, ha.1.2.2, ha.2.2⟩

/-- A Check writes nothing, whatever it asserts. -/
theorem Check.readonly {b c a q k w w'} (h : (Check.exec b c a q k).run w = .ok ((), w')) :
    w' = w := by
  obtain ⟨_, _, _, _, rfl⟩ := (Check.ok_iff ..).1 h
  rfl

/-! ## Reachable states -/

/-- The journal is append-only, an admitted identifier stays admitted, and the head never goes
back. -/
structure Grows (s s' : State) : Prop where
  recs : ∀ k r, s.recs.get k = some r → s'.recs.get k = some r
  admissions : ∀ k r, s.admissions.get k = some r → s'.admissions.get k = some r
  heads : ∀ p h, s.heads.get p = some h → ∃ h', s'.heads.get p = some h' ∧
    h.revision ≤ h'.revision ∧ h.fence ≤ h'.fence ∧ h.total ≤ h'.total

theorem Grows.refl (s : State) : Grows s s :=
  ⟨fun _ _ h => h, fun _ _ h => h, fun _ h hh =>
    ⟨h, hh, Nat.le_refl _, Nat.le_refl _, Nat.le_refl _⟩⟩

theorem Grows.trans {a b c : State} (h1 : Grows a b) (h2 : Grows b c) : Grows a c where
  recs k r h := h2.recs k r (h1.recs k r h)
  admissions k r h := h2.admissions k r (h1.admissions k r h)
  heads p h hh := by
    obtain ⟨x, hx, l1, l2, l3⟩ := h1.heads p h hh
    obtain ⟨y, hy, m1, m2, m3⟩ := h2.heads p x hx
    exact ⟨y, hy, Nat.le_trans l1 m1, Nat.le_trans l2 m2, Nat.le_trans l3 m3⟩

theorem applied_grows {s b q next s'} (h : applied s b q next = some s')
    (hn : ∀ c hd n, s.head q.provider = some hd → next c hd = some n →
      hd.fence ≤ n.fence ∧ hd.total ≤ n.total) : Grows s s' := by
  obtain ⟨c, hd, n, _, hh, hne, _, hr, hf, rfl⟩ := applied_spec h
  obtain ⟨n1, n2⟩ := hn c hd n hh hne
  refine ⟨fun k r hk => ?_, fun k r hk => ?_, fun p x hp => ?_⟩
  · show Table.get (Table.put _ _ _) k = some r
    rw [Table.get_put_ne _ _ (fun e => ?_)]
    · exact hk
    · have e' : (q.provider, hd.revision + 1) = k := e
      rw [e', hk] at hr; cases hr
  · show Table.get (if n.first = true then _ else _) k = some r
    by_cases hc : n.first = true
    · rw [if_pos hc, Table.get_put_ne _ _ (fun e => ?_)]
      · exact hk
      · have e' : (q.provider, n.row.reviewed.id) = k := e
        have := hf hc
        rw [e', hk] at this; cases this
    · rw [if_neg hc]; exact hk
  · show ∃ h', Table.get (Table.put _ _ _) p = some h' ∧ _
    by_cases e : q.provider = p
    · subst e
      rcases head_spec hh with ⟨h0, _⟩ | ⟨h0, _⟩
      · rw [h0] at hp; cases hp
      · rw [h0] at hp; cases hp
        exact ⟨_, Table.get_put_same _ _ _, Nat.le_succ _, n1, n2⟩
    · exact ⟨x, (Table.get_put_ne _ _ e).trans hp, Nat.le_refl _, Nat.le_refl _, Nat.le_refl _⟩

theorem head_total {s : State} {p h} (hh : s.head p = some h) : h.fence = h.total := by
  unfold State.head at hh
  cases hg : s.heads.get p with
  | none =>
    simp only [hg] at hh
    split at hh <;> cases hh
    rfl
  | some x =>
    simp only [hg, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Option.some.injEq,
      Head.valid, Bool.and_eq_true, beq_iff_eq] at hh
    obtain ⟨_, hv, r, _, _, _, _, _, _, _, _, _, rfl⟩ := hh
    exact hv.1.1.1.2

theorem Reserve.grows {b c a q r w w'} (h : (Reserve.exec b c a q r).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨e, _, _, s, hs, rfl⟩ := (Reserve.ok_iff ..).1 h
  refine applied_grows hs (fun k hd n hh hn => ?_)
  simp only [nextReserve, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hn
  obtain ⟨_, _, rfl⟩ := hn
  have := head_total hh
  exact ⟨Nat.le_succ _, by show hd.total ≤ hd.fence + 1; omega⟩

theorem Complete.grows {b c a q k w w'} (h : (Complete.exec b c a q k).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨e, _, _, s, hs, rfl⟩ := (Complete.ok_iff ..).1 h
  refine applied_grows hs (fun k hd n hh hn => ?_)
  simp only [nextComplete, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hn
  obtain ⟨_, _, _, _, rfl⟩ := hn
  exact ⟨Nat.le_refl _, Nat.le_refl _⟩

theorem Expire.grows {b c a q k w w'} (h : (Expire.exec b c a q k).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨e, _, _, s, hs, rfl⟩ := (Expire.ok_iff ..).1 h
  refine applied_grows hs (fun k hd n hh hn => ?_)
  simp only [nextExpire, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hn
  obtain ⟨_, _, _, _, rfl⟩ := hn
  exact ⟨Nat.le_refl _, Nat.le_refl _⟩

/-- Other instructions may change custody, permissions and the ledger, but not this journal. -/
inductive Step : World State → World State → Prop where
  | reserve {w w'} (b c a q r) (h : (Reserve.exec b c a q r).run w = .ok ((), w')) : Step w w'
  | complete {w w'} (b c a q k) (h : (Complete.exec b c a q k).run w = .ok ((), w')) : Step w w'
  | expire {w w'} (b c a q k) (h : (Expire.exec b c a q k).run w = .ok ((), w')) : Step w w'
  | other {w : World State} (l : Ledger) (z : Authz) (u : Custody.State) :
    Step w ⟨l, z, { w.fam with custody := u }⟩

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} : Reach init w → Step w w' → Reach init w'

theorem Step.grows {w w'} (h : Step w w') : Grows w.fam w'.fam := by
  cases h with
  | reserve b c a q r h => exact Reserve.grows h
  | complete b c a q k h => exact Complete.grows h
  | expire b c a q k h => exact Expire.grows h
  | other l z u => exact ⟨fun _ _ h => h, fun _ _ h => h, fun _ h hh =>
      ⟨h, hh, Nat.le_refl _, Nat.le_refl _, Nat.le_refl _⟩⟩

theorem reachable_grows {init w} (h : Reach init w) : Grows init.fam w.fam := by
  induction h with
  | init => exact Grows.refl _
  | step _ hs ih => exact ih.trans hs.grows

/-- **Finding.** A provider that has ever admitted 65,536 operations can never reserve again, in any
later state: the counter is never reset, whatever happens to custody. -/
theorem Reserve.capacity_counterexample {init w w' : World State} {b c a q r h}
    (hr : Reach init w) (hh : init.fam.heads.get q.provider = some h) (ht : h.total = 65536) :
    (Reserve.exec b c a q r).run w ≠ .ok ((), w') := by
  intro hx
  obtain ⟨hd, _, hhd, _, hlt, _⟩ := Reserve.exclusive hx
  obtain ⟨h', hh', _, _, l⟩ := (reachable_grows hr).heads _ _ hh
  rcases head_spec hhd with ⟨h0, _⟩ | ⟨h0, _⟩
  · rw [h0] at hh'; cases hh'
  · rw [h0] at hh'; cases hh'; omega

/-- An admitted identifier is never reserved twice, in any later state. -/
theorem Reserve.once {init w w' : World State} {b c a q r n}
    (hr : Reach init w) (hn : init.fam.admissions.get (q.provider, r.id) = some n) :
    (Reserve.exec b c a q r).run w ≠ .ok ((), w') := by
  intro hx
  obtain ⟨_, _, _, _, _, hnone, _⟩ := Reserve.exclusive hx
  rw [(reachable_grows hr).admissions _ _ hn] at hnone
  cases hnone

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority" / "Reserve" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_authority.rs::impl Execute for MutateSorafsStreamTokenAuthority",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_authority.rs::fn execution(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_authority.rs::fn current_custody(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_authority.rs::fn stage_transition(",
    "crates/iroha_core/src/query/stream_token_authority.rs::pub(crate) fn read_head(",
    "crates/iroha_core/src/query/stream_token_authority/eligibility.rs::pub fn eligible_custody("]
  model := Reserve.exec
  characterization := [Reserve.ok_iff]
  effects := [Reserve.within]
  authority := [Reserve.authority]
  invariant := [Reserve.exclusive, Reserve.grows, Reserve.once]
  property := [Reserve.capacity_counterexample]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority" / "Complete" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_authority.rs::impl Execute for MutateSorafsStreamTokenAuthority",
    "crates/iroha_core/src/query/stream_token_authority.rs::pub(crate) fn read_history(",
    "crates/iroha_data_model/src/sorafs/stream_token_authority/native_contract.rs::pub fn validate_stream_token_complete_request_claim_v1("]
  model := Complete.exec
  characterization := [Complete.ok_iff]
  effects := [Complete.within]
  authority := [Complete.authority]
  invariant := [Complete.grows]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority" / "Expire" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_authority.rs::impl Execute for MutateSorafsStreamTokenAuthority",
    "crates/iroha_data_model/src/sorafs/stream_token_authority.rs::pub fn validate_stream_token_expire_claim_v1("]
  model := Expire.exec
  characterization := [Expire.ok_iff]
  effects := [Expire.within]
  authority := [Expire.authority]
  invariant := [Expire.discipline, Expire.grows]

isi "iroha.instruction.v1::sorafs::MutateSorafsStreamTokenAuthority" / "Check" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_authority/check.rs::pub(super) fn evaluate_check(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_stream_token_authority/check.rs::fn check_floor(",
    "crates/iroha_core/src/query/stream_token_authority/eligibility.rs::pub fn checked_phase(",
    "crates/iroha_core/src/query/stream_token_authority/eligibility.rs::pub fn check_live_custody("]
  model := Check.exec
  characterization := [Check.ok_iff]
  effects := [Check.within]
  authority := [Check.authority]
  property := [Check.readonly]

end Iroha.Isi.SorafsMarket.Token.Authority
