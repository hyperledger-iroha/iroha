import Iroha.Isi.Musubi.ArchiveIsi

/-! Adding, renewing and retiring an archive location. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

structure LocMsg where
  archive : Nat
  location : Nat
  pin : Nat
  order : Nat
  setDigest : Nat
  renewAfter : Nat
  expires : Nat
  expected : Nat

def LocMsg.key (m : LocMsg) : LocKey := (m.archive, m.location)

def LocMsg.valid (m : LocMsg) : Bool :=
  m.archive != 0 && m.location != 0 && m.pin != 0 && m.order != 0 && m.setDigest != 0 &&
  decide (m.renewAfter < m.expires) && m.expected != 0

/-- The immutable request fields of a stored location. -/
def LocMsg.matches_ (m : LocMsg) (l : Location) : Bool :=
  l.pin == m.pin && l.order == m.order && l.setDigest == m.setDigest &&
  l.renewAfter == m.renewAfter && l.expires == m.expires

/-- `validate_exact_archive_location_replay`. -/
def State.replayOk (C : Crypto) (s : State) (a : Archive) (l : Location) : Bool :=
  a.valid C && l.valid && decide (l.revision ≤ a.revision ∧ a.registeredAt ≤ l.height ∧ l.height ≤ s.height) &&
  (s.arc.locationRecords C a l).any (fun rs => rs.length == l.providers.length) &&
  s.arc.byPin.get l.pin == some ⟨l.key, true⟩ &&
  (s.arc.byOrder.get l.order).any (fun o => o.valid C && o.order == l.order &&
    o.commitment == a.commitment && o.life == .active l.key) &&
  l.providers.all (fun p => p != 0 && l.archive != 0 && l.id != 0 &&
    (s.arc.byProvider.get (p, l.key)).isSome)

/-! ## Reverse indices -/

def dropProviders (t : Table (Nat × LocKey) Unit) (k : LocKey) (ps : List Nat) : Table (Nat × LocKey) Unit :=
  ps.foldl (fun t p => t.del (p, k)) t

def addProviders (t : Table (Nat × LocKey) Unit) (k : LocKey) (ps : List Nat) : Table (Nat × LocKey) Unit :=
  ps.foldl (fun t p => t.put (p, k) ()) t

/-- Retire the pin and order rows of a location. -/
def Arc.unbindPin (x : Arc) (l : Location) : Arc :=
  { x with byPin := x.byPin.put l.pin ⟨l.key, false⟩ }

def Arc.unbindOrder (x : Arc) (l : Location) (o : OrderRef) : Arc :=
  { x with byOrder := x.byOrder.put l.order { o with life := .retired l.key l.providers } }

/-- The pin and order rows of a stored location are its own and active. -/
def Arc.boundTo (C : Crypto) (x : Arc) (a : Archive) (l : Location) (k : LocKey) : Option OrderRef :=
  match x.byPin.get l.pin, x.byOrder.get l.order with
  | some r, some o =>
    if r.active && r.location == k && o.valid C && o.life == .active k && o.commitment == a.commitment then some o
    else none
  | _, _ => none

/-- `bind_location_reverse_indices`: what the previous location releases. -/
def Arc.release (C : Crypto) (x : Arc) (a : Archive) (l : Location) : Option Location → Option Arc
  | none => some x
  | some e => (x.boundTo C a e l.key).map fun o =>
    let y := if e.pin != l.pin then x.unbindPin { e with id := l.id, archive := l.archive } else x
    let z := if e.order != l.order then y.unbindOrder { e with id := l.id, archive := l.archive } o else y
    { z with byProvider := dropProviders z.byProvider l.key e.providers }

/-- A pin or order may be used by this location only, and only once. -/
def Arc.mayBind (C : Crypto) (x : Arc) (a : Archive) (l : Location) (e : Option Location) : Bool :=
  (match x.byPin.get l.pin with
   | none => true
   | some r => r.active && r.location == l.key && e.any (fun q => q.pin == l.pin)) &&
  (match x.binding C a l.order with
   | some .preLocation => true
   | some (.active k) => k == l.key && e == some l
   | _ => false)

def Arc.bindLocation (C : Crypto) (x : Arc) (l : Location) : Option Arc :=
  match x.byOrder.get l.order with
  | none => none
  | some o =>
    if ({ o with life := .active l.key } : OrderRef).valid C then
      some { x with
        byPin := x.byPin.put l.pin ⟨l.key, true⟩
        byOrder := x.byOrder.put l.order { o with life := .active l.key }
        byProvider := addProviders x.byProvider l.key l.providers }
    else none

def Arc.rebind (C : Crypto) (x : Arc) (a : Archive) (l : Location) (e : Option Location) : Option Arc :=
  if x.mayBind C a l e then (x.release C a l e).bind (fun y => y.bindLocation C l) else none

/-! ## AddMusubiArchiveLocationV1 -/

def insertLoc (n : Nat) (l : List Nat) : List Nat := if l.contains n then l else insertNat n l

/-- The archive listing the location. -/
def AddLocation.listed (a : Archive) (m : LocMsg) (e : Option Location) : Archive :=
  match e with
  | none => { a with locations := insertLoc m.location a.locations }
  | some _ => a

def AddLocation.location (s : State) (m : LocMsg) (ps : List Nat) (n : Nat) : Location :=
  ⟨m.location, m.archive, m.pin, m.order, ps, m.setDigest, m.renewAfter, m.expires, s.height, n,
    if minReplicas ≤ ps.length then .healthy else .degraded⟩

def AddLocation.write (s : State) (x : Arc) (a : Archive) (l : Location) (n : Nat) : State :=
  { s with arc := { x with
      locations := x.locations.put l.key l
      archives := x.archives.put l.archive { a with revision := n } } }

