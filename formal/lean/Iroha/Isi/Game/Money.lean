import Iroha.Isi.Game.Save

/-! `execute_verified_game_movement`: the exact capability check, then preparation of the complete
batch, then application. Only the settlement purpose turns a failed preparation into retained
claims. Preparation collects lazy maintenance charges first, and those stay collected when the
settlement is deferred (the Rust comment claims preparation writes nothing). -/

namespace Iroha.Isi.Game
variable {A : Type}

def checkedSum : Nat → List Nat → Option Nat
  | t, [] => some t
  | t, q :: qs => (checkedAdd t q).bind fun t' => checkedSum t' qs

theorem checkedSum_eq {qs : List Nat} {t r : Nat} (h : checkedSum t qs = some r) :
    r = t + qs.sum := by
  induction qs generalizing t with
  | nil => simp [checkedSum] at h; simp [h]
  | cons q qs ih =>
    simp only [checkedSum, Option.bind_eq_some_iff] at h
    obtain ⟨x, hx, h⟩ := h
    obtain ⟨_, rfl⟩ := checkedAdd_eq_some.1 hx
    have := ih h
    simp only [List.sum_cons]; omega

def purposeGuards (l : Ledger) (s : Session) (p : Purpose) (authority : AccountId)
    (legs : List Move) : Guards :=
  match p with
  | .funding =>
    [ (legs == [(walletKey authority s, custodyKey s, s.stake)], .policy),
      (s.phase == .lobby, .policy),
      (!s.players.any (fun q => q.account == authority), .policy),
      (l.amount (custodyKey s) == s.liability, .policy) ]
  | .settlement =>
    [ (authority == s.custody && !s.phase.closed && s.claims.isEmpty, .policy),
      (legs.all (fun m => m.1 == custodyKey s && m.2.1.definition == s.asset &&
        s.players.any (fun q => q.account == m.2.1.account)), .policy),
      (checkedSum 0 (legs.map (·.2.2)) == some s.liability, .arithmetic) ]
  | .claim slot =>
    match s.claims.find? (fun c => c.slot == slot), s.players[slot]?, legs with
    | some c, some q, [m] =>
      [ (s.phase.closed && m.1 == custodyKey s && m.2.1.definition == s.asset &&
          m.2.1.account != s.custody && (m.2.1.account == q.account || authority == q.account) &&
          m.2.2 != 0 && decide (m.2.2 ≤ c.remaining), .unauthorized) ]
    | _, _, _ => [(false, .notFound)]

def capability (ctx : Ctx A) (l : Ledger) (s : Session) (p : Purpose) (authority : AccountId)
    (legs : List Move) : Guards :=
  [ (s.custody == ctx.crypto.custody ctx.network s.id s.asset && decide (legs.length ≤ maxPlayers),
      .policy),
    (p == .funding || l.amount (custodyKey s) == s.liability, .policy) ] ++
  purposeGuards l s p authority legs

/-- The custody guards of the shared transfer policy that concern game custody. -/
def custodySafe (f : State A) (p : Purpose) (m : Move) : Bool :=
  m.2.2 != 0 &&
  (p == .funding || (f.custodyOf m.2.1.account).isNone) &&
  (p != .funding || ((f.custodyOf m.1.account).bind f.sessions).all
    (fun s => s.asset != m.1.definition))

/-- The prepared batch can be applied to `l`. -/
def deliverable (ctx : Ctx A) (f : State A) (a : A) (l : Ledger) (p : Purpose)
    (legs : List Move) : Bool :=
  legs.all (custodySafe f p) && ctx.kernel.admit p a l legs &&
  (match replay (legs.map moveEvent) l with | .ok _ => true | .error _ => false)

def movement (ctx : Ctx A) (p : Purpose) (authority : AccountId) (id : Nat) (legs : List Move) :
    P A Bool := do
  let w ← view
  let s ← expect (w.fam.sessions id) .notFound
  checkAll (capability ctx w.ledger s p authority legs)
  let fees := ctx.kernel.settle w.fam.asset w.ledger legs
  ledgers (fees.1.map moveEvent)
  let v ← view
  if deliverable ctx w.fam fees.2 v.ledger p legs = true then do
    require (ctx.kernel.transcript p fees.2 legs) .policy
    ledgers (legs.map moveEvent)
    setFam { w.fam with asset := ctx.kernel.apply p fees.2 legs }
    pure true
  else if p = .settlement then do
    setFam { w.fam with asset := fees.2 }
    pure false
  else fail .policy

