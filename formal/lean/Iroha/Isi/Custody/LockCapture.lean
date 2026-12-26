import Iroha.Core.Catalog

/-! Native escrow capture, shared by lock, marketplace and conditional escrow.
The input selections and published descriptor table are the canonical runtime tables.
The descriptor projection retains dependency kinds, interface targets, namespaces and profile IDs.
Content addresses and the canonical opening digest are represented by natural numbers. -/

namespace Iroha.Isi.Custody.Capture

inductive Kind where
  | marketplace | conditional | lock | controlled | orderbook
  deriving DecidableEq, Inhabited

def wires (k : Kind) : List String := match k with
  | .marketplace => ["AcceptAssetEscrow", "CancelAssetEscrow", "MarkEscrowPaymentSent",
      "OpenAssetEscrow", "OpenEscrowDispute", "ReleaseAssetEscrow", "ResolveEscrowDispute"].map
      ("iroha.instruction.v1::escrow::" ++ ·)
  | .conditional => ["AttestEscrowCondition", "ExpireConditionalEscrow", "OpenConditionalEscrow"].map
      ("iroha.instruction.v1::escrow::" ++ ·)
  | .lock => ["CancelAssetLock", "DrawdownAssetLock", "ExpireAssetLock", "OpenAssetLock"].map
      ("iroha.instruction.v1::escrow::" ++ ·)
  | .controlled => ["cancel", "drawdown", "expire", "open"].map ("iroha.asset.lock.controlled." ++ · ++ ".v1")
  | .orderbook => ["CancelSorafsOrderbookOrder", "MaintainSorafsOrderbook", "MatchSorafsOrderbook",
      "RecordSorafsOrderbookSettlementReceipt", "SubmitSorafsOrderbookOrder"].map
      ("iroha.instruction.v1::sorafs::" ++ ·)

inductive Tag where
  | kernel | commitment | services | storage | host | interface | implementation | migration
  | event | permission | parameter
  deriving DecidableEq, Inhabited

structure Descriptor where
  tag : Tag
  deps : List (Tag × Nat)
  wire : String := ""
  targets : List Nat := []
  namespaceName : String := ""
  services : Nat := 0
  abiVersion : Nat := 0
  abiHash : Nat := 0
  deriving Inhabited

structure Binding where
  wire : String
  interface : Nat
  implementation : Nat
  deriving DecidableEq, Inhabited

structure Profiles where
  kernel : Nat
  commitment : Nat
  services : Nat
  deriving DecidableEq, Inhabited

inductive Restriction where
  | deprecated | closed (fromHeight : Nat) | completion (fromHeight : Nat) | disabled (fromHeight : Nat)
  deriving DecidableEq, Inhabited

structure Selection where
  profiles : Profiles
  active : List Nat
  installed : List Nat
  bindings : List Binding
  restrictions : List (Nat × Restriction)
  deriving Inhabited

structure Runtime where
  canonical : Selection
  actual : Selection
  definitions : List (Nat × Descriptor)
  height : Nat
  /-- Compiled service profile to the optional native service reference hash.
  Missing outer row includes a compiled descriptor of the wrong kind. -/
  serviceCatalog : Nat → Option (Option Nat)
  expectedService : Nat
  /-- Compiled non-implicit profile ABI hashes, paired with the exact descriptor ID for C10 ABI V1. -/
  namedProfiles : List (Nat × Option Nat)
  c10Services : Nat → Option (Option Nat)
  expectedC10 : Nat

structure Closure where
  profiles : Profiles
  hosts : List Nat
  terminal : List Binding
  defaultImpl : Option Nat
  nested : List Binding
  deriving DecidableEq, Inhabited

structure Retained where
  kind : Kind
  opening : Nat
  capture : Closure
  deriving DecidableEq, Inhabited

/-- Optional kind enforces the row kind and reserved namespace jointly. -/
structure Row where
  kind : Option Kind
  live : Bool
  opening : Option Nat
  deriving Inhabited

private def lookup (rt : Runtime) (id : Nat) := rt.definitions.lookup id
private def bound (s : Selection) (wire : String) := s.bindings.find? (·.wire == wire)
private def blocked (s : Selection) (id height : Nat) : Bool :=
  match s.restrictions.lookup id with
  | some (.closed h) | some (.completion h) | some (.disabled h) => h ≤ height
  | _ => false

