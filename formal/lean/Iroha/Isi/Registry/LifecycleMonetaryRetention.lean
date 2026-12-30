import Iroha.Isi.Registry.MetadataCommon

/-! After moderation, the retirement handler checks enacted validation-fee proposals and FX policy.
After the reserve scans, it checks governance, game, oracle, both monetary cuts, repo, settlement
and pinned custody. The final read validates every signed NPoS parameter before comparing XOR. -/
namespace Iroha.Isi.Registry.LifecycleRetention
open Metadata (Guards checks checks_ok checks_within)

inductive Proposal where
  | other | feePolicy (ds xor : AssetDefId) | payout (ds xor : AssetDefId)

def Proposal.has (d : AssetDefId) : Proposal → Bool
  | .other => false | .feePolicy ds x | .payout ds x => d == ds || d == x

structure FeeTables where
  index : List Nat
  proposals : Nat → Option (Bool × Proposal)
  /-- JSON-decoded FX corridors for the retained custom parameter, in map order. -/
  fx : Option (String × Option (List (AssetDefId × AssetDefId)))

def feeChecks (s : FeeTables) (ds : List AssetDefId) : Guards :=
  [(!(s.index.any fun id => (s.proposals id).any (fun (enacted,p) => enacted && ds.any (fun d => p.has d))),.policy)]

def fxChecks (s : FeeTables) (d : AssetDefId) : Guards :=
  match s.fx with
  | none => []
  | some (name,rows) => [(name == "iroha:fx_corridor_policies",.malformed), (rows.isSome,.malformed),
      (!(rows.any (·.any fun (src,dst) => d == src || d == dst)),.policy)]

def feesAndFx (s : FeeTables) (d : AssetDefId) := feeChecks s [d] ++ fxChecks s d

structure Staking where
  currency : AssetDefId
  /-- Canonical image of the other typed policy fields. -/
  rest : String
  deriving DecidableEq

structure PolicyCut where
  fee : Option AssetDefId
  staking : Option Staking
  legacyGenesis : Option Staking
  originalParameter : Option String

def PolicyCut.stake (c : PolicyCut) := c.staking.or c.legacyGenesis

structure Sources where
  header : String
  authenticatedGenesis : Option (String × Staking × String)
  predecessor : PolicyCut
  pending : PolicyCut

def sourceStake (s : Sources) : Option Staking := do
  let some (header,st,raw) := s.authenticatedGenesis | s.predecessor.stake
  if s.header == header && s.pending.stake == some st && s.pending.originalParameter == some raw
  then s.pending.stake else none

def monetary (s : Sources) (d : AssetDefId) : Guards :=
  let st := sourceStake s
  [(s.predecessor.fee.isSome,.policy), (st.isSome,.policy), (s.pending.fee.isSome,.policy),
   (s.pending.stake.isSome,.policy), (s.predecessor.fee != some d,.policy),
   ((st.map Staking.currency) != some d,.policy), (s.pending.fee != some d,.policy),
   ((s.pending.stake.map Staking.currency) != some d,.policy)]

structure Npos where
  xor : AssetDefId
  seed : Nat
  maxValidators : UInt32
  selfBond : Nat
  nomination : Nat
  finality : UInt64
  evidence : UInt64
  lag : UInt64
  slashing : UInt64
  epochLength : { n : UInt64 // n ≠ 0 }

def Npos.valid (canonicalId : AssetDefId → Nat) (n : Npos) : Bool :=
  let count := n.maxValidators.toNat
  let window := n.evidence.toNat + n.slashing.toNat
  let roster := n.epochLength.val.toNat * 3
  canonicalId n.xor != 0x5ecd1e80ac7d4d18b22772091a73fc13 && n.seed != 0 &&
    4 ≤ count && count ≤ 31 && count % 3 == 1 && n.selfBond != 0 && n.nomination != 0 &&
    n.finality != 0 && n.evidence != 0 && n.lag != 0 && n.slashing != 0 &&
    window < 2^64 && roster < 2^64 && window ≤ roster

structure Last where
  voting : AssetDefId
  locks : List (List AssetDefId)
  citizenship : AssetDefId
  viralReward : AssetDefId
  gameAssetRefs : AssetDefId → Option Nat
  oracleReward : AssetDefId
  oracleSlash : AssetDefId
  oracleDisputeBond : AssetDefId
  policies : Sources
  agreements : List (AssetDefId × AssetDefId)
  settlements : List (List (AssetKey × AssetKey))
  stakeCustody : List AssetKey
  stakeReserves : List AssetKey
  npos : Option (String × Option Npos)
  canonicalId : AssetDefId → Nat

def nposGuards (s : Last) (d : AssetDefId) : Guards :=
  match s.npos with
  | some ("sumeragi_npos_parameters",decoded) =>
    [(decoded.isSome,.malformed), (decoded.any (Npos.valid s.canonicalId),.policy),
     (decoded.all (·.xor != d),.policy)]
  | _ => []

def lastGuards (s : Last) (d : AssetDefId) : Guards :=
  [(d != s.voting,.policy), (!(s.locks.any (·.contains d)),.policy),
   (d != s.citizenship,.policy), (d != s.viralReward,.policy),
   ((s.gameAssetRefs d).getD 0 == 0,.policy), (d != s.oracleReward,.policy),
   (d != s.oracleSlash,.policy), (d != s.oracleDisputeBond,.policy)] ++ monetary s.policies d ++
  [(!(s.agreements.any fun (cash,collateral) => d == cash || d == collateral),.policy),
   (!(s.settlements.any (·.any fun (src,dst) => d == src.definition || d == dst.definition)),.policy),
   (!(s.stakeCustody.any (·.definition == d) || s.stakeReserves.any (·.definition == d)),.policy)] ++
  nposGuards s d

def last (d : AssetDefId) : Prog Last Unit := do
  let w ← view
  checks (lastGuards w.fam d)

theorem last_ok (d) (w v : World Last) : (last d).run w = .ok ((),v) ↔
    (∀ g ∈ lastGuards w.fam d, g.1 = true) ∧ v = w := by isi_ok [last,checks_ok]

theorem last_within (d) : (last d).Within Effects.none := by unfold last; effects [checks_within]

theorem pinned_currency {d w v} (h : (last d).run w = .ok ((),v)) :
    w.fam.policies.predecessor.fee ≠ some d ∧ w.fam.policies.pending.fee ≠ some d := by
  have gs := ((last_ok ..).1 h).1
  exact ⟨by simpa using gs (w.fam.policies.predecessor.fee != some d,Err.policy) (by simp [lastGuards,monetary]),
    by simpa using gs (w.fam.policies.pending.fee != some d,Err.policy) (by simp [lastGuards,monetary])⟩

end Iroha.Isi.Registry.LifecycleRetention
