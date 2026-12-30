import Iroha.Isi.Musubi.PublishProof

/-! `PublishMusubiReleaseV1`: an immutable release of an existing package, or the first release of a
package, which claims it. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

def PublishMsg.id (m : PublishMsg) : ReleaseId := m.manifest.release
def PublishMsg.pkg (m : PublishMsg) : PackageId := m.manifest.release.package

namespace Publish

def replay (C : PubCrypto) (w : W) (a : AccountId) (m : PublishMsg) (r : Release) : Guards :=
  [(r.digest == C.releaseDigest m.manifest && r.manifest == m.manifest &&
     (w.fam.gov.packages.get m.pkg).any (fun p => p.ns == m.ns), .alreadyExists),
   (r.publishedBy == a, .unauthorized)]

def fresh (s : State) (a : AccountId) (m : PublishMsg) : Guards :=
  [(s.policy.revision == m.policyRev, .policy), (s.admitted (some m.pkg.ds) a, .unauthorized),
   (s.snapshotOk m.snapshot, .policy), (s.proofOk m, .verification)]

/-- Authority over the package: publish capability at the expected revision, or the namespace claim. -/
def claimGuards (C : PubCrypto) (s : State) (a : AccountId) (m : PublishMsg) : Guards :=
  match s.gov.packages.get m.pkg with
  | some p => [(p.ns == m.ns, .policy), (m.expected == some p.govRev, .policy),
      (s.gov.can m.pkg a .publish, .unauthorized)]
  | none => [(m.expected.isNone, .malformed), ((s.claim C a m).isSome, .unauthorized)]

def newPackage (C : PubCrypto) (s : State) (a : AccountId) (m : PublishMsg) (b : Binding) : Package :=
  ⟨m.pkg, m.ns, C.bindingDigest b, [a], [a], s.height, 1, 1, 1⟩

def newMember (s : State) (a : AccountId) (m : PublishMsg) : Member := ⟨m.pkg, a, .owner, s.height, 1⟩

/-- The package row and governance tables after the publication. -/
def govAfter (C : PubCrypto) (s : State) (a : AccountId) (m : PublishMsg) : Option (Package × Gov) :=
  match s.gov.packages.get m.pkg with
  | some p => (s.gov.plan p s.height none).map fun x =>
      (p.at_ x, (s.gov.putPackage m.pkg (p.at_ x)).applyUpdates x.updates)
  | none => match s.claim C a m with
    | none => none
    | some b =>
      if s.height != 0 && C.metadataOk m.manifest.metadata then
        some (newPackage C s a m b, ((s.gov.putPackage m.pkg (newPackage C s a m b)).putMember m.pkg a
          (newMember s a m)))
      else none

def yank (s : State) (a : AccountId) (m : PublishMsg) : Yank := ⟨m.id, false, 0, a, s.height, 1⟩

def release (C : PubCrypto) (s : State) (a : AccountId) (m : PublishMsg) : Release :=
  ⟨m.manifest, C.releaseDigest m.manifest, a, s.height, yank s a m, true, 1⟩

def row (C : PubCrypto) (s : State) (a : AccountId) (m : PublishMsg) (r : Archive) (v : Availability)
    (idx : Nat) : Row :=
  ⟨m.id, C.releaseDigest m.manifest, r.id, r.commitment.source, m.manifest.interface, m.manifest.abi,
    m.manifest.dependencies, yank s a m, v, true, idx⟩

/-- The release joins its archive's reverse references. -/
def refsAfter (s : State) (m : PublishMsg) (i : Nat) : Option (List ReleaseId) :=
  (s.arc.refs.get i).bind fun rs =>
    let out := if rs.contains m.id then rs else rs ++ [m.id]
    if refsValid i rs && decide (out.length ≤ maxReleases) then some out else none

def latest (s : State) (m : PublishMsg) : Option Nat :=
  some (match s.idx.latest m.pkg with
    | some v => max v m.id.version
    | none => m.id.version)