def enabled (rt : Runtime) : Option Bool := do
  let service ← rt.serviceCatalog rt.canonical.profiles.services
  match service with
  | none => return false
  | some h => guard (h == rt.expectedService); return true

private def rootIds (p : Profiles) := [p.kernel, p.commitment, p.services]
private def ends (b : Binding) := [b.interface, b.implementation]

/-- Each wave includes every typed dependency and, on initial discovery, a bound interface's
implementation. After at most one expansion per published definition, all successors of the last
published definition are present, including any missing dependency. -/
private def closureIds (rt : Runtime) (follow : Bool) (seeds : List Nat) : List Nat :=
  let expand (seen : List Nat) :=
    (seen ++ seen.flatMap (fun id =>
      match lookup rt id with
      | none => []
      | some d =>
        let more := if follow && d.tag == .interface then
          ((bound rt.canonical d.wire).filter (·.interface == id)).toList.map (·.implementation)
          else []
        more ++ d.deps.map Prod.snd)).eraseDups
  (List.range rt.definitions.length).foldl (fun xs _ => expand xs) seeds.eraseDups

private def create (rt : Runtime) (k : Kind) : Option Closure := do
  let s := rt.canonical
  let terminal ← (wires k).mapM fun wire => do
    let b ← bound s wire
    guard (!blocked s b.interface rt.height && !blocked s b.implementation rt.height)
    return b
  let hosts := s.active.filter (fun id => ((lookup rt id).map (·.tag)) == some .host)
  let seen := closureIds rt true (terminal.flatMap ends ++ hosts)
  guard (seen.all (fun id => (lookup rt id).isSome))
  let reached := s.bindings.filter (fun b => terminal.contains b ||
    (seen.contains b.interface && (lookup rt b.interface).any (fun d => d.tag == .interface && d.wire == b.wire)))
  let counts := (reached.map (·.implementation)).eraseDups.map (fun id =>
    (id, reached.countP (·.implementation == id)))
  let winner := counts.foldl (fun best p =>
    if (best : Option (Nat × Nat)).all (fun b => p.2 > b.2 || (p.2 == b.2 && p.1 < b.1))
    then some p else best) none
  let defaultImpl := winner.map Prod.fst
  let nested := reached.filter (fun b => some b.implementation != defaultImpl && !terminal.contains b)
  guard (nested.length ≤ 64)
  return ⟨s.profiles, hosts, terminal, defaultImpl, nested⟩

private def implementation (rt : Runtime) (c : Closure) (wire : String) (id : Nat) : Option Nat := do
  if let some b := (c.terminal ++ c.nested).find? (·.wire == wire) then
    guard (b.interface == id)
    return b.implementation
  let imp ← c.defaultImpl
  let d ← lookup rt imp
  guard (d.tag == .implementation && d.targets.contains id)
  return imp

private def noDisable (s : Selection) (id : Nat) : Bool :=
  match s.restrictions.lookup id with
  | some (.disabled _) => false
  | _ => true

private def has (s : Selection) (id : Nat) :=
  s.active.contains id || s.installed.contains id || (rootIds s.profiles).contains id

private def increasing {α : Type} [LT α] [DecidableLT α] (l : List α) : Bool :=
  decide (l.Pairwise (· < ·))

