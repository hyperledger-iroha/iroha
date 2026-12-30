import Iroha.Isi.Account.EconomicRetention
import Iroha.Isi.Registry.AccountRemovalReferences
import Iroha.Isi.Registry.AccountRemovalRights
import Iroha.Isi.Registry.LifecycleDomainAccounts
import Iroha.Isi.Registry.LifecycleDomainObjects
import Iroha.Isi.Registry.TriggerRemoval
import Iroha.Isi.Registry.LifecycleRetirement
import Iroha.Isi.Account.Reopen
import Iroha.Isi.Account.RekeyDirectory
import Iroha.Isi.Registry.LifecycleAccount

/-! State and refusal conditions of Unregister<Account> on the Initial executor. `triggers` owns
the permission tables; `dir` owns alias, continuity and UAID rows; `quantity` owns balance
indexes. `sellers`, `buyers`, `multisig` and `proposals` are the escrow party indexes and the
native multisig rows: the handler neither reads nor writes them. -/
namespace Iroha.Isi.Registry.AccountRemoval
open Iroha.Isi.Account
open Iroha.Isi.Account.Alias (Bindings Check check need)
open Metadata (Guards Context)
open Iroha.Isi.Asset (RetailDay.Tables)

structure BondParties where
  issuer : AccountId
  payingAgent : AccountId
  servicing : Bool
  /-- Some cash flow is recording, recorded or funded. -/
  openFlow : Bool

structure FeeProposal where
  enacted : Bool
  /-- Treasury, vault, reward custody and reference providers of the typed payload. -/
  accounts : List AccountId

structure SponsorProgram where
  payout : AccountId
  closed : Bool

structure State where
  context : Context
  economic : EconomicRetention.State
  voted : Rekey.Retention.Authority
  transfers : LifecycleRetention.TransferTables
  fields : LifecycleDomainAccounts.AccountFields
  day : Iroha.Isi.Asset.RetailDay.Tables
  dayEntries : List (Bool × Iroha.Isi.Asset.RetailDay.Path)
  vaults : AccountId → Option AssetDefId
  bonds : List (AssetDefId × BondParties)
  sccpEscrows : List AccountId
  maintenance : Iroha.Isi.Asset.Maintenance.State
  fees : Reopen.PolicySource
  custody : Rekey.Retention.Custody
  feeProposals : List FeeProposal
  programs : List SponsorProgram
  soraFs : LifecycleReserveRetention.SoraFs
  kagemushaKey : AccountId → Option Nat
  kagemushaRow : Nat → Option (LifecycleReserveRetention.Raw UInt64)
  privacy : LifecycleReserveRetention.Custody
  dir : Rekey.Directory.State
  ownedDomains : AccountId → List LifecycleDomainLabels.Domain
  ownedDefinitions : AccountId → List AssetDefId
  references : References
  details : AccountId → Option LifecycleAccount.Identity
  quantity : LifecycleRetirement.State
  triggers : Trigger.State
  /-- Every baseline trigger id, then every C10 trigger id, in storage order. -/
  baselineKeys : List Nat
  c10Keys : List Nat
  objects : LifecycleDomainObjects.State
  rights : AccountRemovalRights.Decoders
  sequence : AccountId → Option UInt64
  opaqueUaid : Nat → Option Nat
  claims : Nat → Option Nat
  sellers : AccountId → List Nat
  buyers : AccountId → List Nat
  multisig : AccountId → Option Nat
  proposals : AccountId → List Nat

def token (a : AccountId) : Perm := ⟨"CanUnregisterAccount",[a.id]⟩

/-- Metadata keys of a stored account; the Initial rule tolerates an absent account. -/
def hasKey (s : State) (a : AccountId) (key : String) : Bool :=
  (s.details a).any (fun i => i.metadata.any (fun (k,_) => k == key))

def controlKey := "asset_transfer_controls"
def nonceKey := "contract_deploy_nonce"

/-- The Initial executor's two decisions, in order. -/
def admission (w : World State) (who a : AccountId) : Guards :=
  [(!(w.ledger.account a && hasKey w.fam a controlKey),.unauthorized)] ++
  (if w.fam.context.genesis || who == a then [] else
    [(w.ledger.account who,.notFound), (w.authz.holds who (token a),.unauthorized)])

/-- Partitions of one account in the physical balance table. -/
def partitions (w : World State) (a : AccountId) : List AssetKey :=
  w.fam.quantity.keys.filter (fun k => k.account == a && (w.ledger.bal k).isSome)

def bondChecks (w : World State) (a : AccountId) : Guards :=
  [((w.fam.vaults a).isNone,.policy),
   (!(w.fam.bonds.any fun (_,b) => (b.issuer == a || b.payingAgent == a) && (b.servicing || b.openFlow)),.policy),
   (!((partitions w a).any fun k => w.ledger.amount k != 0 && (w.fam.bonds.any (·.1 == k.definition))),.policy)]

