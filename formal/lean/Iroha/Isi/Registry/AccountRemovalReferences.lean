import Iroha.Isi.Account.RekeyRetention
import Iroha.Isi.Registry.MetadataCommon

/-! Read-only references that retain an account, in the handler's order from the owned-domain
check to the outstanding RWA check. Every table is projected to the account fields that the
handler compares; scans keep no error path, so the order inside one scan is immaterial. -/
namespace Iroha.Isi.Registry.AccountRemoval
open Metadata (Guards)
open Iroha.Isi.Account.Rekey

structure FeeAccounts where
  sink : AccountId
  sponsorVault : AccountId
  exempt : List AccountId
  deriving DecidableEq

structure StakeAccounts where
  escrow : AccountId
  slashSink : AccountId
  /-- Canonical image of the other typed policy fields. -/
  rest : String
  deriving DecidableEq

structure Cut where
  fees : Option FeeAccounts
  staking : Option StakeAccounts
  legacyGenesis : Option StakeAccounts
  parameter : Option String

def Cut.stake (c : Cut) := c.staking.or c.legacyGenesis

/-- Predecessor and pending parameter cuts, with the authenticated genesis installation. -/
structure Monetary where
  header : String
  genesis : Option (String × StakeAccounts × String)
  predecessor : Cut
  pending : Cut

def Monetary.originalStake (s : Monetary) : Option StakeAccounts := do
  let some (header,st,raw) := s.genesis | s.predecessor.stake
  if s.header == header && s.pending.stake == some st && s.pending.parameter == some raw
  then s.pending.stake else none

def FeeAccounts.names (f : FeeAccounts) (a : AccountId) : Bool :=
  f.sink == a || f.sponsorVault == a || f.exempt.contains a

def StakeAccounts.names (f : StakeAccounts) (a : AccountId) : Bool :=
  f.escrow == a || f.slashSink == a

/-- `ensure_account_not_retained_by_monetary_policy`. -/
def monetary (s : Monetary) (a : AccountId) : Guards :=
  let st := s.originalStake
  [(s.predecessor.fees.isSome,.policy), (st.isSome,.policy), (s.pending.fees.isSome,.policy),
   (s.pending.stake.isSome,.policy), (!s.predecessor.fees.any (·.names a),.policy),
   (!st.any (·.names a),.policy), (!s.pending.fees.any (·.names a),.policy),
   (!s.pending.stake.any (·.names a),.policy)]

/-- The accounts of one cut that a rekey may not retire. Unlike removal, a rekey does not look at
the claim-fee exemptions, and an absent policy names nobody. -/
def Cut.pays (c : Cut) (a : AccountId) : Bool :=
  c.fees.any (fun f => f.sink == a || f.sponsorVault == a) || c.stake.any (·.names a)

/-- `ensure_account_rekey_preserves_monetary_policy`: both cuts are bound, so a pending
replacement does not release an account that this block still pays. -/
def Monetary.rekeyClear (s : Monetary) (a : AccountId) : Bool :=
  !s.predecessor.pays a && !s.pending.pays a

structure Lock where
  key : AccountId
  owner : AccountId
  bondEscrow : AccountId
  slashReceiver : AccountId

structure Change where
  proposer : AccountId
  providers : List AccountId
  stages : List (List AccountId × List AccountId)

