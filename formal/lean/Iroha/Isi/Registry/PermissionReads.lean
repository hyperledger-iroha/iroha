import Iroha.Isi.Registry.PermissionSpecial

/-! Unrestricted, restricted, disabled and unselected State-read definitions have different
issuance and revocation conditions. The native issuer test reads the direct and role tables even
with an installed custom executor. AMX owner consent binds every participant and debit field. -/
namespace Iroha.Isi.Registry.Permissions
open Iroha.Isi.Registry.Metadata (Guards)

structure Reads where
  kernel : Nat
  commitment : Nat
  services : Nat
  storage : List Nat
  disabled : List Nat
  keyedProfile : Nat
  keyedCarrier : Nat
  rowDefinition : Nat
  scopeDefinition : Nat
  revokeInterface : Option Nat
  /-- Re-encoded exact row or scoped token after a successful typed payload decode. -/
  canonicalReader : Perm → Bool
  /-- Decode of CanReadStateScope, returning the path only for the ContractStatePrefix variant. -/
  scopePath : Perm → Option (Option String)
  rowSelector : Perm → Option (String × String)
  /-- Success of the byte-for-byte Norito JSON comparator for the entire AMX permission. -/
  canonicalApproval : Perm → Bool
  parent : Nat
  network : Nat
  chain : String
  instanceDigest : Nat → String → Scope → Nat

def Reads.keyed (s : Reads) : Bool := s.commitment == s.keyedProfile || s.commitment == s.keyedCarrier

def Reads.enabled (s : Reads) (sp : Special) (p : Perm) : Bool :=
  (p.name == "CanReadStateRow" && s.keyed) ||
  (p.name == "CanReadStateScope" && sp.active.contains s.scopeDefinition)

def Reads.revokeExecutable (s : Reads) (sp : Special) : Bool :=
  let executes := fun id => !s.disabled.contains id &&
    ([s.kernel,s.commitment,s.services].contains id || sp.active.contains id || s.storage.contains id)
  s.revokeInterface.any executes && (sp.binding .revoke).any executes

def validSelector (table key : String) : Bool :=
  !table.isEmpty && table.toList.all (fun c => c.isAlphanum || ['_','.'].contains c) &&
  table.utf8ByteSize ≤ 256 && key.utf8ByteSize ≤ 8192 && key.utf8ByteSize % 2 == 0 &&
  key.toList.all (fun c => c.isDigit || ('a' ≤ c && c ≤ 'f'))

def Reads.directGuard (s : Reads) (sp : Special) (z : Authz) (who : AccountId)
    (p : Perm) (give : Bool) : Guards :=
  if !s.enabled sp p then [] else
  let valid := if p.name == "CanReadStateRow" then
    (s.rowSelector p).any (fun (t,k) => validSelector t k) else
    (s.scopePath p).any (fun opt => opt.all fun path =>
      path.endsWith "/" && ((path.dropEnd 1).toString.splitOn "/").all (fun part => !part.isEmpty))
  let active := if p.name == "CanReadStateRow" then
      sp.active.contains s.rowDefinition && !sp.restrictions.contains s.rowDefinition
    else s.keyed && !sp.restrictions.contains s.scopeDefinition && s.revokeExecutable sp
  [(valid,.policy), (s.canonicalReader p,.policy), (!give || active,.policy),
   (z.holds who ⟨"CanReadAllLedgerData",[]⟩,.policy)]

def Reads.noRole (s : Reads) (sp : Special) (p : Perm) : Guards :=
  [(!(p.name == "CanReadStateRow" && s.keyed),.policy),
   (!(p.name == "CanReadStateScope" && sp.active.contains s.scopeDefinition),.policy),
   (!sp.serviceScoped p,.policy),
   (!(p.name == "CanPublishContentBundle" && sp.contentSelected),.policy)]

def Reads.amx (s : Reads) (sp : Special) (who : AccountId) (p : Perm) : Except Err Bool := do
  let [parent,net,instanceId,space,tx,account,_,bucket] := p.scope | throw .malformed
  if parent == net || instanceId == 0 || tx == 0 || space == 0 || bucket != space then throw .malformed
  if !s.canonicalApproval p then throw .malformed
  let some scope := sp.root | throw .malformed
  if scope != .dataspace ⟨space⟩ || parent != s.parent || net != s.network ||
      instanceId != s.instanceDigest s.network s.chain scope then throw .policy
  return account == who.id

end Iroha.Isi.Registry.Permissions
