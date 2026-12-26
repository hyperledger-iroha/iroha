import Iroha.Isi.Soracloud.Reconcile

/-!
# What reconciliation guarantees

Placement records belong to unexpired current revisions. An inactive lease retains its original
hosts without making any slot available. Every advert that can still host replicas is peer-bound.
Both owners retain withdrawals. The governed owner also fences older adverts after expiry or
loss of the peer binding.
-/

namespace Iroha.Isi.Soracloud

/-- A placement belongs to the current revision of an unexpired lease.
Exhausted leases have no eligible hosts or available slots. -/
def PlacementsCurrent (s : State) : Prop :=
  ∀ k r, s.inrou.placements k = some r → ∃ d ∈ s.svc.deployments, k = (d.service, d.version) ∧
    ∃ l, d.lease = some l ∧ s.env.height < l.expires ∧
      (d.leaseActive s.env.height = some false →
        r.eligible = 0 ∧ ∀ p ∈ r.placements, p.available = false)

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
    c.dep = d ∧ d.lease = some c.lease ∧ s.env.height < c.lease.expires ∧
      d.leaseActive s.env.height = some c.serving ∧
      d.active = none ∧ s.svc.revisions d.service d.version = some c.bundle ∧
      c.bundle.runtime = .inrou ∧ c.bundle.plane = .http ∧
      c.prev = (match s.inrou.placements (d.service, d.version) with
        | some r => r.placements | none => []) := by
  unfold State.context at h
  split at h
  · simp at h
  · rename_i l hl
    split at h
    · simp at h
    · rename_i he
      split at h
      · cases h
      · rename_i serving ha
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
              exact ⟨rfl, hl, Nat.lt_of_not_ge he, ha, by simpa using hact, hb, hr.1, hr.2, rfl⟩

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

