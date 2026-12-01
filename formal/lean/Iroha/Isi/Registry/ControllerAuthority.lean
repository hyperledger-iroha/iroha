import Iroha.Isi.Registry.LifecycleNamespace

/-! The common Initial-executor authority gate for AddSignatory, RemoveSignatory, and
SetAccountQuorum. A malformed live continuity record aborts the check before token delegation.
This is an admission component. The native rekey that follows has separate state effects.
-/

namespace Iroha.Isi.Registry.Controller
open LifecycleNamespace (Directory ensureE someE)

structure Alias where
  label : String
  domainPart : Option String
  space : Nat
  deriving DecidableEq

structure History where
  label : Alias
  active : AccountId
  previous : List AccountId
  /-- True denotes AccountIdRekey and false denotes AliasReassignment. -/
  isRekey : List Bool

structure AliasLease where
  version : Nat
  suffix : Nat
  normalizedLabel : String
  nameHash : Nat
  owner : AccountId
  tombstone : Bool
  frozenUntil : Option Nat
  expires : Nat
  grace : Nat
  redemption : Nat

structure AuthorityState where
  height : UInt64
  committedHashes : List Nat
  directory : Directory
  /-- Checked construction and canonical spelling of AccountAliasName. -/
  aliasLiteral : Alias → String → Option String
  leases : Nat → Option (Option AliasLease)
  bound : Alias → Option AccountId
  rekeys : Alias → Option History
  aliasIndex : AccountId → List Alias

def leaseOwner (s : AuthorityState) (label : Alias) : Except Err (Option AccountId) := do
  let some space ← LifecycleNamespace.reverse s.directory label.space | return none
  let literal ← someE (s.aliasLiteral label space) .malformed
  let hash := s.directory.selectorHash 1 0x1001 literal
  let some bytes := s.leases hash | return none
  let row ← someE bytes .malformed
  ensureE (row.version == 1 && row.suffix == 0x1001 && row.normalizedLabel == literal && row.nameHash == hash)
    .malformed
  let now := s.directory.now
  if row.tombstone || row.frozenUntil.any (now < ·) ||
      now ≥ row.redemption || now ≥ row.grace || now ≥ row.expires then return none
  return some row.owner

def suffix (h : History) : List AccountId :=
  ((h.previous.zip h.isRekey).reverse.takeWhile (·.2)).reverse.map Prod.fst

/-- A lookup may add a new active target, but cannot replace an existing, different one. -/
def aliasCandidate (s : AuthorityState) (l : Ledger) (requested : AccountId)
    (used : Nat) (label : Alias) : Except Err (Nat × Option AccountId) := do
  let work := used + 1
  ensureE (work ≤ 4096) .policy
  let some active ← leaseOwner s label | return (work, none)
  let some owner := s.bound label | return (work, none)
  let some h := s.rekeys label | return (work, none)
  if owner != h.active || owner != active || !l.account owner then return (work, none)
  ensureE (h.label == label && h.active == active) .policy
  let work := work + h.previous.length
  ensureE (work ≤ 4096) .policy
  ensureE (h.previous.length == h.isRekey.length) .policy
  let previous := suffix h
  -- The loop rejects each active, repeated or still-registered predecessor.
  ensureE (!previous.contains active && previous.Nodup && previous.all (fun old => !l.account old)) .policy
  if requested != active && !previous.contains requested then return (work, none)
  return (work, some active)

def visitAlias (s : AuthorityState) (l : Ledger) (requested : AccountId)
    (acc : Nat × Option AccountId) (label : Alias) : Except Err (Nat × Option AccountId) := do
  let (work, found) ← aliasCandidate s l requested acc.1 label
  match acc.2, found with
  | some old, some active =>
    if old != active then throw .policy else return (work, some old)
  | old, next => return (work, old.or next)

def resolve (s : AuthorityState) (l : Ledger) (a : AccountId) : Except Err (Option AccountId) := do
  let start := if l.account a then some a else none
  let result ← (s.aliasIndex a).foldlM (visitAlias s l a) (0, start)
  return result.2

def sameLineage (s : AuthorityState) (l : Ledger) (a target : AccountId) : Except Err Bool := do
  if a == target then return true
  let some owner ← resolve s l a | return false
  let some active ← resolve s l target | return false
  return owner == active

def token (a : AccountId) : Perm := ⟨"CanReplaceAccountController", [a.id]⟩
def genesis (s : AuthorityState) := s.height == 1 && s.committedHashes.isEmpty

def check (a target : AccountId) : Prog AuthorityState Unit := do
  let w ← view
  if genesis w.fam then return ()
  match sameLineage w.fam w.ledger a target with
  | .error e => fail e
  | .ok true => pure ()
  | .ok false =>
    require (w.ledger.account a) .notFound
    requirePerm a (token target)

