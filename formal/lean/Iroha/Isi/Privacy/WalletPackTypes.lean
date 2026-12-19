import Iroha.Isi.Privacy.WalletCertificates

/-! Verifier-only KAGEMUSHA admission. Raw authority frames and all eleven sigma
descriptor/key pairs followed by the lineage pair remain bound to the immutable original.
PLONK descriptor decoding exposes its normalized query-plan shape and instance references. -/
namespace Iroha.Isi.Privacy.Wallet.Packs

abbrev Bytes := List UInt8
abbrev Selector := Nat × Nat
def catalog : List Selector := [(1,0),(2,0),(3,0),(3,1),(3,2),(3,3),(4,0),(5,0),(6,0),(7,0),(8,0)]
def packCap : Nat := 16*2^20 + 2^16
def rowCap : Nat := packCap+1024
def bounded (b : Bytes) (cap : Nat) := !b.isEmpty && decide (b.length ≤ cap)

structure Original where
  descriptor : Bytes
  key : Bytes
  deriving DecidableEq, Inhabited
structure Pack where
  version : Nat
  scheme : Bytes
  signer : Bytes
  manifest : Bytes
  allowlist : Bytes
  steps : List (Selector × Original)
  lineage : Original
  producerCatalog : Nat
  deriving DecidableEq, Inhabited
structure Installation where
  version : Nat
  scheme : Nat
  authorizingAsset : Nat
  manifest : Nat
  original : Bytes
  deriving DecidableEq, Inhabited
structure Bindings where
  eqProtocol : Nat
  epProtocol : Nat
  profile : Nat
  keys : Nat
  inventory : Nat
  deriving DecidableEq, Inhabited
structure Manifest where
  bodyVersion : Nat
  network : Nat
  relation : Nat
  bindings : Bindings
  provider : Nat
  certificate : Nat
  signature : Nat
  deriving DecidableEq, Inhabited
structure Entry where
  key : Nat
  proofBytes : Nat
  deriving DecidableEq, Inhabited
structure Allowlist where
  version : Nat
  steps : List (Selector × Entry)
  lineage : Entry
  deriving DecidableEq, Inhabited
structure Shape where
  advice : Nat
  lookups : Nat
  permutationSets : Nat
  degree : Nat
  adviceQueries : Nat
  fixedQueries : Nat
  permutationColumns : Nat
  openingPointSets : Nat
structure Descriptor where
  version : Nat
  /-- True for Pallas and false for Vesta, the two supported Pasta curves. -/
  pallas : Bool
  k : Nat
  rp57 : Bool
  direct : Bool
  folded : Bool
  instanceLengths : List Nat
  /-- True denotes a bounded instance column; false denotes a field column. -/
  instanceTypes : Option (List Bool)
  /-- Instance-cell constructor tags in flattened gate polynomials and lookup inputs/tables. -/
  cells : List Bool
  shape : Shape
structure Item where
  pallas : Bool
  k : Nat
  descriptorLength : Nat
  descriptorHash : Nat
  keyLength : Nat
  keyHash : Nat
  descriptorDigest : Nat
  keyDigest : Nat
  bytes : Nat

structure Codec extends Hashes where
  packFrame : Bytes → Option Pack
  schemeFrame : Bytes → Option Scheme
  signerFrame : Bytes → Option Certificate
  manifestFrame : Bytes → Option Manifest
  allowlistFrame : Bytes → Option Allowlist
  rowFrame : Bytes → Option Installation
  encodeRow : Installation → Option Bytes
  manifestId : Manifest → Nat
  relationId : Bindings → Nat
  signManifest : Nat → Manifest → Bool
  keysId : Allowlist → Nat
  /-- Canonical explicit V2 binding and cryptographic native PLONK query-plan decoding. -/
  descriptor : Bytes → Option Descriptor
  /-- VK parsing with the descriptor, and its Pasta-field digest. -/
  nativeKey : Bytes → Bytes → Option Nat
  descriptorId : Bytes → Nat
  sha : Bytes → Nat
  eqProtocolId : Option Nat
  epProtocolId : Option Nat
  inventoryId : Nat → Nat → Nat → Nat → Bytes → List (Selector × Item) → Item → Nat → Option Nat
  /-- Transparent native parameters for the indicated curve and domain. -/
  params : Bool → Nat → Bool

def Pack.bounds (p : Pack) :=
  let os := p.steps.map Prod.snd ++ [p.lineage]
  p.version == 1 && p.steps.map Prod.fst == catalog && p.producerCatalog != 0 &&
    bounded p.allowlist 2048 && os.all (fun o => bounded o.descriptor (2^20) && bounded o.key (2^18)) &&
    decide ((os.map fun o => o.descriptor.length + o.key.length).sum ≤ 16*2^20) &&
    bounded p.scheme 512 && bounded p.signer 512 && bounded p.manifest 1024

