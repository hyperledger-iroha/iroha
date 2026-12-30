import Iroha.Isi.Game.Settle

/-! `ClaimGamePayoutV1`: partial or complete collection of one immutable award. -/

namespace Iroha.Isi.Game
variable {A : Type}

structure ClaimArgs where
  id : Nat
  slot : Nat
  amount : Nat
  destination : AccountId
  deriving DecidableEq

def claimOf (s : Session) (slot : Nat) : Option Claim := s.claims.find? fun c => c.slot == slot

def claimGuards (ctx : Ctx A) (s : Session) (who : AccountId) (a : ClaimArgs) : Guards :=
  [ ((s.players[a.slot]?).isSome, .notFound),
    ((claimOf s a.slot).isSome, .notFound),
    (s.phase.closed && a.destination != s.custody &&
      (s.players[a.slot]?).any (fun p => a.destination == p.account || who == p.account) &&
      a.amount != 0 && (claimOf s a.slot).any (fun c => decide (a.amount ≤ c.remaining)),
      .unauthorized),
    ((claimOf s a.slot).any (fun c => (checkedSub c.remaining a.amount).isSome), .arithmetic),
    ((checkedSub s.liability a.amount).isSome, .arithmetic),
    (s.profile == s.manifest.profile && ctx.crypto.authority s.profile who &&
      ctx.crypto.authority s.profile a.destination, .policy) ]

/-- Reduce the first claim of the slot. -/
def takeFrom (slot q : Nat) : List Claim → List Claim
  | [] => []
  | c :: cs => if c.slot = slot then { c with remaining := c.remaining - q } :: cs
      else c :: takeFrom slot q cs

def claimed (s : Session) (a : ClaimArgs) : Session :=
  { s with claims := takeFrom a.slot a.amount s.claims, liability := s.liability - a.amount }

def claimLeg (s : Session) (a : ClaimArgs) : List Move :=
  [(custodyKey s, walletKey a.destination s, a.amount)]

def claim (ctx : Ctx A) (who : AccountId) (a : ClaimArgs) : Prog (State A) Unit := do
  let s ← load a.id
  checkAll (claimGuards ctx s who a)
  let _ ← movement ctx (.claim a.slot) who s.id (claimLeg s a)
  save ctx (claimed s a)

