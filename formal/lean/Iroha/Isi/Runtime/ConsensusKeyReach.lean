import Iroha.Isi.Runtime.CommitteePeer

/-! Invariants over every reachable state of the consensus-key tables: the three lifecycle
instructions, committee registration, peer removal, and block boundaries that advance the height
and may change the Sumeragi key parameters and the validator records. -/

namespace Iroha.Isi.Runtime.ConsensusKeys

/-- What a block boundary or another family may change. -/
def environment (s : State) (h lead ov cap : Nat) (al : List Algorithm) (vs : List Validator) : State :=
  { s with height := h, noHistory := false, lead := lead, overlap := ov, batchCap := cap,
           allowed := al, validators := vs }

inductive Step (c : Crypto) : World State → World State → Prop
  | register {w w' a id r} : (register c a id r).run w = .ok ((), w') → Step c w w'
  | rotate {w w' a id r} : (rotate c a id r).run w = .ok ((), w') → Step c w w'
  | disable {w w' a id} : (disable a id).run w = .ok ((), w') → Step c w w'
  | committee {w w' a r} : (registerCommittee c a r).run w = .ok ((), w') → Step c w w'
  | evict {w : World State} {p} : p ∈ w.fam.peers → Step c w { w with fam := evict w.fam p }
  | block {w : World State} {h lead ov cap al vs} : w.fam.height ≤ h →
      Step c w { w with fam := environment w.fam h lead ov cap al vs }

/-- Every record is stored under its own identifier, indexed under its key, carries the required
proof of possession, and has an expiry once it is retiring or disabled. -/
structure Sound (c : Crypto) (s : State) : Prop where
  own : ∀ i k, s.keys i = some k → k.id = i
  indexed : ∀ i k, s.keys i = some k → i ∈ ids s k.pub
  possessed : ∀ i k, s.keys i = some k → popOk c k = true
  ended : ∀ i k, s.keys i = some k → k.status = .retiring ∨ k.status = .disabled → k.expiry ≠ none

theorem sound_upsert {c : Crypto} {s : State} {k : Key} (sd : Sound c s) (hp : popOk c k = true)
    (hs : k.status = .pending ∨ k.status = .active)
    (same : ∀ old, s.keys k.id = some old → old.pub = k.pub) : Sound c (upsert s k) := by
  have look : ∀ i k', (upsert s k).keys i = some k' → (i = k.id ∧ k' = k) ∨ (i ≠ k.id ∧ s.keys i = some k') := by
    intro i k' h
    by_cases e : i = k.id
    · subst e; rw [upsert_keys_self] at h; cases h; exact Or.inl ⟨rfl, rfl⟩
    · rw [upsert_keys_ne e] at h; exact Or.inr ⟨e, h⟩
  constructor
  · intro i k' h
    rcases look i k' h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · rfl
    · exact sd.own _ _ h
  · intro i k' h
    rcases look i k' h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · exact mem_ids_upsert_self _ _
    · exact mem_ids_upsert (sd.indexed _ _ h)
  · intro i k' h
    rcases look i k' h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · exact hp
    · exact sd.possessed _ _ h
  · intro i k' h st
    rcases look i k' h with ⟨rfl, rfl⟩ | ⟨_, h⟩
    · rcases hs with q | q <;> rcases st with t | t <;> rw [q] at t <;> cases t
    · exact sd.ended _ _ h st

theorem scheduled_status (s : State) (k : Key) :
    (scheduled s k).status = .pending ∨ (scheduled s k).status = .active := by
  unfold scheduled; split <;> simp

theorem sound_replace {c : Crypto} {s : State} {p : KeyId} {old new : Key} (sd : Sound c s)
    (h : s.keys p = some old) (hid : new.id = old.id) (hpub : new.pub = old.pub)
    (hpop : new.pop = old.pop) (he : new.expiry ≠ none) :
    Sound c { s with keys := put s.keys p (some new) } := by
  have look : ∀ i k', put s.keys p (some new) i = some k' → (i = p ∧ k' = new) ∨ (i ≠ p ∧ s.keys i = some k') := by
    intro i k' q
    by_cases e : i = p
    · subst e; rw [put_self] at q; cases q; exact Or.inl ⟨rfl, rfl⟩
    · rw [put_ne e] at q; exact Or.inr ⟨e, q⟩
  constructor
  · intro i k' q
    rcases look i k' q with ⟨rfl, rfl⟩ | ⟨_, q⟩
    · rw [hid]; exact sd.own _ _ h
    · exact sd.own _ _ q
  · intro i k' q
    rcases look i k' q with ⟨rfl, rfl⟩ | ⟨_, q⟩
    · rw [hpub]; exact sd.indexed _ _ h
    · exact sd.indexed _ _ q
  · intro i k' q
    rcases look i k' q with ⟨rfl, rfl⟩ | ⟨_, q⟩
    · have := sd.possessed _ _ h
      simpa [popOk, hpub, hpop] using this
    · exact sd.possessed _ _ q
  · intro i k' q st
    rcases look i k' q with ⟨rfl, rfl⟩ | ⟨_, q⟩
    · exact he
    · exact sd.ended _ _ q st

