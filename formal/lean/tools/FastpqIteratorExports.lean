import FastpqIteratorBatch

/-! Resolve the two flat imports against the retained arm64 provider.
Read the export range from the dyld info command, follow the compressed
prefixes and decode the image-relative addresses at the leaves. We also
recover the 72 words of the executable section from the same capture.

This models one bundle's regular exports. The OS selects and maps images.
TODO: verify the host's image enumeration, binding order, interposition,
page protection and lifetime for the complete process. -/
namespace Fastpq.Security.IteratorExports
open Link.RelocationBytes (Bytes Records field record)
open IteratorLink (External Resolver uleb)
open IteratorRoute (symbol offset address)
set_option maxRecDepth 8192
set_option maxHeartbeats 800000

-- Source: scripts/formal/fastpq_iterator_exports.py, from the separately
-- linked provider. All offsets below are absolute file offsets.
def headers : Records :=
  [(0,[207,250,237,254,12,0,0,1,0,0,0,0,8,0,0,0,12,0,0,0,96,5,0,0,133,0,0,0,0,0,0,0]),
   (32,[25,0,0,0,40,2,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,64,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,64,0,0,0,0,0,0,5,0,0,0,5,0,0,0,6,0,0,0,0,0,0,0]),
   (104,[95,95,116,101,120,116,0,0,0,0,0,0,0,0,0,0,95,95,84,69,88,84,0,0,0,0,0,0,0,0,0,0,176,5,0,0,0,0,0,0,32,1,0,0,0,0,0,0,176,5,0,0,2,0,0,0,0,0,0,0,0,0,0,0,0,4,0,128,0,0,0,0,0,0,0,0,0,0,0,0]),
   (584,[25,0,0,0,232,0,0,0,95,95,68,65,84,65,95,67,79,78,83,84,0,0,0,0,0,64,0,0,0,0,0,0,0,64,0,0,0,0,0,0,0,64,0,0,0,0,0,0,0,64,0,0,0,0,0,0,3,0,0,0,3,0,0,0,2,0,0,0,16,0,0,0]),
   (816,[25,0,0,0,232,0,0,0,95,95,68,65,84,65,0,0,0,0,0,0,0,0,0,0,0,128,0,0,0,0,0,0,0,64,0,0,0,0,0,0,0,128,0,0,0,0,0,0,0,64,0,0,0,0,0,0,3,0,0,0,3,0,0,0,2,0,0,0,0,0,0,0]),
   (1048,[25,0,0,0,72,0,0,0,95,95,76,73,78,75,69,68,73,84,0,0,0,0,0,0,0,192,0,0,0,0,0,0,0,64,0,0,0,0,0,0,0,192,0,0,0,0,0,0,80,5,0,0,0,0,0,0,1,0,0,0,1,0,0,0,0,0,0,0,0,0,0,0]),
   (1120,[34,0,0,128,48,0,0,0,0,192,0,0,8,0,0,0,8,192,0,0,24,0,0,0,0,0,0,0,0,0,0,0,32,192,0,0,88,0,0,0,120,192,0,0,0,2,0,0]),
   (1168,[2,0,0,0,24,0,0,0]),
   (1192,[11,0,0,0,80,0,0,0]),
   (1272,[50,0,0,0,32,0,0,0]),
   (1304,[42,0,0,0,16,0,0,0]),
   (1320,[12,0,0,0,56,0,0,0]),
   (1376,[38,0,0,0,16,0,0,0]),
   (1392,[41,0,0,0,16,0,0,0])]

def textBytes : Bytes := [255,131,0,209,224,3,0,249,8,0,64,249,232,7,0,249,8,4,64,249,232,11,0,249,1,0,0,20,232,7,64,249,233,11,64,249,8,1,9,235,224,0,0,84,1,0,0,20,233,3,64,249,232,7,64,249,8,97,0,145,40,1,0,249,3,0,0,20,255,15,0,249,7,0,0,20,232,7,64,249,232,15,0,249,1,0,0,20,224,15,64,249,255,131,0,145,192,3,95,214,253,255,255,23,255,67,1,209,253,123,4,169,253,3,1,145,224,15,0,249,226,255,255,151,160,131,31,248,168,131,95,248,8,1,0,241,232,7,159,154,72,0,0,55,14,0,0,20,232,15,64,249,169,131,95,248,169,3,31,248,169,3,95,248,233,3,0,249,9,9,64,249,233,7,0,249,9,9,64,249,40,5,0,145,232,11,0,249,8,1,9,235,35,2,0,84,8,0,0,20,255,23,0,249,1,0,0,20,224,19,64,249,225,23,64,249,253,123,68,169,255,67,1,145,192,3,95,214,232,3,64,249,233,7,64,249,234,11,64,249,235,15,64,249,106,9,0,249,233,19,0,249,232,23,0,249,244,255,255,23,32,0,0,144,0,0,0,145,5,0,0,148,232,3,0,170,0,5,64,249,1,9,64,249,192,3,95,214]

