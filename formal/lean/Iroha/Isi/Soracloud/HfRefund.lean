import Iroha.Isi.Soracloud.HfInvariant

/-!
# Distributing a join fee

`distribute_hf_join_refunds`: one exact payment from the joiner to every active member, each recorded
on the member's row.
-/

namespace Iroha.Isi.Soracloud.Hf

def refundedRow (m : Member) (t now : Nat) : Member := { m with refunded := t, updatedAt := now }

/-- A member's row accepts every refund. Later joiners pay it, so what the member itself paid sets
no limit, and no history of joins can close the window to a new member. -/
theorem refundedRow_valid {m : Member} {t now : Nat} (hm : m.valid = true) (hn : m.joinedAt ≤ now) :
    (refundedRow m t now).valid = true := by
  simp only [Member.valid, refundedRow, Bool.and_eq_true, decide_eq_true_eq] at hm ⊢
  exact ⟨⟨hm.1.1, hn⟩, hm.2⟩

/-- Pay and record each refund in order. -/
def refundAll (a : AccountId) (d : AssetDefId) : List (Member × Nat) → Prog State Unit
  | [] => pure ()
  | (m, r) :: rest => do
    pay a d r m.account
    let w ← view
    let t ← expect (checkedAdd m.refunded r) .arithmetic
    require (refundedRow m t w.fam.env.nowMs).valid .malformed
    setFam (w.fam.putMember (refundedRow m t w.fam.env.nowMs))
    refundAll a d rest

def Refunded (a : AccountId) (d : AssetDefId) : List (Member × Nat) → W → W → Prop
  | [], w, w' => w' = w
  | (m, r) :: rest, w, w' => ∃ v, Paid a d r m.account w v ∧
      ∃ t, checkedAdd m.refunded r = some t ∧ (refundedRow m t v.fam.env.nowMs).valid = true ∧
      Refunded a d rest { v with fam := v.fam.putMember (refundedRow m t v.fam.env.nowMs) } w'

