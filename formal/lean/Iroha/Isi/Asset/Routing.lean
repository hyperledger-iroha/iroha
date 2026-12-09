import Iroha.Isi.Asset.Checked

/-! Ambient numeric balance routing, including home provenance, both route fields, authoritative
SNS lease and rekey lookup, and account/UAID hint discovery. Text normalization, canonical
decoding and name hashes are the only opaque operations in directory lookup. Lists for maps or
sets follow native key iteration order. -/
namespace Iroha.Isi.Asset.Routing

abbrev universal : DataSpaceId := ⟨0⟩
abbrev Domain := String × String

structure Alias where
  label : String
  domain : Option String
  space : DataSpaceId
  deriving DecidableEq, Inhabited

structure Selector where
  version : Nat
  suffix : Nat
  label : String
  deriving DecidableEq, Inhabited

structure Lease where
  selector : Selector
  nameHash : Nat
  owner : AccountId
  tombstoned : Bool
  frozenUntil : Option Nat
  expires : Nat
  graceEnds : Nat
  redemptionEnds : Nat
  /-- Original metadata is absent or decodes to the exact u64, or fails to decode. -/
  numericId : Option (Option DataSpaceId)

def Lease.active (r : Lease) (ms : Nat) :=
  !r.tombstoned && r.frozenUntil.all (· ≤ ms) && ms < r.redemptionEnds && ms < r.graceEnds && ms < r.expires

structure State where
  worldRoute : Option DataSpaceId := none
  txRoute : Option DataSpaceId := none
  restricted : AssetDefId → Bool := fun _ => false
  domainHome : AssetDefId → Option Domain := fun _ => none
  directHome : AssetDefId → Option (Nat × DataSpaceId) := fun _ => none
  liveIncarnation : AssetDefId → Option Nat := fun _ => none
  worldCatalog : List (DataSpaceId × String) := []
  txCatalog : List (DataSpaceId × String) := []
  nowMs : Nat := 0
  indexedAliases : AccountId → List Alias := fun _ => []
  primaryAlias : AccountId → Option Alias := fun _ => none
  indexedOwner : Alias → Option AccountId := fun _ => none
  rekeyOwner : Alias → Option AccountId := fun _ => none
  uaid : AccountId → Option Nat := fun _ => none
  uaidBindings : Nat → List (DataSpaceId × List AccountId) := fun _ => []
  /-- Entries under the SNS data space prefix, with original key hash and decoded row. -/
  spaceLeases : List (Nat × Option Lease) := []
  accountLease : Nat → Option (Option Lease) := fun _ => none
  selectorHash : Selector → Nat
  deriveSpace : String → Option DataSpaceId
  /-- Canonical IDNA/name codec shared by account alias segments. -/
  canonicalName : String → Option String

def byId (catalog : List (DataSpaceId × String)) (id : DataSpaceId) :=
  (catalog.find? (fun p => p.1 == id)).map Prod.snd

def byName (catalog : List (DataSpaceId × String)) (name : String) :=
  (catalog.find? (fun p => p.2 == name)).map Prod.fst

def home (s : State) (d : AssetDefId) : Except Err (Option DataSpaceId) := do
  if let some (inc, ds) := s.directHome d then
    check (ds != universal && inc > 1 && inc % 2 == 1 && s.liveIncarnation d == some inc)
    check (s.domainHome d).isNone
    return some ds
  if let some (_,label) := s.domainHome d then
    return if label.toLower == "universal" then some universal else byName s.worldCatalog label
  check (!s.restricted d)
  return some universal

def route (s : State) := s.txRoute.orElse fun _ => s.worldRoute

def assetHint (s : State) (k : AssetKey) : Option DataSpaceId :=
  match k.scope with
  | .global => route s
  | .dataspace ds => some ds

def authoritative (s : State) (l : Ledger) (d : AssetDefId) : Except Err Unit := do
  let _ ← lookup (l.spec d)
  if !s.restricted d then
    let h := (← home s d).getD universal
    check ((route s).all fun ds => ds == h || ds == universal)

def resolve (s : State) (l : Ledger) (k : AssetKey) (hint : Option DataSpaceId := none) :
    Except Err AssetKey := do
  let _ ← lookup (l.spec k.definition)
  let req := match k.scope with | .global => none | .dataspace d => some d
  if s.restricted k.definition then
    if let some h := (← home s k.definition).filter (· != universal) then
      check (req.all (· == h) && hint.all (· == h))
      check (s.worldRoute.all (· == h))
      return {k with scope := .dataspace h}
    let compatible := req.filter fun x => s.worldRoute.all (fun r => r == universal || r == x)
    let ds ← lookup ((hint.orElse fun _ => compatible).orElse fun _ => s.worldRoute) .policy
    check (req.all (· == ds))
    return {k with scope := .dataspace ds}
  check req.isNone
  return {k with scope := .global}