def Authorized (w : World AuthorityState) (a target : AccountId) : Prop :=
  genesis w.fam = true ∨ sameLineage w.fam w.ledger a target = .ok true ∨
    (sameLineage w.fam w.ledger a target = .ok false ∧ w.ledger.account a = true ∧
      w.authz.holds a (token target) = true)

theorem check_ok (a target : AccountId) (w w' : World AuthorityState) {u : Unit} :
    (check a target).run w = .ok (u,w') ↔ Authorized w a target ∧ w' = w := by
  cases u
  cases hg : genesis w.fam <;> cases hl : sameLineage w.fam w.ledger a target with
  | error e => isi_ok [check, Authorized, hg, hl, ite_true, ite_false] <;> simp
  | ok b =>
    cases b <;> cases ha : w.ledger.account a <;> cases ht : w.authz.holds a (token target) <;>
      isi_ok [check, Authorized, hg, hl, ha, ht] <;> simp_all <;> exact eq_comm

theorem check_within (a target : AccountId) : (check a target).Within Effects.none := by
  unfold check; effects

private theorem error_bind (e : Err) (f : α → Except Err β) :
    ((Except.error e : Except Err α) >>= f) = .error e := rfl
private theorem ok_bind (v : α) (f : α → Except Err β) :
    (Except.ok v >>= f) = f v := rfl
private theorem error_map (e : Err) (f : α → β) :
    f <$> (Except.error e : Except Err α) = .error e := rfl
private theorem ok_map (v : α) (f : α → β) : f <$> (Except.ok v : Except Err α) = .ok (f v) := rfl
private theorem ok_pure (v : α) : (pure v : Except Err α) = .ok v := rfl
attribute [local simp] error_bind ok_bind error_map ok_map ok_pure

private theorem visit_preserves {s l a acc label out b}
    (h : visitAlias s l a acc label = .ok out) (old : acc.2 = some b) : out.2 = some b := by
  cases e : aliasCandidate s l a acc.1 label with
  | error _ => simp [visitAlias, e] at h
  | ok pair =>
    obtain ⟨work, found⟩ := pair
    cases found with
    | none => simp [visitAlias, e, old] at h; cases h; rfl
    | some x =>
      by_cases eqx : b = x
      · simp [visitAlias, e, old, eqx] at h; cases h; simp [eqx]
      · simp [visitAlias, e, old, eqx] at h

private theorem scan_preserves (s l a) (ls : List Alias) (acc out : Nat × Option AccountId) {b}
    (h : ls.foldlM (visitAlias s l a) acc = .ok out) (old : acc.2 = some b) : out.2 = some b := by
  induction ls generalizing acc with
  | nil => cases h; exact old
  | cons x xs ih =>
    simp only [List.foldlM_cons] at h
    cases e : visitAlias s l a acc x with
    | error err => simp [e] at h
    | ok new => exact ih new (by simpa [e] using h) (visit_preserves e old)

/-- A currently registered account can only resolve to itself. -/
theorem registered_resolves_to_self {s l a found} (exists_ : l.account a = true)
    (h : resolve s l a = .ok found) : found = some a := by
  simp only [resolve, exists_, if_true] at h
  cases e : (s.aliasIndex a).foldlM (visitAlias s l a) (0,some a) with
  | error err => simp [e] at h
  | ok result =>
    have hb := scan_preserves s l a _ _ _ e rfl
    simpa [e, hb, eq_comm] using h

/-- Two distinct live accounts cannot acquire each other's controller authority via aliases. -/
theorem distinct_live_requires_token {a target w w'}
    (h : (check a target).run w = .ok ((),w')) (nonGenesis : genesis w.fam = false)
    (aa : w.ledger.account a = true) (at_ : w.ledger.account target = true) (ne : a ≠ target) :
    w.authz.holds a (token target) = true := by
  obtain ⟨hg | hl | ⟨_,_,ht⟩, _⟩ := (check_ok ..).1 h
  · simp [hg] at nonGenesis
  · simp only [sameLineage, beq_iff_eq, if_neg ne] at hl
    cases ha : resolve w.fam w.ledger a with
    | error e => simp [ha] at hl
    | ok oa =>
      have pa := registered_resolves_to_self aa ha
      cases ht : resolve w.fam w.ledger target with
      | error e => simp [ha, pa, ht] at hl
      | ok ot =>
        have pt := registered_resolves_to_self at_ ht
        simp [ha, ht, pa, pt, ne] at hl
  · exact ht

end Iroha.Isi.Registry.Controller
