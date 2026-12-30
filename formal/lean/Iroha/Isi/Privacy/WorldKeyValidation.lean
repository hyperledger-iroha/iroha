import Iroha.Isi.Privacy.WorldKeyTypes

/-! Admission of the verifier registry row and its inline material. The model exposes the STARK
descriptor's numerical bounds after canonical decoding; compiled PIPA-R key identity and schema
hashes are the cryptographic parameters. -/
namespace Iroha.Isi.Privacy.WorldKeys
open WorldChecks

def typedCircuits := ["iroha_bfv_full_bootstrap_v1", "soracloud_fhe_input_admission_v1",
  "soracloud_fhe_public_key_v1", "soracloud_fhe_bootstrap_key_zero_refresh_v1"]

def trustedLabel (s : String) :=
  let compact := s.toList.filter Char.isAlphanum
  ["groth16","kzg","bn254","bn256","bls12","srs","crs","ptau","ceremony","trustedsetup",
   "structuredreferencestring","powersoftau"].any fun t => Text.contains compact t

def reservedStark (s : String) := trustedLabel s ||
  (Text.split [':', '/'] s.toList).any (fun t =>
    t == "ivm".toList || Text.startsWith t "ivm-" || Text.startsWith t "ivm_") ||
  ((Text.after s.toList stark).bind (Text.after · ":")).any fun r =>
    r == "halo2".toList || Text.startsWith r "halo2/" || Text.startsWith r "halo2:"

def starkRegistry (b c : String) := b == stark && (typedCircuits.contains c ||
  (((Text.after c.toList b).bind (Text.after · ":")).any fun tail =>
    portableField c && portableText tail && !(typedCircuits.any fun t => t.toList == tail) &&
      !reservedPrivacy c && !reservedStark c))

def contentUri (s : String) :=
  let body := (Text.after s.toList "ipfs://").orElse fun _ => Text.after s.toList "cid:"
  let path := body.getD s.toList
  decide (s.utf8ByteSize ≤ 512) && !Text.contains path ".." &&
    (Text.split ['/'] path).all (fun seg => !seg.isEmpty &&
      seg.all (fun c => c.isAlphanum || ['-', '_', '.'].contains c))

structure StarkKey where
  circuit : String
  version : Nat
  foldArity : Nat
  merkleArity : Nat
  nLog : Nat
  blowupLog : Nat
  queries : Nat

structure Verifier extends Crypto where
  decodeStark : List UInt8 → Option StarkKey

def genericBinding (c : String) :=
  let labels := typedCircuits ++ ["vote-ballot", "vote-tally", "zk_ace_pq_authorization_v1"]
  !labels.any (fun s => c == s || (':' :: s.toList).isSuffixOf c.toList ||
    ('/' :: s.toList).isSuffixOf c.toList)

def inlineValid (v : Verifier) (id : KeyId) (r : Record) (k : KeyBox) :=
  match r.engine with
  | .native => v.canonicalKey id r.circuit k
  | .stark => (v.decodeStark k.bytes).any fun (p : StarkKey) =>
    decide (r.circuit.utf8ByteSize ≤ 128) && p.version == 1 && p.circuit == r.circuit &&
    p.foldArity == 2 && p.merkleArity == 2 && decide (10 ≤ p.nLog) &&
    (!genericBinding p.circuit || decide (p.nLog ≤ 12)) &&
    decide (3 ≤ p.blowupLog ∧ p.blowupLog ≤ p.nLog ∧ 64 ≤ p.queries ∧
      p.nLog ≤ 24 ∧ p.blowupLog ≤ 24 ∧ p.queries ≤ 64)

def curve (r : Record) := r.curve == (if r.engine == .native then "vesta" else "goldilocks")

def commonChecks (v : Verifier) (id : KeyId) (r : Record) : Checks :=
  let cap := if r.engine == .native then 65536 else 4096
  let relation := if r.engine == .native
    then nativePair id.backend r.circuit && r.schema == v.schemaHash r.circuit
    else starkRegistry id.backend r.circuit
  [(portableField id.backend && portableField id.name, .malformed), (r.commitment != 0, .malformed),
   (r.schema != 0, .malformed), (engine id.backend == some r.engine, .malformed),
   (curve r, .malformed), (relation, .malformed), (decide (r.length.toNat ≤ cap), .malformed),
   (portableField r.namespaceName, .malformed), (r.ownerManifest.all portableField, .malformed),
   (r.gas.any portableField, .malformed), (r.metadataUri.all contentUri, .malformed),
   (r.keyUri.all contentUri, .malformed), (r.activation.all (fun a => r.withdrawal.all (a < ·)), .malformed)] ++
  match r.key with
  | none => []
  | some k => [(decide (k.bytes.length ≤ cap), .malformed), (k.backend == id.backend, .malformed),
    (decide (r.length.toNat = k.bytes.length), .malformed), (v.hashKey k == r.commitment, .verification),
    (inlineValid v id r k, .verification)]

def profiles := [("soracloud_fhe_input_admission_v1", "stark_fri_soracloud_input_admission_v1"),
  ("soracloud_fhe_bootstrap_key_zero_refresh_v1", "stark_fri_soracloud_bootstrap_key_v1"),
  ("iroha_bfv_full_bootstrap_v1", "stark_fri_soracloud_full_bootstrap_execution_v1")]

def profileChecks (v : Verifier) (id : KeyId) (r : Record) : Checks :=
  profiles.flatMap fun (name, gas) =>
    if id.name == name || r.circuit == name then
      [(id.name == name, .malformed), (id.backend == stark, .malformed), (r.namespaceName == "soracloud", .malformed),
       (r.engine == .stark, .malformed), (r.curve == "goldilocks", .malformed), (r.circuit == name, .malformed),
       (r.version == 1, .malformed), (r.schema == v.schemaHash name, .malformed), (r.gas == some gas, .malformed),
       (r.key.all (inlineValid v id r), .verification), (r.status != .active || r.key.isSome, .malformed)]
    else []

end Iroha.Isi.Privacy.WorldKeys