def trieBytes : Bytes := [0,1,95,95,82,78,118,88,115,0,30,0,0,0,0,3,0,176,11,0,3,0,192,13,0,3,0,152,12,0,0,3,50,74,95,78,116,78,116,67,115,51,98,74,69,77,66,88,72,98,119,108,95,52,99,111,114,101,53,115,108,105,99,101,52,105,116,101,114,73,78,116,66,54,95,52,73,116,101,114,73,78,116,78,116,67,115,56,72,104,55,119,87,77,66,72,114,81,95,53,97,108,108,111,99,51,118,101,99,51,86,101,99,104,69,69,78,116,78,116,78,116,78,116,66,97,95,52,105,116,101,114,54,116,114,97,105,116,115,56,105,116,101,114,97,116,111,114,56,73,116,101,114,97,116,111,114,52,110,101,120,116,67,115,50,106,71,120,81,109,113,52,85,111,76,95,49,50,97,104,111,95,99,111,114,97,115,105,99,107,0,15,56,95,78,116,67,115,56,72,104,55,119,87,77,66,72,114,81,95,53,97,108,108,111,99,51,118,101,99,73,78,116,66,53,95,51,86,101,99,104,69,78,116,78,116,78,116,67,115,51,98,74,69,77,66,88,72,98,119,108,95,52,99,111,114,101,51,111,112,115,53,100,101,114,101,102,53,68,101,114,101,102,53,100,101,114,101,102,67,115,49,66,85,73,82,85,98,99,115,110,77,95,49,48,110,117,109,95,98,105,103,105,110,116,0,20,95,78,116,78,116,78,116,67,115,51,98,74,69,77,66,88,72,98,119,108,95,52,99,111,114,101,52,105,116,101,114,56,97,100,97,112,116,101,114,115,57,101,110,117,109,101,114,97,116,101,73,78,116,66,52,95,57,69,110,117,109,101,114,97,116,101,73,78,116,78,116,78,116,66,97,95,53,115,108,105,99,101,52,105,116,101,114,52,73,116,101,114,73,78,116,78,116,67,115,56,72,104,55,119,87,77,66,72,114,81,95,53,97,108,108,111,99,51,118,101,99,51,86,101,99,104,69,69,69,78,116,78,116,78,116,66,56,95,54,116,114,97,105,116,115,56,105,116,101,114,97,116,111,114,56,73,116,101,114,97,116,111,114,52,110,101,120,116,67,115,50,106,71,120,81,109,113,52,85,111,76,95,49,50,97,104,111,95,99,111,114,97,115,105,99,107,0,25,0,0,0,0,0,0,0]

def file : Records := headers ++ [(1456,textBytes),(49272,trieBytes)]

/-- Follow cmdsize from the end of the Mach header. Retain the segment
headers and LC_DYLD_INFO_ONLY body, skipping unrelated command payloads. -/
def commands (rows : Records) (stop : Nat) : Nat → Nat → Option Records
  | 0, i => if i = stop then some [] else none
  | n+1, i => do
    let bs ← rows.lookup i
    let kind := field bs 0
    let size := field bs 4
    guard (8 ≤ size ∧ size%8 = 0 ∧ i+size ≤ stop)
    if kind = 0x19 then
      guard (bs.length = 72 ∧ size = 72+80*field bs 64)
    else if kind = 0x80000022 then
      guard (bs.length = 48 ∧ size = 48)
    else
      guard (bs.length = 8)
    return (i,bs) :: (← commands rows stop n (i+size))

def named (name : String) (bs : Bytes) :=
  field bs 0 == 0x19 && (bs.drop 8).take 16 == name.toList.map Char.toNat ++
    List.replicate (16-name.length) 0