def aliases (s : State) (l : Ledger) (a : AccountId) : List Alias :=
  let indexed := s.indexedAliases a
  let primary := if l.account a then s.primaryAlias a else none
  indexed ++ ((primary.filter fun x => !indexed.contains x).toList)

def spaceAlias (s : State) (id : DataSpaceId) : Except Err (Option String) := do
  let mut resolved := byId s.txCatalog id
  check (resolved.all (·.utf8ByteSize ≤ 255))
  for (key,raw) in s.spaceLeases do
    let r ← lookup raw .malformed
    check (r.selector.label.utf8ByteSize ≤ 255)
    check (r.selector.suffix == 0x1003 && r.nameHash == s.selectorHash r.selector && key == r.nameHash)
    if r.active s.nowMs then
      let dyn ← match r.numericId with
        | some field => lookup field .malformed
        | none => lookup (s.deriveSpace r.selector.label) .policy
      if let some stat := byName s.txCatalog r.selector.label then
        check (stat == dyn || (stat != id && dyn != id))
      if dyn == id then
        check (resolved.all (· == r.selector.label))
        resolved := some r.selector.label
  return resolved

def segment (s : State) (x : String) (dots : Bool) : Except Err String := do
  check (!x.isEmpty && (dots || !x.contains '.'))
  lookup (s.canonicalName x) .malformed

def activeAlias (s : State) (l : Ledger) (a : Alias) : Except Err (Option AccountId) := do
  let some ds ← spaceAlias s a.space | return none
  let label ← segment s a.label true
  let domain ← a.domain.mapM fun d => segment s d false
  let space ← segment s ds false
  let sel : Selector := ⟨1,0x1001,label ++ "@" ++ (domain.map (· ++ ".")).getD "" ++ space⟩
  let nameHash := s.selectorHash sel
  let some raw := s.accountLease nameHash | return none
  let r ← lookup raw .malformed
  check (r.selector == sel && r.nameHash == nameHash)
  if r.active s.nowMs && s.indexedOwner a == some r.owner && s.rekeyOwner a == some r.owner &&
      l.account r.owner then return some r.owner
  return none

def uniqueHint (s : State) (l : Ledger) (a : AccountId) : Except Err (Option DataSpaceId) := do
  check (l.account a) .notFound
  let mut ds := []
  for x in aliases s l a do
    if (← activeAlias s l x) == some a && x.space != universal then ds := x.space :: ds
  if let some uid := s.uaid a then
    for (space, roster) in s.uaidBindings uid do
      if space != universal && roster.contains a then ds := space :: ds
  check (ds.all (fun x => some x == ds.head?))
  return ds.head?

def explicitHint (s : State) (d : DataSpaceId) : Except Err (Option DataSpaceId) := do
  check ((route s).all (fun r => r == universal || r == d))
  return some d

def sourceHint (s : State) (l : Ledger) (k : AssetKey) : Except Err (Option DataSpaceId) := do
  if let .dataspace d := k.scope then return ← explicitHint s d
  let r := route s
  if r.any (· != universal) then return r
  let _ ← lookup (l.spec k.definition)
  if s.restricted k.definition then
    if let some d := (← home s k.definition).filter (· != universal) then return some d
  return (← uniqueHint s l k.account).orElse (fun _ => r)

def destinationHint (s : State) (l : Ledger) (k : AssetKey) : Except Err (Option DataSpaceId) := do
  if let .dataspace d := k.scope then return ← explicitHint s d
  let h ← uniqueHint s l k.account
  check ((route s).all (fun r => r == universal || h.all (· == r)))
  return h.orElse (fun _ => route s)

def destinationFor (s : State) (l : Ledger) (src : Scope) (dst : AssetKey) : Except Err (Option DataSpaceId) := do
  if let .dataspace ds := src then
    if ds == universal then return some universal
    let h ← destinationHint s l dst
    if dst.scope != .global || h.any (· != universal) then return h
    return some ds
  destinationHint s l dst

def transferKeys (s : State) (l : Ledger) (src dst : AssetKey) : Except Err (AssetKey × AssetKey) := do
  authoritative s l src.definition
  let src ← resolve s l src (← sourceHint s l src)
  let dst ← resolve s l dst (← destinationFor s l src.scope dst)
  return (src,dst)

/-- The public ambient resolver can only choose a new partition. -/
theorem resolve_preserves_identity {s l k hint r} (h : resolve s l k hint = .ok r) :
    r.account = k.account ∧ r.definition = k.definition := by
  unfold resolve at h
  simp only [bind, Except.bind, pure, Except.pure, check, lookup] at h
  repeat' first | split at h | contradiction | cases h; exact ⟨rfl,rfl⟩

end Iroha.Isi.Asset.Routing
