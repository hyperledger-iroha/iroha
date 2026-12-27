import Iroha.Isi.Runtime.Containment

/-! Authority, lease bounds, one-shot identities, strengthening, and one active containment per
incident over every history of the containment table. -/

namespace Iroha.Isi.Runtime.Containment

theorem endorsed_spec {c q panel t now es} (h : endorsed c q panel t now es = true) :
    t ≤ (endorsers c panel (c.id q) now es).length ∧
      ∀ m ∈ endorsers c panel (c.id q) now es, m ∈ panel ∧ ∃ e ∈ es, e.member = m ∧
        e.containment = c.id q ∧ c.verify e = true ∧ e.at_ ≤ now ∧ now - e.at_ ≤ c.lifetime := by
  simp only [endorsed, Bool.and_eq_true, decide_eq_true_eq] at h
  refine ⟨h.2, fun m hm => ?_⟩
  simp only [endorsers, List.mem_eraseDups, List.mem_map, List.mem_filter, Bool.and_eq_true,
    beq_iff_eq, decide_eq_true_eq, List.contains_iff_mem] at hm
  obtain ⟨e, ⟨he, ⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩, rfl⟩ := hm
  exact ⟨h4, e, he, rfl, h1, h5, h2, h3⟩

/-- Authority: a threshold of distinct members of one committed panel freshly endorsed exactly this
containment, the panel's term is running, and the lease is inside the panel's bounds. -/
theorem contain_authority {c index who q es} {w w' : World State}
    (h : (contain c index who q es).run w = .ok ((), w')) :
    ∃ p, w.fam.panel = some p ∧ w.fam.nowMs < p.termUntil ∧ q.leaseUntil ≤ satAdd w.fam.nowMs p.maxLease ∧
      ∃ members, (members = p.primary ∨ members = p.backup) ∧
        p.threshold ≤ (endorsers c members (c.id q) w.fam.nowMs es).length ∧
        ∀ m ∈ endorsers c members (c.id q) w.fam.nowMs es, m ∈ members ∧ ∃ e ∈ es, e.member = m ∧
          e.containment = c.id q ∧ c.verify e = true ∧ e.at_ ≤ w.fam.nowMs ∧ w.fam.nowMs - e.at_ ≤ c.lifetime := by
  obtain ⟨⟨p, ok⟩, _⟩ := (contain_ok ..).1 h
  refine ⟨p, ok.panel, ok.term, ok.lease.2, ?_⟩
  rcases ok.endorsed with e | e
  · exact ⟨_, Or.inl rfl, endorsed_spec e⟩
  · exact ⟨_, Or.inr rfl, endorsed_spec e⟩

/-- The same containment is never recorded twice. -/
theorem contain_once {c index who q es} {w w' : World State}
    (h : (contain c index who q es).run w = .ok ((), w')) : w.fam.records (c.id q) = none ∧
      ∃ r, w'.fam.records (c.id q) = some r ∧ r.request = q ∧ r.status = .active := by
  obtain ⟨⟨p, ok⟩, m⟩ := (contain_ok ..).1 h
  refine ⟨ok.new, ?_⟩
  cases hr : renewing w.fam index q.incident with
  | none =>
    rw [hr] at m; obtain ⟨_, rfl⟩ := m
    exact ⟨_, put_self _ _ _, rfl, rfl⟩
  | some x =>
    rw [hr] at m; obtain ⟨_, rfl⟩ := m
    exact ⟨_, put_self _ _ _, rfl, rfl⟩

/-- Every committed verifier hook remains selected, including a replacement already
authorized for the next block. No instruction needs to bind to these definitions. -/
def VerifiersSelected (s : State) : Prop :=
  ∀ d ∈ s.sccpVerifiers, d ∈ s.active ∧ s.restrictions d = none

theorem verifiersAvailable_spec (s : State) :
    verifiersAvailable s s.restrictions = true ↔ VerifiersSelected s := by
  simp only [verifiersAvailable, VerifiersSelected, List.all_eq_true, Bool.and_eq_true,
    List.contains_iff_mem, Option.isNone_iff_eq_none]

theorem contain_verifiers {c index who q es} {w w' : World State}
    (h : (contain c index who q es).run w = .ok ((), w'))
    (ready : renewing w.fam index q.incident = none ∨ VerifiersSelected w.fam) :
    w'.fam.sccpVerifiers = w.fam.sccpVerifiers ∧ VerifiersSelected w'.fam := by
  obtain ⟨_, m⟩ := (contain_ok ..).1 h
  cases hr : renewing w.fam index q.incident with
  | none =>
    rw [hr] at m; obtain ⟨g, rfl⟩ := m
    simp only [freshGuards, List.forall_mem_cons] at g
    exact ⟨rfl, (verifiersAvailable_spec _).1 g.2.2.2.1⟩
  | some x =>
    rw [hr] at m ready; obtain ⟨_, rfl⟩ := m
    exact ⟨rfl, ready.resolve_left (by simp)⟩

/-- Every required SCCP wire has a selected binding whose interface and implementation
remain active and have no blocking restriction, including one that starts in the future. -/
def SccpOpen (s : State) : Prop :=
  ∃ wires, s.sccpCompletions = some wires ∧ ∀ wire ∈ wires,
    ∃ b, s.bindings.find? (fun b => b.wire == wire) = some b ∧
      ∀ d ∈ [b.interface, b.implementation], d ∈ s.active ∧
        ∀ r, s.restrictions d = some r → r.level = .deprecated

theorem sccpAvailable_spec (s : State) :
    sccpAvailable s s.restrictions = true ↔ SccpOpen s := by
  simp only [sccpAvailable, SccpOpen, Option.any_eq_true, List.all_eq_true, Bool.and_eq_true,
    List.contains_iff_mem, Option.all_eq_true, beq_iff_eq]

/-- Fresh containment must establish completion access. Renewal leaves the selection
untouched and therefore preserves any existing access. Neither changes the obligations. -/
theorem contain_sccp {c index who q es} {w w' : World State}
    (h : (contain c index who q es).run w = .ok ((), w'))
    (ready : renewing w.fam index q.incident = none ∨ SccpOpen w.fam) :
    w'.fam.sccpCompletions = w.fam.sccpCompletions ∧ SccpOpen w'.fam := by
  obtain ⟨_, m⟩ := (contain_ok ..).1 h
  cases hr : renewing w.fam index q.incident with
  | none =>
    rw [hr] at m; obtain ⟨g, rfl⟩ := m
    simp only [freshGuards, List.forall_mem_cons] at g
    exact ⟨rfl, (sccpAvailable_spec _).1 g.2.2.2.2.1⟩
  | some x =>
    rw [hr] at m ready; obtain ⟨_, rfl⟩ := m
    exact ⟨rfl, ready.resolve_left (by simp)⟩

theorem find_fresh {s : State} {q : Request} {d : Nat} {e : Entry}
    (h : (fresh s q).find? (fun e => e.definition == d) = some e) :
    e = ⟨d, s.restrictions d, imposed s q.kind⟩ ∧ d ∈ q.targets ∧
      already (s.restrictions d) (imposed s q.kind) = false := by
  have mem := List.mem_of_find?_eq_some h
  have eq : e.definition = d := by simpa using List.find?_some h
  simp only [fresh, List.mem_map, List.mem_filter, Bool.not_eq_true'] at mem
  obtain ⟨d', ⟨hd, hn⟩, rfl⟩ := mem
  simp only at eq; subst eq
  exact ⟨rfl, hd, hn⟩

/-- Contained definitions are active and never bound to a governance or lifecycle wire ID. -/
theorem contain_targets {c index who q es} {w w' : World State}
    (h : (contain c index who q es).run w = .ok ((), w')) (d : Nat)
    (changed : w'.fam.restrictions d ≠ w.fam.restrictions d) :
    d ∈ q.targets ∧ d ∈ w.fam.active ∧ targetOk c w.fam q.kind d = true ∧
      w'.fam.restrictions d = some (imposed w.fam q.kind) := by
  obtain ⟨_, m⟩ := (contain_ok ..).1 h
  cases hr : renewing w.fam index q.incident with
  | some x => rw [hr] at m; obtain ⟨_, rfl⟩ := m; exact absurd rfl changed
  | none =>
    rw [hr] at m; obtain ⟨g, rfl⟩ := m
    simp only [freshGuards, List.forall_mem_cons] at g
    have all := List.all_eq_true.1 g.1
    have hc : restrict w.fam.restrictions (fresh w.fam q) d ≠ w.fam.restrictions d := changed
    unfold restrict at hc
    cases hf : (fresh w.fam q).find? (fun e => e.definition == d) with
    | none => rw [hf] at hc; exact absurd rfl hc
    | some e =>
      obtain ⟨rfl, mem, _⟩ := find_fresh hf
      have t := all d mem
      refine ⟨mem, ?_, t, ?_⟩
      · simp only [targetOk, Bool.and_eq_true, List.contains_iff_mem] at t; exact t.1
      · show restrict _ _ d = _
        unfold restrict; rw [hf]

/-- Restrictions start no later than the next block: governance restricts at its effective height
and containment at the next one. -/
def Started (s : State) : Prop := ∀ d r, s.restrictions d = some r → r.start ≤ satAdd s.height 1

/-- Containment only strengthens: no definition ends with a weaker level than it had. -/
theorem contain_strengthens {c index who q es} {w w' : World State} (st : Started w.fam)
    (h : (contain c index who q es).run w = .ok ((), w')) (d : Nat) (r : Restriction)
    (hr : w.fam.restrictions d = some r) :
    ∃ r', w'.fam.restrictions d = some r' ∧ rank r.level ≤ rank r'.level := by
  by_cases ch : w'.fam.restrictions d = w.fam.restrictions d
  · exact ⟨r, by rw [ch, hr], Nat.le_refl _⟩
  · have im := (contain_targets h d ch).2.2.2
    refine ⟨_, im, ?_⟩
    obtain ⟨_, m⟩ := (contain_ok ..).1 h
    cases hn : renewing w.fam index q.incident with
    | some x => rw [hn] at m; obtain ⟨_, rfl⟩ := m; exact absurd rfl ch
    | none =>
      rw [hn] at m; obtain ⟨_, rfl⟩ := m
      have hc : restrict w.fam.restrictions (fresh w.fam q) d ≠ w.fam.restrictions d := ch
      unfold restrict at hc
      cases hf : (fresh w.fam q).find? (fun e => e.definition == d) with
      | none => rw [hf] at hc; exact absurd rfl hc
      | some e =>
        obtain ⟨_, _, na⟩ := find_fresh hf
        have s1 := st d r hr
        have i1 : (imposed w.fam q.kind).start = satAdd w.fam.height 1 := by
          cases hk : q.kind <;> rfl
        simp only [already, hr, Option.any_some, Bool.and_eq_false_iff, decide_eq_false_iff_not] at na
        rcases na with na | na <;> omega

theorem contain_started {c index who q es} {w w' : World State} (st : Started w.fam)
    (h : (contain c index who q es).run w = .ok ((), w')) : Started w'.fam := by
  have hh : w'.fam.height = w.fam.height := by
    obtain ⟨_, m⟩ := (contain_ok ..).1 h
    cases hn : renewing w.fam index q.incident <;> (rw [hn] at m; obtain ⟨_, rfl⟩ := m; rfl)
  intro d r hr
  by_cases ch : w'.fam.restrictions d = w.fam.restrictions d
  · rw [hh]; exact st d r (by rw [← ch, hr])
  · have := (contain_targets h d ch).2.2.2
    rw [hr] at this; cases this
    rw [hh]; cases q.kind <;> exact Nat.le_refl _

end Iroha.Isi.Runtime.Containment
