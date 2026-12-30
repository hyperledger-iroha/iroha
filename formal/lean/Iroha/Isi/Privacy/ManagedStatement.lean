import Iroha.Isi.Privacy.ManagedSnapshot

namespace Iroha.Isi.Privacy.Managed.Submit
open Snapshot

structure Input where
  outputKey : Nat
  linking : Nat
  rerandomization : Nat
  pseudoOut : Nat
  image : Nat

structure Encrypted where
  recipient : Nat
  ephemeral : Nat
  key : Nat
  bytes : List UInt8

structure Notes where
  root : Nat
  nullifiers : List Nat
  commitments : List Nat
  boundEpoch : Nat

inductive Direction | balanced | intoPool | outOfPool
  deriving DecidableEq
structure Value where
  scope : Scope
  direction : Direction
  amount : Nat

inductive Body where
  | fcmp (layers point : Nat) (inputs : List Input) (outputs : List Output)
  | ivm (program action : Nat) (inputs : Notes) (balance : Value)
  | masp (authorization encryption : Nat) (inputs : Notes)

structure Statement where
  asset : AssetDefId
  pool : Nat
  epoch : Nat
  encrypted : List Encrypted
  body : Body

structure Evidence where
  common : Submission.Crypto Statement
  tree : Managed.Crypto
  actionDigest : Submission.Context → Statement → Option Nat
  x25519 : Nat → Bool
  encapsulation : List UInt8 → Option Nat
  encryptionDigest : List (Nat × Nat) → Option Nat
  /-- FCMP++ membership/balance proof or native STARK and (PQ-MASP) ML-DSA authorization;
      consensus, exact role, proof bytes and statement are bound. -/
  verifies : Submission.Envelope Statement → Nat → Limits → Bool

def Statement.group (x : Statement) : RootGroup := match x.body with
  | .fcmp .. => ⟨.fcmp,.pool x.pool,.output⟩
  | .ivm program .. => ⟨.ivm,.program x.pool program,.program⟩
  | .masp .. => ⟨.masp,.pool x.pool,.note⟩

def Statement.anchor (x : Statement) (c : Evidence) : Link := ⟨x.epoch,match x.body with
  | .fcmp layers point .. => c.tree.curveHistoryHash layers point
  | .ivm _ _ n _ | .masp _ _ n => n.root⟩

def Statement.inputs (x : Statement) := match x.body with
  | .fcmp _ _ ins _ => ins.map Input.image
  | .ivm _ _ n _ | .masp _ _ n => n.nullifiers

def Statement.outputs (x : Statement) (c : Evidence) : List (Nat × Option Output) := match x.body with
  | .fcmp _ _ _ os => os.map fun o => (c.tree.outputId o, some o)
  | .ivm _ _ n _ | .masp _ _ n => n.commitments.map (·,none)

def Value.valid (v : Value) := v.scope != .dataspace ⟨0⟩ && decide (v.amount < 2^128) &&
  (v.direction == .balanced) == (v.amount == 0)

def activeLimits (s : Submission.State) (x : Statement) (c : Evidence) :=
  let lim := Submission.currentLimits s x.group.protocol
  [(lim.values[0]?.any (fun n => decide (x.inputs.length ≤ n)),Err.policy),
   (lim.values[1]?.any (fun n => decide ((x.outputs c).length ≤ n)),Err.policy)]

def format (tag : String) (size offset : Nat) (b : List UInt8) :=
  b.length == size && b.take 4 == tag.toUTF8.data.toList &&
    ((b.drop offset).take 24).any (· != 0) && (b.drop (offset+24)).any (· != 0)

def fields (c : Evidence) (e : Submission.Envelope Statement) (s : Submission.State) : List (Bool × Err) :=
  let x := e.statement
  let l := s.consensus.current
  let outs := (x.outputs c).map Prod.fst
  let ins := x.inputs
  let pre := match x.body with
    | .fcmp layers pt xs _ => decide (0 < layers ∧ layers ≤ 32) && pt != 0 &&
        xs.all (fun i => [i.outputKey,i.linking,i.rerandomization,i.pseudoOut,i.image].all (· != 0)) &&
        decide (xs.map Input.pseudoOut).Nodup && decide (xs.length ≤ l.maxCommitmentsPerAction)
    | .ivm p a n v => c.actionDigest e.ctx {x with body := .ivm p 0 n v} == some a && a != 0 &&
        n.root != 0 && n.boundEpoch == x.epoch && v.valid
    | .masp a k n => a != 0 && k != 0 && n.root != 0 && n.boundEpoch == x.epoch
  let maximum := if x.group.protocol == .fcmp then 4 else 2
  [(x.group.valid && x.epoch != 0 && pre,.malformed),
   (!ins.isEmpty && decide (ins.length ≤ min 2 l.maxNullifiersPerAction) &&
    ins.all (· != 0) && decide ins.Nodup,.malformed),
   (!outs.isEmpty && decide (outs.length ≤ min maximum l.maxCommitmentsPerAction) &&
    outs.all (· != 0) && decide outs.Nodup,.malformed),
   (x.encrypted.map Encrypted.key == outs && x.encrypted.all (fun en =>
       en.recipient != 0 && en.ephemeral != 0 && match x.body with
       | .fcmp .. => format "IFCE" 280 4 en.bytes
       | .ivm .. => format "IPNE" 224 4 en.bytes
       | .masp .. => en.bytes.any (· != 0)),.malformed)]

def encryptedBindings (c : Evidence) (x : Statement) : Bool := match x.body with
  | .fcmp layers pt ins _ => c.tree.rootPoint layers pt && ins.all (fun i =>
        [i.outputKey,i.linking,i.rerandomization,i.pseudoOut,i.image].all c.tree.edwards) &&
      x.encrypted.all (fun e => c.x25519 e.ephemeral)
  | .ivm .. => x.encrypted.all (fun e => c.x25519 e.ephemeral)
  | .masp _ k _ => x.encrypted.all (fun e => format "PQE1" 1344 1092 e.bytes &&
      c.encapsulation ((e.bytes.drop 4).take 1088) == some e.ephemeral) &&
      c.encryptionDigest (x.encrypted.map (fun e => (e.recipient,e.ephemeral))) == some k

end Iroha.Isi.Privacy.Managed.Submit
