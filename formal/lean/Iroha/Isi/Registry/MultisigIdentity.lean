import Iroha.Isi.Registry.ControllerPolicy
import Iroha.Isi.Registry.MultisigTerminal

/-! Re-read a native multisig state row before using its members, quorum, home or TTL.
The row and optional metadata are decoded separately and validated against the canonical
controller constructed from sorted public keys. A single-key controller that is present
in the accounts table is distinct from a valid native multisig state. -/

namespace Iroha.Isi.Registry.MultisigIdentity
open Metadata
open Multisig (Bytes)
open ControllerPolicy (weight)

structure AccountSpec where
  members : List (AccountId × UInt8)
  quorum : UInt16
  ttl : UInt64
  deriving DecidableEq, Inhabited

structure Row where
  account : AccountId
  spec : AccountSpec
  home : Option Nat
  deriving DecidableEq, Inhabited

/-- The key bytes include the algorithm's canonical spelling for the mixed-algorithm sort. -/
abbrev Key := String × List UInt8

structure Codecs where
  single : AccountId → Option Bytes
  parts : Bytes → Option Key
  deriveAccount : UInt16 → List (Key × UInt8) → AccountId
  decodeRow : Bytes → Option Row
  decodeSpec : Bytes → Option AccountSpec
  decodeHome : Bytes → Option (Option Nat)
  stateKey : AccountId → Nat
  i105 : AccountId → Option String
  hashText : AccountId → String

structure Names where
  rows : Nat → Option Bytes
  metadataSpec : AccountId → Option Bytes
  metadataHome : AccountId → Option Bytes
  /-- Interned RoleId and DomainId canonical encodings. -/
  roleId : String → RoleId
  domainText : Nat → String

def role (c : Codecs) (s : Names) (home : Option Nat) (a : AccountId) : RoleId :=
  let suffix := ((c.i105 a).filter (fun str => str.utf8ByteSize ≤ 128)).getD (c.hashText a)
  s.roleId ("MULTISIG_SIGNATORY/" ++ (home.map s.domainText).getD "domainless" ++ "/" ++ suffix)

def encodedMembers (c : Codecs) (spec : AccountSpec) : List (Key × UInt8) :=
  (spec.members.filterMap (fun (a,w) => ((c.single a).bind c.parts).map (·,w))).mergeSort
    (fun x y => x.1.1 < y.1.1 || (x.1.1 == y.1.1 && x.1.2 ≤ y.1.2))

def policyChecks (c : Codecs) (spec : AccountSpec) : Guards :=
  let m := encodedMembers c spec
  let entries := spec.members.flatMap (fun (a,w) =>
    [((c.single a).isSome,Err.policy),(w != 0,.policy),(((c.single a).bind c.parts).isSome,.malformed)])
  entries ++ [(!m.isEmpty,.malformed), (decide (m.length ≤ 65535),.malformed),
    (spec.quorum != 0,.malformed), (decide (m.map Prod.fst).Nodup,.malformed),
    (decide (spec.quorum.toNat ≤ weight spec.members),.policy)]

def validate (c : Codecs) (s : Names) (exists_ : Bool) (id : AccountId) (row : Row) : Guards :=
  let spec := row.spec
  [(row.account == id, .malformed), (decide (spec.quorum.toNat ≤ weight spec.members), .policy),
    (spec.members.all (fun (a,_) => (c.single a).isSome), .policy)] ++
  policyChecks c spec ++ [(c.deriveAccount spec.quorum (encodedMembers c spec) == id,.malformed),
    (exists_,.notFound)] ++
    ((s.metadataSpec id).toList.flatMap (fun bytes =>
      [((c.decodeSpec bytes).isSome,.malformed), (c.decodeSpec bytes == some spec,.malformed)])) ++
    ((s.metadataHome id).toList.flatMap (fun bytes =>
      [((c.decodeHome bytes).isSome,.malformed), (c.decodeHome bytes == some row.home,.malformed)]))

def lookup (c : Codecs) (s : Names) (id : AccountId) : Option Row := (s.rows (c.stateKey id)).bind c.decodeRow

def read (c : Codecs) (s : Names) (l : Ledger) (id : AccountId) : Guards :=
  let bytes := s.rows (c.stateKey id)
  let decoded := lookup c s id
  [(l.account id,.notFound), (bytes.isSome,.notFound),(decoded.isSome,.malformed)] ++
    validate c s (l.account id) id (decoded.getD default)

theorem read_binds_controller {c s l id} (ok : ∀ g ∈ read c s l id, g.1 = true) :
    ∃ row, lookup c s id = some row ∧ row.account = id ∧
      c.deriveAccount row.spec.quorum (encodedMembers c row.spec) = id := by
  cases h : lookup c s id with
  | none => exact False.elim (Bool.noConfusion (ok (false,.malformed) (by simp [read,h])))
  | some row =>
    refine ⟨row,rfl,?_,?_⟩
    · exact beq_iff_eq.mp (ok (row.account == id,.malformed) (by simp [read,h,validate]))
    · exact beq_iff_eq.mp (ok (c.deriveAccount row.spec.quorum (encodedMembers c row.spec) == id,.malformed)
        (by simp [read,h,validate]))

end Iroha.Isi.Registry.MultisigIdentity