theorem refundAll_ok (a d) : ∀ (l : List (Member × Nat)) (w w' : W) {u : Unit},
    (refundAll a d l).run w = .ok (u, w') ↔ Refunded a d l w w'
  | [], w, w', _ => by isi_ok [refundAll, Refunded]
  | (m, r) :: rest, w, w', _ => by
    isi_ok [refundAll, Refunded, pay_ok, refundAll_ok a d rest]

theorem refundAll_within (a d) : ∀ l, (refundAll a d l).Within Effects.transfers
  | [] => Prog.Within.pure _
  | (m, r) :: rest => by
    unfold refundAll
    effects [pay_within, refundAll_within a d rest]

/-- Refunds change nothing but member rows: keys, counts and activity stay as they were. -/
structure SameMembers (ms ms' : List Member) : Prop where
  unique : KeysUnique ms'
  count : ∀ k, count ms' k = Hf.count ms k
  active : ∀ k a m, getMember ms k a = some m → m.active = true →
    ∃ m', getMember ms' k a = some m' ∧ m'.active = true
  absent : ∀ k a, getMember ms k a = none → getMember ms' k a = none
  inactive : ∀ k a m, getMember ms k a = some m → m.active = false → getMember ms' k a = some m

theorem SameMembers.refl {ms : List Member} (h : KeysUnique ms) : SameMembers ms ms :=
  ⟨h, fun _ => rfl, fun _ _ m hm ha => ⟨m, hm, ha⟩, fun _ _ h => h, fun _ _ _ h _ => h⟩

theorem SameMembers.trans {a b c : List Member} (h : SameMembers a b) (g : SameMembers b c) :
    SameMembers a c := by
  refine ⟨g.unique, fun k => (g.count k).trans (h.count k), fun k x m hm ha => ?_, fun k x hn =>
    g.absent k x (h.absent k x hn), fun k x m hm ha => g.inactive k x m (h.inactive k x m hm ha) ha⟩
  obtain ⟨m', hm', ha'⟩ := h.active k x m hm ha
  exact g.active k x m' hm' ha'

/-- Replacing an active row by an active row under the same key. -/
theorem SameMembers.put {ms : List Member} (hu : KeysUnique ms) {m m₀ : Member}
    (hg : getMember ms m.pool m.account = some m₀) (h0 : m₀.active = true) (h1 : m.active = true) :
    SameMembers ms (putMember ms m) := by
  refine ⟨put_unique hu _, fun k => count_replace hu k hg (h0.trans h1.symm), fun k a x hx ha => ?_,
    fun k a hn => ?_, fun k a x hx ha => ?_⟩
  · rw [get_put]
    by_cases e : memberKey m = (k, a)
    · exact ⟨m, if_pos e, h1⟩
    · exact ⟨x, (if_neg e).trans hx, ha⟩
  · rw [get_put, if_neg]
    · exact hn
    · intro e
      simp only [memberKey, Prod.mk.injEq] at e
      rw [e.1, e.2, hn] at hg
      cases hg
  · rw [get_put, if_neg]
    · exact hx
    · intro e
      simp only [memberKey, Prod.mk.injEq] at e
      rw [e.1, e.2, hx] at hg
      cases hg
      rw [ha] at h0; cases h0

/-- The frame of a state update that replaces member rows only. -/
structure MembersOnly (s s' : State) : Prop where
  same : SameMembers s.hf.members s'.hf.members
  rest : s' = setHf s { s.hf with members := s'.hf.members }

theorem refunded_frame {a d} : ∀ {l : List (Member × Nat)} {w w' : W}, Refunded a d l w w' →
    KeysUnique w.fam.hf.members →
    (∀ x ∈ l, x.1.active = true ∧ ∃ m₀, getMember w.fam.hf.members x.1.pool x.1.account = some m₀ ∧
      m₀.active = true) → MembersOnly w.fam w'.fam ∧ w'.authz = w.authz
  | [], w, w', h, hu, _ => by
    have e : w' = w := h
    subst e
    exact ⟨⟨SameMembers.refl hu, rfl⟩, rfl⟩
  | (m, r) :: rest, w, w', h, hu, hl => by
    obtain ⟨v, hv, t, _, _, hr⟩ := h
    obtain ⟨hf, hz⟩ := hv.frame
    rw [hf] at hr
    obtain ⟨hact, m₀, hm₀, ha₀⟩ := hl (m, r) List.mem_cons_self
    have hput : SameMembers w.fam.hf.members
        (putMember w.fam.hf.members (refundedRow m t w.fam.env.nowMs)) :=
      SameMembers.put hu (m := refundedRow m t w.fam.env.nowMs) hm₀ ha₀ hact
    obtain ⟨⟨hs, hrest⟩, hauth⟩ := refunded_frame hr hput.unique (by
      intro x hx
      obtain ⟨h1, m₁, hm₁, ha₁⟩ := hl x (List.mem_cons_of_mem _ hx)
      exact ⟨h1, hput.active _ _ _ hm₁ ha₁⟩)
    exact ⟨⟨hput.trans hs, hrest⟩, hauth.trans hz⟩

theorem get_of_mem : ∀ {ms : List Member}, KeysUnique ms → ∀ m ∈ ms,
    getMember ms m.pool m.account = some m
  | [], _, _, h => by cases h
  | x :: ms, hu, m, h => by
    have hu' : KeysUnique ms := (List.nodup_cons.1 hu).2
    rcases List.mem_cons.1 h with rfl | h
    · exact List.find?_cons_of_pos (by simp [memberKey])
    · unfold getMember
      rw [List.find?_cons_of_neg]
      · exact get_of_mem hu' m h
      · intro hk
        have hk : memberKey x = memberKey m := by simpa [memberKey] using hk
        exact (List.nodup_cons.1 hu).1 (List.mem_map.2 ⟨m, h, hk.symm⟩)

theorem ordered_lookup {ms : List Member} (hu : KeysUnique ms) (p : Nat) :
    ∀ m ∈ ordered ms p, m.active = true ∧ m.pool = p ∧
      ∃ m₀, getMember ms m.pool m.account = some m₀ ∧ m₀.active = true := by
  intro m hm
  have := (List.mem_filter.1 ((ordered_perm ms p).mem_iff.1 hm))
  simp only [Bool.and_eq_true, beq_iff_eq] at this
  exact ⟨this.2.2, this.2.1, m, get_of_mem hu m this.1, this.2.2⟩

theorem ordered_length (ms : List Member) (p : Nat) : (ordered ms p).length = count ms p :=
  (ordered_perm ms p).length_eq

/-- What the joiner pays and what the members' rows gain are the same number. -/
theorem refunded_total {a d} : ∀ {l : List (Member × Nat)} {w w' : W}, Refunded a d l w w' →
    ∃ ts : List Nat, ts.length = l.length ∧
      ts.sum = (l.map (fun x => x.1.refunded)).sum + (l.map (·.2)).sum
  | [], _, _, _ => ⟨[], rfl, rfl⟩
  | (m, r) :: rest, _, _, h => by
    obtain ⟨_, _, t, ht, _, hr⟩ := h
    obtain ⟨ts, h1, h2⟩ := refunded_total hr
    have ht := (checkedAdd_eq_some.1 ht).2
    refine ⟨t :: ts, by simp [h1], ?_⟩
    simp only [List.sum_cons, List.map_cons, h2, ht]
    omega

end Iroha.Isi.Soracloud.Hf
