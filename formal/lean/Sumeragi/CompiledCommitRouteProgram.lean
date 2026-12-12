/-! Generated from production iroha_core MIR by sumeragi_commit_route_ir.py. -/
namespace Sumeragi.CompiledCommitRoute

def forwards : Bool → Bool
  | false => false
  | true => true

def releases : Bool → Bool
  | false => false
  | true => true

def callsCommit : Bool → Bool
  | false => true
  | true => false

def appends : Bool → Bool
  | false => true
  | true => false

end Sumeragi.CompiledCommitRoute
