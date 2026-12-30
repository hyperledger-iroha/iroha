import Iroha.Isi.KaigiSession.Money

/-! The programs of typed calls apart from the three payments: `CreateKaigi`, `PruneKaigiV1`, and the
instructions that run one body over the loaded call. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Artifacts AuthContext Action ProofBytes Lineage active
  sharesFresh need need_eq UsageArgs HealthArgs RosterArgs EndArgs CreateArgs)

variable {A : Type}

/-! ## Create -/

/-- The header that `create` builds, before its route and commitment. -/
def newCall (ctx : Ctx A) (a : CreateArgs) (route : Option Manifest) : Call where
  id := a.id
  inst := ctx.instanceOf a.id a.host ctx.now
  host := a.host
  hostMediaKey := none
  hostCommitment := if a.isPrivate then a.artifacts.commitment else none
  rest := a.rest
  profile := ctx.profileOf a.rest
  limit := a.limit.getD maxMembers
  rate := a.rate
  isPrivate := a.isPrivate
  authenticated := a.authenticated
  route := route
  ended := false
  createdAt := ctx.now
  endedAt := none
  epoch := 0
  pages := []
  retained := 0
  duration := 0
  gas := 0
  segments := 0
  tariff := none
  nextDeposit := 0
  openDeposits := 0

/-- The checks of `create`, and the header with the admitted route. -/
def createdCall (ctx : Ctx A) (w : World (State A)) (who : AccountId) (a : CreateArgs) : Option Call := do
  need (a.limit.all fun n => decide (1 ≤ n ∧ n ≤ maxMembers))
  need (who == a.host && w.ledger.account who && a.billing.all (· == who))
  need (currentLineage w.fam.base.lineage w.ledger who).isSome
  need ((w.fam.calls a.id).isNone && w.fam.base.domains a.id.domain && (w.fam.base.calls a.id).isNone)
  need (decide (ctx.profileOf a.rest ≤ maxProfile))
  let route ← admitRoute ctx w (newCall ctx a none) a.manifest
  need (proven ctx w.fam.base (newCall ctx a none) a.artifacts who 0 .create
    (ctx.base.pure_.rosterRoot []) none)
  pure (newCall ctx a route)

structure Creates (ctx : Ctx A) (w : World (State A)) (who : AccountId) (a : CreateArgs) (c : Call) :
    Prop where
  limit : ∀ n, a.limit = some n → 1 ≤ n ∧ n ≤ maxMembers
  signer : who = a.host ∧ w.ledger.account who = true ∧ (∀ b, a.billing = some b → b = who)
  current : (currentLineage w.fam.base.lineage w.ledger who).isSome = true
  unused : w.fam.calls a.id = none ∧ w.fam.base.domains a.id.domain = true ∧ w.fam.base.calls a.id = none
  profile : ctx.profileOf a.rest ≤ maxProfile
  proof : proven ctx w.fam.base (newCall ctx a none) a.artifacts who 0 .create
    (ctx.base.pure_.rosterRoot []) none = true
  route : ∃ m, admitRoute ctx w (newCall ctx a none) a.manifest = some m ∧ c = newCall ctx a m

theorem createdCall_eq {ctx : Ctx A} {w : World (State A)} {who : AccountId} {a : CreateArgs} {c : Call} :
    createdCall ctx w who a = some c ↔ Creates ctx w who a c := by
  simp only [createdCall, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.and_eq_true,
    Option.all_eq_true, decide_eq_true_eq, beq_iff_eq, Option.isNone_iff_eq_none, Option.pure_def,
    Option.some.injEq]
  constructor
  · rintro ⟨_, h1, _, h2, _, h3, _, h4, _, h5, m, h6, _, h7, rfl⟩
    exact ⟨h1, ⟨h2.1.1, h2.1.2, h2.2⟩, h3, ⟨h4.1.1, h4.1.2, h4.2⟩, h5, h7, m, h6, rfl⟩
  · rintro ⟨h1, h2, h3, h4, h5, h7, m, h6, rfl⟩
    exact ⟨(), h1, (), ⟨⟨h2.1, h2.2.1⟩, h2.2.2⟩, (), h3, (), ⟨⟨h4.1, h4.2.1⟩, h4.2.2⟩, (), h5, m, h6,
      (), h7, rfl⟩

/-- `create`. -/
def create (ctx : Ctx A) (who : AccountId) (a : CreateArgs) : Prog (State A) Unit := do
  let w ← view
  require w.fam.selected .policy
  let c ← expect (createdCall ctx w who a) .policy
  setFam { w.fam with base := chargeProof c a.artifacts w.fam.base }
  storeRoom ctx (w.fam.room c) (c.host :: hopsOf c.route)

/-- The table after a call was created. -/
def createdState (f : State A) (a : CreateArgs) (c : Call) : State A :=
  (({ f with base := chargeProof c a.artifacts f.base } : State A).save (f.room c)).sync (f.room c)
    (c.host :: hopsOf c.route)

