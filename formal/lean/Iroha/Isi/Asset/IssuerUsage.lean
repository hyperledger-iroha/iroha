import Iroha.Isi.Asset.Routing

/-! Issuer subject bindings, domain overlays and Space Directory capability evaluation.
Asset movements request no program, method or role. A matching deny ends evaluation and
the last matching allowance determines the quantitative bound. -/
namespace Iroha.Isi.Asset.IssuerUsage

structure Binding where
  domains : List Routing.Domain
  spaces : List DataSpaceId

structure Policy where
  mustBind : Bool := false
  bindings : AccountId → Option Binding := fun _ => none

structure DomainPolicy where
  allow : List AssetDefId := []
  deny : List AssetDefId := []

def DomainPolicy.permits (p : DomainPolicy) (d : AssetDefId) :=
  !p.deny.contains d && (p.allow.isEmpty || p.allow.contains d)

inductive Effect where
  | deny
  | allow (maxAmount : Option Nat)
  deriving DecidableEq

structure Rule where
  space : Option DataSpaceId
  program : Option Nat
  method : Option Nat
  asset : Option AssetDefId
  role : Option Nat
  effect : Effect

def Rule.applicable (r : Rule) (ds : DataSpaceId) (d : AssetDefId) :=
  r.space.all (· == ds) && r.program.isNone && r.method.isNone && r.asset.all (· == d) && r.role.isNone

structure Manifest where
  activated : Option Nat
  expired : Option Nat
  revoked : Option Nat
  space : DataSpaceId
  start : Nat
  expiry : Option Nat
  rules : List Rule

structure State where
  height : Nat
  /-- Outer absence is missing metadata. Inner absence is a canonical JSON decode failure. -/
  policy : AssetDefId → Option (Option Policy)
  domains : Routing.Domain → Bool
  domainPolicy : Routing.Domain → Option (Option DomainPolicy)
  manifests : Nat → DataSpaceId → Option Manifest

def decodeDefault (r : Option (Option α)) (fallback : α) : Except Err α :=
  match r with
  | none => .ok fallback
  | some v => lookup v .malformed

def aliasDomain (s : Routing.State) (a : Routing.Alias) : Except Err (Option Routing.Domain) := do
  let some d := a.domain | return none
  let ds ← lookup (Routing.byId s.txCatalog a.space) .policy
  let x ← lookup (s.canonicalName d) .malformed
  check (!x.contains '.')
  let y ← lookup (s.canonicalName ds) .malformed
  check (!y.contains '.')
  return some (x,y)

def checkDomains (s : State) (r : Routing.State) (l : Ledger) (d : AssetDefId)
    (a : AccountId) (b : Binding) : Except Err Unit := do
  if b.domains.isEmpty then return ()
  let mut owned := []
  for alias in Routing.aliases r l a do
    if (← Routing.activeAlias r l alias) == some a then
      if let some domain ← aliasDomain r alias then owned := domain :: owned
  for domain in b.domains do
    if owned.contains domain then
      check (s.domains domain) .notFound
      let overlay ← decodeDefault (s.domainPolicy domain) {}
      if overlay.permits d then return ()
  throw .policy

def evaluate (m : Manifest) (height : Nat) (ds : DataSpaceId) (d : AssetDefId) (q : Option Nat) :
    Except Err Unit := do
  check (m.space == ds)
  check (m.start ≤ height && m.expiry.all (height ≤ ·))
  let mut selected : Option (Option Nat) := none
  for r in m.rules do
    if r.applicable ds d then
      match r.effect with
      | .deny => throw .policy
      | .allow limit => selected := some limit
  let cap ← lookup selected .policy
  check (q.all (fun x => cap.all (x ≤ ·)))

def checkSpaces (s : State) (r : Routing.State) (l : Ledger) (d : AssetDefId)
    (a : AccountId) (q : Option Nat) (ds : Option DataSpaceId) (b : Binding) : Except Err Unit := do
  if b.spaces.isEmpty then return ()
  let space ← lookup (ds.orElse (fun _ => Routing.route r)) .policy
  check (b.spaces.contains space)
  check (l.account a) .notFound
  let uid ← lookup (r.uaid a) .policy
  let m ← lookup (s.manifests uid space) .policy
  check (m.activated.isSome && m.expired.isNone && m.revoked.isNone)
  evaluate m s.height space d q

def checkAccounts (s : State) (routes : Routing.State) (l : Ledger) (d : AssetDefId)
    (participants : List (AccountId × Option DataSpaceId)) (quantity : Option Nat) : Except Err Unit := do
  let _ ← lookup (l.spec d)
  let p ← decodeDefault (s.policy d) {}
  for (a,space) in participants do
    let b := p.bindings a
    check (!p.mustBind || b.isSome)
    if let some binding := b then
      checkDomains s routes l d a binding
      checkSpaces s routes l d a quantity space binding

/-- Missing or corrupt metadata have distinct outcomes. -/
theorem malformed_issuer_refused {s routes l d participants quantity sp}
    (existsDef : l.spec d = some sp) (bad : s.policy d = some none) :
    checkAccounts s routes l d participants quantity = .error .malformed := by
  simp [checkAccounts,decodeDefault,lookup,existsDef,bad,Bind.bind,Except.bind]

theorem denied_domain_overrides_allow {p : DomainPolicy} {d : AssetDefId} (h : d ∈ p.deny) :
    p.permits d = false := by simp [DomainPolicy.permits,h]

end Iroha.Isi.Asset.IssuerUsage
