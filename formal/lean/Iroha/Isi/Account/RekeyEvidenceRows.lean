import Iroha.Isi.Account.RekeyRewards

/-! Typed record checks for the block-wide native fee corpus. Each decoded payload carries
its original encoded storage value for the canonical proof serializer. Hashes and Norito
encodings, including framed sizes, are parameters. Quantities are in Core exact units and
integer fields use their native u64 or validated u128 domain. -/
namespace Iroha.Isi.Account.Rekey.Evidence
open Iroha.Isi.Account.Alias (Check check need)
open Iroha.Isi.Finance.Oracle.Fee (Registry Payout validPayout validRegistry)
abbrev Bytes := Rewards.Bytes
abbrev Amounts := List (AccountId × Nat)

structure Allocation where
  sequence : UInt64
  period : UInt64
  height : UInt64
  sbd : Nat
  minimum : Nat
  xor : Nat
  service : Amounts
  gross : Amounts
  referenceSizes : List (Option Nat)
  framedBytes : Option Nat

structure Entitlement where
  height : UInt64
  start : UInt64
  stop : UInt64
  validators : List (AccountId × AccountId)
  shares : Amounts
  sequence : UInt64
  validator : AccountId
  page : UInt64

structure Exposure where
  period : UInt64
  validator : AccountId
  page : UInt64
  /-- Number of service blocks and map from reward recipient to exact eligible stake. -/
  cohorts : List (Nat × Amounts)
  framedBytes : Option Nat

inductive Tag
  | head | receipt | allocation | entitlement | aliasRow | revision | attempt | claim | service | exposure
  deriving DecidableEq

inductive Payload
  | head (height sequence : UInt64) (wallet : AccountId) (lastHash : Option Bytes)
  | receipt (height : UInt64) (account : AccountId) (idHex : String) (paid waived scheduled : Nat)
  | allocation (a : Allocation) (source : Bool)
  | entitlement (v : Entitlement)
  | aliasRow (account original : AccountId)
  | revision (r : Rewards.Revision)
  | attempt (height : UInt64) (refs : List (Option Nat)) (sbd minimum : Nat)
  | claim (height : UInt64) (account original : AccountId) (revision : UInt64) (xor : Nat)
  | service (period : UInt64) (weights : Amounts)
  | exposure (page : Exposure)
  | custody (p : Payout) (pending reserve fundsX fundsY scale : Nat)
  | registry (r : Registry)

def Payload.tag : Payload → Option Tag
  | .head .. => some .head | .receipt .. => some .receipt | .allocation .. => some .allocation
  | .entitlement .. => some .entitlement | .aliasRow .. => some .aliasRow | .revision .. => some .revision
  | .attempt .. => some .attempt | .claim .. => some .claim | .service .. => some .service
  | .exposure .. => some .exposure | _ => none

structure Record where
  key : String
  payload : Payload
  /-- Retained value for fields outside the typed projections. Custody with no State
  uses the default custody record. The registry carries its complete typed value. -/
  source : Option Bytes

structure Codec where
  /-- Native typed row decoder. The flag selects exact canonical decoding for immutable
  changed/pre-block values, and the normal typed state reader for reattached sources. -/
  decode : Bool → Tag → Bytes → Option Payload
  custodyState : Bytes → Option (Nat × Nat)
  checkpoint : Bytes → Option (UInt64 × UInt64)
  journal : Bytes → Option (String × Bytes)
  /-- Fixed-width path, compressed node depth and hash. -/
  node : Bytes → Option (Nat × Nat × Nat)
  emptyHash : Nat
  nodeHash : Nat → Nat → Nat
  /-- Canonical framed serialization of the snapshot and complete fixed-path proof. -/
  snapshotBytes : UInt64 → Nat → Nat → Nat → Option Bytes
  proofBytes : Bytes → Bytes → List Nat → UInt64 → List Record → Option Bytes

def month (n : UInt64) : Bool :=
  (Iroha.Isi.Asset.Maintenance.bounds n.toNat).toOption.any (fun p => p.1 == n.toNat)

def bounded (s : Rewards.State) (a : AccountId) : Bool :=
  (s.fee.codec.identityLength a).any (· ≤ 256)

