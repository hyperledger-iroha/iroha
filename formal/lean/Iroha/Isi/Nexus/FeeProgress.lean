import Iroha.Isi.Nexus.FeeSolvency

/-! Program lifecycle over every transition: revisions only increase, a closing program only
closes, a closed program never changes, and the payout account is fixed at creation. -/

namespace Iroha.Isi.Nexus.Fee

structure Program.Coherent (r : Program) : Prop where
  scheduled : ∀ n h, r.scheduled = some (n, h) → r.staged = some n
  ended : r.lifecycle = .closing ∨ r.lifecycle = .closed → r.staged = none ∧ r.scheduled = none
  order : ∀ n m, r.staged = some n → r.active = some m → m < n

structure Lawful (w : W) : Prop where
  programs : ∀ p r, w.fam.programs.get p = some r → r.Coherent
  revisions : ∀ k v, w.fam.revisions.get k = some v → v.number = k.2

/-- Allowed evolution of one program row. -/
structure Forward (r r' : Program) : Prop where
  id : r'.id = r.id
  payout : r'.payout = r.payout
  closed : r.lifecycle = .closed → r' = r
  closing : r.lifecycle = .closing → r'.lifecycle = .closing ∨ r'.lifecycle = .closed
  active : r'.lifecycle ≠ .closed → ∀ m, r.active = some m → ∃ m', r'.active = some m' ∧ m ≤ m'

theorem Forward.refl (r : Program) : Forward r r :=
  ⟨rfl, rfl, fun _ => rfl, Or.inl, fun _ m h => ⟨m, h, Nat.le_refl m⟩⟩

theorem Forward.trans {r s t : Program} (h : Forward r s) (g : Forward s t) : Forward r t where
  id := g.id.trans h.id
  payout := g.payout.trans h.payout
  closed hc := by
    have h1 := h.closed hc
    rw [g.closed (h1 ▸ hc), h1]
  closing hc := by
    rcases h.closing hc with e | e
    · exact g.closing e
    · exact Or.inr (by rw [g.closed e]; exact e)
  active hn m hm := by
    have hs : s.lifecycle ≠ .closed := fun e => hn (by rw [g.closed e]; exact e)
    obtain ⟨m', hm', hle⟩ := h.active hs m hm
    obtain ⟨m'', hm'', hle'⟩ := g.active hn m' hm'
    exact ⟨m'', hm'', Nat.le_trans hle hle'⟩

/-- Writing one program forward keeps every row moving forward. -/
theorem forward_put {t : Table ProgramId Program} {p : ProgramId} {r r' : Program}
    (hp : t.get p = some r) (hf : Forward r r') :
    ∀ q x, t.get q = some x → ∃ y, (t.put p r').get q = some y ∧ Forward x y := by
  intro q x hq
  rw [Table.get_put]
  split
  · rename_i he
    subst he
    rw [hp] at hq; cases hq
    exact ⟨r', rfl, hf⟩
  · exact ⟨x, hq, .refl x⟩

theorem coherent_put {t : Table ProgramId Program} {p : ProgramId} {r : Program}
    (h : ∀ q x, t.get q = some x → x.Coherent) (hr : r.Coherent) :
    ∀ q x, (t.put p r).get q = some x → x.Coherent := by
  intro q x hq
  rw [Table.get_put] at hq
  split at hq
  · cases hq; exact hr
  · exact h q x hq

theorem forward_same (t : Table ProgramId Program) :
    ∀ q x, t.get q = some x → ∃ y, t.get q = some y ∧ Forward x y :=
  fun _ x h => ⟨x, h, .refl x⟩

/-! ## Row lemmas -/

theorem Program.pause_ok {r : Program} (hc : r.Coherent) (hl : r.lifecycle = .active) :
    r.pause.Coherent ∧ Forward r r.pause := by
  refine ⟨⟨?_, ?_, hc.order⟩, ⟨rfl, rfl, ?_, ?_, fun _ m h => ⟨m, h, Nat.le_refl m⟩⟩⟩ <;>
    simp [pause, hl]

theorem Program.beginClose_ok {r : Program} (hl : r.lifecycle = .paused) :
    r.beginClose.Coherent ∧ Forward r r.beginClose := by
  refine ⟨⟨?_, ?_, ?_⟩, ⟨rfl, rfl, ?_, ?_, fun _ m h => ⟨m, h, Nat.le_refl m⟩⟩⟩ <;>
    simp [beginClose, hl]

theorem Program.close_ok {r : Program} (hl : r.lifecycle = .closing) :
    r.close.Coherent ∧ Forward r r.close := by
  refine ⟨⟨?_, ?_, ?_⟩, ⟨rfl, rfl, ?_, ?_, ?_⟩⟩ <;> simp [close, hl]

theorem Program.stage_ok {r : Program} {n : Nat}
    (hl : (r.lifecycle != .closing && r.lifecycle != .closed) = true)
    (hs : (r.staged.isNone && r.scheduled.isNone) = true)
    (ha : r.active.all (fun m => decide (m < n)) = true) :
    ({ r with staged := some n } : Program).Coherent ∧ Forward r { r with staged := some n } := by
  simp only [Bool.and_eq_true, bne_iff_ne, Option.isNone_iff_eq_none] at hl hs
  refine ⟨⟨?_, ?_, ?_⟩, ⟨rfl, rfl, ?_, ?_, fun _ m h => ⟨m, h, Nat.le_refl m⟩⟩⟩
  · simp [hs.2]
  · simp [hl.1, hl.2]
  · intro k m hk hm
    cases hk
    rw [show r.active = some m from hm] at ha
    simpa using ha
  · exact fun h => absurd h hl.2
  · exact Or.inl

/-- A switch of a staged, scheduled or due revision. -/
theorem Program.switch_ok {r : Program} {n : Nat} (hc : r.Coherent) (hs : r.staged = some n)
    (hl : r.lifecycle ≠ .closing ∧ r.lifecycle ≠ .closed) :
    ({ r with active := some n, staged := none, scheduled := none, lifecycle := .active } :
      Program).Coherent ∧
    Forward r { r with active := some n, staged := none, scheduled := none, lifecycle := .active } := by
  refine ⟨⟨?_, ?_, ?_⟩, ⟨rfl, rfl, fun h => absurd h hl.2, fun h => absurd h hl.1, ?_⟩⟩
  · simp
  · simp
  · simp
  · exact fun _ m hm => ⟨n, rfl, Nat.le_of_lt (hc.order n m hs hm)⟩

theorem Program.schedule_ok {r : Program} {n h : Nat} (hc : r.Coherent) (hs : r.staged = some n)
    (hl : r.lifecycle ≠ .closing ∧ r.lifecycle ≠ .closed) :
    ({ r with scheduled := some (n, h) } : Program).Coherent ∧
    Forward r { r with scheduled := some (n, h) } := by
  refine ⟨⟨?_, ?_, hc.order⟩, ⟨rfl, rfl, fun e => absurd e hl.2, fun e => absurd e hl.1,
    fun _ m h => ⟨m, h, Nat.le_refl m⟩⟩⟩
  · intro k j hk; cases hk; exact hs
  · simp [hl.1, hl.2]

theorem Create.coherent {a r} {w w' : W} (h : (Create.exec a r).run w = .ok ((), w')) :
    r.Coherent := by
  obtain ⟨_, _, h1, h2, h3, h4⟩ := Create.fresh h
  refine ⟨?_, ?_, ?_⟩ <;> simp [h1, h2, h3, h4]

/-- The block-start pass moves a program forward. -/
theorem blockStart_ok {s : State} {p : ProgramId}
    (hc : ∀ q x, s.programs.get q = some x → x.Coherent) :
    (∀ q x, (blockStart s p).programs.get q = some x → x.Coherent) ∧
    ∀ q x, s.programs.get q = some x → ∃ y, (blockStart s p).programs.get q = some y ∧ Forward x y := by
  unfold blockStart
  split
  · exact ⟨hc, forward_same _⟩
  rename_i r hr
  split
  · exact ⟨hc, forward_same _⟩
  rename_i n at_ hsch
  have hco := hc p r hr
  have hst := hco.scheduled n at_ hsch
  have hl : r.lifecycle ≠ .closing ∧ r.lifecycle ≠ .closed :=
    ⟨fun e => by simp [(hco.ended (Or.inl e)).1] at hst,
     fun e => by simp [(hco.ended (Or.inr e)).1] at hst⟩
  split
  · split
    · exact ⟨hc, forward_same _⟩
    · split
      · rename_i h _ _
        have := Program.schedule_ok (h := h) hco hst hl
        exact ⟨coherent_put hc this.1, forward_put hr this.2⟩
      · split
        · exact ⟨hc, forward_same _⟩
        · have := Program.switch_ok hco hst hl
          exact ⟨coherent_put hc this.1, forward_put hr this.2⟩
  · exact ⟨hc, forward_same _⟩

end Iroha.Isi.Nexus.Fee
