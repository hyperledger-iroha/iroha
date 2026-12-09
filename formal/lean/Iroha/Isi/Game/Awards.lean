import Iroha.Isi.Game.Reveal

/-! Terminal awards: `payout`, `prepare_item_payouts` and `apply_item_payouts`. -/

namespace Iroha.Isi.Game
variable {A : Type}

def seatAccount (s : Session) (i : Nat) : AccountId := ((s.players[i]?).map (·.account)).getD default

def payoutGuards (s : Session) (recipients : List Nat) (refund : Bool) : Guards :=
  [ (!recipients.isEmpty && recipients.all (fun i => decide (i < s.players.length)) &&
      decide (recipients.Pairwise (· < ·)) &&
      (!refund || recipients == List.range s.players.length), .policy) ]

def payoutAmounts (s : Session) (n : Nat) (refund : Bool) : Option (List Nat) :=
  if refund then refundAmounts s.stake s.liability n
  else winnerAmounts s.liability n s.payoutScale

/-- Nonzero awards with their permanent slots. -/
def awards (recipients amounts : List Nat) : List (Nat × Nat) :=
  (recipients.zip amounts).filter fun x => x.2 != 0

def awardLegs (s : Session) (xs : List (Nat × Nat)) : List Move :=
  xs.map fun x => (custodyKey s, walletKey (seatAccount s x.1) s, x.2)

def awardClaims (xs : List (Nat × Nat)) (paid : Bool) : List Claim :=
  xs.map fun x => ⟨x.1, x.2, if paid then 0 else x.2⟩

/-- The session with its immutable awards: paid out, or fully backed and claimable. -/
def awarded (s : Session) (xs : List (Nat × Nat)) (paid : Bool) : Session :=
  { s with claims := awardClaims xs paid, liability := if paid then 0 else s.liability }

def payout (ctx : Ctx A) (s : Session) (recipients : List Nat) (refund : Bool) : P A Session :=
  if s.liability = 0 then pure s
  else do
    checkAll (payoutGuards s recipients refund)
    let amounts ← expect (payoutAmounts s recipients.length refund) .arithmetic
    require (recipients.all fun i => decide (i ≤ 255)) .arithmetic
    let paid ← movement ctx .settlement s.custody s.id (awardLegs s (awards recipients amounts))
    pure (awarded s (awards recipients amounts) paid)

/-- Exact effect of an initial award. -/
def PaidOut (ctx : Ctx A) (s : Session) (recipients : List Nat) (refund : Bool)
    (w : World (State A)) (t : Session) (m : World (State A)) : Prop :=
  (s.liability = 0 ∧ t = s ∧ m = w) ∨
  (s.liability ≠ 0 ∧ Passed (payoutGuards s recipients refund) ∧
    ∃ amounts paid, payoutAmounts s recipients.length refund = some amounts ∧
      (recipients.all fun i => decide (i ≤ 255)) = true ∧
      Movement ctx .settlement s.custody s.id (awardLegs s (awards recipients amounts)) w paid m ∧
      t = awarded s (awards recipients amounts) paid)

theorem payout_ok {ctx : Ctx A} {s t : Session} {recipients : List Nat} {refund : Bool}
    {w m : World (State A)} :
    (payout ctx s recipients refund).run w = .ok (t, m) ↔ PaidOut ctx s recipients refund w t m := by
  unfold payout PaidOut
  by_cases h : s.liability = 0
  · rw [if_pos h, pure_ok_iff]
    constructor
    · rintro ⟨rfl, rfl⟩; exact .inl ⟨h, rfl, rfl⟩
    · rintro (⟨_, rfl, rfl⟩ | ⟨h0, _⟩)
      · exact ⟨rfl, rfl⟩
      · exact absurd h h0
  · rw [if_neg h]
    constructor
    · intro r0
      obtain ⟨_, _, a1, r1⟩ := bind_ok_iff.1 r0
      obtain ⟨hg, rfl⟩ := checkAll_ok.1 a1
      obtain ⟨am, _, a2, r2⟩ := bind_ok_iff.1 r1
      obtain ⟨ha, rfl⟩ := expect_ok_iff.1 a2
      obtain ⟨_, _, a3, r3⟩ := bind_ok_iff.1 r2
      obtain ⟨hf, rfl⟩ := require_ok_iff.1 a3
      obtain ⟨b, _, hm, r4⟩ := bind_ok_iff.1 r3
      obtain ⟨rfl, rfl⟩ := pure_ok_iff.1 r4
      exact .inr ⟨h, hg, am, b, ha, hf, movement_ok.1 hm, rfl⟩
    · rintro (⟨h0, _⟩ | ⟨_, hg, am, b, ha, hf, hm, rfl⟩)
      · exact absurd h0 h
      · exact bind_ok_iff.2 ⟨(), w, checkAll_ok.2 ⟨hg, rfl⟩, bind_ok_iff.2 ⟨am, w,
          expect_ok_iff.2 ⟨ha, rfl⟩, bind_ok_iff.2 ⟨(), w, require_ok_iff.2 ⟨hf, rfl⟩,
            bind_ok_iff.2 ⟨b, m, movement_ok.2 hm, pure_ok_iff.2 ⟨rfl, rfl⟩⟩⟩⟩⟩

