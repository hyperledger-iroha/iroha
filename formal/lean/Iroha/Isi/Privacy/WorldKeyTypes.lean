import Iroha.Isi.Privacy.WorldChecks

/-! Shared verifying key identifiers, lifecycle and circuit labels used by the world handlers. -/
namespace Iroha.Isi.Privacy.WorldKeys

abbrev Digest := Fin (2^256)
inductive Engine | native | stark deriving DecidableEq, Inhabited
inductive Status | proposed | active | withdrawn deriving DecidableEq, Inhabited
structure KeyId where
  backend : String
  name : String
  deriving DecidableEq, Inhabited
structure KeyBox where
  backend : String
  bytes : List UInt8
  deriving Inhabited
structure Record where
  version : UInt32
  circuit : String
  ownerManifest : Option String
  namespaceName : String
  engine : Engine
  curve : String
  schema : Digest
  commitment : Digest
  length : UInt32
  maxProofBytes : UInt32
  gas : Option String
  metadataUri : Option String
  keyUri : Option String
  activation : Option UInt64
  withdrawal : Option UInt64
  key : Option KeyBox
  status : Status
  deriving Inhabited

def Record.activeAt (r : Record) (h : UInt64) : Bool :=
  r.status == .active && r.activation.all (· ≤ h) && r.withdrawal.all (h < ·)

def stark := "stark/fri/poseidon-x7-goldilocks-6x64-v1"
def full := "pipa-r/pasta/confidential-unshield-full-v1"
def change := "pipa-r/pasta/confidential-unshield-change-v1"
def nativeCircuits := ["pipa-r/pasta/kaigi-authorization-v1", "pipa-r/pasta/kaigi-usage-v1",
  "pipa-r/pasta/confidential-transfer-v1", full, change]

def nativePair (backend circuit : String) : Bool :=
  nativeCircuits.contains circuit && (backend == "pipa-r/pasta" || backend == circuit)

def engine (backend : String) : Option Engine :=
  if backend == stark then some .stark else
  if backend == "pipa-r/pasta" || nativeCircuits.contains backend then some .native else none

/-! Text is scanned by structural recursion over its characters, so that Lean's kernel can evaluate
the admission rules. Every pattern used below is ASCII, and an ASCII byte of a UTF-8 string always is
a character of its own, so these are the byte scans of the Rust handlers. -/
namespace Text

/-- `str::contains`. -/
def contains (s : List Char) (pattern : String) : Bool :=
  match s with
  | [] => pattern.toList.isEmpty
  | c :: rest => pattern.toList.isPrefixOf (c :: rest) || contains rest pattern

/-- `str::split`: the components between the separators, at least one. -/
def split (separators : List Char) : List Char → List (List Char)
  | [] => [[]]
  | c :: rest =>
    if separators.contains c then [] :: split separators rest
    else match split separators rest with
      | [] => [[c]]
      | first :: others => (c :: first) :: others

/-- `str::strip_prefix`: what follows the prefix. -/
def after (s : List Char) (pref : String) : Option (List Char) := pref.toList.isPrefixOf? s

/-- `str::starts_with`. -/
def startsWith (s : List Char) (pref : String) : Bool := pref.toList.isPrefixOf s

end Text

def lowerDigit (c : Char) : Bool := c.isLower || c.isDigit

def portableText (s : List Char) : Bool :=
  s.head?.any lowerDigit && s.getLast?.any lowerDigit &&
    !(["..", "//", ":::", "/:", ":/", "/.", "./", ":.", ".:"].any fun sep => Text.contains s sep) &&
    s.all (fun c => lowerDigit c || ['-', '_', '/', ':', '.'].contains c)

def portable (s : String) : Bool := portableText s.toList

def portableField (s : String) := decide (s.utf8ByteSize ≤ 256) && portable s

def privacyStems := ["zk-ace-pq-authorization", "anonymous-pgc-k-out-of-n", "verange-transparent-range",
  "iroha-zk-ams", "vega-existing-credential-zk", "iroha-zk-x509-stark-p256",
  "iroha-jindo-polynomial-commitment", "iroha-bootle-lantern-anoncred", "orchard-halo2-actions",
  "monero-fcmp-plus-plus", "iroha-ivm-private-note-stark", "pq-masp-stark"]

def versioned (s pref : List Char) := (pref.isPrefixOf? s).any fun tail =>
  !tail.isEmpty && tail.all Char.isDigit

def reservedPrivacy (s : String) := (Text.split [':', '/'] s.toList).any fun t =>
  privacyStems.any fun stem => versioned t (stem.toList ++ ['-', 'v']) ||
    versioned t (stem.toList.map (fun c => if c == '-' then '_' else c) ++ ['_', 'v'])
def admitted (backend circuit : String) := portableField circuit && !reservedPrivacy circuit &&
  (engine backend != some .native || nativePair backend circuit)

structure Registry where
  keys : KeyId → Option Record
  circuits : String × UInt32 → Option KeyId

/-- Hashes and canonical, compiled key material are functions of their exact inputs. -/
structure Crypto where
  hashKey : KeyBox → Digest
  schemaHash : String → Digest
  canonicalKey : KeyId → String → KeyBox → Bool

end Iroha.Isi.Privacy.WorldKeys
