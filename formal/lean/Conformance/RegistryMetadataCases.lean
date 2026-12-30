import Conformance.Vector

/-! Shared authorization and frame cases for registry metadata. Account 0 owns the domain, account
1 owns the definition and trigger, and account 2 is the independent grantee. Account 3 is absent.
Each successful instruction observes multiple keys and an unrelated object. -/

namespace Iroha.Conformance.RegistryMetadataCases
open Iroha

def base : Setup where
  accounts := [0, 1, 2]
  definitions := [⟨8, some 0, 1, .infinitely⟩]
  balances := [⟨2, 8, whole⟩]
  metadata := [⟨2, 8, "frame", "9"⟩]
  nfts := [⟨5, 2⟩]
  nftContent := [(5, "frame", "10")]
  registry := { entries := [
    ⟨.domain, 0, "note", "2"⟩, ⟨.domain, 0, "keep", "3"⟩,
    ⟨.account, 1, "note", "4"⟩, ⟨.account, 1, "keep", "5"⟩, ⟨.account, 2, "note", "6"⟩,
    ⟨.definition, 8, "note", "7"⟩, ⟨.definition, 8, "keep", "8"⟩] }

def withLimit (s : Setup) : Setup := {s with registry := {s.registry with limit := some 3}}

def both (family : String) (kind : RegistryKind) (object owner : Nat) (token : String)
    (s : Setup) : List Case := Id.run do
  let permission : Perm := ⟨token, [object]⟩
  let direct := {s with grants := [⟨2, permission⟩]}
  let viaRole := {s with roles := [⟨4, [permission], [2]⟩]}
  let wrong := {s with grants := [⟨2, ⟨token, [object + 1]⟩⟩]}
  let mk (label : String) (a : Nat) (setup : Setup) (id : Nat) (k : String) (v : Option String) : Case :=
    ⟨family ++ "/" ++ label, a, setup, .registryMeta ⟨kind, id, k, v⟩⟩
  let common := ["set","remove"].flatMap fun op =>
    let v := if op == "set" then some "1" else none
    [mk (op ++ "-owner") owner s object "note" v,
     mk (op ++ "-direct-grant") 2 direct object "note" v,
     mk (op ++ "-role-grant") 2 viaRole object "note" v,
     mk (op ++ "-unrelated") 2 s object "note" v,
     mk (op ++ "-wrong-object-grant") 2 wrong object "note" v,
     mk (op ++ "-unregistered-authority") 3 s object "note" v,
     mk (op ++ "-missing-object") (if kind == .account then 77 else owner) s 77 "note" v] ++
    (if owner == 0 then [] else [mk (op ++ "-domain-owner") 0 s object "note" v])
  return common ++ [
    mk "insert" owner s object "new" "\"new\"",
    mk "remove-missing-key" owner s object "new" none,
    mk "exact-byte-limit" owner (withLimit s) object "new" "\"x\"",
    mk "over-byte-limit" owner (withLimit s) object "new" "\"é\""]

end Iroha.Conformance.RegistryMetadataCases
