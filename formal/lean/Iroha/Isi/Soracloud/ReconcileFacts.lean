import Iroha.Isi.Soracloud.Reconcile

/-!
# What reconciliation guarantees

Placement records exist only for actively leased current revisions, a retained slot keeps its exact
host, hosts that stay are live and peer-bound, and no other table changes.
-/

namespace Iroha.Isi.Soracloud

/-- Every placement record is keyed by the active revision of a deployed service. -/
def PlacementsCurrent (s : State) : Prop :=
  ∀ k r, s.inrou.placements k = some r → ∃ d ∈ s.svc.deployments, k = (d.service, d.version)

theorem mem_of_mapM {α β : Type} {f : α → Option β} {l : List α} {l' : List β}
    (h : l.mapM f = some l') : ∀ b ∈ l', ∃ a ∈ l, f a = some b := by
  induction l generalizing l' with
  | nil => simp at h; subst h; simp
  | cons a l ih =>
    simp only [List.mapM_cons, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def,
      Option.some.injEq] at h
    obtain ⟨b, hb, bs, hbs, rfl⟩ := h
    intro x hx
    rcases List.mem_cons.1 hx with rfl | hx
    · exact ⟨a, List.mem_cons_self, hb⟩
    · obtain ⟨a', ha', h'⟩ := ih hbs x hx
      exact ⟨a', List.mem_cons_of_mem _ ha', h'⟩

theorem context_spec {s : State} {d : Deployment} {c : Ctx} (h : s.context d = some (some c)) :
    c.dep = d ∧ d.lease = some c.lease ∧ d.leaseActive s.env.height = some true ∧
      d.active = none ∧ s.svc.revisions d.service d.version = some c.bundle ∧
      c.bundle.runtime = .inrou ∧ c.bundle.plane = .http ∧
      c.prev = (match s.inrou.placements (d.service, d.version) with
        | some r => r.placements | none => []) := by
  unfold State.context at h
  split at h
  · cases h
  · simp at h
  · rename_i ha
    split at h
    · cases h
    · rename_i l hl
      split at h
      · cases h
      · rename_i hact
        split at h
        · cases h
        · rename_i b hb
          split at h
          · simp at h
          · rename_i hr
            simp only [Option.some.injEq] at h
            subst h
            simp only [not_or, Decidable.not_not] at hr
            exact ⟨rfl, hl, ha, by simpa using hact, hb, hr.1, hr.2, rfl⟩

theorem contexts_spec {s : State} {cs : List Ctx} (h : s.contexts = some cs) :
    ∀ c ∈ cs, ∃ d ∈ s.svc.deployments, s.context d = some (some c) := by
  unfold State.contexts at h
  rw [Option.map_eq_some_iff] at h
  obtain ⟨os, hm, rfl⟩ := h
  intro c hc
  obtain ⟨o, ho, hoc⟩ := List.mem_filterMap.1 hc
  obtain ⟨d, hd, hf⟩ := mem_of_mapM hm o ho
  refine ⟨d, (List.mem_mergeSort.1 hd), ?_⟩
  rw [hf]; exact congrArg some hoc

theorem placeService_key {s : State} {r m c m'} {rec : PlacementRecord}
    (h : s.placeService r m c = some (m', rec)) :
    rec.service = c.dep.service ∧ rec.version = c.dep.version ∧ rec.desired = c.bundle.replicas := by
  unfold State.placeService at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq,
    Prod.mk.injEq] at h
  obtain ⟨_, _, _, _, _, rfl⟩ := h
  exact ⟨rfl, rfl, rfl⟩

theorem placeAll_mem {s : State} {r : UsageMap} : ∀ {cs : List Ctx} {m : UsageMap}
    {rs : List PlacementRecord}, s.placeAll r cs m = some rs →
    ∀ rec ∈ rs, ∃ c ∈ cs, ∃ m₀ m₁, s.placeService r m₀ c = some (m₁, rec)
  | [], m, rs, h => by simp [State.placeAll] at h; subst h; simp
  | c :: cs, m, rs, h => by
    unfold State.placeAll at h
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at h
    obtain ⟨⟨m', rec₀⟩, h₀, rest, h₁, rfl⟩ := h
    intro rec hrec
    rcases List.mem_cons.1 hrec with rfl | hrec
    · exact ⟨c, List.mem_cons_self, m, m', h₀⟩
    · obtain ⟨c', hc', hx⟩ := placeAll_mem h₁ rec hrec
      exact ⟨c', List.mem_cons_of_mem _ hc', hx⟩

/-- The pieces of a successful reconciliation. -/
theorem reconcile_spec {s s' : State} (h : s.reconcile = some s') :
    ∃ cs reserved rs, s.contexts = some cs ∧ reserveAll cs (fun _ => {}) = some reserved ∧
      s.placeAll reserved cs reserved = some rs ∧ rs.all (·.valid) = true ∧
      s' = { s with inrou := { hosts := s.liveHosts, placements := lookupRecord rs
                               runtime := keepRuntime rs s.inrou.runtime } } := by
  unfold State.reconcile at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨cs, hc, reserved, hr, rs, hp, h⟩ := h
  split at h
  · rename_i hv
    exact ⟨cs, reserved, rs, hc, hr, hp, hv, (Option.some.inj h).symm⟩
  · cases h

/-- No table outside the Inrou tables changes. -/
theorem reconcile_frame {s s' : State} (h : s.reconcile = some s') :
    s'.env = s.env ∧ s'.seq = s.seq ∧ s'.svc = s.svc ∧ s'.hf = s.hf ∧ s'.agents = s.agents ∧
      s'.models = s.models := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := reconcile_spec h
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

/-- Afterwards every record belongs to the current, actively leased Inrou revision. -/
theorem reconcile_current {s s' : State} (h : s.reconcile = some s') : PlacementsCurrent s' := by
  obtain ⟨cs, reserved, rs, hc, _, hp, _, rfl⟩ := reconcile_spec h
  intro k r hk
  have hk' : lookupRecord rs k = some r := hk
  have hmem := List.mem_of_find?_eq_some hk'
  have hkey := List.find?_some hk'
  obtain ⟨c, hcm, m₀, m₁, hs⟩ := placeAll_mem hp r hmem
  obtain ⟨d, hd, hctx⟩ := contexts_spec hc c hcm
  obtain ⟨e1, e2, _⟩ := placeService_key hs
  obtain ⟨rfl, _⟩ := context_spec hctx
  refine ⟨c.dep, hd, ?_⟩
  simp only [beq_iff_eq] at hkey
  rw [← hkey, e1, e2]

/-- Every surviving host advert is live and bound to an active validator record. -/
theorem reconcile_hosts {s s' : State} (h : s.reconcile = some s') :
    ∀ x ∈ s'.inrou.hosts, x ∈ s.inrou.hosts ∧ x.canHost s.env.nowMs = true ∧
      s.env.peerBound x.validator x.peer = true := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := reconcile_spec h
  intro x hx
  have := List.mem_filter.1 (show x ∈ s.liveHosts from hx)
  simp only [Bool.and_eq_true] at this
  exact ⟨this.1, this.2.1, this.2.2⟩

/-! ## A retained slot keeps its host -/

theorem fillSlot_mono {s : State} {c r st slot st'} (h : s.fillSlot c r st slot = some st') :
    ∀ p ∈ st.placed, p ∈ st'.placed := by
  intro p hp
  unfold State.fillSlot at h
  split at h
  · simp only [Option.some.injEq] at h; subst h; exact List.mem_append_left _ hp
  · unfold State.selectSlot at h
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨o, _, h⟩ := h
    split at h
    · simp only [Option.pure_def, Option.some.injEq] at h; subst h; exact hp
    · simp only [Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at h
      obtain ⟨_, _, _, _, rfl⟩ := h
      exact List.mem_append_left _ hp

theorem fold_mono {s : State} {c : Ctx} {r : UsageMap} : ∀ {l : List Nat} {st st' : Slots},
    l.foldlM (s.fillSlot c r) st = some st' → ∀ p ∈ st.placed, p ∈ st'.placed
  | [], st, st', h => by simp at h; subst h; exact fun _ hp => hp
  | x :: l, st, st', h => by
    simp only [List.foldlM_cons, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨m, h1, h2⟩ := h
    exact fun p hp => fold_mono h2 p (fillSlot_mono h1 p hp)

theorem fold_retains {s : State} {c : Ctx} {r : UsageMap} {p : Placement} :
    ∀ {l : List Nat} {st st' : Slots}, l.foldlM (s.fillSlot c r) st = some st' →
      ∀ slot ∈ l, c.previous slot = some p →
        { p with available := s.exactEligible c.bundle p (r p.validator) } ∈ st'.placed
  | [], _, _, _, slot, hs, _ => by simp at hs
  | x :: l, st, st', h, slot, hs, hp => by
    simp only [List.foldlM_cons, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨m, h1, h2⟩ := h
    rcases List.mem_cons.1 hs with rfl | hs
    · refine fold_mono h2 _ ?_
      unfold State.fillSlot at h1
      rw [hp] at h1
      simp only [Option.some.injEq] at h1
      subst h1
      exact List.mem_append_right _ (List.mem_singleton.2 rfl)
    · exact fold_retains h2 slot hs hp

/-- The placement of a retained slot: same validator, peer, incarnation, ISA and lease. -/
theorem placeService_retains {s : State} {r m c m'} {rec : PlacementRecord}
    (h : s.placeService r m c = some (m', rec)) {slot : Nat} (h1 : 1 ≤ slot)
    (h2 : slot ≤ c.bundle.replicas) {p : Placement} (hp : c.previous slot = some p) :
    { p with available := s.exactEligible c.bundle p (r p.validator) } ∈ rec.placements := by
  unfold State.placeService at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq,
    Prod.mk.injEq] at h
  obtain ⟨_, _, st, hst, _, rfl⟩ := h
  exact fold_retains hst slot (List.mem_range'_1.2 ⟨h1, by omega⟩) hp

end Iroha.Isi.Soracloud
