import Iroha.Isi.Account.CodeActivationGate
import Iroha.Isi.Registry.TriggerRegistration

/-! Resolve each indexed trigger callback, add immutable dispatch metadata and construct the
appropriate typed action. Canonical namespace, JSON, address, filter and header encodings are
parameters. Cross-contract callbacks read live instance, alias, subject, root and artifact tables. -/
namespace Iroha.Isi.Account.Activation
open Alias (Check check need)
open Iroha.Isi.Registry.TriggerRegistration (Action Fields Filter)

abbrev Descriptor := Instance.Descriptor

structure Codecs where
  address : String → Option Nat
  alias : String → Option ContractAlias.Name
  fromComponents : String → String → Option ContractAlias.Name
  jsonString : String → String
  readString : String → Option String
  addressText : Nat → String
  hashText : Nat → String
  idText : Nat → String
  /-- Exact by-call filter encoding with its authority inserted. -/
  byCall : Nat → AccountId → Nat
  parsedInterface : Code.Profile → Code.Bytes → Option (List (String × Kind))

structure Environment where
  codec : Codecs
  /-- Actual immutable root scope, with absent/malformed distinct from global. -/
  root : Option (Option Nat)

def trimmed (s : String) : String :=
  String.ofList (((s.toList.dropWhile Contract.blankChar).reverse.dropWhile Contract.blankChar).reverse)

def aliasText (n : ContractAlias.Name) : String :=
  n.label ++ "::" ++ (n.domain.map (· ++ ".")).getD "" ++ n.space

def expired (now : Nat) (b : ContractAlias.Binding) : Bool :=
  match b.expiry,b.grace with
  | none,none => false
  | none,some _ => true
  | some e,some g => g < e || now > g
  | some e,none => now ≥ e

def callbackAddress (e : Environment) (s : Context) (ns : String) : Check Nat := do
  let text := trimmed ns
  check (!text.isEmpty) .malformed
  if let some addr := e.codec.address text then return addr
  let name ← need (if text.contains "::" then e.codec.alias text
                   else e.codec.fromComponents text "universal") .malformed
  let addr ← need (s.aliases.aliases name)
  if let some row := s.aliases.bindings addr then
    check (row.name == name && !expired s.aliases.dir.now row) .policy
  return addr

structure Callback where
  addr : Nat
  name : Option ContractAlias.Name
  hash : Nat
  bytes : Code.Bytes

def callback (env : Environment) (w : World Context) (addr hash : Nat) (bytes : Code.Bytes)
    (ns : Option String) : Check Callback := do
  let some text := ns | return ⟨addr,none,hash,bytes⟩
  let s := w.fam
  let address ← callbackAddress env s text
  let codeHash ← need (s.core.binding.instances address)
  let k ← artifactId s address codeHash
  let root ← need env.root .policy
  check (root.all (· == k.space))
  let b ← need (s.core.binding.bindings address)
  check (b.subject == s.core.binding.subjectId address && b.lifecycle.valid &&
    b.lifecycle.active == some codeHash && w.ledger.account b.subject)
  let _ ← need (Instance.registered s.core.artifacts k)
  let code ← need (s.core.artifacts.code k)
  let binding := s.aliases.bindings address
  check (binding.all fun row => s.aliases.aliases row.name == some address)
  return ⟨address,binding.map (·.name),codeHash,code⟩

def addField (codec : Codecs) (m : Fields) (kv : String × String) : Check Fields := do
  let v := codec.jsonString kv.2
  check ((m.get? kv.1).all (· == v)) .malformed
  return m.insert kv.1 v

def action (env : Environment) (w : World Context) (addr hash : Nat) (input : Code.Bytes)
    (subject : AccountId) (d : Descriptor) : Check Action := do
  let c := env.codec
  let call ← callback env w addr hash input d.callbackNamespace
  let kvs := [("contract_address",c.addressText call.addr)] ++
    (call.name.map (fun n => ("contract_alias", aliasText n))).toList ++
    (d.callbackNamespace.map (fun n => ("contract_callback_namespace", trimmed n))).toList ++
    [("contract_entrypoint", d.entry),("contract_code_hash",c.hashText call.hash),
     ("contract_trigger_id",c.idText d.id)]
  let md ← kvs.foldlM (addField c) d.metadata
  if let some v := md.get? "contract_alias" then
    let val ← need (c.readString v) .malformed
    check ((c.alias (trimmed val)).isSome) .malformed
  let ep := trimmed d.entry
  check (!ep.isEmpty) .malformed
  check (!(md.contains "contract_payload"))
  let p := Code.profile w.fam.core.artifacts call.bytes
  let entries ← need (c.parsedInterface p call.bytes) .malformed
  check (entries.lookup ep == some .kotoage)
  let owner := d.owner.getD subject
  let filter ← need d.filter .malformed
  if filter == .byCall then check (d.callFilterOwner.all (· == owner)) .malformed
  let encoded := if filter == .byCall then c.byCall d.filterEncoding owner else d.filterEncoding
  return ⟨d.id,owner,d.repeats,md,none,filter,encoded,.single ⟨call.addr,d.entry,call.hash,none⟩⟩

end Iroha.Isi.Account.Activation
