import Iroha.Isi.Privacy.WalletRecords
import Iroha.Isi.Privacy.Bridge

/-! Permanent registration of one exact KAGEMUSHA reserve bucket. An equal retry checks
both original records and returns before incrementing either reference count. Other
custody indexes are read through the numeric asset owner's decoded projections.
The reserve key is a pure function of the complete asset bucket. A payment may
reuse its unmetered derivation for the same account, definition and scope. The
owner index and registration are always reread and validated on this World. -/
namespace Iroha.Isi.Privacy.Wallet.Registry
open Iroha.Isi.Asset (Numeric.Custody)

structure State extends Wallet.State where
  otherCustody : Iroha.Isi.Asset.Numeric.Custody
  privacy : Reserve.State
  owners : Nat → Cell (Nat × Nat)
  accountRefs : Nat → Cell Nat
  definitionRefs : Nat → Cell Nat

def project (w : World State) : World Wallet.State := ⟨w.ledger,w.authz,w.fam.toState⟩

def management (r : Registration) : Perm := ⟨"CanManageKagemushaWallet",[r.asset.definition.id]⟩

structure Payload where
  scheme : Nat
  schemeBytes : List UInt8
  assetBytes : List UInt8
  reserve : AccountId
  scope : Scope

structure Codec extends Wallet.Hashes where
  decodeScheme : List UInt8 → Option Scheme
  decodeAsset : List UInt8 → Option Asset
  encodeRegistration : Registration → Option Nat
  /-- The canonical encoding and keyed digest for each permanent index namespace. -/
  reserveKey : AssetKey → Option Nat
  accountKey : AccountId → Option Nat
  definitionKey : AssetDefId → Option Nat
  privacyKey : AssetKey → Option Nat
  encodeOwner : Nat × Nat → Bool
  encodeCount : Nat → Bool

def reserve (r : Registration) : AssetKey := ⟨r.reserve,r.asset.definition,r.scope⟩

def decode (c : Codec) (p : Payload) : Option Registration := do
  guard (decide (p.schemeBytes.length ≤ 512))
  let s ← c.decodeScheme p.schemeBytes
  guard (s.valid c.toHashes && c.scheme s == p.scheme)
  guard (decide (p.assetBytes.length ≤ 512))
  let a ← c.decodeAsset p.assetBytes
  return ⟨s,a,p.reserve,p.scope⟩

def refChecks (c : Codec) (rows : Nat → Cell Nat) (key : Option Nat) : List (Bool × Err) :=
  let v := rows (key.getD 0)
  let old := v.join.getD 0
  [(key.any (· != 0), .malformed), (v.all (fun x => x.any (fun n => decide (0 < n ∧ n ≤ u64Max))), .malformed),
   (decide (old < u64Max), .arithmetic), (c.encodeCount (old+1), .malformed)]

def ownerRead (c : Codec) (s : State) (k : AssetKey) : Option Registration := do
  let id ← c.reserveKey k
  guard (id != 0)
  let (scheme,asset) ← (s.owners id).join
  let r ← (s.registrations (scheme,asset)).join
  guard (validRegistration c.toHashes scheme asset r && reserve r == k)
  return r

def existing (c : Codec) (s : State) (r : Registration) := s.registrations (c.scheme r.scheme,c.asset r.asset)

def available (c : Codec) (w : World State) (r : Registration) : List (Bool × Err) :=
  let s := w.fam
  let k := reserve r
  let other := s.otherCustody
  [((Iroha.Isi.Asset.Numeric.noNative other k).toOption.isSome, .policy),
   ((Iroha.Isi.Asset.Numeric.noSora other k).toOption.isSome, .policy),
   (!other.sccpRoutes.contains k.account, .policy),
   ((Iroha.Isi.Asset.Numeric.noFx other k).toOption.isSome, .policy),
   ((Bridge.owner s.privacy c.privacyKey k).toOption == some none, .policy),
   ((other.games k.account).isNone, .policy),
   ((c.reserveKey k).any (fun id => id != 0 && (s.owners id).isNone), .policy)]

def checks (c : Codec) (a : AccountId) (p : Payload) (r : Registration) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  let d := r.asset.definition
  let asset := c.asset r.asset
  let id := c.reserveKey (reserve r)
  [(validRegistration c.toHashes p.scheme asset r, .malformed),
   (r.scheme.network == s.network, .policy), ((w.ledger.spec d).isSome && (s.incarnation d).isSome, .notFound),
   (s.incarnation d == some r.asset.incarnation && (w.ledger.spec d).any
        (fun spec => spec.scale.getD maxScale == r.asset.scale) && homeMatches s.toState r, .policy),
   (a == r.reserve && w.authz.holds a (management r), .unauthorized), ((c.encodeRegistration r).isSome, .malformed)] ++
  match existing c s r with
  | some old => [(old == some r, .alreadyExists), ((ownerRead c s (reserve r)).isSome, .notFound),
       (registration c.toHashes (project w) p.scheme asset == some r, .policy)]
  | none => available c w r ++ [(id.any (· != 0), .malformed), ((s.owners (id.getD 0)).isNone, .alreadyExists),
       (c.encodeOwner (p.scheme,asset), .malformed)] ++ refChecks c s.accountRefs (c.accountKey r.reserve) ++
       refChecks c s.definitionRefs (c.definitionKey d)

