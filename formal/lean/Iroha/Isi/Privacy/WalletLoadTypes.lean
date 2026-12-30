import Iroha.Isi.Privacy.WalletCertificates

namespace Iroha.Isi.Privacy.Wallet

structure ChargeQuote where
  version : Nat
  scheme : Nat
  asset : Nat
  wallet : Nat
  isLoad : Bool
  ordinal : Nat
  net : Nat
  online : Nat
  beneficiary : Nat
  issued : Nat
  signer : Nat
  signature : Nat
  deriving DecidableEq

structure QuoteMaterial where
  digest : ChargeQuote → Nat
  verify : Nat → ChargeQuote → Bool

def ChargeQuote.valid (q : ChargeQuote) (c : Hashes) : Bool :=
  q.version == 1 && [q.scheme,q.asset,q.wallet,q.beneficiary,q.signer].all (· != 0) &&
    c.fieldCanonical q.signer && q.online != 0 &&
    (if q.isLoad then decide (q.net+q.online < 2^128) else q.net != 0 && decide (q.online ≤ q.net)) &&
    c.signatureCanonical q.signature

def ChargeQuote.verified (q : ChargeQuote) (c : Hashes) (m : QuoteMaterial) (scheme : Scheme)
    (cert : Certificate) : Bool :=
  q.valid c && q.scheme == c.scheme scheme && c.certificate cert == q.signer &&
    cert.verified c scheme && cert.role.val == 1 && m.verify cert.key q

def ChargeQuote.terms (q : ChargeQuote) (load : Bool) (wallet ord amount online : Nat) : Bool :=
  q.isLoad == load && q.wallet == wallet && q.ordinal == ord && q.net == amount && q.online == online

namespace Load

structure Instruction (α : Type) where
  scheme : Nat
  wallet : Nat
  asset : Nat
  ordinal : Nat
  request : Nat
  amount : Nat
  charge : Option (α × AccountId)
  deriving DecidableEq

abbrev Wire := Instruction (List UInt8)
abbrev Command := Instruction ChargeQuote

structure Receipt where
  version : Nat
  scheme : Nat
  asset : Nat
  wallet : Nat
  ordinal : Nat
  amount : Nat
  online : Nat
  quote : Nat
  transaction : Nat
  height : Nat
  request : Nat
  payerDigest : Nat
  deriving DecidableEq

structure Issuance where
  command : Command
  payer : AccountId
  body : Receipt
  deriving DecidableEq

def Receipt.valid (c : Hashes) (r : Receipt) : Bool :=
  r.version == 1 && [r.scheme,r.asset,r.wallet,r.request,r.transaction,r.payerDigest,r.amount].all (· != 0) &&
    decide (2 ≤ r.height) && c.fieldCanonical r.quote && (r.online == 0) == (r.quote == 0) &&
    decide (r.ordinal + 1 < 2^128 ∧ r.amount + r.online < 2^128)

def Issuance.valid (c : Hashes) (m : QuoteMaterial) (account : AccountId → Option Nat)
    (s wallet request : Nat) (i : Issuance) : Bool :=
  let r := i.body
  let cmd := i.command
  s != 0 && wallet != 0 && request != 0 && r.valid c && cmd.scheme == s &&
  cmd.wallet == wallet && cmd.request == request && r.scheme == s && r.wallet == wallet &&
  cmd.amount == r.amount && cmd.asset == r.asset && cmd.ordinal == r.ordinal && cmd.request == r.request &&
  account i.payer == some r.payerDigest && match cmd.charge with
    | none => r.online == 0 && r.quote == 0
    | some (q,a) => q.valid c && q.terms true r.wallet r.ordinal r.amount r.online &&
      q.scheme == s && q.asset == r.asset && m.digest q == r.quote && account a == some q.beneficiary

def decoded (decode : List UInt8 → Option ChargeQuote) (w : Wire) : Option Command := do
  let charge ← match w.charge with
    | none => some none
    | some (bytes,a) => do
      guard (decide (bytes.length ≤ 1024))
      let q ← decode bytes
      pure (some (q,a))
  return ⟨w.scheme,w.wallet,w.asset,w.ordinal,w.request,w.amount,charge⟩

/-- Projection of the committed handshake parameter. The only wire encoding for DA is RS16. -/
structure Handshake where
  global : Bool
  version : Nat
  amxHash : Nat
  policyHash : Nat
  chunk : Nat
  dataShards : Nat
  parity : Nat
  maxPayload : Nat
  maxCount : Nat

def Handshake.globalValid (r : Handshake) : Bool :=
  let cap := r.chunk * r.dataShards
  let stripes := (r.maxPayload+cap-1)/cap
  let rest := r.maxPayload-(stripes-1)*cap
  let terminal := ((rest+2*r.dataShards-1)/(2*r.dataShards))*2
  let n := r.dataShards+r.parity
  r.global && r.version == 1 && r.amxHash%2 == 1 && r.policyHash%2 == 1 &&
  decide (2 ≤ r.chunk ∧ r.chunk ≤ 256*1024 ∧ r.chunk%2 = 0 ∧
    1 ≤ r.dataShards ∧ r.dataShards ≤ 16 ∧ 1 ≤ r.parity ∧ r.parity ≤ 16 ∧
    1 ≤ r.maxPayload ∧ r.maxPayload ≤ 16*1024*1024 ∧ 1 ≤ r.maxCount ∧ r.maxCount ≤ 1024 ∧
    stripes*n ≤ r.maxCount ∧ ((stripes-1)*r.chunk+terminal)*n ≤ 32*1024*1024)

structure Binding where
  authority : AccountId
  signedHash : Nat
  entryHash : Nat
  entryIndex : Nat
  instructions : Nat → Option Wire

structure Genesis where
  header : Nat
  entryHash : Nat
  entryIndex : Nat
  global : Bool

end Load
end Iroha.Isi.Privacy.Wallet
