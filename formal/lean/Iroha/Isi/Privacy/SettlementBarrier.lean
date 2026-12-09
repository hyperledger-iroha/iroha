import Iroha.Isi.Privacy.SettlementGovernance

/-! Public Prepare material and the exact staged-lock records. The proof predicates below
authenticate BLS signatures and proofs of possession. The roster selection, bitmap quorum,
phase body, manifest bindings, ciphertext framing, ordinals and resource keys are explicit. -/

namespace Iroha.Isi.Privacy.Settlement

structure FeeIntent where
  sponsorProgram : Option (Nat × Nat)
  limits : List (Nat × AssetDefId × Nat)
  gas : Option Nat
  deriving DecidableEq

structure Leg where
  ordinal : Nat
  key : PoolKey
  asset : Nat
  audit : Nat
  payload : Nat
  delta : Nat
  availability : Nat
  deriving DecidableEq

structure Manifest where
  version : Nat
  network : Nat
  bundle : Nat
  context : Nat
  expiry : Nat
  sponsor : AccountId
  fee : FeeIntent
  feeDigest : Nat
  reimbursement : Nat
  reimbursementLeg : Nat
  legs : List Leg
  deriving DecidableEq

structure Encrypted where
  recipient : Nat
  ephemeral : Nat
  commitment : Nat
  ciphertext : List UInt8
  deriving DecidableEq

structure Delta where
  version : Nat
  bundle : Nat
  ordinal : Nat
  key : PoolKey
  asset : Nat
  oldRoot : Nat
  newRoot : Nat
  oldEpoch : Nat
  newEpoch : Nat
  nullifiers : List Nat
  outputs : List Nat
  encrypted : List Encrypted
  statement : Nat
  proof : Nat
  capsule : Nat
  audit : Nat
  auditEpoch : Nat
  deriving DecidableEq

structure Roster where
  hash : Nat
  validators : List Nat
  pops : List (List UInt8)
  deriving DecidableEq

structure Catalog where
  rosters : List Roster
  slots : List Nat
  deriving DecidableEq

structure Body where
  network : Nat
  bundle : Nat
  manifest : Nat
  ordinal : Nat
  route : Route
  delta : Nat
  authority : Nat
  prepared : Nat
  commit : Bool
  context : Nat
  expiry : Nat
  deriving DecidableEq

structure Cert where
  index : Nat
  body : Body
  bitmap : Nat
  signature : List UInt8
  deriving DecidableEq

structure Barrier where
  version : Nat
  manifest : Manifest
  catalog : Catalog
  deltas : List Delta
  prepares : List Cert
  prepared : Nat
  deriving DecidableEq

structure Wire where
  feeHash : FeeIntent → Option Nat
  /-- The callback receives the bundle-ID preimage with the bundle id and final sidecar
  digests removed. -/
  bundleHash : Manifest → Option Nat
  manifestHash : Manifest → Option Nat
  deltaHash : Delta → Option Nat
  rosterHash : List Nat → Nat
  authorityHash : Route → Roster → Option Nat
  blsKeys : Nat → Bool
  verifiesPop : Nat → List UInt8 → Bool
  verifyQC : Body → List (Nat × List UInt8) → List UInt8 → Bool
  preparedHash : Manifest → Catalog → List Delta → List (Nat × Body) → Option Nat

def routeOrder (r : Route) : List Nat := [r.space,r.lane,r.incarnation]

def Manifest.intentMaterial (m : Manifest) : Manifest :=
  {m with
    bundle := 0
    version := 0
    fee := ⟨none,[],none⟩
    legs := m.legs.map (fun l => {l with payload := 0, delta := 0, availability := 0})}

