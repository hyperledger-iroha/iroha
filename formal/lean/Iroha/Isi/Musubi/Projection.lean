import Iroha.Isi.Musubi.Alias
import Iroha.Isi.Musubi.Evidence

/-! Availability projections. `refresh_archive_availability` recomputes one archive's availability
from its current locations and copies it into every resolver row and directory entry that shows it;
`refresh_musubi_locations` first reclassifies locations. Both are modelled as one function that
refuses with `none`. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

/-- The resolver row of a referenced release is exactly its authoritative projection. -/
def rowAgrees (s : State) (C : Crypto) (a : Archive) (v : Availability) (i : ReleaseId) : Bool :=
  match s.idx.releases.get i, s.idx.rows.get i, s.gov.packages.get i.package with
  | some r, some q, some p =>
    r.valid C && r.manifest.release == i && r.manifest.archive == a.id && q.valid && q.release == i &&
    q.digest == r.digest && q.archive == a.id && q.source == a.commitment.source &&
    q.interface == r.manifest.interface && q.abi == r.manifest.abi &&
    q.dependencies == r.manifest.dependencies && q.yank == r.yank && q.storage == v &&
    q.available == r.available && p.valid && p.id == i.package
  | _, _, _ => false

def ascendingReleases : List ReleaseId → Bool
  | a :: b :: t => a != b && ascendingReleases (b :: t)
  | _ => true

/-- Canonical order of releases is not used beyond distinctness of neighbours. -/
def refsValid (archive : Nat) (rs : List ReleaseId) : Bool :=
  archive != 0 && decide (rs.length ≤ maxReleases) && ascendingReleases rs

/-- `exact_archive_projection_references`. -/
def State.projectionRefs (C : Crypto) (s : State) (i : Nat) (v : Availability) : Option (List ReleaseId) :=
  match s.arc.archives.get i, s.arc.refs.get i with
  | some a, some rs =>
    if a.valid C && a.id == i && v.valid && v.archive == i && refsValid i rs &&
        rs.all (rowAgrees s C a v) then some rs else none
  | _, _ => none

/-- The active locations of an archive, each stored, valid, unretired and not newer than it. -/
def State.activeLocations (C : Crypto) (s : State) (i : Nat) : Option (List Location) :=
  match s.arc.archives.get i with
  | none => none
  | some a =>
    if !(a.valid C && a.id == i) then none else
    a.locations.mapM fun k => match s.arc.locations.get (i, k) with
      | some l => if l.key == (i, k) && l.valid && decide (l.revision ≤ a.revision) && l.state != .retired
          then some l else none
      | none => none

def union (xs ys : List Nat) : List Nat := ys.foldl (fun l y => if l.contains y then l else l ++ [y]) xs

/-- Distinct current providers over the locations, and the number of locations with evidence. -/
def State.health (C : Crypto) (s : State) (ls : List Location) : List Nat × Nat :=
  ls.foldl (fun acc l => match s.currentProviders C l with
    | some ps => (union acc.1 ps, acc.2 + 1)
    | none => acc) ([], 0)

/-- `plan_replication_shortfall_transition`. -/
def shortfall (current : Nat) (prev next : Storage) (n : Nat) : Option Nat :=
  if (prev == .selectable) == (next == .selectable) || n == 0 then some current
  else if next == .selectable then (if n ≤ current then some (current - n) else none)
  else addMax u64Max current n

def Idx.setStorage (x : Idx) (v : Availability) : List ReleaseId → Option Idx
  | [] => some x
  | i :: t => match x.rows.get i with
    | none => none
    | some r => ({ x with rows := x.rows.put i { r with storage := v, index := v.index } }).setStorage v t

/-- Refresh the directory entry of every distinct package. -/
def Idx.refreshAll (x : Idx) (g : Gov) (index : Nat) : List PackageId → Option Idx
  | [] => some x
  | p :: t => match g.packages.get p with
    | none => none
    | some r => (x.refresh r index).bind (fun y => y.refreshAll g index t)

def packagesOf (rs : List ReleaseId) : List PackageId :=
  rs.foldl (fun l r => if l.contains r.package then l else l ++ [r.package]) []

def State.newAvailability (C : Crypto) (s : State) (i idx : Nat) (ls : List Location) : Availability :=
  let h := s.health C ls
  ⟨i, classify h.1.length h.2, h.1.length, h.2, s.height, s.blockHash, idx⟩

/-- `refresh_archive_availability`. -/
def State.refreshAvailability (C : Crypto) (s : State) (i : Nat) : Option State :=
  match s.arc.availability.get i, s.activeLocations C i with
  | some v, some ls =>
    match s.projectionRefs C i v with
    | none => none
    | some rs =>
      let h := s.health C ls
      if v.storage == classify h.1.length h.2 && v.healthy == h.1.length && v.active == h.2 then some s
      else
        match shortfall s.arc.shortfall v.storage (classify h.1.length h.2) rs.length,
          addMax u64Max s.idx.revision 1 with
        | some sf, some idx =>
          let n := s.newAvailability C i idx ls
          if !n.valid then none else
          match ({ s.idx with revision := idx }).setStorage n rs with
          | none => none
          | some x => (x.refreshAll s.gov idx (packagesOf rs)).map fun y =>
            { s with
              idx := y
              arc := { s.arc with availability := s.arc.availability.put i n, shortfall := sf } }
        | _, _ => none
  | _, _ => none