structure References where
  bondEscrow : AccountId
  citizenshipEscrow : AccountId
  slashReceiver : AccountId
  locks : List (List Lock)
  viralPool : AccountId
  viralEscrow : AccountId
  oracleReward : AccountId
  oracleSlash : AccountId
  monetary : Monetary
  submitters : List AccountId
  providerSubmitters : List (List AccountId)
  configuredOwners : List AccountId
  providerOwners : List AccountId
  citizens : List AccountId
  stakeCustody : List (AccountId × AssetKey)
  stakeReserves : List AssetKey
  /-- Lane and validator of the key; lane, validator and stake account of the record. -/
  validators : List ((Nat × AccountId) × (Nat × AccountId × AccountId))
  shares : List ((Nat × AccountId × AccountId) × (Nat × AccountId × AccountId))
  feeds : List (List AccountId)
  changes : List Change
  disputes : List (AccountId × AccountId)
  stats : List AccountId
  observations : List (List AccountId)
  /-- Oracle ids of every successful event in each feed's history. -/
  history : List (List AccountId)
  repos : List (AccountId × AccountId × Option AccountId)
  receipts : List Retention.Receipt
  proposers : List AccountId
  /-- Accounts with a row in `world.citizen_referendum_proposers`: every author of a citizen
  referendum, closed or not. -/
  referendumAuthors : List AccountId
  slashes : List (List AccountId)
  content : List AccountId
  twitterProviders : List AccountId
  viralSenders : List AccountId
  pins : List AccountId
  manifestAliases : List AccountId
  replicationIssuers : List AccountId
  daOwners : List AccountId
  /-- Parliament member reference counters have a nonzero component. -/
  parliament : AccountId → Bool
  rwaOwners : List AccountId

def matchesKey (r : (Nat × AccountId) × (Nat × AccountId × AccountId)) : Bool :=
  r.1 == (r.2.1,r.2.2.1)

/-- Configuration, governance, staking and oracle references. -/
def live (s : References) (a : AccountId) : Guards :=
  [(a != s.bondEscrow,.policy), (a != s.citizenshipEscrow,.policy), (a != s.slashReceiver,.policy),
   (!(s.locks.any (·.any fun l => l.bondEscrow == a || l.slashReceiver == a)),.policy),
   (a != s.viralPool,.policy), (a != s.viralEscrow,.policy), (a != s.oracleReward,.policy),
   (a != s.oracleSlash,.policy)] ++ monetary s.monetary a ++
  [(!s.submitters.contains a,.policy), (!(s.providerSubmitters.any (·.contains a)),.policy),
   (!s.configuredOwners.contains a,.policy), (!s.providerOwners.contains a,.policy),
   (!s.citizens.contains a,.policy),
   (!(s.stakeCustody.any (fun (v,k) => v == a || k.account == a) ||
      s.stakeReserves.any (·.account == a)),.policy),
   (!(s.validators.any fun r => matchesKey r && (r.1.2 == a || r.2.2.2 == a)),.policy),
   (!(s.shares.any fun r => r.1 == r.2 &&
      (r.1.2.1 == a || r.1.2.2 == a || r.2.2.1 == a || r.2.2.2 == a)),.policy),
   (!(s.feeds.any (·.contains a)),.policy),
   (!(s.changes.any fun c => c.proposer == a || c.providers.contains a ||
      c.stages.any (fun (y,n) => y.contains a || n.contains a)),.policy),
   (!(s.disputes.any fun (x,y) => x == a || y == a),.policy),
   (!s.stats.contains a,.policy), (!(s.observations.any (·.contains a)),.policy),
   (!(s.history.any (·.contains a)),.policy)]

/-- Audit references of settlement, governance, content, social, storage and RWA records. -/
def audit (s : References) (a : AccountId) : Guards :=
  [(!(s.repos.any fun (i,c,k) => i == a || c == a || k == some a),.policy),
   (Retention.receiptsClear s.receipts a,.policy), (!s.proposers.contains a,.policy),
   (!s.referendumAuthors.contains a,.policy),
   (!(s.locks.any (·.any fun l => l.key == a || l.owner == a)),.policy),
   (!(s.slashes.any (·.contains a)),.policy), (!s.content.contains a,.policy),
   (!s.twitterProviders.contains a,.policy), (!s.viralSenders.contains a,.policy),
   (!s.pins.contains a,.policy), (!s.manifestAliases.contains a,.policy),
   (!s.replicationIssuers.contains a,.policy), (!s.daOwners.contains a,.policy),
   (!s.parliament a,.policy), (!s.rwaOwners.contains a,.policy)]

end Iroha.Isi.Registry.AccountRemoval
