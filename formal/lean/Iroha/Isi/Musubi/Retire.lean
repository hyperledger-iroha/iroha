import Iroha.Isi.Musubi.Location

/-! Retiring a location, and what location changes may not touch. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

/-! ## Archives keep their content -/

theorem archives_put {s t : State} {i : Nat} {r q : Archive} (hr : s.arc.archives.get i = some r)
    (hq : SameArchive r q) (ht : t.arc.archives = s.arc.archives.put i q) : ArchivesKept s t := by
  intro j x hj
  rw [ht, Table.get_put]
  split
  · rename_i e; subst e; rw [hr] at hj; cases hj; exact ⟨q, rfl, hq⟩
  · exact ⟨x, hj, .refl x⟩

theorem ArchivesKept.trans {s t u : State} (h : ArchivesKept s t) (g : ArchivesKept t u) :
    ArchivesKept s u := by
  intro i r hr
  obtain ⟨q, hq, a⟩ := h i r hr
  obtain ⟨x, hx, b⟩ := g i q hq
  exact ⟨x, hx, b.commitment.trans a.commitment, b.receipt.trans a.receipt,
    b.registeredBy.trans a.registeredBy, b.registeredAt.trans a.registeredAt⟩

theorem refreshAvailability_archives {C : Crypto} {s t : State} {i : Nat}
    (h : s.refreshAvailability C i = some t) : t.arc.archives = s.arc.archives := by
  unfold State.refreshAvailability at h
  split at h
  · split at h
    · cases h
    · dsimp only at h
      split at h
      · cases h; rfl
      · split at h
        · split at h
          · cases h
          · split at h
            · cases h
            · rw [Option.map_eq_some_iff] at h
              obtain ⟨y, _, rfl⟩ := h
              rfl
        · cases h
  · cases h

theorem refreshLocation_archives {C : Crypto} {s t : State} {k : LocKey}
    (h : s.refreshLocation C k = some t) : ArchivesKept s t := by
  unfold State.refreshLocation at h
  split at h
  · cases h; exact fun i r hr => ⟨r, hr, .refl r⟩
  · split at h
    · cases h; exact fun i r hr => ⟨r, hr, .refl r⟩
    · split at h
      · intro i r hr; exact ⟨r, by rw [refreshAvailability_archives h]; exact hr, .refl r⟩
      · split at h
        · cases h
        · rename_i a ha
          split at h
          · cases h
          · rename_i n _
            exact archives_put ha (q := { a with revision := n }) ⟨rfl, rfl, rfl, rfl⟩
              (refreshAvailability_archives h)

/-- The archive, reference and provider tables a rebind leaves alone. -/
theorem rebind_frame {C : Crypto} {x y : Arc} {a : Archive} {l : Location} {e : Option Location}
    (h : x.rebind C a l e = some y) : y.archives = x.archives ∧ y.attestations = x.attestations ∧
      y.refs = x.refs := by
  unfold Arc.rebind at h
  split at h
  · rw [Option.bind_eq_some_iff] at h
    obtain ⟨z, hz, h⟩ := h
    have hz' : z.archives = x.archives ∧ z.attestations = x.attestations ∧ z.refs = x.refs := by
      unfold Arc.release at hz
      cases e with
      | none => cases hz; exact ⟨rfl, rfl, rfl⟩
      | some e =>
        simp only [Option.map_eq_some_iff] at hz
        obtain ⟨o, _, rfl⟩ := hz
        dsimp only
        split <;> split <;> exact ⟨rfl, rfl, rfl⟩
    unfold Arc.bindLocation at h
    split at h
    · cases h
    · split at h
      · cases h; exact hz'
      · cases h
  · cases h

