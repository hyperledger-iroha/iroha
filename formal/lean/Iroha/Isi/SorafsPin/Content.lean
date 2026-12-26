import Iroha.Isi.SorafsPin.Common

/-!
# Content bundles

`PublishContentBundle` and `RetireContentBundle`. Archive bytes, hashes and the tar header decoding
are opaque facts of the submitted archive; every size, count, path, cache, expiry, ownership and
reference-count rule is concrete. `Hash::new`, the index hash and the chunk hashes are values of
`Tar`. The chunk root and the record's derived fields carry no guard and are omitted.
-/

namespace Iroha.Isi.SorafsPin.Content

/-- One tar header as `parse_tar_index` reads it. -/
structure Header where
  /-- Type flag, UTF-8 name and prefix, and octal size all decode. -/
  decodes : Bool
  path : Nat
  pathLen : Nat
  /-- Payload end does not overflow or leave the archive. -/
  fits : Bool
  fileHash : Nat
  deriving DecidableEq

/-- The submitted archive. -/
structure Tar where
  length : Nat
  hash : Nat
  /-- Headers up to the first all-zero header or the end of the archive. -/
  headers : List Header
  /-- `hash_index` of the parsed entries. -/
  indexHash : Nat
  /-- `(blake3, bytes)` of every chunk for one chunk size. -/
  chunks : Nat → List (Nat × Nat)

structure Manifest where
  bundleId : Nat
  indexHash : Nat
  cacheAge : Nat
  immutableBundle : Bool
  stripe : Nat × Nat
  mimePaths : List Nat
  /-- Data space, lane, class, retention and read mode. -/
  rest : Nat
  deriving DecidableEq

structure Config where
  maxBundleBytes : Nat
  chunkSize : Nat
  maxFiles : Nat
  maxPathLen : Nat
  maxRetention : Nat
  defaultCacheAge : Nat
  maxCacheAge : Nat
  immutableBundles : Bool
  stripe : Nat × Nat
  defaultRest : Nat

structure Chunk where
  data : Nat
  refs : Nat
  deriving DecidableEq

structure Bundle where
  manifest : Manifest
  totalBytes : Nat
  chunkSize : Nat
  chunkHashes : List Nat
  files : List Header
  createdBy : AccountId
  createdHeight : Nat
  expires : Option Nat

structure State where
  cfg : Config
  height : Nat
  bundles : Table Nat Bundle
  chunks : Table Nat Chunk

/-- `parse_tar_index`. -/
def Tar.indexed (c : Config) (t : Tar) : Bool :=
  decide (512 ≤ t.length) &&
  t.headers.all (fun h => h.decodes && decide (h.pathLen ≠ 0) && decide (h.pathLen ≤ c.maxPathLen)
    && h.fits) &&
  decide (t.headers.length ≤ c.maxFiles) && !t.headers.isEmpty &&
  decide (t.length ≤ c.maxBundleBytes)

def Config.cacheAge (c : Config) : Nat := max (min c.defaultCacheAge c.maxCacheAge) 1

/-- The manifest before normalization. -/
def proposed (c : Config) (t : Tar) : Option Manifest → Option Manifest
  | some m => if m.bundleId = t.hash ∧ m.indexHash = t.indexHash then some m else none
  | none => some ⟨t.hash, t.indexHash, c.cacheAge, c.immutableBundles, c.stripe, [], c.defaultRest⟩

def normalized (c : Config) (m : Manifest) : Manifest :=
  { m with
    cacheAge := if m.cacheAge = 0 then c.cacheAge else m.cacheAge
    immutableBundle := m.immutableBundle || c.immutableBundles
    stripe := if m.stripe.1 = 0 ∨ m.stripe.2 = 0 then c.stripe else m.stripe }

