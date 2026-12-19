import Iroha.Isi.Musubi.Invitations

/-! Resolver index helpers, package metadata, yank, and the release digest assertion. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

def maxDependencies : Nat := 256

def ascendingDeps : List (Nat × PackageId × Nat) → Bool
  | a :: b :: t => decide (a.1 < b.1) && ascendingDeps (b :: t)
  | _ => true

def Yank.valid (y : Yank) : Bool := y.height != 0 && y.revision != 0

/-- `MusubiResolverReleaseRowV1::validate`. -/
def Row.valid (r : Row) : Bool :=
  r.yank.valid && r.storage.valid && r.digest != 0 && r.archive != 0 && r.source != 0 &&
  r.interface != 0 && r.index != 0 && decide (r.dependencies.length ≤ maxDependencies) &&
  ascendingDeps r.dependencies && r.yank.release == r.release && r.storage.archive == r.archive &&
  decide (r.storage.index ≤ r.index)

/-- `MusubiReleaseRecordV1::validate`. -/
def Release.valid (C : Crypto) (r : Release) : Bool :=
  C.manifestOk r.manifest && r.yank.valid && r.governanceRev != 0 &&
  r.digest == C.releaseDigest r.manifest && r.yank.release == r.manifest.release && r.publishedAt != 0

/-- Largest fresh-selectable version of a package. -/
def Idx.latest (x : Idx) (p : PackageId) : Option Nat :=
  ((x.rows.filter (fun e => e.1.package == p && e.2.selectable)).map (fun e => e.1.version)).max?

/-- `plan_package_directory_entry`. -/
def entryFor (p : Package) (latest : Option Nat) (index : Nat) : Option Directory :=
  if p.metaRev != 0 && index != 0 then some ⟨p.id, latest, p.metaRev, index⟩ else none

def Idx.putEntry (x : Idx) (p : Package) (d : Directory) : Idx :=
  { x with directory := x.directory.put (p.ns, p.id.name) d }

/-- `refresh_directory_for_package`. -/
def Idx.refresh (x : Idx) (p : Package) (index : Nat) : Option Idx :=
  (entryFor p (x.latest p.id) index).map (x.putEntry p)

theorem refresh_rows {x y : Idx} {p : Package} {n : Nat} (h : x.refresh p n = some y) :
    y.rows = x.rows ∧ y.releases = x.releases ∧ y.revision = x.revision ∧ y.metadata = x.metadata := by
  unfold Idx.refresh at h
  rw [Option.map_eq_some_iff] at h
  obtain ⟨d, _, rfl⟩ := h
  exact ⟨rfl, rfl, rfl, rfl⟩

/-! ## Metadata -/

def SetMetadata.guards (w : W) (a : AccountId) (i : PackageId) (p : Package)
    (expected : Nat) : Guards :=
  [(w.fam.gov.can i a .metadata, .unauthorized), (p.metaRev == expected, .policy)]

def SetMetadata.bump (p : Package) (n : Nat) : Package := { p with metaRev := n }

/-- The index before the directory refresh. -/
def SetMetadata.index (s : State) (a : AccountId) (i : PackageId) (m n idx : Nat) : Idx :=
  { s.idx with metadata := s.idx.metadata.put i ⟨i, m, n, a, s.height⟩, revision := idx }

def SetMetadata.after (s : State) (i : PackageId) (p : Package) (x : Idx) : State :=
  { s with gov := s.gov.putPackage i p, idx := x }

/-- `SetMusubiPackageMetadataV1`. -/
def SetMetadata.exec (C : Crypto) (a : AccountId) (i : PackageId) (m expected : Nat) :
    Prog State Unit := do
  let w ← view
  require (C.metadataOk m) .malformed
  let p ← expect (w.fam.gov.packages.get i) .notFound
  checkAll (SetMetadata.guards w a i p expected)
  let n ← expect (addMax u64Max p.metaRev 1) .arithmetic
  let idx ← expect (addMax u64Max w.fam.idx.revision 1) .arithmetic
  let x ← expect ((SetMetadata.index w.fam a i m n idx).refresh (SetMetadata.bump p n) idx) .policy
  setFam (SetMetadata.after w.fam i (SetMetadata.bump p n) x)