def Manifest.valid (c : Wire) (m : Manifest) : Bool :=
  decide (2 ≤ m.legs.length ∧ m.legs.length ≤ 255) && m.version == 1 && m.context != 0 &&
  decide (m.context < m.expiry ∧ m.reimbursementLeg < m.legs.length) &&
  m.fee.sponsorProgram.all (fun (_,revision) => revision != 0) &&
  m.fee.limits.all (fun (_,_,amount) => amount != 0) &&
  decide ((m.fee.limits.map Prod.fst).Pairwise (· < ·)) &&
  m.feeDigest != 1 && m.reimbursement != 1 && c.feeHash m.fee == some m.feeDigest &&
  m.legs.zipIdx.all (fun (l,i) => l.ordinal == i) &&
  decide ((m.legs.map (fun l => routeOrder l.key.route)).Pairwise (· < ·)) &&
  decide ((m.legs.map (fun l => l.key.route.space)).Nodup) &&
  m.legs.all (fun l => l.key.route.incarnation != 1 && l.key.id != 0 && l.asset != 1 && l.audit != 1) &&
  c.bundleHash m.intentMaterial == some m.bundle &&
  m.legs.all (fun l => l.payload != 1 && l.delta != 1 && l.availability != 1)

def Delta.valid (d : Delta) : Bool :=
  d.version == 1 &&
  [d.bundle,d.key.route.incarnation,d.asset,d.statement,d.proof,d.capsule,d.audit].all (· != 1) &&
  [d.key.id,d.oldRoot,d.newRoot,d.oldEpoch,d.auditEpoch].all (· != 0) &&
  d.oldRoot != d.newRoot && decide (d.oldEpoch < u64Max) && d.newEpoch == d.oldEpoch+1 &&
  d.nullifiers.length == 2 && d.outputs.length == 3 && d.encrypted.length == 3 &&
  !d.nullifiers.contains 0 && !d.outputs.contains 0 && decide d.nullifiers.Nodup &&
  decide d.outputs.Nodup && decide (d.encrypted.map Encrypted.recipient).Nodup &&
  (d.outputs.zip d.encrypted).all fun (v,o) =>
    o.recipient != 0 && o.ephemeral != 0 && o.commitment == v &&
    o.ciphertext.length == 224 && o.ciphertext.take 4 == [73,80,78,69] &&
    ((o.ciphertext.drop 4).take 24).any (· != 0) && (o.ciphertext.drop 28).any (· != 0)

def Roster.shape (c : Wire) (r : Roster) : Bool :=
  r.validators.length == 4 && r.pops.length == 4 && decide r.validators.Nodup &&
  r.pops.all (·.length == 96) && r.hash == c.rosterHash r.validators

def Roster.signedKeys (c : Wire) (r : Roster) : Bool :=
  r.shape c && (r.validators.zip r.pops).all (fun (k,p) => c.blsKeys k && c.verifiesPop k p)

def Catalog.atLeg (cat : Catalog) (i : Nat) : Option Roster := do
  let idx ← cat.slots[i]?
  cat.rosters[idx]?

def Catalog.valid (c : Wire) (cat : Catalog) (m : Manifest) : Bool :=
  cat.slots.length == m.legs.length && !cat.rosters.isEmpty && decide (cat.rosters.length ≤ m.legs.length) &&
  cat.rosters.all (Roster.shape c) && decide (cat.rosters.map Roster.hash).Nodup &&
  cat.slots.eraseDups == List.range cat.rosters.length

def Cert.shape (ord : Nat) (body : Body) (q : Cert) : Bool :=
  q.index == ord && q.body == body && decide (q.bitmap < 16) &&
  ((List.range 4).filter q.bitmap.testBit).length == 3 &&
  q.signature.length == 96 && q.body.bundle != 1 && q.body.manifest != 1 && q.body.delta != 1 &&
  q.body.authority != 1 && q.body.commit == (q.body.prepared != 1)

def Cert.verify (c : Wire) (r : Roster) (ord : Nat) (body : Body) (q : Cert) : Bool :=
  let members := (r.validators.zip r.pops).zipIdx.filterMap fun (kp,i) =>
    if q.bitmap.testBit i then some kp else none
  q.shape ord body && members.length == 3 && c.verifyQC q.body members q.signature