theorem AddLocation.plan_kept {C : Crypto} {s t : State} {a : Archive} {m : LocMsg}
    {e : Option Location} (ha : s.arc.archives.get m.archive = some a)
    (h : plan C s a m e = some t) : Kept s t ∧ ArchivesKept s t := by
  unfold plan at h
  split at h
  · rename_i ps n _ _
    split at h
    · cases h
    · split at h
      · cases h
      · rename_i x hx
        split at h
        · cases h
        · obtain ⟨h1, h2, _⟩ := rebind_frame hx
          have hk := refreshLocation_kept h
          have hA := refreshLocation_archives h
          refine ⟨⟨hk.gov, hk.releases, hk.aliases, hk.namespaces, hk.attestations.trans h2, hk.metadata⟩, ?_⟩
          have hsame : SameArchive a { listed a m e with revision := n } := by
            unfold listed
            cases e <;> exact ⟨rfl, rfl, rfl, rfl⟩
          refine ArchivesKept.trans (archives_put ha hsame ?_) hA
          show x.archives.put m.archive _ = _
          rw [h1]
  · cases h

theorem AddLocation.kept {C a m} {w w' : W} (h : (AddLocation.exec C a m).run w = .ok ((), w')) :
    Kept w.fam w'.fam ∧ ArchivesKept w.fam w'.fam := by
  obtain ⟨_, r, hr, _, _, hres⟩ := (ok_iff ..).1 h
  unfold AddLocation.Result at hres
  split at hres
  · obtain ⟨_, rfl⟩ := hres; exact ⟨.refl _, fun i r hr => ⟨r, hr, .refl r⟩⟩
  · obtain ⟨_, _, s, hs, rfl⟩ := hres
    exact plan_kept hr hs

/-! ## RetireMusubiArchiveLocationV1 -/

structure RetireMsg where
  archive : Nat
  location : Nat
  expected : Nat
  reasonOk : Bool

def RetireMsg.key (m : RetireMsg) : LocKey := (m.archive, m.location)

/-- `archive_has_protected_release`: some referenced release is not taken down. -/
def State.protectedRelease (s : State) (i : Nat) : Bool :=
  ((s.arc.refs.get i).getD []).any (fun r => (s.idx.releases.get r).any (·.available))

/-- Distinct current providers of the archive's other locations. -/
def State.remaining (C : Crypto) (s : State) (a : Archive) (k : LocKey) : List Nat :=
  a.locations.foldl (fun acc l => if (a.id, l) = k then acc else
    match (s.arc.locations.get (a.id, l)).bind (s.currentProviders C) with
    | some ps => union acc ps
    | none => acc) []

/-- `ensure_locations_may_be_invalidated` for one location. -/
def State.mayInvalidate (C : Crypto) (s : State) (a : Archive) (k : LocKey) : Bool :=
  !s.protectedRelease k.1 || decide (minReplicas ≤ (s.remaining C a k).length)

def RetireLocation.guards (C : Crypto) (s : State) (a : Archive) (m : RetireMsg) (l : Location) : Guards :=
  [(l.state != .retired, .policy), (s.mayInvalidate C a m.key, .policy), (m.reasonOk, .malformed)]

def RetireLocation.archive (a : Archive) (m : RetireMsg) (n : Nat) : Archive :=
  { a with revision := n, locations := a.locations.filter (· ≠ m.location) }

def RetireLocation.location (s : State) (l : Location) (n : Nat) : Location :=
  { l with state := .retired, height := s.height, revision := n }

def RetireLocation.arc (x : Arc) (a : Archive) (m : RetireMsg) (l : Location) (o : OrderRef) : Arc :=
  { ((x.unbindPin l).unbindOrder l o) with
    byProvider := dropProviders x.byProvider l.key l.providers
    locations := x.locations.put m.key l
    archives := x.archives.put m.archive a }

/-- The whole state change of a retirement; `l.key` is the location's embedded key. -/
def RetireLocation.plan (C : Crypto) (s : State) (a : Archive) (m : RetireMsg) (l : Location) : Option State :=
  match addMax u64Max a.revision 1 with
  | none => none
  | some n =>
    match s.arc.archives.get l.archive with
    | none => none
    | some b => match s.arc.boundTo C b l l.key with
      | none => none
      | some o =>
        if !(RetireLocation.archive a m n).valid C then none else
        ({ s with arc := (RetireLocation.arc s.arc (RetireLocation.archive a m n) m
          (RetireLocation.location s l n) o) }).refreshAvailability C m.archive

