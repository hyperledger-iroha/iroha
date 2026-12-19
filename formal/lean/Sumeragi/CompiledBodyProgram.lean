import Sumeragi.DelayedApply

/-! Generated from the production on_body, put_body and after_body MIR. -/
namespace Sumeragi.CompiledBody

inductive Op where | store | removeWant | insert | flush
  deriving DecidableEq, Repr

def operations : Bool → Bool → List Op
  | false, false => []
  | false, true => []
  | true, false => [.store, .removeWant, .insert, .flush]
  | true, true => [.flush]

end Sumeragi.CompiledBody