theorem sound_rotate {c : Crypto} {s : State} {p : KeyId} {prev r : Key} (sd : Sound c s)
    (hp : s.keys p = some prev) (hf : s.keys r.id = none) (pop : popOk c r = true) :
    Sound c (upsert { s with keys := put s.keys p (some (retired s r prev)) } (scheduled s r)) := by
  have hn : r.id ≠ p := by intro e; rw [e, hp] at hf; cases hf
  refine sound_upsert (sound_replace sd hp rfl rfl rfl (by simp [retired])) pop (scheduled_status _ _) ?_
  intro old ho
  have ho' : put s.keys p (some (retired s r prev)) r.id = some old := ho
  rw [put_ne hn, hf] at ho'; cases ho'

theorem sound_disable {c : Crypto} {s : State} {id : KeyId} {k : Key} (sd : Sound c s)
    (h : s.keys id = some k) : Sound c (disableAfter s id) := by
  have hi : id ∈ ids s k.pub := sd.indexed _ _ h
  have e : disableAfter s id = { s with keys := put s.keys id (some (disabledRow s k)) } := by
    simp [disableAfter, h, hi]
  rw [e]
  exact sound_replace sd h rfl rfl rfl (by simp [disabledRow])

theorem sound_evict {c : Crypto} {s : State} (p : Nat) (sd : Sound c s) : Sound c (evict s p) := by
  have look : ∀ i k', (evict s p).keys i = some k' →
      ∃ k, s.keys i = some k ∧ (k' = k ∨ k' = disabledRow s k) := by
    intro i k' h
    simp only [evict] at h
    split at h
    · simp only [Option.map_eq_some_iff] at h
      obtain ⟨k, hk, e⟩ := h
      refine ⟨k, hk, ?_⟩
      split at e
      · exact Or.inl e.symm
      · exact Or.inr e.symm
    · exact ⟨k', h, Or.inl rfl⟩
  constructor
  · intro i k' h
    obtain ⟨k, hk, e⟩ := look i k' h
    have := sd.own i k hk
    rcases e with e | e <;> (rw [e]; exact this)
  · intro i k' h
    obtain ⟨k, hk, e⟩ := look i k' h
    have := sd.indexed i k hk
    rcases e with e | e <;> (rw [e]; exact this)
  · intro i k' h
    obtain ⟨k, hk, e⟩ := look i k' h
    have := sd.possessed i k hk
    rcases e with e | e <;> (rw [e]; exact this)
  · intro i k' h st
    obtain ⟨k, hk, rfl | rfl⟩ := look i k' h
    · exact sd.ended _ _ hk st
    · simp [disabledRow]

theorem step_sound {c : Crypto} {w w' : World State} (sd : Sound c w.fam) (st : Step c w w') :
    Sound c w'.fam := by
  cases st with
  | register h =>
    obtain ⟨ok, rfl⟩ := (register_ok ..).1 h
    refine sound_upsert sd (validity_window ok.2.2.2).2.2.2 (scheduled_status _ _) ?_
    intro old ho
    have : w.fam.keys _ = some old := ho
    simp only [scheduled, ok.2.1, ok.2.2.1] at this; cases this
  | rotate h =>
    obtain ⟨p, prev, ok, rfl⟩ := (rotate_ok ..).1 h
    exact sound_rotate sd ok.found (by rw [ok.named]; exact ok.fresh) (validity_window ok.valid).2.2.2
  | disable h =>
    obtain ⟨_, ⟨k, hk, _⟩, rfl⟩ := (disable_ok ..).1 h
    exact sound_disable sd hk
  | @committee w' a r h =>
    obtain ⟨ok, rfl⟩ := (registerCommittee_ok ..).1 h
    by_cases hp : r.peer ∈ w.fam.peers
    · simpa [committeeAfter, hp] using sd
    · have f := ok.fresh hp
      have := sound_upsert (s := w.fam) (k := committeeKey c w.fam r) sd
        (validity_window f.2.2).2.2.2 (scheduled_status _ _) f.2.1
      simp only [committeeAfter, if_neg hp]
      exact ⟨this.own, this.indexed, this.possessed, this.ended⟩
  | evict => exact sound_evict _ sd
  | block => exact ⟨sd.own, sd.indexed, sd.possessed, sd.ended⟩

/-- The invariant holds in every reachable state. -/
theorem reach_sound {c : Crypto} {w w' : World State} (h : Reach (Step c) w w')
    (sd : Sound c w.fam) : Sound c w'.fam := h.invariant (P := fun w => Sound c w.fam) step_sound sd

theorem register_sound {c a id r} {w w' : World State} (sd : Sound c w.fam)
    (h : (register c a id r).run w = .ok ((), w')) : Sound c w'.fam := step_sound sd (.register h)
theorem rotate_sound {c a id r} {w w' : World State} (sd : Sound c w.fam)
    (h : (rotate c a id r).run w = .ok ((), w')) : Sound c w'.fam := step_sound sd (.rotate h)
theorem disable_sound {c : Crypto} {a id} {w w' : World State} (sd : Sound c w.fam)
    (h : (disable a id).run w = .ok ((), w')) : Sound c w'.fam := step_sound sd (.disable h)
theorem registerCommittee_sound {c a r} {w w' : World State} (sd : Sound c w.fam)
    (h : (registerCommittee c a r).run w = .ok ((), w')) : Sound c w'.fam := step_sound sd (.committee h)

end Iroha.Isi.Runtime.ConsensusKeys