/-- Exact result of one capability movement. -/
def Movement (ctx : Ctx A) (p : Purpose) (authority : AccountId) (id : Nat) (legs : List Move)
    (w : World (State A)) (b : Bool) (w' : World (State A)) : Prop :=
  let fees := ctx.kernel.settle w.fam.asset w.ledger legs
  ∃ s l₁, w.fam.sessions id = some s ∧ Passed (capability ctx w.ledger s p authority legs) ∧
    replay (fees.1.map moveEvent) w.ledger = .ok l₁ ∧
    ((b = true ∧ deliverable ctx w.fam fees.2 l₁ p legs = true ∧
        ctx.kernel.transcript p fees.2 legs = true ∧
        ∃ l₂, replay (legs.map moveEvent) l₁ = .ok l₂ ∧
          w' = ⟨l₂, w.authz, { w.fam with asset := ctx.kernel.apply p fees.2 legs }⟩) ∨
     (b = false ∧ deliverable ctx w.fam fees.2 l₁ p legs = false ∧ p = .settlement ∧
        w' = ⟨l₁, w.authz, { w.fam with asset := fees.2 }⟩))

theorem movement_ok {ctx : Ctx A} {p : Purpose} {authority : AccountId} {id : Nat}
    {legs : List Move} {w w' : World (State A)} {b : Bool} :
    (movement ctx p authority id legs).run w = .ok (b, w') ↔
      Movement ctx p authority id legs w b w' := by
  unfold movement Movement
  simp only [bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, ledgers_ok, ite_ok_iff,
    require_ok_iff, setFam_ok_iff, pure_ok_iff, fail_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, s, _, ⟨hs, rfl⟩, _, _, ⟨hc, rfl⟩, _, _, ⟨l₁, hl, rfl⟩,
      _, _, ⟨rfl, rfl⟩, h⟩
    refine ⟨s, l₁, hs, hc, hl, ?_⟩
    rcases h with ⟨hd, _, _, ⟨ht, rfl⟩, _, _, ⟨l₂, h₂, rfl⟩, _, _, rfl, rfl, rfl⟩ | ⟨hd, h⟩
    · exact .inl ⟨rfl, hd, ht, l₂, h₂, rfl⟩
    · rcases h with ⟨hp, _, _, rfl, rfl, rfl⟩ | ⟨_, h⟩
      · exact .inr ⟨rfl, by simpa using hd, hp, rfl⟩
      · exact h.elim
  · rintro ⟨s, l₁, hs, hc, hl, h⟩
    refine ⟨w, w, ⟨rfl, rfl⟩, s, w, ⟨hs, rfl⟩, (), w, ⟨hc, rfl⟩, (), _, ⟨l₁, hl, rfl⟩,
      _, _, ⟨rfl, rfl⟩, ?_⟩
    rcases h with ⟨rfl, hd, ht, l₂, h₂, rfl⟩ | ⟨rfl, hd, hp, rfl⟩
    · exact .inl ⟨hd, (), _, ⟨ht, rfl⟩, (), _, ⟨l₂, h₂, rfl⟩, (), _, rfl, rfl, rfl⟩
    · exact .inr ⟨by simp [hd], .inl ⟨hp, (), _, rfl, rfl, rfl⟩⟩

theorem movement_within (ctx : Ctx A) (p : Purpose) (authority : AccountId) (id : Nat)
    (legs : List Move) : (movement ctx p authority id legs).Within custodyEffects := by
  unfold movement
  effects [checkAll_within, ledgers_within (moveEvents_allowed (c := custodyEffects) rfl _)]

/-- Only the settlement purpose can defer. -/
theorem Movement.paid {ctx : Ctx A} {p : Purpose} {authority : AccountId} {id : Nat}
    {legs : List Move} {w w' : World (State A)} {b : Bool}
    (h : Movement ctx p authority id legs w b w') (hp : p ≠ .settlement) : b = true := by
  obtain ⟨_, _, _, _, _, h | h⟩ := h
  · exact h.1
  · exact absurd h.2.2.1 hp

/-- A movement touches balances and the asset family's tables only. -/
theorem Movement.frame {ctx : Ctx A} {p : Purpose} {authority : AccountId} {id : Nat}
    {legs : List Move} {w w' : World (State A)} {b : Bool}
    (h : Movement ctx p authority id legs w b w') :
    w'.authz = w.authz ∧ (∃ a, w'.fam = { w.fam with asset := a }) ∧
    w'.ledger.account = w.ledger.account ∧ w'.ledger.spec = w.ledger.spec := by
  obtain ⟨s, l₁, _, _, hl, ⟨_, _, _, l₂, h₂, rfl⟩ | ⟨_, _, _, rfl⟩⟩ := h
  · have a := replay_moves_static hl
    have b := replay_moves_static h₂
    exact ⟨rfl, ⟨_, rfl⟩, b.1.trans a.1, b.2.trans a.2⟩
  · have a := replay_moves_static hl
    exact ⟨rfl, ⟨_, rfl⟩, a.1, a.2⟩

attribute [irreducible] movement

end Iroha.Isi.Game
