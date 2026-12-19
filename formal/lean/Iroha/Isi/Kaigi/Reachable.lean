import Iroha.Isi.Kaigi.Health

/-! Call histories. In every reachable state a call keeps its identity, host and creation time; its
nullifier and usage logs are append-only, totals never fall, and an ended call never changes. No
instruction of the family touches value. -/

namespace Iroha.Isi.Kaigi

/-- What a call keeps from one state to a later one. -/
structure Grows (r s : Record) : Prop where
  id : s.id = r.id
  host : s.host = r.host
  created : s.createdAt = r.createdAt
  mode : s.isPrivate = r.isPrivate
  commitment : s.hostCommitment = r.hostCommitment
  nullifiers : ∃ xs, s.nullifiers = r.nullifiers ++ xs
  usage : ∃ xs, s.usage = r.usage ++ xs
  duration : r.duration ≤ s.duration
  gas : r.gas ≤ s.gas
  segments : r.segments ≤ s.segments
  final : r.ended = true → s = r

theorem Grows.refl (r : Record) : Grows r r :=
  ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], by simp⟩, ⟨[], by simp⟩, Nat.le_refl _, Nat.le_refl _,
    Nat.le_refl _, fun _ => rfl⟩

theorem Grows.trans {a b c : Record} (h : Grows a b) (k : Grows b c) : Grows a c := by
  obtain ⟨xs, hx⟩ := h.nullifiers
  obtain ⟨ys, hy⟩ := k.nullifiers
  obtain ⟨us, hu⟩ := h.usage
  obtain ⟨vs, hv⟩ := k.usage
  refine ⟨k.id.trans h.id, k.host.trans h.host, k.created.trans h.created, k.mode.trans h.mode,
    k.commitment.trans h.commitment, ⟨xs ++ ys, by rw [hy, hx, List.append_assoc]⟩,
    ⟨us ++ vs, by rw [hv, hu, List.append_assoc]⟩, Nat.le_trans h.duration k.duration,
    Nat.le_trans h.gas k.gas, Nat.le_trans h.segments k.segments, fun he => ?_⟩
  have hb := h.final he
  rw [hb] at k
  rw [← hb]
  have := k.final he
  rw [this, hb]

inductive Step (w v : World State) : Prop
  | create (ctx who a) (h : (create ctx who a).run w = .ok ((), v))
  | join (ctx who a) (h : (join ctx who a).run w = .ok ((), v))
  | leave (ctx who a) (h : (leave ctx who a).run w = .ok ((), v))
  | finish (ctx who a) (h : (endCall ctx who a).run w = .ok ((), v))
  | usage (ctx who a) (h : (recordUsage ctx who a).run w = .ok ((), v))
  | manifest (ctx who id m) (h : (setManifest ctx who id m).run w = .ok ((), v))
  | register (ctx who a) (h : (registerRelay ctx who a).run w = .ok ((), v))
  | unregister (ctx who relay) (h : (unregisterRelay ctx who relay).run w = .ok ((), v))
  | health (ctx who a) (h : (reportHealth ctx who a).run w = .ok ((), v))

/-- An edit that only grows the call it decodes, and whose side effects leave calls alone. -/
theorem edited_grows {ctx : Ctx} {id : CallId} {who : AccountId} {open_ : Bool} {body : Body}
    {w v : World State} {r : Record} {a : Bool} {e : Edit}
    (h : Edited ctx id who open_ body w v r a e) (he : (e.effect w.fam).calls = w.fam.calls)
    (hg : ∀ s, e.record = some s → Grows r s) {i : CallId} {o : Record}
    (ho : w.fam.calls i = some o) : ∃ s, v.fam.calls i = some s ∧ Grows o s := by
  obtain ⟨hc, hid, _⟩ := stored_eq h.record
  rcases h.result with ⟨_, rfl⟩ | ⟨s, hs, _, rfl⟩
  · exact ⟨o, by show (e.effect w.fam).calls i = _; rw [he]; exact ho, .refl o⟩
  · have hgs := hg s hs
    have hsid : s.id = id := hgs.id.trans hid
    by_cases hi : i = id
    · subst hi
      rw [hc] at ho; cases ho
      exact ⟨s, by simp [withRecord, hsid], hgs⟩
    · refine ⟨o, ?_, .refl o⟩
      simp only [withRecord]
      rw [put_other _ _ (by rw [hsid]; exact hi), he]; exact ho

theorem charge_calls (f : State) (a : Artifacts) : (charge f a).calls = f.calls := rfl

