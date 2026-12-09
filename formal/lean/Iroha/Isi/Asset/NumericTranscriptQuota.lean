import Iroha.Isi.Asset.Checked

/-! Logical-entry quota inside a live, exclusively borrowed FASTPQ journal. A pool stores the
native entry bindings and usage together: generation and maximum indexes internal to the
reservation owner are represented by construction. Host allocation failures are outside the
successful physical-allocation domain. Canonical frame lengths are codec observations;
counts, shape, repeated prefix checks and intrinsic/block ceilings are computed here. -/
namespace Iroha.Isi.Asset.Transcript

structure Delta where
  src : AccountId
  dst : AccountId
  asset : AssetDefId
  amount : Nat
  srcBefore : Nat
  srcAfter : Nat
  dstBefore : Nat
  dstAfter : Nat
  srcWitness : Nat := 0
  dstWitness : Nat := 0
  deriving DecidableEq

structure Occurrence where
  call : Nat
  deltas : List Delta
  authorityDigest : Nat
  poseidon : Option Nat
  deriving DecidableEq

structure Usage where
  entries : Nat := 0
  occurrences : Nat := 0
  deltas : Nat := 0
  input : Nat := 0
  largest : Nat := 0
  total : Nat := 0
  deriving DecidableEq, Inhabited

def Usage.combine (a b : Usage) : Usage :=
  ⟨a.entries+b.entries,a.occurrences+b.occurrences,a.deltas+b.deltas,a.input+b.input,
    max a.largest b.largest,a.total+b.total⟩

def Usage.fits (a b : Usage) :=
  a.entries ≤ b.entries && a.occurrences ≤ b.occurrences && a.deltas ≤ b.deltas &&
  a.input ≤ b.input && a.largest ≤ b.largest && a.total ≤ b.total

structure Codec where
  authority : AccountId → Nat
  poseidon : Delta → Nat → Nat
  inputBytes : Occurrence → Option Nat
  publicBytes : Nat → List Occurrence → Option Nat

structure Entry where
  hash : Nat
  ownerGeneration : Nat
  slotGeneration : Option Nat
  usage : Usage
  staged : Bool

structure Pool where
  owners : List Entry
  intrinsic : Usage
  block : Usage
  construction : Usage
  nextGeneration : Nat

inductive PoolKind where | ordinary | native | mandatory deriving DecidableEq

structure Quota where
  pools : PoolKind → Option Pool
  failed : Bool
  nativePurpose : Option Nat
  retailBatch : Bool
  retailReceipt : Option Nat
  governance : Bool

def mkOcc (codec : Codec) (a : AccountId) (hash : Nat) (ds : List Delta) : Occurrence :=
  ⟨hash,ds,codec.authority a,match ds with | [d] => some (codec.poseidon d hash) | _ => none⟩

/-- Recompute every growing delta prefix, including the singleton digest frame that disappears
when a second delta arrives. The final public statement wraps the complete order of bundles. -/
def measure (codec : Codec) (limit : Usage) (hash : Nat) (bundle : List Occurrence) : Except Err Usage := do
  let mut u : Usage := {entries := 1}
  check (limit.occurrences < 2^32 && u.fits limit)
  let mut previous := []
  for t in bundle do
    check (t.call == hash && !t.deltas.isEmpty && (t.poseidon.isSome == (t.deltas.length == 1)))
    u := {u with occurrences := u.occurrences+1, deltas := u.deltas+t.deltas.length}
    check (2 * u.deltas < 2^32 && u.fits limit)
    let mut current := []
    let mut bytes := 0
    for d in t.deltas do
      current := current ++ [d]
      -- The fixed-width hash payload of the temporary singleton is used for length only.
      let part := {t with deltas := current, poseidon := if current.length = 1 then some hash else none}
      bytes ← lookup (codec.inputBytes part) .malformed
      check (u.input + bytes ≤ limit.input)
      let publicSize ← lookup (codec.publicBytes hash [part]) .malformed
      check (publicSize ≤ min limit.largest limit.total)
    previous := previous ++ [t]
    let size ← lookup (codec.publicBytes hash previous) .malformed
    u := {u with input := u.input+bytes, largest := size, total := size}
    check (u.fits limit)
  check (bundle.isEmpty || (u.deltas ≥ u.occurrences && u.input != 0 && u.total != 0))
  return u

def budget (p : Pool) (hash : Nat) (u : Usage) : Except Err Unit := do
  let others := ((p.owners.filter (·.hash != hash)).map Entry.usage).foldl Usage.combine {}
  check (others.fits p.block)
  check (u.fits p.intrinsic)
  check ((others.combine u).fits p.block)

def nativeMember (q : Quota) (hash : Nat) :=
  q.nativePurpose == some hash || (q.retailBatch && (q.retailReceipt == some hash ||
    (q.pools .native).any fun p => p.owners.any fun e => e.hash == hash && e.staged))

def reserve (codec : Codec) (q : Quota) (hash : Nat) (protocol : Bool)
    (bundle : List Occurrence) : Except Err Quota := do
  check (!q.failed)
  let native := protocol && nativeMember q hash
  check (!native || !bundle.isEmpty)
  if protocol && !native then
    for k in [PoolKind.native,.ordinary] do
      let p ← lookup (q.pools k) .policy
      check (!p.owners.any (·.hash == hash))
    check q.governance
  let kind := if native then PoolKind.native else if protocol then .mandatory else .ordinary
  let p ← lookup (q.pools kind) .policy
  let old := p.owners.find? (·.hash == hash)
  check (protocol || old.isSome)
  if old.isNone then
    budget p hash {entries := 1}
    check (p.nextGeneration + 1 < 2^64)
  let u ← measure codec p.construction hash bundle
  budget p hash u
  let slotGen := p.nextGeneration + (if old.isNone then 1 else 0)
  check (slotGen + 1 < 2^64)
  let e : Entry := ⟨hash,(old.map Entry.ownerGeneration).getD p.nextGeneration,
    some slotGen,u,old.all Entry.staged⟩
  let next := {p with owners := e :: p.owners.filter (·.hash != hash), nextGeneration := slotGen+1}
  return {q with pools := replace q.pools kind (some next)}

theorem measure_empty_ok {c lim h u} (ok : measure c lim h [] = .ok u) : u.entries = 1 := by
  simp [measure,check,Bind.bind,Except.bind,Pure.pure,Except.pure] at ok
  split at ok <;> cases ok
  rfl

end Iroha.Isi.Asset.Transcript
