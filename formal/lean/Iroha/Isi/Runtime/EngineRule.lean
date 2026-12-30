/-! Which selection must already support the lifecycle engine at admission. The
projection checks this rule at each earlier scheduled transition and at the new one.
Activation and child administration always use the committed selection. -/
namespace Iroha.Isi

inductive EngineRule where
  | committed
  | met
  deriving BEq, DecidableEq

/-- The block header identifies genesis by its one-based height. Only a genesis
plan can rely on an earlier projected step to install the lifecycle engine. -/
def EngineRule.atHeight (height : Nat) : EngineRule :=
  if height == 1 then .met else .committed

def EngineRule.judged (rule : EngineRule) (committed met : Nat) : Nat :=
  match rule with
  | .committed => committed
  | .met => met

theorem EngineRule.afterGenesis {height : Nat} (later : height ≠ 1) (committed met : Nat) :
    (atHeight height).judged committed met = committed := by
  simp [atHeight, later, judged]

end Iroha.Isi