/-- Inactive contexts can only append an existing placement with availability cleared. -/
theorem fold_inactive {s : State} {c : Ctx} {r : UsageMap} (hc : c.serving = false) :
    ∀ {l : List Nat} {st st' : Slots}, l.foldlM (s.fillSlot c r) st = some st' →
      st'.usage = st.usage ∧ ∀ q ∈ st'.placed, q ∈ st.placed ∨
        ∃ slot p, c.previous slot = some p ∧ q = { p with available := false }
  | [], st, st', h => by
    simp at h
    subst h
    exact ⟨rfl, fun _ hq => .inl hq⟩
  | x :: l, st, st', h => by
    simp only [List.foldlM_cons, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨next, h1, h2⟩ := h
    obtain ⟨hu, hp⟩ := fold_inactive hc h2
    cases hx : c.previous x with
    | none =>
      simp [State.fillSlot, hx, hc] at h1
      subst h1
      exact ⟨hu, hp⟩
    | some p =>
      simp [State.fillSlot, hx, hc] at h1
      subst h1
      refine ⟨hu, ?_⟩
      intro q hq
      rcases hp q hq with hm | hm
      · rcases List.mem_append.1 hm with hold | hnew
        · exact .inl hold
        · exact .inr ⟨x, p, hx, List.mem_singleton.1 hnew⟩
      · exact .inr hm

/-- A non-serving service cannot allocate a new slot or advertise a retained one. -/
theorem placeService_inactive {s : State} {r m c m'} {rec : PlacementRecord}
    (h : s.placeService r m c = some (m', rec)) (hc : c.serving = false) :
    m' = m ∧ rec.eligible = 0 ∧ ∀ q ∈ rec.placements,
      ∃ slot p, c.previous slot = some p ∧ q = { p with available := false } := by
  unfold State.placeService at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq,
    Prod.mk.injEq] at h
  obtain ⟨n, hn, st, hst, hm, rfl⟩ := h
  obtain ⟨hu, hp⟩ := fold_inactive hc hst
  refine ⟨hm.symm.trans hu, ?_, ?_⟩
  · simpa [hc] using hn.symm
  · exact fun q hq => (hp q hq).resolve_left (by simp)

/-- Each retained slot consumes one host reservation regardless of availability. -/
theorem reserveOne_count {m m' : UsageMap} {a : AccountId} {b : Bundle}
    (h : reserveOne m a b = some m') (v : AccountId) :
    (m' v).replicas = (m v).replicas + if a = v then 1 else 0 := by
  obtain ⟨u, hu, rfl⟩ := Option.map_eq_some_iff.1 h
  by_cases hv : a = v
  · subst v
    simp only [↓reduceIte]
    unfold Usage.add at hu
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at hu
    obtain ⟨n, hn, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := hu
    exact (addMax_eq_some.1 hn).2
  · simp [hv, Ne.symm hv]

theorem reserveList_count {b : Bundle} (v : AccountId) :
    ∀ {ps : List Placement} {m m' : UsageMap},
      ps.foldlM (fun u p => reserveOne u p.validator b) m = some m' →
      (m' v).replicas = (m v).replicas + (ps.filter (·.validator == v)).length
  | [], m, m', h => by simp at h; subst h; simp
  | p :: ps, m, m', h => by
    simp only [List.foldlM_cons, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨u, hu, hf⟩ := h
    rw [reserveList_count v hf, reserveOne_count hu]
    by_cases hv : p.validator = v <;> simp [hv, Nat.add_assoc, Nat.add_comm]

/-- The initial reservation map counts all retained slots, including those
held by non-serving services, before the first new host can be selected. -/
theorem reserveAll_count (v : AccountId) :
    ∀ {cs : List Ctx} {m m' : UsageMap}, reserveAll cs m = some m' →
      (m' v).replicas = (m v).replicas +
        ((cs.flatMap Ctx.retained).filter (·.validator == v)).length
  | [], m, m', h => by simp [reserveAll] at h; subst h; simp
  | c :: cs, m, m', h => by
    simp only [reserveAll, List.foldlM_cons, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨u, hu, hf⟩ := h
    rw [reserveAll_count v (cs := cs) (m := u) hf, reserveList_count v hu]
    simp [List.filter_append, Nat.add_assoc]

/-- A malformed host binding refuses the whole sweep, even when there are no deployments. -/
theorem reconcile_invalid {s : State} (h : s.env.inrouWatermarks = none) :
    s.reconcile = none := by
  simp [State.reconcile, h]

/-- The pieces of a successful reconciliation. -/
theorem reconcile_spec {s s' : State} (h : s.reconcile = some s') :
    ∃ cs reserved rs, s.contexts = some cs ∧ reserveAll cs (fun _ => {}) = some reserved ∧
      s.placeAll reserved cs reserved = some rs ∧ rs.all (·.valid) = true ∧
      s' = { s with inrou := { hosts := s.sweptHosts, placements := lookupRecord rs
                               runtime := keepRuntime rs s.inrou.runtime } } := by
  unfold State.reconcile at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, _, cs, hc, reserved, hr, rs, hp, h⟩ := h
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

/-- Afterwards every record belongs to the current Inrou revision. -/
theorem reconcile_current {s s' : State} (h : s.reconcile = some s') : PlacementsCurrent s' := by
  obtain ⟨cs, reserved, rs, hc, _, hp, _, rfl⟩ := reconcile_spec h
  intro k r hk
  have hk' : lookupRecord rs k = some r := hk
  have hmem := List.mem_of_find?_eq_some hk'
  have hkey := List.find?_some hk'
  obtain ⟨c, hcm, m₀, m₁, hs⟩ := placeAll_mem hp r hmem
  obtain ⟨d, hd, hctx⟩ := contexts_spec hc c hcm
  obtain ⟨e1, e2, _⟩ := placeService_key hs
  obtain ⟨rfl, hl, he, ha, _⟩ := context_spec hctx
  refine ⟨c.dep, hd, ?_, c.lease, hl, he, ?_⟩
  · simp only [beq_iff_eq] at hkey
    rw [← hkey, e1, e2]
  · intro hinactive
    obtain ⟨_, hz, ho⟩ := placeService_inactive hs (Option.some.inj (ha.symm.trans hinactive))
    refine ⟨hz, ?_⟩
    intro q hq
    obtain ⟨_, _, _, rfl⟩ := ho q hq
    rfl

/-- Every advert that can still host replicas was stored before and is bound to an active validator
record. -/
theorem reconcile_hosts {s s' : State} (h : s.reconcile = some s') :
    ∀ x ∈ s'.inrou.hosts, x.canHost s.env.nowMs = true →
      x ∈ s.inrou.hosts ∧ s.env.peerBound x.validator x.peer = true := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := reconcile_spec h
  intro x hx hc
  obtain ⟨y, hy, hxy⟩ := List.mem_map.1 (show x ∈ s.sweptHosts from hx)
  by_cases hb : s.env.peerBound y.validator y.peer = true
  · rw [if_pos hb] at hxy
    subst hxy
    exact ⟨(List.mem_filter.1 hy).1, hb⟩
  · rw [if_neg hb] at hxy
    subst hxy
    rw [Host.withdraw_ended] at hc
    cases hc

/-- Either sweep preserves every live, peer-bound host unchanged. -/
theorem reconcile_keeps_live {s s' : State} (h : s.reconcile = some s') :
    ∀ x ∈ s.inrou.hosts, x.canHost s.env.nowMs = true →
      s.env.peerBound x.validator x.peer = true → x ∈ s'.inrou.hosts := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := reconcile_spec h
  intro x hx hc hb
  show x ∈ s.sweptHosts
  exact List.mem_map.2 ⟨x, List.mem_filter.2 ⟨hx, Env.keepAdvert_live hc hb⟩, if_pos hb⟩

/-- The baseline only deletes rows. Every survivor was already withdrawn or is still eligible. -/
theorem reconcile_baseline {s s' : State} (h : s.reconcile = some s')
    (base : s.env.inrouWatermarks = some false) :
    ∀ x ∈ s'.inrou.hosts, x ∈ s.inrou.hosts ∧ (x.withdrawn = true ∨
      (x.canHost s.env.nowMs = true ∧ s.env.peerBound x.validator x.peer = true)) := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := reconcile_spec h
  intro x hx
  obtain ⟨y, hy, hxy⟩ := List.mem_map.1 (show x ∈ s.sweptHosts from hx)
  obtain ⟨hmem, hk⟩ := List.mem_filter.1 hy
  by_cases hw : y.withdrawn = true
  · have he : y.heartbeatExpires = y.advertisedAt := by simpa [Host.withdrawn] using hw
    have hw' : y.withdraw = y :=
      congrArg (fun t => { y with heartbeatExpires := t }) he.symm
    simp only [hw', ite_self] at hxy
    subst x
    exact ⟨hmem, Or.inl hw⟩
  · have live : y.canHost s.env.nowMs = true ∧ s.env.peerBound y.validator y.peer = true := by
      simpa [Env.keepAdvert, base, hw] using hk
    rw [if_pos live.2] at hxy
    subst x
    exact ⟨hmem, Or.inr live⟩

/-- A withdrawal always fences delayed adverts until lapse. Other rows have the same
guarantee only under the governed watermark owner. -/
theorem reconcile_watermark {s s' : State} (h : s.reconcile = some s') :
    ∀ x ∈ s.inrou.hosts, (s.env.inrouWatermarks = some true ∨ x.withdrawn = true) →
      x.lapsed s.env.nowMs = false →
      ∃ y ∈ s'.inrou.hosts, y.validator = x.validator ∧ y.advertisedAt = x.advertisedAt := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := reconcile_spec h
  intro x hx hr hl
  have hk : s.env.keepAdvert x = true := by
    unfold Env.keepAdvert
    rw [if_pos hr]
    simp [hl]
  refine ⟨if s.env.peerBound x.validator x.peer = true then x else x.withdraw,
    List.mem_map.2 ⟨x, List.mem_filter.2 ⟨hx, hk⟩, rfl⟩, ?_⟩
  split <;> exact ⟨rfl, rfl⟩

/-! ## A retained slot keeps its host -/

theorem fillSlot_mono {s : State} {c r st slot st'} (h : s.fillSlot c r st slot = some st') :
    ∀ p ∈ st.placed, p ∈ st'.placed := by
  intro p hp
  unfold State.fillSlot at h
  split at h
  · simp only [Option.some.injEq] at h; subst h; exact List.mem_append_left _ hp
  · split at h
    · unfold State.selectSlot at h
      simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
      obtain ⟨o, _, h⟩ := h
      split at h
      · simp only [Option.pure_def, Option.some.injEq] at h; subst h; exact hp
      · simp only [Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at h
        obtain ⟨_, _, _, _, rfl⟩ := h
        exact List.mem_append_left _ hp
    · cases h; exact hp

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
        { p with available := c.serving && s.exactEligible c.bundle p (r p.validator) } ∈ st'.placed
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
    { p with available := c.serving && s.exactEligible c.bundle p (r p.validator) } ∈ rec.placements := by
  unfold State.placeService at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq,
    Prod.mk.injEq] at h
  obtain ⟨_, _, st, hst, _, rfl⟩ := h
  exact fold_retains hst slot (List.mem_range'_1.2 ⟨h1, by omega⟩) hp

end Iroha.Isi.Soracloud