/-- `build_manifest`. -/
def build (c : Config) (t : Tar) (given : Option Manifest) : Option Manifest := do
  let m ← proposed c t given
  let n := normalized c m
  if n.cacheAge ≤ c.maxCacheAge ∧
    n.mimePaths.all (fun p => t.headers.any (fun h => h.path == p)) = true then some n else none

def expiryOk (c : Config) (height : Nat) : Option Nat → Bool
  | none => true
  | some e => decide (e ≤ satAdd u64Max height c.maxRetention) && decide (height ≤ e)

/-- Reference one chunk: `ContentChunk::inc` or a new chunk. -/
def addChunk (t : Table Nat Chunk) (c : Nat × Nat) : Table Nat Chunk :=
  match t.get c.1 with
  | some x => t.put c.1 { x with refs := satAdd u32Max x.refs 1 }
  | none => t.put c.1 ⟨c.2, 1⟩

/-- Release one reference: `dec_and_should_prune`. -/
def dropChunk (t : Table Nat Chunk) (h : Nat) : Table Nat Chunk :=
  match t.get h with
  | none => t
  | some x =>
    if x.refs = 0 then t.del h
    else if x.refs - 1 = 0 then t.del h
    else t.put h { x with refs := x.refs - 1 }

def addChunks (t : Table Nat Chunk) (cs : List (Nat × Nat)) : Table Nat Chunk := cs.foldl addChunk t
def dropChunks (t : Table Nat Chunk) (hs : List Nat) : Table Nat Chunk := hs.foldl dropChunk t

def record (s : State) (a : AccountId) (t : Tar) (m : Manifest) (e : Option Nat) : Bundle :=
  ⟨m, t.length, s.cfg.chunkSize, (t.chunks s.cfg.chunkSize).map Prod.fst, t.headers, a, s.height, e⟩

def published (s : State) (a : AccountId) (t : Tar) (m : Manifest) (e : Option Nat) : State :=
  { s with
    chunks := addChunks s.chunks (t.chunks s.cfg.chunkSize)
    bundles := s.bundles.put t.hash (record s a t m e) }

/-- `PublishContentBundle`. Who may publish is the executor's decision. -/
def Publish.exec (a : AccountId) (id : Nat) (t : Tar) (given : Option Manifest) (e : Option Nat) :
    Prog State Unit := do
  let w ← view
  require (decide (t.length ≠ 0)) .policy
  require (decide (t.length ≤ w.fam.cfg.maxBundleBytes)) .policy
  require (t.hash == id) .policy
  expectNone (w.fam.bundles.get t.hash) .alreadyExists
  require (decide (w.fam.cfg.chunkSize ≠ 0)) .policy
  require (t.indexed w.fam.cfg) .policy
  let m ← expect (build w.fam.cfg t given) .policy
  require (expiryOk w.fam.cfg w.fam.height e) .policy
  setFam (published w.fam a t m e)

structure Publish.Guards (s : State) (id : Nat) (t : Tar) (given : Option Manifest)
    (e : Option Nat) (m : Manifest) : Prop where
  nonempty : t.length ≠ 0
  bounded : t.length ≤ s.cfg.maxBundleBytes
  content : t.hash = id
  fresh : s.bundles.get t.hash = none
  chunkSize : s.cfg.chunkSize ≠ 0
  indexed : t.indexed s.cfg = true
  built : build s.cfg t given = some m
  expiry : expiryOk s.cfg s.height e = true