/-- The whole state change of an added or renewed location. -/
def AddLocation.plan (C : Crypto) (s : State) (a : Archive) (m : LocMsg) (e : Option Location) : Option State :=
  match s.locationProviders C (AddLocation.listed a m e) m.pin m.order m.setDigest m.expires,
    addMax u64Max a.revision 1 with
  | some ps, some n =>
    if !(AddLocation.location s m ps n).valid then none else
    match s.arc.rebind C a (AddLocation.location s m ps n) e with
    | none => none
    | some x =>
      if !({ AddLocation.listed a m e with revision := n } : Archive).valid C then none else
      (AddLocation.write s x (AddLocation.listed a m e) (AddLocation.location s m ps n) n).refreshLocation C m.key
  | _, _ => none

def AddLocation.existing (a : Archive) (m : LocMsg) (l : Location) : Guards :=
  [(l.state != .retired, .policy), (l.key == m.key, .policy), (a.locations.contains m.location, .policy),
   (decide (a.locations.length ≤ maxLocations), .policy)]

/-- An exact retry is validated and changes nothing. -/
def AddLocation.isReplay (m : LocMsg) (e : Option Location) : Bool := e.any m.matches_

def AddLocation.exec (C : Crypto) (a : AccountId) (m : LocMsg) : Prog State Unit := do
  let w ← view
  require m.valid .malformed
  let r ← expect (w.fam.arc.archives.get m.archive) .notFound
  checkAll [(r.valid C && r.id == m.archive, .policy), (w.fam.manager r a, .unauthorized)]
  checkAll (((w.fam.arc.locations.get m.key).map (AddLocation.existing r m)).getD [])
  if AddLocation.isReplay m (w.fam.arc.locations.get m.key) then
    require ((w.fam.arc.locations.get m.key).any (w.fam.replayOk C r)) .policy
  else do
    require (r.revision == m.expected) .policy
    require ((w.fam.arc.locations.get m.key).isSome || decide (r.locations.length < maxLocations)) .policy
    let s ← expect (AddLocation.plan C w.fam r m (w.fam.arc.locations.get m.key)) .policy
    setFam s

/-- Replay, or a planned change at the expected revision. -/
def AddLocation.Result (C : Crypto) (r : Archive) (m : LocMsg) (w w' : W) : Prop :=
  if AddLocation.isReplay m (w.fam.arc.locations.get m.key) then
    (w.fam.arc.locations.get m.key).any (w.fam.replayOk C r) = true ∧ w' = w
  else r.revision = m.expected ∧
    ((w.fam.arc.locations.get m.key).isSome || decide (r.locations.length < maxLocations)) = true ∧
    ∃ s, AddLocation.plan C w.fam r m (w.fam.arc.locations.get m.key) = some s ∧ w' = { w with fam := s }

theorem AddLocation.ok_iff (C : Crypto) (a : AccountId) (m : LocMsg) (w w' : W) :
    (AddLocation.exec C a m).run w = .ok ((), w') ↔ m.valid = true ∧
      ∃ r, w.fam.arc.archives.get m.archive = some r ∧
        Guards.hold [(r.valid C && r.id == m.archive, .policy), (w.fam.manager r a, .unauthorized)] ∧
        Guards.hold (((w.fam.arc.locations.get m.key).map (AddLocation.existing r m)).getD []) ∧
        AddLocation.Result C r m w w' := by
  unfold AddLocation.Result
  simp only [AddLocation.exec, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, checkAll_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hv, rfl⟩, r, _, ⟨hr, rfl⟩, _, _, ⟨hg, rfl⟩, _, _, ⟨he, rfl⟩, h⟩
    refine ⟨hv, r, hr, hg, he, ?_⟩
    split at h
    · rename_i hc; rw [if_pos hc]; exact require_ok_iff.1 h
    · rename_i hc
      rw [if_neg hc]
      simp only [bind_ok_iff, require_ok_iff, expect_ok_iff, setFam_ok_iff, beq_iff_eq] at h
      obtain ⟨_, _, ⟨h1, rfl⟩, _, _, ⟨h2, rfl⟩, s, _, ⟨h3, rfl⟩, h4⟩ := h
      exact ⟨h1, h2, s, h3, h4⟩
  · rintro ⟨hv, r, hr, hg, he, h⟩
    refine ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨hv, rfl⟩, r, w, ⟨hr, rfl⟩, (), w, ⟨hg, rfl⟩, (), w, ⟨he, rfl⟩, ?_⟩
    split at h
    · rename_i hc; rw [if_pos hc]; exact require_ok_iff.2 h
    · rename_i hc
      rw [if_neg hc]
      obtain ⟨h1, h2, s, h3, h4⟩ := h
      simp only [bind_ok_iff, require_ok_iff, expect_ok_iff, setFam_ok_iff, beq_iff_eq]
      exact ⟨(), w, ⟨h1, rfl⟩, (), w, ⟨h2, rfl⟩, s, w, ⟨h3, rfl⟩, h4⟩

theorem AddLocation.within (C : Crypto) (a : AccountId) (m : LocMsg) :
    (AddLocation.exec C a m).Within Effects.tables := by
  unfold AddLocation.exec; effects [checkAll_within]

theorem AddLocation.authority {C a m} {w w' : W} (h : (AddLocation.exec C a m).run w = .ok ((), w')) :
    ∃ r, w.fam.arc.archives.get m.archive = some r ∧ w.fam.manager r a = true := by
  obtain ⟨_, r, hr, hg, _⟩ := (ok_iff ..).1 h
  exact ⟨r, hr, hg.nth 1 rfl⟩

end Iroha.Isi.Musubi