def bump (rows : Nat → Cell Nat) (id : Nat) := putRow rows id (some (some ((rows id).join.getD 0 + 1)))

def after (c : Codec) (r : Registration) (s : State) : State :=
  if (existing c s r).isSome then s else
  let pair := (c.scheme r.scheme,c.asset r.asset)
  {s with registrations := putRow s.registrations pair (some (some r))
          owners := putRow s.owners ((c.reserveKey (reserve r)).getD 0) (some (some pair))
          accountRefs := bump s.accountRefs ((c.accountKey r.reserve).getD 0)
          definitionRefs := bump s.definitionRefs ((c.definitionKey r.asset.definition).getD 0)}

def exec (c : Codec) (a : AccountId) (p : Payload) : Prog State Unit := do
  let w ← view
  require (p.scheme != 0) .malformed
  require w.fam.tx.isSome .policy
  let r ← expect (decode c p) .malformed
  checkAll (checks c a p r w)
  setFam (after c r w.fam)

theorem success (c a p) (w out : World State) :
    (exec c a p).run w = .ok ((),out) ↔ p.scheme ≠ 0 ∧ w.fam.tx.isSome = true ∧ ∃ r,
      decode c p = some r ∧ (∀ g ∈ checks c a p r w, g.1 = true) ∧ out = {w with fam := after c r w.fam} := by
  isi_ok [exec,checkAll_ok]
  simp

theorem within (c a p) : (exec c a p).Within Effects.tables := by
  unfold exec
  effects [checkAll_within]

theorem authority (h : (exec c a p).run w = .ok ((),out)) :
    ∃ r, decode c p = some r ∧ a = r.reserve ∧ w.authz.holds a (management r) = true := by
  obtain ⟨_,_,r,hd,hv,_⟩ := (success ..).1 h
  have ha := hv (a == r.reserve && w.authz.holds a (management r),.unauthorized) (by simp [checks])
  simpa [Bool.and_eq_true] using (show ∃ x, decode c p = some x ∧ (a == x.reserve && w.authz.holds a (management x)) = true from ⟨r,hd,ha⟩)

theorem retry_unchanged (h : (exec c a p).run w = .ok ((),out)) (hd : decode c p = some r)
    (present : (existing c w.fam r).isSome = true) : out = w := by
  obtain ⟨_,_,r',hd',_,rfl⟩ := (success ..).1 h
  rw [hd] at hd'
  cases hd'
  simp [after,present]

theorem installed (h : (exec c a p).run w = .ok ((),out)) (hd : decode c p = some r)
    (newRow : existing c w.fam r = none) :
    existing c out.fam r = some (some r) ∧
    out.fam.owners ((c.reserveKey (reserve r)).getD 0) = some (some (c.scheme r.scheme,c.asset r.asset)) ∧
    (out.fam.accountRefs ((c.accountKey r.reserve).getD 0)).join =
      some ((w.fam.accountRefs ((c.accountKey r.reserve).getD 0)).join.getD 0 + 1) := by
  obtain ⟨_,_,r',hd',_,rfl⟩ := (success ..).1 h
  rw [hd] at hd'
  cases hd'
  simp only [after,newRow,Option.isSome_none, Bool.false_eq_true, if_false]
  simp [existing,bump,putRow]

isi "iroha.kagemusha.wallet.ledger.v1" / "Register" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kagemusha_wallet.rs::impl Execute for KagemushaWalletLedgerV1", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::pub(crate) fn register(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn require_asset(", "crates/iroha_core/src/kagemusha_wallet_v1/wsv.rs::fn insert_immutable(", "crates/iroha_core/src/kagemusha_wallet_v1/custody.rs::pub fn reserve_registration(", "crates/iroha_core/src/kagemusha_wallet_v1/custody.rs::pub(crate) fn reserve_registration_for_payment(", "crates/iroha_core/src/kagemusha_wallet_v1/custody.rs::fn projected_key(", "crates/iroha_core/src/kagemusha_wallet_v1/storage.rs::pub(super) fn reserve_key(", "crates/iroha_core/src/fastpq/transfer_digest_plan/accounts.rs::pub(crate) fn reserve_projection(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_not_kagemusha_reserve_source(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn ensure_kagemusha_reserve_available(", "crates/iroha_core/src/smartcontracts/isi/asset.rs::fn ensure_no_custody_owner("]
  model := exec
  characterization := [success]
  effects := [within]
  authority := [authority]
  invariant := [retry_unchanged,installed]

end Iroha.Isi.Privacy.Wallet.Registry