def exposureValid (s : Rewards.State) (p : Exposure) : Bool :=
  let recipients := (p.cohorts.flatMap (fun (_,stakes) => stakes.map Prod.fst)).eraseDups
  bounded s p.validator && !p.cohorts.isEmpty && p.cohorts.length ≤ 1024 &&
    (p.cohorts.map (fun x => x.2.length)).sum ≤ 4096 &&
    p.cohorts.all (fun (blocks,stakes) => blocks > 0 && !stakes.isEmpty && stakes.length ≤ 256 &&
      stakes.all (·.2 > 0)) && (p.cohorts.map Prod.fst).sum < 2^64 &&
    recipients.length ≤ 256 && recipients.all (bounded s) &&
    (p.cohorts.zip (p.cohorts.drop 1)).all (fun (a,b) => a.2 != b.2) &&
    p.framedBytes.any (· ≤ 128*1024)

def valid (c : Rewards.Codec) (s : Rewards.State) (r : Record) : Bool := Id.run do
  let k := r.key
  let scope := k.contains "/ValidationFeeRewards/"
  let h := s.height
  if h == 0 then return false
  match r.payload with
  | .registry reg => return k == "native_fee_registry_v1" && validRegistry s.fee.codec reg
  | .head atH seq wallet last =>
    return atH == h && ((seq == 0) == last.isNone) &&
      c.path ("retail_fee_heads_v1/" ++ c.accountHash wallet) == some k
  | .receipt atH a hash paid waived scheduled =>
    return atH == h && paid + waived < 2^64 && paid + waived == scheduled &&
      c.path ("retail_fee_receipts_v1/" ++ c.accountHash a ++ "/" ++ hash) == some k
  | .custody p pending reserve x y scale =>
    let key := (c.scope p.custody).bind (fun prefixKey => c.path (prefixKey ++ "/State"))
    return validPayout s.fee.codec p && scale ≤ 18 && pending ≤ x && reserve ≤ y &&
      key == some k && scope && k.endsWith "/State"
  | .service n weights =>
    return month n && !weights.isEmpty && weights.length ≤ 4096 && weights.all (·.2 > 0) &&
      scope && k.endsWith ("/Service/" ++ Rewards.pad n)
  | .allocation a source =>
    return (if source then a.height ≤ h else a.height == h) && a.height != 0 && a.sbd > 0 &&
      a.minimum > 0 && !a.service.isEmpty && a.service.length ≤ 4096 && a.service.all (·.2 > 0) &&
      a.gross.map Prod.fst == a.service.map Prod.fst && a.referenceSizes.length ≤ 5 &&
      a.referenceSizes.all (fun n => n.any (· ≤ 16384)) && a.framedBytes.any (· ≤ 3*1024*1024) &&
      (a.gross.map Prod.snd).sum < 2^128 && (a.gross.map Prod.snd).sum == a.xor && a.xor ≥ a.minimum &&
      scope && k.endsWith ("/Allocation/" ++ toString a.sequence)
  | .exposure p =>
    return month p.period && exposureValid s p && scope &&
      k.endsWith ("/Exposure/" ++ Rewards.pad p.period ++ "/" ++ c.accountHash p.validator ++ "/" ++ Rewards.pad p.page)
  | .entitlement e =>
    return e.height == h && e.stop > e.start && !e.shares.isEmpty && e.shares.length ≤ 256 &&
      e.validators.map Prod.fst == e.shares.map Prod.fst && (e.shares.map Prod.snd).sum < 2^128 &&
      scope && k.endsWith ("/Entitlement/" ++ Rewards.pad e.sequence ++ "/" ++
        c.accountHash e.validator ++ "/" ++ Rewards.pad e.page)
  | .attempt atH refs x y =>
    return atH == h && refs.length ≤ 5 && refs.all (fun n => n.any (· ≤ 16384)) &&
      x > 0 && y > 0 && scope && k.contains "/Attempt/"
  | .claim atH _ _ _ q => return atH == h && q > 0 && scope && k.contains "/Claim/"
  | .aliasRow a original =>
    return scope && bounded s a && bounded s original && k.endsWith ("/BeneficiaryAlias/" ++ c.accountHash a)
  | .revision v =>
    return v.height > 0 && bounded s v.account && bounded s v.original && v.previous.all (bounded s) &&
      v.height ≤ h && ((v.index == 0 && v.account == v.original && v.previous.isNone) ||
        (v.index != 0 && v.previous.any (· != v.account))) && scope &&
      k.endsWith ("/BeneficiaryHistory/" ++ c.accountHash v.original ++ "/" ++ Rewards.pad v.index)

end Iroha.Isi.Account.Rekey.Evidence
