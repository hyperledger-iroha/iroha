import Iroha.Isi.Amx.Balances
import Iroha.Isi.Finance.OracleFeeRegistry

/-! The fee payout permission is pinned by the newest enacted revision, even in its enactment
block. The Finance model supplies the exact registry and certificate/proposal/attempt bindings.
Its projected attempt rows describe attempts after the Parliament restoration check. -/
namespace Iroha.Isi.Registry.Permissions.Fee
open Iroha.Isi.Finance.Oracle.Fee

structure WorldView where
  rows : State
  codec : Codec
  amx : Amx.Balances

def validated (view : WorldView) (l : Ledger) : Except Err (Option Registry) := do
  let key := "iroha:validation_fee_policy_registry_v1"
  let s := view.rows
  let c := view.codec
  let some (id,bytes) := s.parameters key | return none
  if id != key then throw .malformed
  let some r := c.decodeRegistry bytes | throw .malformed
  if !validRegistry c r then throw .policy
  for t in r.pricing do
    if !governed c s (.pricing t.auth.operator t.policy) t.auth then throw .policy
  for x in r.payouts do
    let some (name,payload) := s.parameters "sumeragi_npos_parameters" | throw .notFound
    let some d := c.networkXor name payload | throw .malformed
    if x.binding.custody.xor != d then throw .policy
    let some spec := l.spec d | throw .notFound
    if spec.scale != some 9 || view.amx.restricted d then throw .policy
    if !governed c s (.payout x.auth.operator x.binding) x.auth then throw .policy
  return some r

/-- A fourth component retains the wire identity of a decodable noncanonical transfer payload.
Only role normalization strips it. Direct permission tables continue to compare the full token. -/
def normalizeRoleToken (p : Perm) : Perm :=
  if p.name != "CanTransferAsset" then p else
  match p.scope with
  | [a,d,b,_encoding] => ⟨p.name,[a,d,b]⟩
  | _ => p

/-- The wrapper permission uses the global bucket 0. On a restricted participant,
the exact scoped treasury permission (data space n encoded as n+1) has the same owner. -/
def transferOwner (view : WorldView) (l : Ledger) (p : Perm) : Except Err (Option AccountId) := do
  let [acct,defn,bucket] := (normalizeRoleToken p).scope | throw .malformed
  let some registry ← validated view l | return none
  let some head := registry.payouts.getLast? | return none
  let custody := head.binding.custody
  let asset := view.amx.paymentAsset custody.treasury custody.asset
  let localBucket := match asset.scope with
    | .global => 0
    | .dataspace d => d.id + 1
  return if acct == custody.treasury.id && defn == custody.asset.id &&
      (bucket == 0 || bucket == localBucket) then
    some head.binding.vault else none

end Iroha.Isi.Registry.Permissions.Fee
