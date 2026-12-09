import Iroha.Isi.Registry.MetadataCommon

/-! Pricing and independent conversion registry validation for native retail enrollment.
Hash, certificate and canonical codec results are projections of the source value. The model
checks the surrounding identities, heights, time intervals, cardinalities and arithmetic. -/
namespace Iroha.Isi.Registry.Metadata.Retail

def u64Max : Nat := 2^64 - 1

def monthLength (y m : Nat) : Nat :=
  if m = 2 then if y % 4 = 0 && (y % 100 != 0 || y % 400 == 0) then 29 else 28
  else if [4,6,9,11].contains m then 30 else 31

/-- Convert Unix days to the Gregorian calendar using March-based 400-year cycles.
The workspace's time crate uses the default four-digit year range. -/
def monthBounds (ms : Nat) : Option (Nat × Nat) := Id.run do
  let dayMs := 86400000
  let offset := 39600000
  let localDay := (ms + offset) / dayMs
  let z := localDay + 719468
  let era := z / 146097
  let doe := z % 146097
  let yoe := (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365
  let doy := doe - (365*yoe + yoe/4 - yoe/100)
  let mp := (5*doy + 2) / 153
  let m := if mp < 10 then mp + 3 else mp - 9
  let y := era*400 + yoe + (if m ≤ 2 then 1 else 0)
  let dayInMonth := doy - (153*mp + 2)/5
  let first := (localDay - dayInMonth) * dayMs
  if first < offset || y > 9999 || (m == 12 && y == 9999) then return none
  return some (first-offset, first + monthLength y m * dayMs - offset)

structure Custody where
  contract : Nat
  treasury : AccountId
  asset : AssetDefId
  xorAsset : AssetDefId
  rewards : AccountId
  lane : Nat
  deriving DecidableEq

structure Certificate where
  fingerprint : Nat
  certValid : Bool
  certId : Nat
  derivedId : Nat
  contentId : Nat
  height : UInt64
  certHeight : UInt64

def Certificate.valid (c : Certificate) : Bool :=
  c.fingerprint != 0 && c.certValid && c.certId != 0 && c.certId == c.derivedId &&
  c.contentId == c.fingerprint && c.height == c.certHeight

structure Classifiers where
  /-- Hash-derived contract subject. -/
  subject : Nat → AccountId
  /-- Canonical account encoding length (none on encoding failure). -/
  accountBytes : AccountId → Option Nat
  /-- The controller's key, only for single-signature identities. -/
  singleKey : AccountId → Option Nat

structure Conversion where
  revision : UInt64
  proposalId : Nat
  lifecycleSeal : Nat
  computedSeal : Option Nat
  computedProposal : Nat
  cert : Certificate
  custody : Custody
  vault : AccountId
  pool : Nat
  wrapperHash : Nat
  poolHash : Nat
  entry : String
  feedVersion : UInt32
  providers : List AccountId
  perAttempt : UInt64
  perDay : UInt64
  minInterval : UInt64
  maxAge : UInt64
  slippage : UInt16
  minClaim : UInt64

def Conversion.valid (f : Classifiers) (p : Conversion) : Bool :=
  let c := p.custody
  let keys := p.providers.filterMap f.singleKey
  p.revision != 0 &&
  (c.treasury :: p.vault :: c.rewards :: p.providers).all (fun a => (f.accountBytes a).any (· ≤ 256)) &&
  p.wrapperHash != 0 && p.poolHash != 0 && p.entry == "autonomous_validation_fee_tick" &&
  c.treasury != p.vault && c.rewards != p.vault && c.treasury != c.rewards &&
  f.subject c.contract == c.treasury && f.subject p.pool == p.vault && c.asset != c.xorAsset &&
  p.feedVersion != 0 && p.providers.length == 5 && keys.length == 5 && decide keys.Nodup &&
  p.perAttempt != 0 && p.perDay >= p.perAttempt && p.minInterval != 0 && p.maxAge != 0 &&
  p.slippage < 10000 && p.minClaim != 0 && p.cert.valid && p.computedSeal == some p.lifecycleSeal &&
  p.proposalId == p.computedProposal && p.cert.fingerprint == p.computedProposal

def conversionsValid (f : Classifiers) (retired : Nat) (xs : List Conversion) : Bool :=
  match xs with
  | [] => false
  | first :: _ =>
    xs.zipIdx.all (fun (p,i) => p.revision.toNat == retired+i+1 && p.valid f && p.custody == first.custody) &&
    (xs.zip xs.tail).all (fun (p,q) => p.cert.height ≤ q.cert.height) &&
    decide (xs.map Conversion.proposalId).Nodup

structure Policy where
  schema : UInt16
  version : UInt64
  previous : Option Nat
  network : Nat
  asset : AssetDefId
  treasury : AccountId
  scale : UInt8
  /-- Quantity expressed in the shared ledger's units. -/
  fee : Nat
  included : UInt64
  overage : UInt64
  tiers : List (UInt64 × UInt64)
  notice : UInt64
  effective : UInt64
  exempt : List String
  custody : Custody
  digest : Nat
  computedDigest : Option Nat
  cert : Certificate
  computedProposal : Nat

def Policy.valid (f : Classifiers) (p : Policy) : Bool :=
  let c := p.custody
  p.schema == 1 && p.network != 0 && p.version != 0 && ((p.version == 1) == p.previous.isNone) &&
  p.scale == 2 && p.fee != 0 && p.fee % 10^26 == 0 &&
  p.included != 0 && p.overage != 0 && !p.tiers.isEmpty && p.tiers.length ≤ 32 &&
  p.tiers.head?.any (fun t => t.1 == 0) && p.tiers.all (fun t => t.2 != 0) &&
  (p.tiers.zip p.tiers.tail).all (fun (x,y) => x.1 < y.1 && x.2 ≤ y.2) &&
  p.notice.toNat + 30*86400000 ≤ p.effective.toNat &&
  (monthBounds p.effective.toNat).any (fun span => span.1 == p.effective.toNat) &&
  p.exempt == ["TREASURY_PAYOUT"] && f.subject c.contract == c.treasury &&
  c.treasury != c.rewards && c.asset != c.xorAsset && c.treasury == p.treasury && c.asset == p.asset

structure History where
  archived : UInt64
  registryHash : Nat
  genesisHash : Option Nat
  retired : UInt64
  retiredHash : Option Nat
  retiredPayout : UInt64

def History.valid (h : History) : Bool :=
  h.archived ≥ 2 && h.registryHash != 0 && ((h.retired == 0) == h.retiredHash.isNone) &&
    (h.retired == 0 || h.genesisHash.isSome) && (h.retired != 0 || h.retiredPayout != 0)

structure Registry where
  encodedLength : Option Nat
  history : Option History
  payouts : List Conversion
  prices : List Policy

def Registry.valid (f : Classifiers) (r : Registry) : Bool :=
  let retired := (r.history.map (fun h => h.retired.toNat)).getD 0
  let genesisHash := r.history.bind History.genesisHash
  r.encodedLength.any (· ≤ 1048576) && r.history.all History.valid &&
    conversionsValid f ((r.history.map (fun h => h.retiredPayout.toNat)).getD 0) r.payouts &&
    match r.prices with
    | [] => retired == 0 && genesisHash.isNone
    | first :: _ =>
      (first.version != 1 || genesisHash.all (· == first.digest)) &&
      r.payouts.getLast?.any (fun c => c.custody == first.custody) &&
      r.prices.zipIdx.all (fun (p,i) =>
        p.version.toNat == retired + i + 1 && p.version.toNat < u64Max &&
        p.valid f && p.asset == first.asset && p.treasury == first.treasury && p.custody == first.custody &&
        p.network == first.network && p.cert.valid && p.computedProposal == p.cert.fingerprint &&
        p.computedDigest == some p.digest) &&
      first.previous == r.history.bind History.retiredHash &&
      decide (r.prices.map Policy.digest).Nodup &&
      (r.prices.zip r.prices.tail).all (fun (p,q) => q.previous == some p.digest &&
        p.cert.height ≤ q.cert.height && p.effective < q.effective)

def Registry.effective (r : Registry) (height now : Nat) : Option Policy :=
  r.prices.reverse.find? (fun p => p.cert.height.toNat < height && p.effective.toNat ≤ now)

end Iroha.Isi.Registry.Metadata.Retail