/-- From the voted SoraFS authorities to the SCCP escrow list. -/
def beforeClose (w : World State) (a : AccountId) : Guards :=
  [(!(EconomicRetention.retained w.fam.economic a),.policy)] ++
  LifecycleDomainAccounts.readCheck (Rekey.Retention.sorafs w.fam.voted a w.authz) ++
  LifecycleDomainAccounts.uidAccount w.fam.transfers w.fam.fields a ++
  LifecycleDomainAccounts.readCheck (do
    let retained ← Rekey.Retention.retailAccount ⟨w.fam.day,w.fam.dayEntries⟩ a
    let governed ← LifecycleDomainAccounts.governedHoldings w.fam.day (partitions w a)
    check (!retained && !governed)) ++
  bondChecks w a ++ [(!w.fam.sccpEscrows.contains a,.policy)]

def bindingWorld (w : World State) : World Bindings := ⟨w.ledger,w.authz,w.fam.dir.bindings⟩

def kagemushaChecks (s : State) (a : AccountId) : Guards :=
  match s.kagemushaKey a with
  | none => [(false,.malformed)]
  | some k => match s.kagemushaRow k with
    | none => []
    | some raw => [(decide (raw.bytes ≤ 128) && raw.decoded.isSome,.malformed),
        (raw.decoded.any (· != 0),.policy), (false,.policy)]

def soraFsChecks (s : LifecycleReserveRetention.SoraFs) (a : AccountId) : Guards :=
  match s.singleton with
  | none => []
  | some raw =>
    ([(decide (raw.bytes ≤ 2097152),.malformed), (raw.decoded.isSome,.malformed)] : Guards) ++
    match raw.decoded with
    | none => []
    | some r => [(r.p.valid,.policy), (s.policyDigest r.p == some r.digest && r.activated != 0,.policy),
        (r.sequence != 0 && r.height != 0,.policy), (LifecycleReserveRetention.terminal s r,.policy),
        (r.p.custody != a,.policy)]

def fxChecks (c : Rekey.Retention.Custody) (a : AccountId) : Guards :=
  match c.fx with
  | none => []
  | some raw => [(raw.isSome,.malformed),
      (!(raw.getD []).any (fun (corridor,asset) => c.fxAccount corridor asset == a),.policy)]

/-- Custody, retained-reference and account-row refusals after the retail wallet was closed. -/
def afterClose (w : World State) (a : AccountId) : Guards :=
  let s := w.fam
  let c := s.custody
  let aliases := (s.dir.bindings.byOwner a).mergeSort LifecycleDomainKaigi.aliasOrder
  [((c.historicalSubjects a).isNone,.policy),
   (!(c.contracts.any (fun (owner,pending) => owner == some a || pending == some a)),.policy),
   ((c.gameCustody a).isNone && (c.gameReferences a).getD 0 == 0 && (c.nftCustody a).isNone &&
     (c.nftReferences a).getD 0 == 0,.policy)] ++
  LifecycleDomainAccounts.readCheck (Rekey.Retention.moderation c.moderation a) ++
  LifecycleDomainAccounts.readCheck (LifecycleDomainKaigi.preflight (bindingWorld w) s.dir.kaigi aliases) ++
  LifecycleDomainAccounts.readCheck (Rekey.Directory.beforeAliasless (bindingWorld w) s.dir.kaigi a) ++
  [(!(s.feeProposals.any fun p => p.enacted && p.accounts.contains a),.policy),
   (!(s.programs.any fun p => p.payout == a && !p.closed),.policy)] ++
  fxChecks c a ++ soraFsChecks s.soraFs a ++ kagemushaChecks s a ++
  [(!(c.amx.any (fun r => r.custody == a || r.escrows.any (fun (src,dst,settled) =>
      settled.isNone && (src.account == a || dst == a))) || (c.gameCustody a).isSome ||
      c.assetEscrows.contains a || c.vpnLeases.contains a || c.kaigiDeposits == some a),.policy),
   ((c.activeVpn a).isNone,.policy), (w.ledger.account a,.notFound),
   (!hasKey s a nonceKey,.policy), (!hasKey s a controlKey,.policy)] ++
  LifecycleDomainAccounts.readCheck (Rekey.Retention.privacy s.privacy a) ++
  (match s.dir.bindings.primaryLabel a with
    | none => []
    | some k => [(!s.dir.bindings.pendingRequest k,.policy), (!s.dir.bindings.recoveryPolicy k,.policy)]) ++
  [((s.ownedDomains a).isEmpty,.policy), ((s.ownedDefinitions a).isEmpty,.policy)] ++
  live s.references a ++ audit s.references a

end Iroha.Isi.Registry.AccountRemoval
