import Iroha.Isi.Registry.MetadataCommon
import Iroha.Isi.Registry.DeferredCapture

/-! Baseline boxed trigger registration. Canonical encodings retain otherwise uninterpreted
instruction/call/filter fields. The recursive syntax exposes nested trigger bodies and decoded
multisig proposals to both static scans. The proposal children correspond to a successful
Norito multisig decode before the selected grammar check. -/
namespace Iroha.Isi.Registry.TriggerRegistration
open Metadata (Guards)

structure Call where
  address : Nat
  entry : String
  expectedHash : Nat
  arguments : Option Nat
  deriving DecidableEq, Inhabited

inductive Op where
  | ordinary | bootstrapIronwood | submitIronwood | scheduleIronwood
  | outbound | fundReconciliation | registerSccpToken
  | boxedRegister | typedRegister | proposal | typedProposal
  | call (c : Call)
  deriving DecidableEq

/-- Sibling and child links for the typed carriers. For a nested register the children are
its executable's instructions, proved overlay or batch. Other executable forms have no children.
Only batch items can have a contract-call node. -/
inductive Forest where
  | nil
  | cons (op : Op) (wire : Option String) (payload : Nat) (children rest : Forest)
  deriving DecidableEq, Inhabited

def Forest.needsIronwood : Forest → Bool
  | .nil => false
  | .cons op _ _ children rest =>
    (match op with
    | .bootstrapIronwood | .submitIronwood | .scheduleIronwood => true
    | .boxedRegister | .typedRegister => children.needsIronwood
    | _ => false) || rest.needsIronwood

/-- Signed-only SCCP debits are forbidden through nested triggers and proposals.
Current-binding proposals are typed and need no boxed multisig decode. The initial
list is depth zero and depth 64 is the last inspected list. -/
def Forest.signedDebit (active : Bool) : Forest → Nat → Bool
  | .nil, _ | _, 0 => false
  | .cons op _ _ children rest, n+1 =>
    (match op with
    | .outbound | .fundReconciliation | .registerSccpToken => true
    | .boxedRegister | .typedRegister | .typedProposal => children.signedDebit active n
    | .proposal => (active || !children.needsIronwood) && children.signedDebit active n
    | _ => false) || rest.signedDebit active (n+1)
termination_by f _ => sizeOf f

example : Forest.signedDebit false
    (.cons .typedRegister none 0 (.cons .typedProposal none 0
      (.cons .fundReconciliation none 0 .nil .nil) .nil) .nil) 65 = true := by decide +kernel

example : Forest.signedDebit false
    (.cons .boxedRegister none 0 (.cons .proposal none 0
      (.cons .registerSccpToken none 0 .nil .nil) .nil) .nil) 65 = true := by decide +kernel

def Forest.wires : Forest → List (Option String)
  | .nil => []
  | .cons (.call _) _ _ _ rest => rest.wires
  | .cons _ w _ _ rest => w :: rest.wires

def Forest.calls : Forest → List Call
  | .nil => []
  | .cons (.call c) _ _ _ rest => c :: rest.calls
  | .cons _ _ _ _ rest => rest.calls

/-- Header fields used to validate the trace bound, plus the loader's artifact kind. -/
structure ProgramSummary where
  generic : Bool
  zk : Bool
  cycles : UInt64

/-- The bytecode input boundary is the loader's immutable artifact summary. `none`
denotes failure to prepare a summary. The separate standalone IVM validator (CNTR interface,
literal table, instruction/control-flow and syscall analysis) is not formalized here. -/
structure Program where
  bytes : Nat
  summary : Option ProgramSummary

inductive Body where
  | instructions (f : Forest) | batch (f : Forest) | single (c : Call)
  | ivm (p : Program) | proved (overlay : Forest)

def Body.items : Body → Forest
  | .instructions f | .batch f | .proved f => f
  | _ => .nil

def Body.calls : Body → List Call
  | .single c => [c]
  | .batch f => f.calls
  | _ => []

def Body.opaqueConsent : Body → Bool
  | .ivm _ | .single _ => true
  | .batch f => !f.calls.isEmpty
  | _ => false

/-- Header admission precedes generic metadata checks. Only ZK traces use the pipeline ceiling. -/
def Body.policy (b : Body) (metadata : List (String × String)) (bound : UInt64) : Guards :=
  match b with
  | .ivm p => match p.summary with
    | none => [(false,.malformed)]
    | some v =>
      [(v.zk == (v.cycles != 0),.malformed)] ++
      (if v.generic then
        [(!["contract_manifest","gov_contract_address","gov_manifest_approvers","contract_address",
            "contract_alias","contract_entrypoint","contract_payload"].any
           (fun k => (metadata.lookup k).isSome), .policy)] else []) ++
      [(!v.zk || decide (v.cycles ≤ bound),.policy)]
  | .proved _ => [(false,.closed)]
  | .single c => [(c.arguments.isNone,.policy)]
  | _ => []

example :
    let allowed := fun (zk : Bool) (cycles : UInt64) =>
      ((Body.ivm ⟨0, some ⟨true, zk, cycles⟩⟩).policy [] 10).all Prod.fst
    [allowed false 0, allowed false 1, allowed true 0, allowed true 10, allowed true 11] =
      [true, false, false, true, false] := by decide +kernel

example : ((Body.ivm ⟨0, some ⟨true, false, 0⟩⟩).policy
    [("contract_manifest", "m")] 10).all Prod.fst = false := by decide +kernel

/-- Canonical frame lengths of the maximal Network, Pipeline, and Time terminal rows, as
measured by ExecutionOutputTerminalCeilings::derive. The arithmetic below specializes
maximum_network_inputs > 0 to the exact bound for one Network input. -/
structure OutputPolicy where
  outputs : UInt32
  pipeline : UInt32
  time : UInt32
  invocations : UInt32
  rowBytes : UInt64
  totalBytes : UInt64
  wireBytes : UInt64

def OutputPolicy.valid (p : OutputPolicy) (terminal : Option (Nat × Nat × Nat)) : Bool := Id.run do
  let some (net,pipe,time) := terminal | return false
  let pipes := p.pipeline.toNat
  let times := p.invocations.toNat
  return p.outputs != 0 && p.rowBytes != 0 && p.totalBytes != 0 && p.wireBytes != 0 &&
    p.rowBytes ≤ p.totalBytes && p.totalBytes ≤ p.wireBytes && p.wireBytes.toNat ≤ 256*1024*1024 &&
    p.time != 0 && p.invocations != 0 && 0 < net && net ≤ p.rowBytes.toNat &&
    (pipes == 0 || (0 < pipe && pipe ≤ p.rowBytes.toNat)) && 0 < time && time ≤ p.rowBytes.toNat &&
    1 + 2*pipes + times ≤ p.outputs.toNat && net + 2*pipes*pipe + times*time ≤ p.totalBytes.toNat

/-- The immutable compiled descriptors grouped by physical storage owner. Each pair is the
definition hash and whether its shape, key, value, projection and initial-state contract
match Ironwood. Exactly one descriptor per owner must be installed. -/
def ironwood (descriptorGroups : List (List (Nat × Bool))) (installed : List Nat) : Bool :=
  descriptorGroups.all fun defs => match defs.filter (fun d => installed.contains d.1) with
    | [(_,ok)] => ok
    | _ => false

end Iroha.Isi.Registry.TriggerRegistration