theorem payout_within (ctx : Ctx A) (s : Session) (recipients : List Nat) (refund : Bool) :
    (payout ctx s recipients refund).Within custodyEffects := by
  unfold payout
  split
  · exact .pure _
  · exact .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ =>
      .bind (.require _ _) fun _ => .bind (movement_within ..) fun _ => .pure _

attribute [irreducible] payout

/-! ## Arithmetic of the award set -/

theorem awards_sum : ∀ {rs am : List Nat}, am.length = rs.length →
    ((awards rs am).map (·.2)).sum = am.sum
  | [], [], _ => by simp [awards]
  | r :: rs, a :: am, h => by
    have ih := awards_sum (rs := rs) (am := am) (by simpa using h)
    unfold awards at ih ⊢
    simp only [List.zip_cons_cons, List.filter_cons, List.sum_cons]
    by_cases ha : a = 0
    · simp [ha, ih]
    · simp [ha, ih]
  | [], _ :: _, h => by simp at h
  | _ :: _, [], h => by simp at h

theorem payoutAmounts_sum {s : Session} {n : Nat} {refund : Bool} {am : List Nat}
    (h : payoutAmounts s n refund = some am) : am.sum = s.liability ∧ am.length = n := by
  unfold payoutAmounts at h
  split at h
  · exact refundAmounts_sum h
  · exact winnerAmounts_sum h

/-- Awards add up to the pot; what stays claimable equals what stays in custody. -/
theorem PaidOut.accounting {ctx : Ctx A} {s t : Session} {recipients : List Nat} {refund : Bool}
    {w m : World (State A)} (h : PaidOut ctx s recipients refund w t m) (hne : s.liability ≠ 0) :
    (t.claims.map (·.amount)).sum = s.liability ∧
    (t.claims.map (·.remaining)).sum = t.liability ∧
    (∀ c ∈ t.claims, c.remaining ≤ c.amount) ∧ (t.claims.map (·.slot)).Nodup ∧
    (∀ c ∈ t.claims, c.slot < s.players.length) ∧
    (t.liability = 0 ∨ t.liability = s.liability) := by
  rcases h with ⟨h0, _⟩ | ⟨_, hg, am, paid, ha, _, _, rfl⟩
  · exact absurd h0 hne
  have hs := payoutAmounts_sum ha
  have hsum := awards_sum (rs := recipients) hs.2
  simp only [payoutGuards, passed_cons, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at hg
  obtain ⟨⟨⟨⟨_, hin⟩, hsorted⟩, _⟩, _⟩ := hg
  have hsub : ((awards recipients am).map (·.1)).Sublist recipients := by
    refine (List.Sublist.map _ List.filter_sublist).trans ?_
    rw [List.map_fst_zip (by omega)]
    exact List.Sublist.refl _
  have hslots : ((awards recipients am).map (·.1)).Nodup :=
    (hsorted.imp (fun h => Nat.ne_of_lt h)).sublist hsub
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · simp only [awarded, awardClaims, List.map_map, Function.comp_def]
    rw [← hs.1, ← hsum]
  · simp only [awarded, awardClaims, List.map_map, Function.comp_def]
    cases paid
    · simp only [Bool.false_eq_true, if_false]; rw [← hs.1, ← hsum]
    · simp only [if_true]
      generalize awards recipients am = xs
      induction xs with
      | nil => rfl
      | cons x xs ih => simpa using ih
  · intro c hc
    simp only [awarded, awardClaims, List.mem_map] at hc
    obtain ⟨x, _, rfl⟩ := hc
    cases paid <;> simp
  · simpa [awarded, awardClaims, List.map_map, Function.comp_def] using hslots
  · intro c hc
    simp only [awarded, awardClaims, List.mem_map] at hc
    obtain ⟨x, hx, rfl⟩ := hc
    exact hin _ (hsub.subset (List.mem_map_of_mem (f := (·.1)) hx))
  · simp only [awarded]; cases paid <;> simp

/-! ## Items and equipment -/

def itemSlot (winners : List Nat) (i : ItemStake) : Nat :=
  if winners.length = 1 then winners.headD 0 else i.slot

def itemReleases (s : Session) (winners : List Nat) : List Release :=
  s.items.map (fun i => ⟨.gameWager, i.nft, seatAccount s (itemSlot winners i)⟩) ++
  s.resources.map fun r => ⟨.gameResource, r.nft, r.owner⟩

def itemAwardGuards (ctx : Ctx A) (l : Ledger) (t : NftTables) (s : Session) (winners : List Nat) :
    Guards :=
  [ (decide (s.items.length ≤ 32) && s.items.all (fun i => !i.claimed && i.recipient.isNone),
      .policy),
    (s.items.all (fun i => decide (itemSlot winners i < s.players.length)), .policy),
    (s.admission.valid ctx.crypto.sizes, .policy),
    (s.resources.all (fun r => r.releasedAt.isNone), .policy),
    (s.resources.all (fun r => (s.players[r.slot]?).map (·.account) == some r.owner), .policy) ] ++
  releaseGuards ctx l t s.id (itemReleases s winners)

/-- The session's own record of the released items. -/
def itemsAwarded (ctx : Ctx A) (s : Session) (winners : List Nat) : Session :=
  { s with
    items := s.items.map fun i =>
      { i with recipient := some (seatAccount s (itemSlot winners i)), claimed := true }
    resources := s.resources.map fun r => { r with releasedAt := some ctx.height } }

end Iroha.Isi.Game