theorem claim_ok {ctx : Ctx A} {who : AccountId} {a : ClaimArgs} {w w' : World (State A)}
    {u : Unit} :
    (claim ctx who a).run w = .ok (u, w') ↔
      ∃ s m, w.fam.sessions a.id = some s ∧ Passed (claimGuards ctx s who a) ∧
        Movement ctx (.claim a.slot) who s.id (claimLeg s a) w true m ∧
        Savable ctx m.fam (claimed s a) ∧
        w' = { m with fam := stored m.fam (sealed ctx (claimed s a)) } := by
  unfold claim
  constructor
  · intro r0
    obtain ⟨s, _, a1, r1⟩ := bind_ok_iff.1 r0
    obtain ⟨hs, rfl⟩ := load_ok.1 a1
    obtain ⟨_, _, a2, r2⟩ := bind_ok_iff.1 r1
    obtain ⟨hg, rfl⟩ := checkAll_ok.1 a2
    obtain ⟨b, m, a3, r3⟩ := bind_ok_iff.1 r2
    have hm := movement_ok.1 a3
    have hb := hm.paid (by simp)
    subst hb
    obtain ⟨hv, rfl⟩ := save_ok.1 r3
    exact ⟨s, m, hs, hg, hm, hv, rfl⟩
  · rintro ⟨s, m, hs, hg, hm, hv, rfl⟩
    exact bind_ok_iff.2 ⟨s, w, load_ok.2 ⟨hs, rfl⟩, bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨hg, rfl⟩,
      bind_ok_iff.2 ⟨true, m, movement_ok.2 hm, save_ok.2 ⟨hv, rfl⟩⟩⟩⟩

theorem claim_within (ctx : Ctx A) (who : AccountId) (a : ClaimArgs) :
    (claim ctx who a).Within custodyEffects := by
  unfold claim
  exact .bind (load_within a.id) fun _ => .bind (checkAll_within _) fun _ =>
    .bind (movement_within ..) fun _ => save_within rfl ctx _

theorem claim_conserves {ctx : Ctx A} {who : AccountId} {a : ClaimArgs} {w w' : World (State A)}
    (h : (claim ctx who a).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  conserves (claim_within ctx who a) h

/-- An award goes to its owner, or wherever its owner's signature directs it, and never beyond the
unpaid remainder. Anybody may push an award to its owner's own wallet. -/
theorem claim_authority {ctx : Ctx A} {who : AccountId} {a : ClaimArgs} {w w' : World (State A)}
    (h : (claim ctx who a).run w = .ok ((), w')) :
    ∃ s p c, w.fam.sessions a.id = some s ∧ s.players[a.slot]? = some p ∧
      claimOf s a.slot = some c ∧ s.phase.closed = true ∧
      (a.destination = p.account ∨ who = p.account) ∧ a.destination ≠ s.custody ∧
      0 < a.amount ∧ a.amount ≤ c.remaining ∧ a.amount ≤ s.liability := by
  obtain ⟨s, m, hs, hg, _⟩ := claim_ok.1 h
  simp only [claimGuards, passed_cons, Bool.and_eq_true, bne_iff_ne] at hg
  obtain ⟨h1, h2, ⟨⟨⟨⟨h3, h4⟩, h5⟩, h6⟩, h7⟩, _, h8, _⟩ := hg
  obtain ⟨p, hp⟩ := Option.isSome_iff_exists.1 h1
  obtain ⟨c, hc⟩ := Option.isSome_iff_exists.1 h2
  simp only [hp, hc, Option.any_some, Bool.or_eq_true, beq_iff_eq, decide_eq_true_eq] at h5 h7
  obtain ⟨x, hx⟩ := Option.isSome_iff_exists.1 h8
  exact ⟨s, p, c, hs, hp, hc, h3, h5, h4, Nat.pos_of_ne_zero h6, h7, (checkedSub_eq_some.1 hx).1⟩

/-! ## Claim arithmetic -/

theorem takeFrom_amounts (slot q : Nat) (cs : List Claim) :
    (takeFrom slot q cs).map (·.amount) = cs.map (·.amount) ∧
    (takeFrom slot q cs).map (·.slot) = cs.map (·.slot) := by
  induction cs with
  | nil => simp [takeFrom]
  | cons c cs ih =>
    unfold takeFrom
    split
    · simp
    · simp [ih.1, ih.2]

theorem takeFrom_remaining {slot q : Nat} {cs : List Claim} {c : Claim}
    (h : cs.find? (fun c => c.slot == slot) = some c) (hq : q ≤ c.remaining) :
    ((takeFrom slot q cs).map (·.remaining)).sum + q = (cs.map (·.remaining)).sum := by
  induction cs with
  | nil => simp at h
  | cons x xs ih =>
    unfold takeFrom
    by_cases hx : x.slot = slot
    · simp [hx] at h; subst h
      simp only [hx, if_true, List.map_cons, List.sum_cons]; omega
    · have : xs.find? (fun c => c.slot == slot) = some c := by simpa [List.find?_cons, hx] using h
      have := ih this
      simp only [hx, if_false, List.map_cons, List.sum_cons]; omega

theorem takeFrom_bounded {slot q : Nat} {cs : List Claim}
    (h : ∀ c ∈ cs, c.remaining ≤ c.amount) : ∀ c ∈ takeFrom slot q cs, c.remaining ≤ c.amount := by
  induction cs with
  | nil => simp [takeFrom]
  | cons x xs ih =>
    unfold takeFrom
    split
    · intro c hc
      rcases List.mem_cons.1 hc with rfl | hc
      · exact Nat.le_trans (Nat.sub_le _ _) (h x (by simp))
      · exact h c (by simp [hc])
    · intro c hc
      rcases List.mem_cons.1 hc with rfl | hc
      · exact h c (by simp)
      · exact ih (fun y hy => h y (by simp [hy])) c hc

/-- A claim pays exactly what it removes from the award and from the liability. -/
theorem claim_accounting {ctx : Ctx A} {who : AccountId} {a : ClaimArgs} {w w' : World (State A)}
    (h : (claim ctx who a).run w = .ok ((), w')) :
    ∃ s t, w.fam.sessions a.id = some s ∧ w'.fam.sessions s.id = some t ∧
      (t.claims.map (·.remaining)).sum + a.amount = (s.claims.map (·.remaining)).sum ∧
      t.liability + a.amount = s.liability ∧
      t.claims.map (·.amount) = s.claims.map (·.amount) := by
  obtain ⟨s, p, c, hs, _, hc, _, _, _, _, hq, hl⟩ := claim_authority h
  obtain ⟨s', m, hs', _, _, _, rfl⟩ := claim_ok.1 h
  rw [hs] at hs'; cases hs'
  refine ⟨s, sealed ctx (claimed s a), hs, by simp [stored, claimed], ?_, ?_, ?_⟩
  · exact takeFrom_remaining hc hq
  · simp only [sealed, claimed]; omega
  · exact (takeFrom_amounts ..).1

/-- A fully paid award is spent: a second collection of the same slot is refused. -/
theorem claim_once {ctx : Ctx A} {who : AccountId} {a : ClaimArgs} {s : Session} {c : Claim}
    {w w' : World (State A)} (hs : w.fam.sessions a.id = some s) (hc : claimOf s a.slot = some c)
    (hz : c.remaining = 0) : (claim ctx who a).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨s', p, c', hs', _, hc', _, _, _, h0, hq, _⟩ := claim_authority h
  rw [hs] at hs'; cases hs'
  rw [hc] at hc'; cases hc'
  omega

/-- A new entry asset cannot change the disposition of an existing claim. -/
theorem claim_entry_asset (ctx : Ctx A) (asset : Option AssetDefId) (who : AccountId)
    (a : ClaimArgs) (w : World (State A)) :
    (claim { ctx with policy := { ctx.policy with asset := asset } } who a).run w =
      (claim ctx who a).run w := by
  with_unfolding_all rfl

/-- Restricting new Stock entries preserves the exact claim result. -/
theorem claim_through_restriction (ctx : Ctx A) (who : AccountId) (a : ClaimArgs)
    (w : World (State A)) :
    (claim { ctx with policy := ⟨ctx.policy.asset, .restricted⟩ } who a).run w =
      (claim { ctx with policy := ⟨ctx.policy.asset, .admitting⟩ } who a).run w := by
  with_unfolding_all rfl

isi "iroha.instruction.v1::game::ClaimGamePayoutV1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game.rs::impl Execute for ClaimGamePayoutV1",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_game_movement"]
  model := claim
  characterization := [claim_ok]
  effects := [claim_within]
  authority := [claim_authority, claim_entry_asset, claim_through_restriction]
  conservation := [claim_conserves, claim_accounting]
  invariant := [claim_once]

end Iroha.Isi.Game