def idxAfter (C : PubCrypto) (s : State) (a : AccountId) (m : PublishMsg) (p : Package) (d : Directory)
    (r : Archive) (v : Availability) (idx : Nat) (first : Bool) : Idx :=
  { s.idx with
    revision := idx
    releases := s.idx.releases.put m.id (release C s a m)
    rows := s.idx.rows.put m.id (row C s a m r v idx)
    directory := s.idx.directory.put (p.ns, p.id.name) d
    metadata := if first then s.idx.metadata.put m.pkg ⟨m.pkg, m.manifest.metadata, 1, a, s.height⟩
      else s.idx.metadata }

/-- The complete successor of a first publication. -/
def after (C : PubCrypto) (s : State) (a : AccountId) (m : PublishMsg) (r : Archive) (v : Availability) :
    Option State :=
  match govAfter C s a m, addMax u64Max s.idx.revision 1, refsAfter s m r.id with
  | some (p, g), some idx, some rs =>
    match entryFor p (latest s m) idx with
    | none => none
    | some d =>
      if p.valid && (release C s a m).valid C.toCrypto && (row C s a m r v idx).valid then
        some { s with
          gov := g
          idx := idxAfter C s a m p d r v idx (s.gov.packages.get m.pkg).isNone
          arc := { s.arc with refs := s.arc.refs.put r.id rs } }
      else none
  | _, _, _ => none

def publish (C : PubCrypto) (a : AccountId) (m : PublishMsg) : Prog State Unit := do
  let w ← view
  checkAll (fresh w.fam a m)
  let r ← expect (w.fam.arc.archives.get m.manifest.archive) .notFound
  let v ← expect (w.fam.arc.availability.get r.id) .notFound
  checkAll [(v.storage == .selectable, .policy), (w.fam.evidenceOk C.toCrypto m.manifest r a, .verification)]
  checkAll (claimGuards C w.fam a m)
  let s ← expect (after C w.fam a m r v) .policy
  setFam s

def exec (C : PubCrypto) (a : AccountId) (m : PublishMsg) : Prog State Unit := do
  let w ← view
  require (C.publicationOk m) .malformed
  match w.fam.idx.releases.get m.id with
  | some r => checkAll (replay C w a m r)
  | none => publish C a m