/-- Checks the capture's format, scoped selection construction, closure consistency and the
actual execution's preservation of scoped dependencies and interface bindings. -/
def execution (rt : Runtime) (c : Closure) : Bool := Id.run do
  let cur := rt.canonical
  let actual := rt.actual
  if c.terminal.isEmpty || c.terminal.length > 16 || !increasing (c.terminal.map Binding.wire) ||
     c.nested.length > 64 || !increasing (c.nested.map Binding.wire) ||
     c.nested.any (fun n => c.terminal.any (·.wire == n.wire)) || !increasing c.hosts then return false
  if c.profiles != cur.profiles then return false
  let ids := closureIds rt false (rootIds c.profiles ++ c.hosts ++ c.defaultImpl.toList ++
    (c.terminal ++ c.nested).flatMap ends)
  let tag (id : Nat) := (lookup rt id).map (·.tag)
  if tag c.profiles.kernel != some .kernel || tag c.profiles.commitment != some .commitment ||
      tag c.profiles.services != some .services then return false
  let stor := ids.filter (fun id => tag id == some .storage)
  let active := ids.filter (fun id => !(tag id).any (fun t => [.kernel,.services,.commitment,.storage].contains t))
  let selected := fun id => stor.contains id || active.contains id
  if !(stor.map (fun id => ((lookup rt id).map (·.namespaceName)).getD "")).Nodup then return false
  if !(active.filterMap (fun id => ((lookup rt id).filter (·.tag == .interface)).map (·.wire))).Nodup then return false
  for id in ids do
    let some d := lookup rt id | return false
    if d.tag == .storage && !cur.installed.contains id then return false
    if active.contains id then
      if !cur.active.contains id then return false
      if [.implementation,.migration].contains d.tag && d.services != c.profiles.services then return false
      if !d.deps.all (fun (k,i) => tag i == some k && (selected i || (rootIds c.profiles).contains i)) then return false
      if d.tag == .interface then
        let some imp := implementation rt c d.wire id | return false
        if !active.contains imp || !(lookup rt imp).any (fun desc =>
            desc.tag == .implementation && desc.targets.contains id) then return false
    if (cur.restrictions.lookup id).isSome && !selected id then return false
  if c.profiles != actual.profiles then return false
  for id in ids do
    if (selected id || (rootIds c.profiles).contains id) && noDisable cur id &&
        !(has actual id && noDisable actual id) then return false
    if let some d := lookup rt id then
      if d.tag == .interface then
        if let some imp := implementation rt c d.wire id then
          if bound actual d.wire != some ⟨d.wire,id,imp⟩ then return false
  return true

private def namedProfile (rt : Runtime) (id : Nat) : Bool :=
  (lookup rt id).any (fun d => d.tag == .host && d.abiVersion == 1 &&
    rt.namedProfiles.any (fun (hash,required) => hash == d.abiHash &&
      required.all (fun expected => id == expected &&
        rt.c10Services rt.actual.profiles.services == some (some rt.expectedC10))))

def prepare (rt : Runtime) (prior : Option Row) (old : Option Retained) (candidate : Row)
    (kind : Kind) : Option (Option Retained) := do
  if !(← enabled rt) then return none
  guard (candidate.live && candidate.kind == some kind && prior.isNone && old.isNone)
  let c ← create rt kind
  guard (c.hosts.all (fun h => !namedProfile rt h || !blocked rt.actual h rt.height))
  guard (execution rt c)
  let digest ← candidate.opening
  return some ⟨kind,digest,c⟩

def guardExisting (rt : Runtime) (prior : Option Row) (old : Option Retained) : Option Unit := do
  if !(← enabled rt) then return
  let row ← prior
  let recd ← old
  guard (row.live && row.kind == some recd.kind)
  let digest ← row.opening
  guard (digest == recd.opening && execution rt recd.capture)

protected def guard (rt : Runtime) (prior : Option Row) (old : Option Retained) : Bool :=
  (guardExisting rt prior old).isSome

def write (rt : Runtime) (prior : Option Row) (old : Option Retained) (candidate : Row)
    (prepared : Option (Option Retained)) : Option (Option Retained) := do
  if !(← enabled rt) then
    guard (prepared.join).isNone
    return old
  match prior with
  | none =>
    let recd ← (prepared.join)
    guard candidate.live
    let digest ← candidate.opening
    guard (recd.opening == digest && candidate.kind == some recd.kind && old.isNone)
    guard (execution rt recd.capture)
    return some recd
  | some prev =>
    guard prepared.isNone
    let prevDigest ← prev.opening
    let nextDigest ← candidate.opening
    guard (prevDigest == nextDigest)
    if !prev.live then
      guard (!candidate.live && old.isNone)
      return old
    let recd ← old
    guard (recd.opening == prevDigest && prev.kind == some recd.kind && execution rt recd.capture)
    return if candidate.live then old else none

/-- Publication of a terminal row drops its selected capture in both previous-status cases. -/
theorem terminal_drops_capture (rt : Runtime) (prior candidate : Row) (old next : Option Retained)
    (hs : enabled rt = some true) (ht : candidate.live = false)
    (h : write rt (some prior) old candidate none = some next) : next = none := by
  cases hp : prior.opening <;> cases hc : candidate.opening <;> cases hl : prior.live <;>
    cases old <;> simp_all [write, guard, pure, failure, Bool.and_eq_true]
  all_goals repeat first | split at h <;> simp_all | exact h.symm
end Iroha.Isi.Custody.Capture