def Manifest.valid (m : Manifest) (c : Codec) (s : Scheme) (cert : Certificate) :=
  let b := m.bindings
  m.bodyVersion == 1 && marked m.network &&
    [b.eqProtocol,b.epProtocol,b.profile,b.keys,b.inventory,m.certificate].all (· != 0) &&
    c.fieldCanonical m.certificate && m.relation == c.relationId b && m.provider == c.provider &&
    c.signatureCanonical m.signature && m.network == s.network && m.relation == s.relation &&
    m.provider == s.provider && m.certificate == c.certificate cert && cert.role.val == 3 &&
    cert.verified c.toHashes s && c.signManifest cert.key m

def Allowlist.valid (l : Allowlist) :=
  let send := ((l.steps.filter fun (sel,_) => sel.1 == 3).map (·.2.proofBytes)).foldl max 0
  l.version == 1 && l.steps.map Prod.fst == catalog &&
    l.steps.all (fun (sel,v) => v.key != 0 && decide (0 < v.proofBytes ∧ v.proofBytes ≤ 3520) &&
      (sel.1 != 4 || decide (v.proofBytes ≤ 10034-679))) &&
    l.lineage.key != 0 && decide (0 < l.lineage.proofBytes ∧ l.lineage.proofBytes ≤ 5120 ∧
      send + l.lineage.proofBytes ≤ 8640)

def Descriptor.suitable (lineage : Bool) (d : Descriptor) :=
  d.version == 1 && !d.cells.any id && d.pallas == lineage && decide (12 ≤ d.k ∧ d.k ≤ 16) &&
    (!lineage || d.k == 16) && d.rp57 && d.direct && d.folded &&
    d.instanceLengths == (if lineage then [1,2,16] else [1]) &&
    d.instanceTypes == some (if lineage then [true,false,true] else [true])

def Descriptor.proofBytes (lineage : Bool) (d : Descriptor) : Nat :=
  let s := d.shape
  let points := s.advice + 3*s.lookups + s.permutationSets + s.degree + 2 + 2*d.k + 1
  let scalars := s.adviceQueries+s.fixedQueries+1+s.permutationColumns+(3*s.permutationSets-1)+
    5*s.lookups+s.openingPointSets+2
  (points+scalars)*32 + (if lineage then 2*32*(1+16) else 0)

def parse (c : Codec) (lineage : Bool) (o : Original) (expected : Entry) : Option Item := do
  let d ← c.descriptor o.descriptor
  guard (d.suitable lineage)
  let key ← c.nativeKey o.descriptor o.key
  let n := d.proofBytes lineage
  guard (decide (n ≤ u32Max) && key == expected.key && n == expected.proofBytes)
  return ⟨d.pallas,d.k,o.descriptor.length,c.sha o.descriptor,o.key.length,c.sha o.key,
    c.descriptorId o.descriptor,key,n⟩

structure Signed where
  pack : Pack
  scheme : Scheme
  manifest : Manifest

def signed (c : Codec) (key : Nat) (r : Installation) : Option Signed := do
  guard (r.version == 1 && r.scheme != 0 && r.authorizingAsset != 0 && r.manifest != 0 && key == r.scheme)
  guard (bounded r.original packCap)
  let p ← c.packFrame r.original
  guard p.bounds
  let s ← c.schemeFrame p.scheme
  guard (s.valid c.toHashes && c.scheme s == r.scheme)
  let cert ← c.signerFrame p.signer
  guard (cert.verified c.toHashes s)
  let m ← c.manifestFrame p.manifest
  guard (m.valid c s cert && c.manifestId m == r.manifest)
  return ⟨p,s,m⟩

def decodeRow (c : Codec) (key : Nat) (bytes : Bytes) : Option Installation := do
  guard (bounded bytes rowCap)
  let r ← c.rowFrame bytes
  let _ ← signed c key r
  return r

def mountedInventory (c : Codec) (key : Nat) (r : Installation) : Option (Scheme × Allowlist) := do
  let s ← signed c key r
  let p := s.pack
  let m := s.manifest
  let l ← c.allowlistFrame p.allowlist
  guard (l.valid && c.keysId l == m.bindings.keys)
  let eq ← c.eqProtocolId
  let ep ← c.epProtocolId
  let steps ← (p.steps.zip l.steps).mapM fun ((sel,art),(other,expected)) => do
    guard (sel == other)
    return (sel,← parse c false art expected)
  let omega ← parse c true p.lineage l.lineage
  let inventory ← c.inventoryId p.version eq ep m.bindings.profile p.allowlist steps omega p.producerCatalog
  guard (eq == m.bindings.eqProtocol && ep == m.bindings.epProtocol && inventory == m.bindings.inventory)
  guard (steps.all (fun (_,i) => c.params false i.k) && c.params false 16 && c.params true 16)
  return (s.scheme,l)

def mount (c : Codec) (key : Nat) (r : Installation) : Option Scheme :=
  (mountedInventory c key r).map Prod.fst

end Iroha.Isi.Privacy.Wallet.Packs