theorem Publish.exec_ok_iff (a : AccountId) (id : Nat) (t : Tar) (given : Option Manifest)
    (e : Option Nat) (w w' : World State) :
    (Publish.exec a id t given e).run w = .ok ((), w') ↔
      ∃ m, Publish.Guards w.fam id t given e m ∧ w' = { w with fam := published w.fam a t m e } := by
  isi_ok [Publish.exec]
  constructor
  · rintro ⟨h1, h2, h3, h4, h5, h6, m, h7, h8, h9⟩
    exact ⟨m, ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩, h9⟩
  · rintro ⟨m, ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩, h9⟩
    exact ⟨h1, h2, h3, h4, h5, h6, m, h7, h8, h9⟩

theorem Publish.exec_within (a : AccountId) (id : Nat) (t : Tar) (given : Option Manifest)
    (e : Option Nat) : (Publish.exec a id t given e).Within Effects.tables := by
  unfold Publish.exec; effects

/-- The native handler has no publisher list: success does not depend on the account. -/
theorem Publish.native_permissionless (a b : AccountId) (id : Nat) (t : Tar)
    (given : Option Manifest) (e : Option Nat) (w w' : World State)
    (h : (Publish.exec a id t given e).run w = .ok ((), w')) :
    ∃ v, (Publish.exec b id t given e).run w = .ok ((), v) := by
  obtain ⟨m, g, _⟩ := (Publish.exec_ok_iff ..).1 h
  exact ⟨_, (Publish.exec_ok_iff ..).2 ⟨m, g, rfl⟩⟩

/-- Content is immutable while it is stored: a published identity cannot be republished. -/
theorem Publish.no_replay (a b : AccountId) (id : Nat) (t : Tar) (given : Option Manifest)
    (e e' : Option Nat) (w w' : World State)
    (h : (Publish.exec a id t given e).run w = .ok ((), w')) :
    ¬ ∃ v, (Publish.exec b id t given e').run w' = .ok ((), v) := by
  obtain ⟨m, g, rfl⟩ := (Publish.exec_ok_iff ..).1 h
  rintro ⟨v, hv⟩
  obtain ⟨_, g', _⟩ := (Publish.exec_ok_iff ..).1 hv
  have := g'.fresh
  simp [published] at this

/-- Post-genesis the frozen baseline executor refuses publication. -/
theorem Publish.baseline_genesis_only (a : AccountId) (id : Nat) (t : Tar) (given : Option Manifest)
    (e : Option Nat) (w : World State) :
    (genesisOnly false (Publish.exec a id t given e)).run w = .error .unauthorized :=
  genesisOnly_post _ _

def retired (s : State) (id : Nat) (b : Bundle) : State :=
  { s with bundles := s.bundles.del id, chunks := dropChunks s.chunks b.chunkHashes }

/-- `RetireContentBundle`. -/
def Retire.exec (a : AccountId) (id : Nat) : Prog State Unit := do
  let w ← view
  let b ← expect (w.fam.bundles.get id) .notFound
  require (b.createdBy == a) .unauthorized
  setFam (retired w.fam id b)

theorem Retire.exec_ok_iff (a : AccountId) (id : Nat) (w w' : World State) :
    (Retire.exec a id).run w = .ok ((), w') ↔
      ∃ b, w.fam.bundles.get id = some b ∧ b.createdBy = a ∧
        w' = { w with fam := retired w.fam id b } := by
  isi_ok [Retire.exec]

theorem Retire.exec_within (a : AccountId) (id : Nat) :
    (Retire.exec a id).Within Effects.tables := by
  unfold Retire.exec; effects

/-- Only the creator may retire a bundle. -/
theorem Retire.authority (a : AccountId) (id : Nat) (w w' : World State)
    (h : (Retire.exec a id).run w = .ok ((), w')) :
    ∃ b, w.fam.bundles.get id = some b ∧ b.createdBy = a := by
  obtain ⟨b, h1, h2, _⟩ := (Retire.exec_ok_iff ..).1 h
  exact ⟨b, h1, h2⟩

/-- A retired bundle is absent and cannot be retired again. -/
theorem Retire.no_replay (a b : AccountId) (id : Nat) (w w' : World State)
    (h : (Retire.exec a id).run w = .ok ((), w')) :
    (Retire.exec b id).run w' = .error .notFound := by
  obtain ⟨x, _, _, rfl⟩ := (Retire.exec_ok_iff ..).1 h
  simp [Retire.exec, retired]

end Iroha.Isi.SorafsPin.Content