/-- What a new publication requires and leaves. -/
def Published (C : PubCrypto) (a : AccountId) (m : PublishMsg) (w w' : W) : Prop :=
  (fresh w.fam a m).hold ∧ ∃ r, w.fam.arc.archives.get m.manifest.archive = some r ∧
  ∃ v, w.fam.arc.availability.get r.id = some v ∧
  Guards.hold [(v.storage == .selectable, .policy),
    (w.fam.evidenceOk C.toCrypto m.manifest r a, .verification)] ∧
  (claimGuards C w.fam a m).hold ∧ ∃ s, after C w.fam a m r v = some s ∧ w' = { w with fam := s }

def Result (C : PubCrypto) (a : AccountId) (m : PublishMsg) (w w' : W) : Prop :=
  match w.fam.idx.releases.get m.id with
  | some r => (replay C w a m r).hold ∧ w' = w
  | none => Published C a m w w'

theorem publish_ok {C a m} {w w' : W} {u : Unit} :
    (publish C a m).run w = .ok (u, w') ↔ Published C a m w w' := by
  cases u
  isi_ok [publish, checkAll_ok, Published]

theorem ok_iff (C : PubCrypto) (a : AccountId) (m : PublishMsg) (w w' : W) :
    (exec C a m).run w = .ok ((), w') ↔ C.publicationOk m = true ∧ Result C a m w w' := by
  unfold Result
  simp only [exec, bind_ok_iff, view_ok_iff, require_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hv, rfl⟩, h⟩
    refine ⟨hv, ?_⟩
    split at h
    · exact checkAll_ok.1 h
    · exact publish_ok.1 h
  · rintro ⟨hv, h⟩
    refine ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨hv, rfl⟩, ?_⟩
    split at h
    · exact checkAll_ok.2 h
    · exact publish_ok.2 h

theorem within (C : PubCrypto) (a : AccountId) (m : PublishMsg) :
    (exec C a m).Within Effects.tables := by
  unfold exec publish; effects [checkAll_within]

theorem after_fields {C : PubCrypto} {s t : State} {a m r v} (h : after C s a m r v = some t) :
    ∃ p g, govAfter C s a m = some (p, g) ∧ t.gov = g ∧
      t.idx.releases = s.idx.releases.put m.id (release C s a m) ∧ t.aliases = s.aliases ∧
      t.namespaces = s.namespaces ∧ t.arc.archives = s.arc.archives ∧
      t.arc.attestations = s.arc.attestations := by
  unfold after at h
  split at h
  · rename_i p g idx rs hg _ _
    split at h
    · cases h
    · split at h
      · cases h
        exact ⟨p, g, hg, rfl, rfl, rfl, rfl, rfl, rfl⟩
      · cases h
  · cases h

/-- The submitter may publish in the package, or claims it as namespace owner or delegate, and its
own authenticated archive backs the release with three attesting providers. -/
theorem authority {C a m} {w w' : W} (h : (exec C a m).run w = .ok ((), w')) (hn : w' ≠ w) :
    (w.fam.gov.can m.pkg a .publish = true ∨
      (w.fam.gov.packages.get m.pkg = none ∧ ∃ b, w.fam.claim C a m = some b)) ∧
    ∃ r, w.fam.arc.archives.get m.manifest.archive = some r ∧ r.receipt.publisher = a ∧
      ∃ ps, w.fam.attested C.toCrypto m.manifest r r.locations [] = some ps ∧ minReplicas ≤ ps.length := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold Result at hr
  split at hr
  · exact absurd hr.2 hn
  · obtain ⟨_, r, hr, v, _, hg, hc, _⟩ := hr
    refine ⟨?_, r, hr, ?_⟩
    · unfold claimGuards at hc
      split at hc
      · exact Or.inl (hc.nth 2 rfl)
      · rename_i hp
        have := hc.nth 1 rfl
        rw [Option.isSome_iff_exists] at this
        exact Or.inr ⟨hp, this⟩
    · have h1 := hg.nth 1 rfl
      simp only [State.evidenceOk, Bool.and_eq_true, beq_iff_eq] at h1
      refine ⟨h1.1.1, ?_⟩
      cases ha : w.fam.attested C.toCrypto m.manifest r r.locations [] with
      | none => rw [ha] at h1; cases h1.2
      | some ps =>
        rw [ha] at h1
        exact ⟨ps, rfl, by simpa using h1.2⟩

/-- A published release is never changed by a publication. -/
theorem immutable {C a m} {w w' : W} (h : (exec C a m).run w = .ok ((), w')) :
    ∀ i r, w.fam.idx.releases.get i = some r → w'.fam.idx.releases.get i = some r := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact fun _ _ h => h
  · rename_i hn
    obtain ⟨_, r, _, v, _, _, _, s, hs, rfl⟩ := hr
    obtain ⟨_, _, _, _, hrel, _⟩ := after_fields hs
    intro i q hq
    show s.idx.releases.get i = some q
    have hne : m.id ≠ i := fun e => by rw [e, hq] at hn; cases hn
    rw [hrel, Table.get_put_ne _ _ hne]
    exact hq

theorem govAfter_owned {C : PubCrypto} {s : State} {a m} {p : Package} {g : Gov} (hg : Owned s.gov)
    (h : govAfter C s a m = some (p, g)) : Owned g := by
  unfold govAfter at h
  split at h
  · rename_i q hq
    rw [Option.map_eq_some_iff] at h
    obtain ⟨x, _, he⟩ := h
    cases he
    refine hg.update (q := q.at_ x) hq rfl (hg.owner _ q hq) (fun a => hg.subset _ q a hq) ?_ ?_ ?_ ?_
    · simp [Gov.putPackage]
    · intro j b _; simp [Gov.putPackage]
    · intro b; simp only [applyUpdates_members, Gov.putPackage]; exact hg.member _ q b hq
    · intro b m' hm; simp only [applyUpdates_members, Gov.putPackage] at hm
      exact hg.role _ q b m' hq hm
  · rename_i hn
    split at h
    · cases h
    · rename_i b hb
      split at h
      · cases h
        have none_ : ∀ c, s.gov.members.get (m.pkg, c) = none := by
          intro c
          cases hm : s.gov.members.get (m.pkg, c) with
          | none => rfl
          | some x => have := hg.rooted _ _ _ hm; rw [hn] at this; cases this
        have get : ∀ j r, (s.gov.packages.put m.pkg (newPackage C s a m b)).get j = some r →
            (m.pkg = j ∧ r = newPackage C s a m b) ∨ (m.pkg ≠ j ∧ s.gov.packages.get j = some r) := by
          intro j r hj
          rw [Table.get_put] at hj
          split at hj
          · rename_i e; cases hj; exact Or.inl ⟨e, rfl⟩
          · rename_i e; exact Or.inr ⟨e, hj⟩
        have mem : ∀ j c, (s.gov.members.put (m.pkg, a) (newMember s a m)).get (j, c) =
            if (m.pkg, a) = (j, c) then some (newMember s a m) else s.gov.members.get (j, c) :=
          fun j c => Table.get_put ..
        refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
        · intro j r hj
          rcases get j r hj with ⟨rfl, rfl⟩ | ⟨_, hj⟩
          · rfl
          · exact hg.key j r hj
        · intro j r hj
          rcases get j r hj with ⟨rfl, rfl⟩ | ⟨_, hj⟩
          · simp [newPackage]
          · exact hg.owner j r hj
        · intro j r c hj hc
          rcases get j r hj with ⟨rfl, rfl⟩ | ⟨_, hj⟩
          · exact hc
          · exact hg.subset j r c hj hc
        · intro j r c hj
          show _ ↔ (Table.get (s.gov.members.put (m.pkg, a) (newMember s a m)) (j, c)).isSome = true
          rw [mem]
          rcases get j r hj with ⟨rfl, rfl⟩ | ⟨e, hj⟩
          · by_cases hc : a = c
            · subst hc; simp [newPackage]
            · have : c ≠ a := fun x => hc x.symm
              simp [newPackage, hc, this, none_]
          · simp only [Prod.mk.injEq, e, false_and, if_false]
            exact hg.member j r c hj
        · intro j r c x hj hx
          have hx : Table.get (s.gov.members.put (m.pkg, a) (newMember s a m)) (j, c) = some x := hx
          rw [mem] at hx
          rcases get j r hj with ⟨rfl, rfl⟩ | ⟨e, hj⟩
          · by_cases hc : a = c
            · subst hc
              simp only [if_true, Option.some.injEq] at hx
              subst hx
              simp [newPackage, newMember]
            · simp [hc, none_] at hx
          · simp only [Prod.mk.injEq, e, false_and, if_false] at hx
            exact hg.role j r c x hj hx
        · intro j c x hx
          show (Table.get (s.gov.packages.put m.pkg (newPackage C s a m b)) j).isSome = true
          have hx : Table.get (s.gov.members.put (m.pkg, a) (newMember s a m)) (j, c) = some x := hx
          rw [mem] at hx
          rw [Table.get_put]
          split
          · rfl
          · rename_i e
            simp only [Prod.mk.injEq, e, false_and, if_false] at hx
            exact hg.rooted j c x hx
      · cases h

theorem owned {C a m} {w w' : W} (hg : Owned w.fam.gov) (h : (exec C a m).run w = .ok ((), w')) :
    Owned w'.fam.gov := by
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact hg
  · obtain ⟨_, r, _, v, _, _, _, s, hs, rfl⟩ := hr
    obtain ⟨p, g, hga, hgov, _⟩ := after_fields hs
    show Owned s.gov
    rw [hgov]
    exact govAfter_owned hg hga

end Publish
end Iroha.Isi.Musubi
