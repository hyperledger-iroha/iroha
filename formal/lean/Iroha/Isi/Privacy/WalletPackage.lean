import Iroha.Isi.Privacy.SpartanUnload
import Iroha.Isi.Privacy.WalletRequest

/-! Package verification common to the four ledger proof-consuming actions. The four
admissible effects select exact receipt, credential and predecessor terms. Other effect
constructors all fail the outer action check. A Package stores original proof bytes and
their signed public outputs. Hashes, P-256 signatures and sigma/omega verification are
parameters of the cryptographic interpretation. -/
namespace Iroha.Isi.Privacy.Wallet.Native

structure Send where
  credit : Nat
  receiver : Nat
  ordinal : Nat
  amount : Nat
  fee : Nat
  request : Nat
  lower : Nat
  upper : Nat
  deriving DecidableEq, Inhabited

structure Terms where
  nullifier : Nat
  ordinal : Nat
  amount : Nat
  charge : Nat
  quote : Nat
  deriving DecidableEq, Inhabited

inductive Effect where
  | bootstrap (enrollment marker : Nat)
  | retiring
  | send (s : Send)
  | unload (u : Terms)
  | other
  deriving DecidableEq, Inhabited

structure Public where
  version : Nat
  scheme : Nat
  relation : Nat
  credential : Nat
  retiring : Bool
  controls : Nat
  burned : Nat
  pendingRoot : Nat
  deriving DecidableEq, Inhabited

structure Lineage extends Public where
  head : Nat
  wallet : Nat
  paymentKey : Nat
  policyEpoch : Nat
  creditRoot : Nat
  proof : List UInt8
  deriving DecidableEq, Inhabited

structure Statement extends Public where
  asset : Nat
  sequence : Nat
  nextLoad : Nat
  pred : Nat
  succ : Nat
  effect : Effect
  deriving DecidableEq, Inhabited

structure Package where
  version : Nat
  statement : Statement
  omega : Option Lineage
  sigma : List UInt8
  receiptVersion : Nat
  operation : Nat
  capsule : Nat
  paymentDigest : Nat
  signature : Nat
  deriving DecidableEq, Inhabited

structure Control where
  version : Nat
  scheme : Nat
  wallet : Nat
  asset : Nat
  nonce : Nat
  /-- None is Activate, Some is CloseLoads at the bound next_load ordinal. -/
  closeOrdinal : Option Nat
  package : Nat
  signature : Nat
  deriving DecidableEq, Inhabited

structure Crypto extends Spartan.Crypto where
  nullifier : Nat → Nat → Nat → Nat
  operationId : Nat → Effect → Nat
  packageDigest : Package → Nat
  verifyReceipt : Nat → Nat → Package → Bool
  controlSignature : Nat → Control → Bool
  verifyProofs : List UInt8 → Wallet.Scheme → Package → Bool

def field (c : Crypto) (n : Nat) : Bool := n != 0 && c.fieldCanonical n

def Effect.consumes : Effect → Bool
  | .send _ | .unload _ | .retiring => true
  | _ => false

def Effect.valid (c : Crypto) : Effect → Bool
  | .bootstrap e m => e != 0 && m != 0
  | .retiring => true
  | .send s => field c s.credit && s.receiver != 0 && field c s.request && s.amount != 0 &&
    decide (s.amount+s.fee < 2^128 ∧ s.lower ≤ s.upper)
  | .unload u => field c u.nullifier && c.fieldCanonical u.quote && u.amount != 0 &&
    decide (u.charge ≤ u.amount ∧ u.amount < 2^128) && ((u.charge == 0) == (u.quote == 0))
  | .other => false

def walletEffect (c : Crypto) (scheme wallet : Nat) : Effect → Bool
  | .send s => s.receiver != wallet
  | .unload u => u.nullifier == c.nullifier scheme wallet u.ordinal
  | _ => true

def Statement.valid (s : Statement) (c : Crypto) : Bool :=
  s.version == 1 && s.scheme != 0 && s.relation != 0 && s.asset != 0 && field c s.credential &&
  decide (s.controls < 4) && c.fieldCanonical s.pred && field c s.succ && c.fieldCanonical s.pendingRoot &&
  s.effect.valid c && (if s.effect.consumes then s.pendingRoot != 0 else s.burned == 0 && s.pendingRoot == 0) &&
  match s.effect with
  | .bootstrap _ _ => s.sequence == 0 && s.pred == 0 && !s.retiring && s.nextLoad == 0 && s.controls == 0
  | _ => s.sequence != 0 && s.pred != 0 && (s.effect != .retiring || s.retiring)