theorem step_grows {w v : World State} (h : Step w v) {i : CallId} {o : Record}
    (ho : w.fam.calls i = some o) : ∃ s, v.fam.calls i = some s ∧ Grows o s := by
  cases h with
  | create ctx who a h =>
    have hn := (create_authority h).2.2.2.2
    obtain ⟨_, _, rfl⟩ := create_ok.1 h
    have hi : i ≠ a.id := fun e => by rw [e, hn] at ho; cases ho
    refine ⟨o, ?_, .refl o⟩
    simp only [withRecord]
    rw [put_other _ _ (show i ≠ (createdRecord ctx a).id from hi)]
    simp only [createEffect]
    split
    · exact ho
    · exact ho
  | join ctx who a h =>
    obtain ⟨r, s, e, h⟩ := join_ok.1 h
    cases joinBody_cases h.action with
    | invite ha _ _ he =>
      subst he
      refine edited_grows h rfl (fun s hs => ?_) ho
      simp only [Option.some.injEq] at hs
      subst hs
      exact ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], by simp [offered]⟩, ⟨[], by simp [offered]⟩,
        Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, fun hx => by rw [ha] at hx; cases hx⟩
    | transparent _ _ ha _ _ _ _ he =>
      subst he
      refine edited_grows h rfl (fun s hs => ?_) ho
      simp only [Option.some.injEq] at hs
      subst hs
      exact ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], by simp [joinedPublic]⟩, ⟨[], by simp [joinedPublic]⟩,
        Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, fun hx => by rw [ha] at hx; cases hx⟩
    | hidden o' q c n _ _ ha _ _ _ _ _ _ _ he =>
      subst he
      refine edited_grows h rfl (fun s hs => ?_) ho
      simp only [Option.some.injEq] at hs
      subst hs
      exact ⟨rfl, rfl, rfl, rfl, rfl, ⟨[n], rfl⟩, ⟨[], by simp [joinedPrivate]⟩,
        Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, fun hx => by rw [ha] at hx; cases hx⟩
  | leave ctx who a h =>
    obtain ⟨r, s, e, h⟩ := leave_ok.1 h
    obtain ⟨ha, hl⟩ := leaveBody_cases h.action
    cases hl with
    | cancel _ _ he =>
      subst he
      refine edited_grows h rfl (fun s hs => ?_) ho
      simp only [Option.some.injEq] at hs
      subst hs
      exact ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], by simp [cancelled]⟩, ⟨[], by simp [cancelled]⟩,
        Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, fun hx => by rw [ha] at hx; cases hx⟩
    | revoke live _ _ he =>
      subst he
      refine edited_grows h rfl (fun s hs => ?_) ho
      simp only [Option.some.injEq] at hs
      subst hs
      exact ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], by simp [revoked]⟩, ⟨[], by simp [revoked]⟩,
        Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, fun hx => by rw [ha] at hx; cases hx⟩
    | transparent x _ _ _ _ he =>
      subst he
      refine edited_grows h rfl (fun s hs => ?_) ho
      simp only [Option.some.injEq] at hs
      subst hs
      exact ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], by simp [leftPublic]⟩, ⟨[], by simp [leftPublic]⟩,
        Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, fun hx => by rw [ha] at hx; cases hx⟩
    | hidden o' q c n _ _ _ _ _ he =>
      subst he
      refine edited_grows h rfl (fun s hs => ?_) ho
      simp only [Option.some.injEq] at hs
      subst hs
      exact ⟨rfl, rfl, rfl, rfl, rfl, ⟨[n], rfl⟩, ⟨[], by simp [leftPrivate]⟩,
        Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, fun hx => by rw [ha] at hx; cases hx⟩
  | finish ctx who a h =>
    obtain ⟨r, s, e, h⟩ := endCall_ok.1 h
    obtain ⟨ha, _, rfl⟩ := endBody_cases h.action
    refine edited_grows h (by simp only [endEdit]; split <;> rfl) (fun s hs => ?_) ho
    simp only [endEdit, Option.some.injEq] at hs
    subst hs
    refine ⟨rfl, rfl, rfl, rfl, rfl, ?_, ⟨[], by simp [endedRecord]⟩, Nat.le_refl _, Nat.le_refl _,
      Nat.le_refl _, fun hx => by rw [ha] at hx; cases hx⟩
    simp only [endedRecord]
    split
    · exact ⟨_, rfl⟩
    · exact ⟨[], by simp⟩
  | usage ctx who a h =>
    obtain ⟨_, r, s, e, h⟩ := recordUsage_ok.1 h
    have hact := h.action
    unfold usageBody at hact
    split at hact
    · rename_i hc
      cases hact
      refine edited_grows h (by dsimp only; split <;> rfl) (fun s hs => ?_) ho
      simp only [Option.some.injEq] at hs
      subst hs
      refine ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], by simp [usedRecord]⟩, ?_, Nat.le_add_right _ _,
        Nat.le_add_right _ _, Nat.le_add_right _ _, fun hx => by rw [hc.2.1] at hx; cases hx⟩
      simp only [usedRecord]
      split
      · exact ⟨_, rfl⟩
      · exact ⟨[], by simp⟩
    · cases hact
  | manifest ctx who id m h =>
    obtain ⟨r, s, e, h⟩ := setManifest_ok.1 h
    have hact := h.action
    unfold manifestBody at hact
    split at hact
    · rename_i hc
      cases hact
      refine edited_grows h rfl (fun s hs => ?_) ho
      dsimp only at hs
      split at hs
      · cases hs
      · simp only [Option.some.injEq] at hs
        subst hs
        exact ⟨rfl, rfl, rfl, rfl, rfl, ⟨[], by simp⟩, ⟨[], by simp⟩, Nat.le_refl _, Nat.le_refl _,
          Nat.le_refl _, fun hx => by rw [hc.2.1] at hx; cases hx⟩
    · cases hact
  | register ctx who a h =>
    obtain ⟨_, d, old, f, _, _, _, hr, rfl⟩ := registerRelay_ok.1 h
    refine ⟨o, ?_, .refl o⟩
    unfold registered at hr
    split at hr
    · cases hr
    · split at hr
      · cases hr; exact ho
      · split at hr <;> cases hr
        exact ho
  | unregister ctx who relay h =>
    obtain ⟨_, _, d, _, _, rfl⟩ := unregisterRelay_ok.1 h
    exact ⟨o, ho, .refl o⟩
  | health ctx who a h =>
    obtain ⟨_, _, _, _, _, _, _, hc⟩ := reportHealth_authority h
    exact ⟨o, by rw [hc]; exact ho, .refl o⟩