/-- Only the provider's unslid, file-aligned text and link-edit mappings.
The first section must be executable __text, the export table read-only. -/
def ranges (rows : Records) : Option (Nat × Nat × Nat × Nat) := do
  let h ← record rows 0 32
  guard (field h 0 = 0xfeedfacf ∧ field h 4 = 0x100000c ∧ field h 12 = 8)
  let stop := 32 + field h 20
  let cs ← commands rows stop (field h 16) 32
  let [(p,t)] := cs.filter (fun pair => named "__TEXT" pair.2) | none
  let [(_,l)] := cs.filter (fun pair => named "__LINKEDIT" pair.2) | none
  let [(_,d)] := cs.filter (fun pair => field pair.2 0 == 0x80000022) | none
  let sect ← record rows (p+72) 80
  guard (field t 24 8 = 0 ∧ field t 40 8 = 0 ∧ field t 60 = 5 ∧
    field t 48 8 ≤ field t 32 8 ∧ 0 < field t 64)
  guard (sect.take 16 = "__text".toList.map Char.toNat ++ List.replicate 10 0 ∧
    (sect.drop 16).take 16 = (t.drop 8).take 16)
  let start := field sect 48
  let count := field sect 40 8
  guard (start = field sect 32 8 ∧ stop ≤ start ∧ count%4 = 0 ∧ start+count ≤ field t 48 8)
  let off := field d 40
  let size := field d 44
  let base := field l 40 8
  let span := field l 48 8
  guard (field l 60 = 1 ∧ base = field l 24 8 ∧ span ≤ field l 32 8 ∧
    field t 32 8 ≤ base ∧ base ≤ off ∧ off+size ≤ base+span)
  return (start,count,off,size)

theorem layout : ranges file = some (1456,288,49272,512) := by decide +kernel

def image (rows : Records) : Option (Bytes × Bytes) := do
  let (start,n,off,size) ← ranges rows
  return (← record rows start n,← record rows off size)

theorem read : image file = some (textBytes,trieBytes) := by
  rw [image, layout]
  rfl

def words : Bytes → Option (List Nat)
  | [] => some []
  | a::b::c::d::tail => (words tail).map fun ws => (a+256*(b+256*(c+256*d)))::ws
  | _ => none

theorem executable : (image file).bind (fun p => words p.1) = some IteratorImage.code := by
  rw [read]
  rfl

/-- Parse one nonempty ASCII edge. A zero byte terminates the label.
Child pointers are offsets from the beginning of the export table. -/
def edge (xs : Bytes) : Option (Bytes × Nat × Bytes) := do
  let label := xs.takeWhile (· != 0)
  guard (!label.isEmpty && label.all (· < 128))
  let 0::ys := xs.drop label.length | none
  let (child,rest) ← uleb ys
  return (label,child,rest)

def children : Nat → Bytes → Option (List (Bytes × Nat))
  | 0, _ => some []
  | n+1, xs => do
    let (label,pos,rest) ← edge xs
    return (label,pos) :: (← children n rest)

/-- Only ordinary, image-relative symbols (zero flags). No re-exports,
absolute addresses, weak definitions or stub resolvers occur here.
ULEB operands in this capture fit in the supported three-byte form. -/
def node (blob : Bytes) (pos : Nat) :
    Option (Option Nat × List (Bytes × Nat)) := do
  let (size,body) ← uleb (blob.drop pos)
  let n::xs := body.drop size | none
  let edges ← children n xs
  if size = 0 then return (none,edges)
  let (0,data) ← uleb (body.take size) | none
  let (addr,[]) ← uleb data | none
  return (some addr,edges)

abbrev Symbols := List (String × Nat)

/-- Exhaust the reachable trie. Fuel bounds the number of nodes on a
single path and is independent of storage order and the number of edges. -/
def walk (blob : Bytes) : Nat → Nat → Bytes → Option Symbols
  | 0, _, _ => none
  | fuel+1, pos, stem => do
    let (terminal,edges) ← node blob pos
    let here := terminal.toList.map fun addr => (String.ofList (stem.map Char.ofNat),addr)
    let sub ← edges.mapM fun pair => walk blob fuel pair.2 (stem ++ pair.1)
    return here ++ sub.flatten

def exports (rows : Records) := (image rows).bind fun p => walk p.2 3 0 []

theorem table : exports file = some
    [(IteratorImage.sliceName,1456),(IteratorImage.derefName,1728),(IteratorImage.nextName,1560)] := by
  rw [exports,read]
  rfl

/-- The offsets are addresses relative to the image base. An invalid
load does not produce a truncated machine address. -/
def resolver (base : Nat) : Resolver := fun key => do
  let names ← exports file
  let off ← names.lookup key
  guard (base + off < 2^64)
  return UInt64.ofNat (base + off)

theorem names (x : External) :
    (exports file).bind (fun xs => xs.lookup (symbol x)) = some (offset x) := by
  rw [table]
  cases x <;> rfl

theorem absent (base : Nat) (key : String)
    (a : key ≠ IteratorImage.sliceName) (b : key ≠ IteratorImage.derefName)
    (c : key ≠ IteratorImage.nextName) : resolver base key = none := by
  rw [resolver, table]
  simp [List.lookup,beq_eq_false_iff_ne.mpr a,beq_eq_false_iff_ne.mpr b,beq_eq_false_iff_ne.mpr c]

