import Iroha.Isi.Finance.OracleReportTypes
import Iroha.Isi.Asset.NumericApply

/-! Oracle numeric movements reuse the ambient transfer kernel. A retained penalty or escrow
payout follows the same debit exception and receiver checks as a retained unbond. Rewards keep
the ordinary outbound control check, while only user-funded dispute bonds record retail payments.
The Core movement uses the numeric model's explicit prepared-to-live balance alignment domain. -/

namespace Iroha.Isi.Finance.Oracle

open Iroha.Isi.Asset
namespace Money

structure State extends Oracle.State where
  numeric : Numeric.State
  economics : Economics
  stats : Table (String × AccountId) Stats
  disputes : Table UInt64 Dispute
  windows : Table WindowKey Window

def numLens : Lens State Numeric.State where
  get := State.numeric
  put s n := {s with numeric := n}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def oracleLens : Lens State Oracle.State where
  get := State.toState
  put s o := {s with toState := o}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def key (a : AccountId) (d : AssetDefId) : AssetKey := ⟨a,d,.global⟩

def satInc (n : UInt64) := if n == 18446744073709551615 then n else n+1

def counted (s : State) (f : String) (a : AccountId) (cls : Class) : State :=
  let row := (s.stats (f,a)).getD {}
  let stats := match cls with
    | .inlier => {row with rewards := satInc row.rewards, inliers := satInc row.inliers}
    | .outlier => {row with slashes := satInc row.slashes, outliers := satInc row.outliers}
    | .error => {row with slashes := satInc row.slashes, errors := satInc row.errors}
    | .noShow => {row with slashes := satInc row.slashes, noShows := satInc row.noShows}
    | _ => {row with slashes := satInc row.slashes}
  {s with stats := put s.stats (f,a) (some stats)}

def price (e : Economics) : Class → Nat
  | .inlier => e.reward | .outlier | .dispute => e.outlier | .error | .badSignature => e.error | .noShow => e.noShow

def historyFor (s : Oracle.State) (feed : String) := (s.history feed).getD []

def latest (s : Oracle.State) (feed : String) : Nat :=
  (historyFor s feed).foldl (fun high r => max high r.slot.toNat) 0

def retained (s : Oracle.State) (k : WindowKey) :=
  (historyFor s k.feed).find? fun r => r.version == k.version && r.slot == k.slot && r.request == k.request

end Money
end Iroha.Isi.Finance.Oracle
