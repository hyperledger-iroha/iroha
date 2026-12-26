import Iroha.Isi.Account.RekeyEvidenceSources

/-! Block-wide validation called after native beneficiary rekey. It uses the changed keys
from all transactions in the block plus the current overlay, the post-write balances and
the block undo preimages. Snapshot and proof bytes use the same framed serialization and
the same number of fixed-width siblings as the Rust budgeting path. -/
namespace Iroha.Isi.Account.Rekey.Evidence
open Iroha.Isi.Account.Alias (Check check need)
open Iroha.Isi.Finance.Oracle.Fee (Registry Payout)

def active (reg : Option Registry) (h : UInt64) : Option Payout := do
  let ps := (← reg).payouts
  return (← (ps.reverse.find? (·.auth.enacted < h)).orElse (fun _ => ps.getLast?)).binding

def balance (amx : Amx.Balances) (l : Ledger) (d : AssetDefId) (a : AccountId) : Check Nat := do
  let spec ← need (l.spec d)
  let scale ← need spec.scale .malformed
  let some n := l.bal (amx.paymentAsset a d) | return 0
  check (scale ≤ 18)
  let divisor := 10^(maxScale-scale)
  check (n % divisor == 0 && n / divisor < 2^128) .arithmetic
  return n / divisor

def snapshots (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (l : Ledger)
    (reg : Option Registry) : Check (List Record) := do
  let mut rows := []
  if let some binding := active reg s.height then
    let k := binding.custody
    let scope ← need (rc.scope k) .malformed
    let stateKey ← Rewards.key rc scope "State"
    let (pending,reserve) := (← Rewards.readVal s stateKey c.custodyState).getD (0,0)
    let x ← balance s.fee.amx l k.asset k.treasury
    let y ← balance s.fee.amx l k.xor k.reward
    let xs ← need (l.spec k.xor)
    let scale ← need xs.scale .malformed
    rows := [⟨stateKey,.custody binding pending reserve x y scale,s.raw stateKey⟩]
  if let some r := reg then
    let key ← need (rc.path "native_fee_registry_v1") .malformed
    rows := rows ++ [⟨key,.registry r,none⟩]
  return rows

def collect (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (l : Ledger) : Check (List Record) := do
  let reg ← Iroha.Isi.Registry.Permissions.Fee.validated s.fee l
  let initial ← snapshots c rc s l reg
  let mut rows ← (s.changed.eraseDups.mergeSort (· ≤ ·)).foldlM (addChanged c rc s) initial
  if let some p := active reg s.height then
    let scope ← need (rc.scope p.custody) .malformed
    rows ← entitlementSources c rc s scope rows
  if let some p := reg.bind (·.payouts.getLast?) then
    let scope ← need (rc.scope p.binding.custody) .malformed
    rows ← beneficiarySources c rc s scope rows
  rows := rows.mergeSort fun a b => a.key ≤ b.key
  check (rows.all (valid rc s))
  check ((rows.map Record.key).Pairwise (· < ·))
  return rows

def headsRoot (c : Codec) (s : Rewards.State) : Check Nat := do
  let some bs := s.raw "retail_fee_head_tree_v1/Root" | return c.emptyHash
  let (path,depth,hash) ← need (c.node bs) .malformed
  check (depth ≤ 256)
  -- Node paths are interpreted least-significant bit first within each byte.
  return (List.range depth).reverse.foldl (fun h i => if path.testBit i then c.nodeHash c.emptyHash h
    else c.nodeHash h c.emptyHash) hash

def witnessKey : Bytes := 0xDA :: "iroha:fee-evidence:root:v1".toUTF8.data.toList

def proof (c : Codec) (s : Rewards.State) (rs : List Record) : Check Bytes := do
  let root ← headsRoot c s
  let snap ← need (c.snapshotBytes s.height c.emptyHash root rs.length) .malformed
  need (c.proofBytes witnessKey snap (List.replicate 256 c.emptyHash) s.height rs) .malformed

def validate (c : Codec) (rc : Rewards.Codec) (s : Rewards.State) (l : Ledger) : Check Unit := do
  let rs ← collect c rc s l
  check (rs.length ≤ 4096)
  let bytes ← proof c s rs
  check (bytes.length ≤ 8*1024*1024)

theorem valid_iff (c rc s l) : validate c rc s l = .ok () ↔
    ∃ rs bytes, collect c rc s l = .ok rs ∧ rs.length ≤ 4096 ∧ proof c s rs = .ok bytes ∧
      bytes.length ≤ 8*1024*1024 := by
  cases h : collect c rc s l with
  | error e => simp [validate,h,Bind.bind,Except.bind]
  | ok rs =>
    cases hp : proof c s rs with
    | error e =>
      by_cases n : rs.length ≤ 4096 <;> simp [validate,h,hp,check,n,Bind.bind,Except.bind]
    | ok bytes =>
      by_cases n : rs.length ≤ 4096 <;> by_cases b : bytes.length ≤ 8*1024*1024 <;>
        simp [validate,h,hp,check,n,b,Bind.bind,Except.bind]

end Iroha.Isi.Account.Rekey.Evidence