def RetireLocation.exec (C : Crypto) (a : AccountId) (m : RetireMsg) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.arc.archives.get m.archive) .notFound
  checkAll [(w.fam.manager r a, .unauthorized), (r.revision == m.expected, .policy)]
  let l ← expect (w.fam.arc.locations.get m.key) .notFound
  checkAll (RetireLocation.guards C w.fam r m l)
  let s ← expect (RetireLocation.plan C w.fam r m l) .policy
  setFam s

theorem RetireLocation.ok_iff (C : Crypto) (a : AccountId) (m : RetireMsg) (w w' : W) :
    (RetireLocation.exec C a m).run w = .ok ((), w') ↔
      ∃ r, w.fam.arc.archives.get m.archive = some r ∧
        Guards.hold [(w.fam.manager r a, .unauthorized), (r.revision == m.expected, .policy)] ∧
      ∃ l, w.fam.arc.locations.get m.key = some l ∧ (RetireLocation.guards C w.fam r m l).hold ∧
      ∃ s, RetireLocation.plan C w.fam r m l = some s ∧ w' = { w with fam := s } := by
  isi_ok [RetireLocation.exec, checkAll_ok]

theorem RetireLocation.within (C : Crypto) (a : AccountId) (m : RetireMsg) :
    (RetireLocation.exec C a m).Within Effects.tables := by
  unfold RetireLocation.exec; effects [checkAll_within]

theorem RetireLocation.authority {C a m} {w w' : W}
    (h : (RetireLocation.exec C a m).run w = .ok ((), w')) :
    ∃ r, w.fam.arc.archives.get m.archive = some r ∧ w.fam.manager r a = true := by
  obtain ⟨r, hr, hg, _⟩ := (ok_iff ..).1 h
  exact ⟨r, hr, hg.nth 0 rfl⟩

/-- An archive with a release that is not taken down keeps three distinct current providers at its
other locations. -/
theorem RetireLocation.quorum {C a m} {w w' : W} (h : (RetireLocation.exec C a m).run w = .ok ((), w'))
    (hp : w.fam.protectedRelease m.archive = true) : ∃ r, w.fam.arc.archives.get m.archive = some r ∧
      minReplicas ≤ (w.fam.remaining C r m.key).length := by
  obtain ⟨r, hr, _, l, _, hg, _⟩ := (ok_iff ..).1 h
  have h1 := hg.nth 1 rfl
  have e : w.fam.protectedRelease m.key.1 = true := hp
  simp only [State.mayInvalidate, e, Bool.not_true, Bool.false_or, decide_eq_true_eq] at h1
  exact ⟨r, hr, h1⟩

theorem RetireLocation.kept {C a m} {w w' : W}
    (h : (RetireLocation.exec C a m).run w = .ok ((), w')) :
    Kept w.fam w'.fam ∧ ArchivesKept w.fam w'.fam := by
  obtain ⟨r, hr, _, l, _, _, s, hs, rfl⟩ := (ok_iff ..).1 h
  unfold plan at hs
  split at hs
  · cases hs
  · split at hs
    · cases hs
    · split at hs
      · cases hs
      · split at hs
        · cases hs
        · have hk := refreshAvailability_kept hs
          have hA := refreshAvailability_archives hs
          refine ⟨⟨hk.gov, hk.releases, hk.aliases, hk.namespaces, hk.attestations, hk.metadata⟩, ?_⟩
          exact archives_put hr (q := archive r m _) ⟨rfl, rfl, rfl, rfl⟩ hA

/-- A retired location stays retired under Add: its identity cannot be reused. -/
theorem AddLocation.no_reuse {C a m l} {w w' : W} (hl : w.fam.arc.locations.get m.key = some l)
    (hr : l.state = .retired) : (AddLocation.exec C a m).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, r, _, _, he, _⟩ := (ok_iff ..).1 h
  rw [hl] at he
  have := he.nth 0 rfl
  simp [hr] at this

end Iroha.Isi.Musubi