def phaseBody (c : Wire) (m : Manifest) (r : Roster) (l : Leg) (d : Delta)
    (commit : Bool) (prepared : Nat) : Option Body := do
  if d.bundle != m.bundle || d.ordinal != l.ordinal || d.key != l.key || d.asset != l.asset ||
      d.audit != l.audit || c.deltaHash d != some l.delta then none else
  let mh ← c.manifestHash m
  let authority ← c.authorityHash l.key.route r
  return ⟨m.network,m.bundle,mh,d.ordinal,d.key.route,l.delta,authority,prepared,commit,m.context,m.expiry⟩

def Barrier.statements (b : Barrier) : List (Nat × Body) := b.prepares.map (fun q => (q.index,q.body))

def Barrier.equivalent (a b : Barrier) : Bool :=
  a.version == b.version && a.manifest == b.manifest && a.catalog == b.catalog &&
  a.deltas == b.deltas && a.statements == b.statements && a.prepared == b.prepared

def Barrier.valid (c : Wire) (b : Barrier) : Bool :=
  let m := b.manifest
  b.version == 1 && m.valid c && b.deltas.length == m.legs.length && b.prepares.length == m.legs.length &&
  b.prepared != 1 && b.catalog.valid c m &&
  decide ((b.deltas.flatMap (fun d => d.encrypted.map Encrypted.recipient)).Nodup) &&
  m.legs.zipIdx.all (fun (l,i) => (do
    let d ← b.deltas[i]?
    let q ← b.prepares[i]?
    let r ← b.catalog.atLeg i
    let body ← phaseBody c m r l d false 1
    return d.valid && r.signedKeys c && q.verify c r i body).getD false) &&
  c.preparedHash m b.catalog b.deltas b.statements == some b.prepared

inductive Resource where
  | bundle (id : Nat)
  | poolHead (key : PoolKey) (epoch root : Nat)
  | nullifier (key : PoolKey) (n : Nat)
  | output (key : PoolKey) (v : Nat)
  | recipient (id : Nat)
  deriving DecidableEq

inductive Lock where
  | barrier (original : Barrier) (registered : Nat)
  | resource (bundle prepared ordinal : Nat)
  deriving DecidableEq

def Barrier.resourceRows (b : Barrier) (h : Nat) : List (Resource × Lock) :=
  (.bundle b.manifest.bundle, .barrier b h) :: b.deltas.zipIdx.flatMap fun (d,i) =>
    let owner := Lock.resource b.manifest.bundle b.prepared i
    ((Resource.poolHead d.key d.oldEpoch d.oldRoot :: d.nullifiers.map (.nullifier d.key)) ++
      d.outputs.map (Resource.output d.key) ++ d.encrypted.map (fun o => Resource.recipient o.recipient)).map (·,owner)

def Barrier.lockable (c : Wire) (b : Barrier) (h : Nat) : Bool :=
  b.valid c && h != 0 && decide (b.manifest.context ≤ h ∧ h < b.manifest.expiry) &&
  decide ((b.resourceRows h).map Prod.fst).Nodup

def lookupLock (rows : List (Resource × Lock)) (k : Resource) : Option Lock :=
  (rows.find? (fun e => e.1 == k)).map Prod.snd

def owned (b : Nat) (row : Resource × Lock) : Bool :=
  match row.2 with | .barrier .. => false | .resource id .. => id == b

def exactLocks (c : Wire) (rows : List (Resource × Lock)) (b : Barrier) : Option (List Resource) := do
  let .barrier old h ← lookupLock rows (.bundle b.manifest.bundle) | none
  if !old.equivalent b || !old.lockable c h then none else
  let expected := old.resourceRows h
  if !expected.all (fun (k,v) => lookupLock rows k == some v) ||
      rows.any (fun r => owned b.manifest.bundle r && !(expected.map Prod.fst).contains r.1) then
    none else some (expected.map Prod.fst)

end Iroha.Isi.Privacy.Settlement