theorem lookup (base : Nat) (x : External) :
    resolver base (symbol x) =
      if base + offset x < 2^64 then some (address base x) else none := by
  have found := names x
  rw [table,Option.bind_some] at found
  simp only [resolver,table,bind,Option.bind_some,found]
  split <;> simp_all only [guard,↓reduceIte,Option.bind_some,pure]
  <;> rfl

variable {base : Nat} {slide : UInt64}

theorem linked (hs : Link.NativeLoading.placement slide)
    (aligned : base%4096 = 0) (room : base+16384+24 ≤ 2^64) :
    IteratorRoute.Linked slide base (resolver base) := by
  refine ⟨hs,aligned,room,?_⟩
  intro x
  rw [lookup]
  have bound := IteratorRoute.identity x
  split <;> first | rfl | omega

/-- First matching ordinary definition in an ordered flat namespace. -/
def search : List Resolver → Resolver
  | [], _ => none
  | r::rs, key => match r key with
    | none => search rs key
    | some addr => some addr

theorem first (before after : List Resolver) (r : Resolver) (key : String) (pc : UInt64)
    (prior : ∀ provider ∈ before, provider key = none) (hit : r key = some pc) :
    search (before ++ r::after) key = some pc := by
  induction before with
  | nil => simp [search,hit]
  | cons a xs ih =>
    simp only [List.cons_append,search,prior a (.head _)]
    exact ih (fun p mem => prior p (.tail _ mem))

theorem flat (hs : Link.NativeLoading.placement slide)
    (aligned : base%4096 = 0) (room : base+16384+24 ≤ 2^64)
    (before after : List Resolver)
    (prior : ∀ p ∈ before, ∀ x, p (symbol x) = none) :
    IteratorRoute.Linked slide base (search (before ++ resolver base :: after)) := by
  refine ⟨hs,aligned,room,?_⟩
  intro x
  exact first _ _ _ _ _ (fun p mem => prior p mem x) ((linked hs aligned room).resolves x)

theorem dispatch (r : Native.Abi.Relation) (x : External)
    (hs : Link.NativeLoading.placement slide)
    (aligned : base%4096 = 0) (room : base+16384+24 ≤ 2^64) :
    IteratorLink.dispatch r x slide (resolver base) =
      some (address base x, IteratorLink.lr r x slide) :=
  (IteratorRoute.dispatch r x (linked hs aligned room)).2

theorem instruction (x : External)
    (hs : Link.NativeLoading.placement slide)
    (aligned : base%4096 = 0) (room : base+16384+24 ≤ 2^64) :
    IteratorImage.fetch base (address base x).toNat =
      (image file).bind fun p => (words p.1).bind fun code => code[IteratorRoute.index x]? := by
  rw [IteratorRoute.valid x (linked hs aligned room), IteratorRoute.reads _ aligned]
  rw [← Option.bind_assoc,executable]
  rfl

theorem invoke (r : Native.Abi.Relation) (x : External) (d : IteratorMachine.Triple)
    (hs : Link.NativeLoading.placement slide)
    (aligned : base%4096 = 0) (room : base+16384+24 ≤ 2^64) :
    IteratorRoute.invoke r x slide base (resolver base) d =
      some (IteratorMachine.execute (IteratorRoute.index x) d) :=
  IteratorRoute.invoke_eq r x d (linked hs aligned room)

open FieldRealization FixedAirInputs

theorem loop {σ : Type} (v : Verifier.Profile Base Extension)
    (raw : RustLib.Failure → Fin 13 → Nat) (f : VerifierReport.Event → σ)
    (r : Native.Abi.Relation) (ctx : Nat → IteratorLoop.Context)
    (hs : Link.NativeLoading.placement slide)
    (aligned : base%4096 = 0) (room : base+16384+24 ≤ 2^64) :
    IteratorLoop.linkedRun v raw f r slide ctx base (resolver base) =
      IteratorLoop.run v raw f r slide ctx :=
  IteratorLoop.linked _ _ _ _ _ _ (linked hs aligned room)

/-- The typed relations and policies for other positions are still
inputs. No name-to-address function is required from the caller. -/
def environment (u : IteratorAdmission.Input) (base : Nat)
    (aligned : base%4096 = 0) (room : base+16384+24 ≤ 2^64)
    (other : Nat → Implementation.Submission × Oracle.Table) : IteratorBatch.Environment u :=
  ⟨base,resolver base,linked u.mapped aligned room,other⟩

end Fastpq.Security.IteratorExports