inductive Reachable (w : World State) : World State → Prop
  | refl : Reachable w w
  | next {v u} : Reachable w v → Step v u → Reachable w u

/-- The history of a call in every reachable state. -/
theorem reachable_grows {w v : World State} (h : Reachable w v) {i : CallId} {o : Record}
    (ho : w.fam.calls i = some o) : ∃ s, v.fam.calls i = some s ∧ Grows o s := by
  induction h with
  | refl => exact ⟨o, ho, .refl o⟩
  | next _ st ih =>
    obtain ⟨s, hs, hg⟩ := ih
    obtain ⟨t, ht, hg'⟩ := step_grows st hs
    exact ⟨t, ht, hg.trans hg'⟩

/-- An ended call is final. -/
theorem ended_final {w v : World State} (h : Reachable w v) {i : CallId} {o : Record}
    (ho : w.fam.calls i = some o) (he : o.ended = true) : v.fam.calls i = some o := by
  obtain ⟨s, hs, hg⟩ := reachable_grows h ho
  rw [hg.final he] at hs; exact hs

/-- A spent nullifier of a call stays spent: no replay in any later state. -/
theorem nullifier_spent {w v : World State} (h : Reachable w v) {i : CallId} {o : Record} {n : Nat}
    (ho : w.fam.calls i = some o) (hn : n ∈ o.nullifiers) :
    ∃ s, v.fam.calls i = some s ∧ n ∈ s.nullifiers := by
  obtain ⟨s, hs, hg⟩ := reachable_grows h ho
  obtain ⟨xs, hx⟩ := hg.nullifiers
  exact ⟨s, hs, by rw [hx]; exact List.mem_append_left _ hn⟩

/-- Kaigi instructions move, issue and destroy nothing and change no permission. -/
theorem step_inert {w v : World State} (h : Step w v) :
    v.ledger.bal = w.ledger.bal ∧ v.ledger.supply = w.ledger.supply ∧ v.authz = w.authz := by
  have key : ∀ p : Prog State Unit, p.Within Effects.tables → p.run w = .ok ((), v) →
      v.ledger.bal = w.ledger.bal ∧ v.ledger.supply = w.ledger.supply ∧ v.authz = w.authz :=
    fun p hp hr => ⟨(hp.ledger_eq rfl rfl rfl rfl hr).1, (hp.ledger_eq rfl rfl rfl rfl hr).2,
      hp.authz_eq rfl hr⟩
  cases h with
  | create ctx who a h => exact key _ (create_within ..) h
  | join ctx who a h => exact key _ (join_within ..) h
  | leave ctx who a h => exact key _ (leave_within ..) h
  | finish ctx who a h => exact key _ (endCall_within ..) h
  | usage ctx who a h => exact key _ (recordUsage_within ..) h
  | manifest ctx who id m h => exact key _ (setManifest_within ..) h
  | register ctx who a h => exact key _ (registerRelay_within ..) h
  | unregister ctx who relay h => exact key _ (unregisterRelay_within ..) h
  | health ctx who a h => exact key _ (reportHealth_within ..) h

end Iroha.Isi.Kaigi