def State.nextState (C : Crypto) (s : State) (l : Location) : LocState :=
  if minReplicas ≤ ((s.currentProviders C l).map List.length).getD 0 then .healthy else .degraded

/-- `refresh_musubi_locations` for one location key. -/
def State.refreshLocation (C : Crypto) (s : State) (k : LocKey) : Option State :=
  match s.arc.locations.get k with
  | none => some s
  | some l =>
    if l.state == .retired then some s
    else if l.state == s.nextState C l then s.refreshAvailability C k.1
    else match s.arc.archives.get k.1 with
      | none => none
      | some a => match addMax u64Max a.revision 1 with
        | none => none
        | some n =>
          ({ s with arc := { s.arc with
            locations := s.arc.locations.put k { l with state := s.nextState C l, revision := n, height := s.height }
            archives := s.arc.archives.put k.1 { a with revision := n } } }).refreshAvailability C k.1

/-! ## Frames: projections never touch packages, members, releases or aliases -/

/-- What a projection refresh may not change. -/
structure Kept (s t : State) : Prop where
  gov : t.gov = s.gov
  releases : t.idx.releases = s.idx.releases
  aliases : t.aliases = s.aliases
  namespaces : t.namespaces = s.namespaces
  attestations : t.arc.attestations = s.arc.attestations
  metadata : t.idx.metadata = s.idx.metadata

theorem Kept.refl (s : State) : Kept s s := ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem Kept.trans {s t u : State} (h : Kept s t) (g : Kept t u) : Kept s u :=
  ⟨g.gov.trans h.gov, g.releases.trans h.releases, g.aliases.trans h.aliases,
    g.namespaces.trans h.namespaces, g.attestations.trans h.attestations, g.metadata.trans h.metadata⟩

theorem setStorage_keeps {v : Availability} : ∀ {rs : List ReleaseId} {x y : Idx},
    x.setStorage v rs = some y → y.releases = x.releases ∧ y.metadata = x.metadata
  | [], x, y, h => by cases h; exact ⟨rfl, rfl⟩
  | i :: t, x, y, h => by
    unfold Idx.setStorage at h
    split at h
    · cases h
    · obtain ⟨h1, h2⟩ := setStorage_keeps h
      exact ⟨h1, h2⟩

theorem refreshAll_keeps {g : Gov} {n : Nat} : ∀ {ps : List PackageId} {x y : Idx},
    x.refreshAll g n ps = some y → y.releases = x.releases ∧ y.metadata = x.metadata
  | [], x, y, h => by cases h; exact ⟨rfl, rfl⟩
  | p :: t, x, y, h => by
    unfold Idx.refreshAll at h
    split at h
    · cases h
    · rw [Option.bind_eq_some_iff] at h
      obtain ⟨z, hz, h⟩ := h
      obtain ⟨_, h1, _, h2⟩ := refresh_rows hz
      obtain ⟨h3, h4⟩ := refreshAll_keeps h
      exact ⟨h3.trans h1, h4.trans h2⟩

theorem refreshAvailability_kept {C : Crypto} {s t : State} {i : Nat}
    (h : s.refreshAvailability C i = some t) : Kept s t := by
  unfold State.refreshAvailability at h
  split at h
  · split at h
    · cases h
    · dsimp only at h
      split at h
      · cases h; exact .refl s
      · split at h
        · split at h
          · cases h
          · split at h
            · cases h
            · rename_i x hx
              rw [Option.map_eq_some_iff] at h
              obtain ⟨y, hy, rfl⟩ := h
              obtain ⟨h1, h2⟩ := setStorage_keeps hx
              obtain ⟨h3, h4⟩ := refreshAll_keeps hy
              exact ⟨rfl, h3.trans h1, rfl, rfl, rfl, h4.trans h2⟩
        · cases h
  · cases h

theorem refreshLocation_kept {C : Crypto} {s t : State} {k : LocKey}
    (h : s.refreshLocation C k = some t) : Kept s t := by
  unfold State.refreshLocation at h
  split at h
  · cases h; exact .refl s
  · split at h
    · cases h; exact .refl s
    · split at h
      · exact refreshAvailability_kept h
      · split at h
        · cases h
        · split at h
          · cases h
          · have hk := refreshAvailability_kept h
            exact ⟨hk.gov, hk.releases, hk.aliases, hk.namespaces, hk.attestations, hk.metadata⟩

end Iroha.Isi.Musubi