theorem SetMetadata.ok_iff (C : Crypto) (a : AccountId) (i : PackageId) (m expected : Nat) (w w' : W) :
    (SetMetadata.exec C a i m expected).run w = .ok ((), w') ↔ C.metadataOk m = true ∧
      ∃ p, w.fam.gov.packages.get i = some p ∧ (SetMetadata.guards w a i p expected).hold ∧
      ∃ n, addMax u64Max p.metaRev 1 = some n ∧
      ∃ idx, addMax u64Max w.fam.idx.revision 1 = some idx ∧
      ∃ x, (SetMetadata.index w.fam a i m n idx).refresh (SetMetadata.bump p n) idx = some x ∧
        w' = { w with fam := SetMetadata.after w.fam i (SetMetadata.bump p n) x } := by
  isi_ok [SetMetadata.exec, checkAll_ok]

theorem SetMetadata.within (C : Crypto) (a : AccountId) (i : PackageId) (m expected : Nat) :
    (SetMetadata.exec C a i m expected).Within Effects.tables := by
  unfold SetMetadata.exec; effects [checkAll_within]

theorem SetMetadata.authority {C a i m e} {w w' : W}
    (h : (SetMetadata.exec C a i m e).run w = .ok ((), w')) : w.fam.gov.can i a .metadata = true := by
  obtain ⟨_, p, _, hg, _⟩ := (ok_iff ..).1 h
  exact hg.nth 0 rfl

/-- The metadata revision advances by one; releases and owners are untouched. -/
theorem SetMetadata.monotone {C a i m e} {w w' : W}
    (h : (SetMetadata.exec C a i m e).run w = .ok ((), w')) : ∃ p q, w.fam.gov.packages.get i = some p ∧
      w'.fam.gov.packages.get i = some q ∧ p.metaRev = e ∧ q.metaRev = p.metaRev + 1 ∧
      q.owners = p.owners ∧ w'.fam.idx.releases = w.fam.idx.releases := by
  obtain ⟨_, p, hp, hg, n, hn, idx, _, x, hx, rfl⟩ := (ok_iff ..).1 h
  obtain ⟨_, rfl⟩ := addMax_some.1 hn
  refine ⟨p, bump p (p.metaRev + 1), hp, by simp [after, Gov.putPackage], ?_, rfl, rfl, ?_⟩
  · simpa using hg.nth 1 rfl
  · exact (refresh_rows hx).2.1

/-! ## Yank -/

structure YankMsg where
  release : ReleaseId
  yanked : Bool
  reason : Nat
  reasonOk : Bool
  expected : Nat

def SetYank.guards (w : W) (a : AccountId) (m : YankMsg) (r : Release) : Guards :=
  [(w.fam.gov.can m.release.package a .yank, .unauthorized), (r.yank.revision == m.expected, .policy),
   (r.yank.yanked != m.yanked, .policy)]

def SetYank.yank (s : State) (a : AccountId) (m : YankMsg) (n : Nat) : Yank :=
  ⟨m.release, m.yanked, m.reason, a, s.height, n⟩

def SetYank.release (r : Release) (y : Yank) : Release := { r with yank := y }
def SetYank.row (r : Row) (y : Yank) (idx : Nat) : Row := { r with yank := y, index := idx }

def SetYank.index (x : Idx) (i : ReleaseId) (r : Release) (q : Row) (idx : Nat) : Idx :=
  { x with releases := x.releases.put i r, rows := x.rows.put i q, revision := idx }

/-- `SetMusubiReleaseYankV1`; `revisions.yank` is the yank record's own revision. -/
def SetYank.exec (C : Crypto) (a : AccountId) (m : YankMsg) : Prog State Unit := do
  let w ← view
  require m.reasonOk .malformed
  let r ← expect (w.fam.idx.releases.get m.release) .notFound
  checkAll (SetYank.guards w a m r)
  let n ← expect (addMax u64Max r.yank.revision 1) .arithmetic
  let idx ← expect (addMax u64Max w.fam.idx.revision 1) .arithmetic
  let q ← expect (w.fam.idx.rows.get m.release) .notFound
  require ((SetYank.release r (SetYank.yank w.fam a m n)).valid C &&
    (SetYank.row q (SetYank.yank w.fam a m n) idx).valid) .policy
  let p ← expect (w.fam.gov.packages.get m.release.package) .notFound
  let x ← expect ((SetYank.index w.fam.idx m.release (SetYank.release r (SetYank.yank w.fam a m n))
    (SetYank.row q (SetYank.yank w.fam a m n) idx) idx).refresh p idx) .policy
  setFam { w.fam with idx := x }

theorem SetYank.ok_iff (C : Crypto) (a : AccountId) (m : YankMsg) (w w' : W) :
    (SetYank.exec C a m).run w = .ok ((), w') ↔ m.reasonOk = true ∧
      ∃ r, w.fam.idx.releases.get m.release = some r ∧ (SetYank.guards w a m r).hold ∧
      ∃ n, addMax u64Max r.yank.revision 1 = some n ∧
      ∃ idx, addMax u64Max w.fam.idx.revision 1 = some idx ∧
      ∃ q, w.fam.idx.rows.get m.release = some q ∧
        (SetYank.release r (SetYank.yank w.fam a m n)).valid C = true ∧
        (SetYank.row q (SetYank.yank w.fam a m n) idx).valid = true ∧
      ∃ p, w.fam.gov.packages.get m.release.package = some p ∧
      ∃ x, (SetYank.index w.fam.idx m.release (SetYank.release r (SetYank.yank w.fam a m n))
        (SetYank.row q (SetYank.yank w.fam a m n) idx) idx).refresh p idx = some x ∧
        w' = { w with fam := { w.fam with idx := x } } := by
  isi_ok [SetYank.exec, checkAll_ok]

theorem SetYank.within (C : Crypto) (a : AccountId) (m : YankMsg) :
    (SetYank.exec C a m).Within Effects.tables := by
  unfold SetYank.exec; effects [checkAll_within]

theorem SetYank.authority {C a m} {w w' : W} (h : (SetYank.exec C a m).run w = .ok ((), w')) :
    w.fam.gov.can m.release.package a .yank = true := by
  obtain ⟨_, r, _, hg, _⟩ := (ok_iff ..).1 h
  exact hg.nth 0 rfl

/-- The published contents of a release. -/
structure SameRelease (r q : Release) : Prop where
  manifest : q.manifest = r.manifest
  digest : q.digest = r.digest
  publishedBy : q.publishedBy = r.publishedBy
  publishedAt : q.publishedAt = r.publishedAt

/-- A yank toggles the flag and nothing else of the published release. -/
theorem SetYank.immutable {C a m} {w w' : W} (h : (SetYank.exec C a m).run w = .ok ((), w')) :
    ∀ i r, w.fam.idx.releases.get i = some r →
      ∃ q, w'.fam.idx.releases.get i = some q ∧ SameRelease r q := by
  obtain ⟨_, r, hr, hg, n, _, idx, _, q, _, _, _, p, _, x, hx, rfl⟩ := (ok_iff ..).1 h
  intro i r' hi
  show ∃ q, x.releases.get i = some q ∧ _
  rw [(refresh_rows hx).2.1]
  show ∃ q, (w.fam.idx.releases.put m.release _).get i = some q ∧ _
  rw [Table.get_put]
  split
  · rename_i he
    rw [he, hi] at hr; cases hr
    exact ⟨_, rfl, rfl, rfl, rfl, rfl⟩
  · exact ⟨r', hi, rfl, rfl, rfl, rfl⟩

/-! ## Assert -/

/-- `AssertMusubiReleaseDigestV1`: a read-only check anyone may make. -/
def Assert.exec (_a : AccountId) (i : ReleaseId) (d : Nat) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.idx.releases.get i) .notFound
  require (r.digest == d) .policy

theorem Assert.ok_iff (a : AccountId) (i : ReleaseId) (d : Nat) (w w' : W) :
    (Assert.exec a i d).run w = .ok ((), w') ↔
      ∃ r, w.fam.idx.releases.get i = some r ∧ r.digest = d ∧ w' = w := by
  isi_ok [Assert.exec]

theorem Assert.within (a : AccountId) (i : ReleaseId) (d : Nat) :
    (Assert.exec a i d).Within Effects.none := by
  unfold Assert.exec; effects

theorem Assert.permissionless (a : AccountId) (i : ReleaseId) (w : W) (r : Release)
    (h : w.fam.idx.releases.get i = some r) : (Assert.exec a i r.digest).run w = .ok ((), w) :=
  (ok_iff ..).2 ⟨r, h, rfl, rfl⟩

end Iroha.Isi.Musubi