theorem create_ok {ctx : Ctx A} {who : AccountId} {a : CreateArgs} {w w' : World (State A)} {u : Unit} :
    (create ctx who a).run w = .ok (u, w') ↔ ∃ c, w.fam.selected = true ∧ Creates ctx w who a c ∧
      storable ctx c = true ∧ w' = { w with fam := createdState w.fam a c } := by
  unfold create
  simp only [bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, setFam_ok_iff, storeRoom_ok,
    createdCall_eq]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, c, _, ⟨h2, rfl⟩, _, _, rfl, h3, h4⟩
    exact ⟨c, h1, h2, h3, h4⟩
  · rintro ⟨c, h1, h2, h3, h4⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, c, w, ⟨h2, rfl⟩, (), _, rfl, h3, h4⟩

theorem create_within (ctx : Ctx A) (who : AccountId) (a : CreateArgs) :
    (create ctx who a).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.setFam rfl _) fun _ => storeRoom_within rfl ..

/-! ## Prune -/

/-- `kaigi_calls.remove`. The other tables keep the rows of `r`. -/
def State.remove (f : State A) (r : Room) : State A :=
  { f.save r with calls := put f.calls r.call.id none }

/-- Nothing refers to the header any more. -/
def Room.bare (r : Room) : Prop := r.call.retained = 0 ∧ r.call.openDeposits = 0

instance (r : Room) : Decidable r.bare := by unfold Room.bare; infer_instance

/-- `PruneKaigiV1`. -/
def prune (ctx : Ctx A) (who : AccountId) (id : CallId) : Prog (State A) Unit := do
  let r ← load id
  let w ← view
  require (w.ledger.account who) .notFound
  require r.call.ended .unauthorized
  require (pastRetention ctx.now r.call) .unauthorized
  let n ← expect r.prune .arithmetic
  if n.bare then modifyFam fun f => f.remove n
  else do
    require (!r.seats.isEmpty) .unauthorized
    storeRoom ctx n []

structure Prunes (ctx : Ctx A) (who : AccountId) (id : CallId) (w w' : World (State A)) (c : Call)
    (n : Room) : Prop where
  loaded : Loaded w id c
  signer : w.ledger.account who = true
  ended : c.ended = true
  due : pastRetention ctx.now c = true
  rows : (w.fam.room c).prune = some n
  result : (n.bare ∧ w' = { w with fam := w.fam.remove n }) ∨
    (¬n.bare ∧ w.fam.seats c.id ≠ [] ∧ storable ctx n.call = true ∧
      w' = { w with fam := (w.fam.save n).sync n [] })

theorem prune_ok {ctx : Ctx A} {who : AccountId} {id : CallId} {w w' : World (State A)} {u : Unit} :
    (prune ctx who id).run w = .ok (u, w') ↔ ∃ c n, Prunes ctx who id w w' c n := by
  unfold prune
  simp only [bind_ok_iff, load_ok, view_ok_iff, require_ok_iff, expect_ok_iff, ite_ok_iff, modifyFam_ok_iff,
    storeRoom_ok, Bool.not_eq_true', List.isEmpty_eq_false_iff]
  constructor
  · rintro ⟨_, _, ⟨c, h1, rfl, rfl⟩, _, _, ⟨rfl, rfl⟩, _, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, _, _, ⟨h3', rfl⟩,
      n, _, ⟨h4, rfl⟩, h⟩
    refine ⟨c, n, h1, h2, h3, h3', h4, ?_⟩
    rcases h with ⟨h5, h6⟩ | ⟨h5, _, _, ⟨h6, rfl⟩, h7, h8⟩
    · exact .inl ⟨h5, h6⟩
    · exact .inr ⟨h5, h6, h7, h8⟩
  · rintro ⟨c, n, h1, h2, h3, h3', h4, h⟩
    refine ⟨_, w, ⟨c, h1, rfl, rfl⟩, w, w, ⟨rfl, rfl⟩, (), w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, (), w, ⟨h3', rfl⟩,
      n, w, ⟨h4, rfl⟩, ?_⟩
    rcases h with ⟨h5, h6⟩ | ⟨h5, h6, h7, h8⟩
    · exact .inl ⟨h5, h6⟩
    · exact .inr ⟨h5, (), w, ⟨h6, rfl⟩, h7, h8⟩

theorem prune_within (ctx : Ctx A) (who : AccountId) (id : CallId) :
    (prune ctx who id).Within Effects.tables := by
  refine .bind (load_within _) fun _ => .bind .view fun _ => .bind (.require _ _) fun _ =>
    .bind (.require _ _) fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ => ?_
  split
  · exact .modifyFam rfl _
  · exact .bind (.require _ _) fun _ => storeRoom_within rfl ..

/-! ## Instructions over one loaded call -/

def join (ctx : Ctx A) (who : AccountId) (a : RosterArgs) : Prog (State A) Unit :=
  edit ctx a.id (joinBody ctx who a)
def leave (ctx : Ctx A) (who : AccountId) (a : RosterArgs) : Prog (State A) Unit :=
  edit ctx a.id (leaveBody ctx who a)
def endCall (ctx : Ctx A) (who : AccountId) (a : EndArgs) : Prog (State A) Unit :=
  edit ctx a.id (endBody ctx who a)
def recordUsage (ctx : Ctx A) (who : AccountId) (a : UsageArgs) : Prog (State A) Unit :=
  edit ctx a.id (usageBody ctx who a)
def setRoute (ctx : Ctx A) (who : AccountId) (id : CallId) (m : Option Manifest) : Prog (State A) Unit :=
  edit ctx id (routeBody ctx who m)
def reportHealth (ctx : Ctx A) (who : AccountId) (a : HealthArgs) : Prog (State A) Unit :=
  edit ctx a.id (healthBody ctx who a)
def setMediaKey (ctx : Ctx A) (who : AccountId) (id : CallId) (key : Option Nat) : Prog (State A) Unit :=
  edit ctx id (mediaKeyBody ctx who key)
def setTariff (ctx : Ctx A) (who : AccountId) (id : CallId) (t : Tariff) : Prog (State A) Unit :=
  edit ctx id (tariffBody ctx who t)

theorem join_ok {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w w' : World (State A)} {u : Unit} :
    (join ctx who a).run w = .ok (u, w') ↔ ∃ c e, Edited ctx a.id (joinBody ctx who a) w w' c e := edit_ok
theorem leave_ok {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w w' : World (State A)} {u : Unit} :
    (leave ctx who a).run w = .ok (u, w') ↔ ∃ c e, Edited ctx a.id (leaveBody ctx who a) w w' c e := edit_ok
theorem endCall_ok {ctx : Ctx A} {who : AccountId} {a : EndArgs} {w w' : World (State A)} {u : Unit} :
    (endCall ctx who a).run w = .ok (u, w') ↔ ∃ c e, Edited ctx a.id (endBody ctx who a) w w' c e := edit_ok
theorem recordUsage_ok {ctx : Ctx A} {who : AccountId} {a : UsageArgs} {w w' : World (State A)} {u : Unit} :
    (recordUsage ctx who a).run w = .ok (u, w') ↔ ∃ c e, Edited ctx a.id (usageBody ctx who a) w w' c e :=
  edit_ok
theorem setRoute_ok {ctx : Ctx A} {who : AccountId} {id : CallId} {m : Option Manifest}
    {w w' : World (State A)} {u : Unit} :
    (setRoute ctx who id m).run w = .ok (u, w') ↔ ∃ c e, Edited ctx id (routeBody ctx who m) w w' c e := edit_ok
theorem reportHealth_ok {ctx : Ctx A} {who : AccountId} {a : HealthArgs} {w w' : World (State A)} {u : Unit} :
    (reportHealth ctx who a).run w = .ok (u, w') ↔ ∃ c e, Edited ctx a.id (healthBody ctx who a) w w' c e :=
  edit_ok
theorem setMediaKey_ok {ctx : Ctx A} {who : AccountId} {id : CallId} {key : Option Nat}
    {w w' : World (State A)} {u : Unit} :
    (setMediaKey ctx who id key).run w = .ok (u, w') ↔
      ∃ c e, Edited ctx id (mediaKeyBody ctx who key) w w' c e := edit_ok
theorem setTariff_ok {ctx : Ctx A} {who : AccountId} {id : CallId} {t : Tariff} {w w' : World (State A)}
    {u : Unit} : (setTariff ctx who id t).run w = .ok (u, w') ↔
      ∃ c e, Edited ctx id (tariffBody ctx who t) w w' c e := edit_ok

theorem join_within (ctx : Ctx A) (who : AccountId) (a : RosterArgs) :
    (join ctx who a).Within Effects.tables := edit_within ..
theorem leave_within (ctx : Ctx A) (who : AccountId) (a : RosterArgs) :
    (leave ctx who a).Within Effects.tables := edit_within ..
theorem endCall_within (ctx : Ctx A) (who : AccountId) (a : EndArgs) :
    (endCall ctx who a).Within Effects.tables := edit_within ..
theorem recordUsage_within (ctx : Ctx A) (who : AccountId) (a : UsageArgs) :
    (recordUsage ctx who a).Within Effects.tables := edit_within ..
theorem setRoute_within (ctx : Ctx A) (who : AccountId) (id : CallId) (m : Option Manifest) :
    (setRoute ctx who id m).Within Effects.tables := edit_within ..
theorem reportHealth_within (ctx : Ctx A) (who : AccountId) (a : HealthArgs) :
    (reportHealth ctx who a).Within Effects.tables := edit_within ..
theorem setMediaKey_within (ctx : Ctx A) (who : AccountId) (id : CallId) (key : Option Nat) :
    (setMediaKey ctx who id key).Within Effects.tables := edit_within ..
theorem setTariff_within (ctx : Ctx A) (who : AccountId) (id : CallId) (t : Tariff) :
    (setTariff ctx who id t).Within Effects.tables := edit_within ..

end Iroha.Isi.KaigiSession