def Lineage.valid (l : Lineage) (c : Crypto) : Bool :=
  l.version == 1 && l.scheme != 0 && l.relation != 0 && l.wallet != 0 && field c l.credential &&
  c.keyValid l.paymentKey && field c l.head && field c l.pendingRoot && field c l.creditRoot &&
  decide (l.controls < 4) && !l.proof.isEmpty

def Lineage.matches (l : Lineage) (c : Crypto) (s : Statement) : Bool :=
  l.valid c && l.scheme == s.scheme && l.relation == s.relation && l.head == s.pred &&
  l.credential == s.credential && l.burned == s.burned && l.pendingRoot == s.pendingRoot &&
  l.controls == s.controls && l.retiring == (if s.effect == .retiring then false else s.retiring) &&
  walletEffect c s.scheme l.wallet s.effect

def Package.versions (p : Package) : Bool :=
  p.version == 1 && p.statement.version == 1 && p.omega.all (·.version == 1) && p.receiptVersion == 1

def Package.shaped (p : Package) (c : Crypto) : Bool :=
  p.versions && p.statement.valid c && !p.sigma.isEmpty && field c p.operation && p.capsule != 0 &&
  c.fieldCanonical p.paymentDigest && c.signatureCanonical p.signature &&
  p.omega.isSome == p.statement.effect.consumes && p.omega.all (fun l => l.matches c p.statement) &&
  p.paymentDigest == 0

def Package.signed (p : Package) (c : Crypto) (wallet key : Nat) : Bool :=
  p.shaped c && p.operation == c.operationId wallet p.statement.effect && c.verifyReceipt key wallet p

def Package.forCredential (p : Package) (c : Crypto) (credential : Credential) : Bool :=
  let s := p.statement
  s.scheme == credential.scheme && s.asset == credential.asset && s.credential == c.credential credential &&
  walletEffect c s.scheme credential.wallet s.effect &&
  (match s.effect with | .bootstrap e _ => e == credential.enrollment | _ => true) &&
  p.omega.all (fun l => l.wallet == credential.wallet && l.paymentKey == credential.paymentKey) &&
  p.signed c credential.wallet credential.paymentKey

def Control.valid (t : Control) (c : Crypto) (p : Credential) : Bool :=
  t.version == 1 && [t.scheme,t.wallet,t.asset,t.nonce].all (· != 0) && field c t.package &&
  t.scheme == p.scheme && t.asset == p.asset && t.wallet == p.wallet &&
  c.signatureCanonical t.signature && c.controlSignature p.paymentKey t

def exactCerts (c : Crypto) (p : Credential) (cs : List Certificate) (extra : Option Nat) : Bool :=
  let expected := (p.issuer,0) :: extra.toList.map (fun h => (h,1))
  setValid c.toHashes cs && cs.all (fun t => t.scheme == p.scheme && expected.contains (c.certificate t,t.role.val)) &&
  expected.all (fun pair => cs.any (fun t => (c.certificate t,t.role.val) == pair))

def proofBytes (p : Package) := p.sigma.length + (p.omega.map (fun l => l.proof.length)).getD 0

def quotaChecks (q : WorldProofs.Quota) (p : Package) : WorldChecks.Checks :=
  if p.omega.isSome then Spartan.quotaChecks q (proofBytes p)
  else
    let n := proofBytes p
    let within := fun (limit x : Nat) => limit == 0 || decide (x ≤ limit)
    [(within q.maxProofSize n,.policy), (decide (q.ops+1 ≤ u32Max ∧ q.calls+1 ≤ u32Max),.arithmetic),
     (within q.maxTxCalls (q.calls+1),.policy), (decide (q.blockCalls+q.calls+1 ≤ u32Max),.arithmetic),
     (within q.maxBlockCalls (q.blockCalls+q.calls+1),.policy), (decide (q.blockOps+q.ops+1 ≤ u32Max),.arithmetic),
     (within q.maxBlockOps (q.blockOps+q.ops+1),.policy), (decide (n ≤ u64Max ∧ q.bytes+n ≤ u64Max ∧
       q.blockBytes+q.bytes+n ≤ u64Max),.arithmetic), (within q.maxBlockBytes (q.blockBytes+q.bytes+n),.policy)]

def charge (q : WorldProofs.Quota) (p : Package) : WorldProofs.Quota :=
  {q with calls := q.calls+(if p.omega.isSome then 2 else 1), bytes := q.bytes+proofBytes p, ops := q.ops+1}

end Iroha.Isi.Privacy.Wallet.Native
