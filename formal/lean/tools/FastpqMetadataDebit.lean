import FastpqCompoundDebit

/-! Ordered resource operations for the canonical compact metadata child.
The parent already charged its metadata field. This traversal starts at
decode_field_canonical::<Metadata>, including its depth and field checks.

Inputs are typed replay entries in UTF-8 key order, with valid NFC names
and canonical Norito JSON. The byte scan below measures those spellings.
It does not decide JSON syntax, numeric spelling or Unicode normalization.
TODO: verify those text policies independently, and connect the fallible
allocation responses and normal returns of infallible constructors to the
host allocator. The active owner order is stable during each call. -/
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn decode_codec_field<T>(
-- Rust: crates/iroha_model_base/src/metadata.rs::impl<'de> ncore::DeserializePayload<'de> for Metadata {
-- Rust: crates/norito/src/core.rs::fn read_sequence_source(
-- Rust: crates/norito/src/core.rs::fn decode_sequence_values<T>(
-- Rust: crates/norito/src/core.rs::fn visit_sequence_plan<T>(
-- Rust: crates/norito/src/core.rs::macro_rules! impl_tuple {
-- Rust: crates/norito/src/core/owned_collection_allocation.rs::pub fn owned_btree_allocation_bytes<K, V>(
-- Rust: crates/iroha_model_base/src/name.rs::fn decode_wire(
-- Rust: crates/iroha_model_base/src/name/nfc_scratch.rs::pub fn request_bytes(
-- Rust: crates/iroha_primitives/src/json.rs::fn decode_wire_text(
-- Rust: crates/iroha_primitives/src/json.rs::fn require_canonical_text(
-- Rust: crates/iroha_primitives/src/json.rs::fn try_from_canonical_string(
-- Rust: crates/norito/src/lib.rs::fn preflight_container_entries(
-- Rust: crates/norito/src/json/structure.rs::pub(super) fn document_json_value_depth(
-- Rust: crates/norito/src/json/canonical.rs::fn validate_value<B, E>(
-- Rust: crates/norito/src/json/string_decode.rs::fn parse_key_with_owned<B, E: From<Error>>(
namespace Fastpq.Security.MetadataDebit
open NoritoProof (Bytes)
open CompactFields (wrap)
open ReplayFields (Entry)
open CompoundDebit (Debit Cost run total)
open FieldDebit (Tls)
open PaymentScalars (Bases)
open Fastpq.Security.Runtime (Store Address)
set_option maxHeartbeats 900000
set_option maxRecDepth 8192

/- 64-bit host layouts. Name wraps ConstString (the larger of a boxed
slice and a tagged inline string). Shared is one NonNull pointer. A
SequenceSpan holds two offsets. In Shared<JsonText, Option<AllocationCharge>>
the shell has one atomic count, a String and two optional credits. Each
credit contains a non-null RefundOwner and a Layout (size and alignment).
Both options use the existing niche on the pinned target. -/
def word := 8
def nameSize := 2 * word
def jsonSize := word
def spanSize := 2 * word
def pairSize := nameSize + jsonSize
def shell := word + (3 * word + (word + 2 * word)) + (word + 2 * word)

/-- The conservative Rust node bound adds padding per field. A leaf has
five fields, an internal node adds a sixth for its twelve edge pointers. -/
def nodeFields := word + 2 + 2 + 11 * nameSize + 11 * jsonSize
def leaf := nodeFields + 5 * (word - 1)
def internal := nodeFields + 12 * word + 6 * (word - 1)

def tree (n : Nat) :=
  if n = 0 then 0 else if n ≤ 11 then leaf else (1 + (n-1) / 5) * internal

theorem layout : spanSize = 16 ∧ pairSize = 24 ∧ shell = 80 ∧
    leaf = 311 ∧ internal = 414 ∧ tree 0 = 0 ∧ tree 11 = 311 ∧ tree 12 = 1242 := by decide

/-- ICU normalization growth is computed on scalar count, not UTF-8
length. The name limit implies at most 1020 decomposed scalars. -/
def scratch (key : String) :=
  let n := key.length * 4
  if key.toList.all (fun c => c.toNat < 128) || n ≤ 17 then 0
  else
    let capacity := 2 ^ ((n-1).log2 + 1)
    (capacity * 2 - 32) * 4 + (if n > 4096 / 4 then n * 4 else 0)

inductive Token where
  | container (count : Nat)
  | string (width : Nat) (owned : Bool)
  deriving Repr, DecidableEq

structure Json where
  nested : Nat
  tokens : List Token
  deriving Repr, DecidableEq

private structure Scan where
  containers : Nat := 0
  deepest : Nat := 1
  quoted : Bool := false
  escaped : Bool := false
  skip : Nat := 0
  width : Nat := 0
  count : Nat := 0
  reverse : List Token := []
  stack : List (Nat × List Token) := []

/-- Norito's canonical writer escapes only quotes, backslashes and ASCII
controls. Every escape therefore decodes to one byte. All other UTF-8
bytes count individually. A plain key is followed immediately by a colon.
An empty container counts itself but has no nested child. The visitors
charge a container's direct entries on opening it. To recover that order
without rescanning every subtree, accumulate commas in the current frame
and prepend the count to its children's operations on close. -/
private def advance (s : Scan) (b : UInt8) (next : Option UInt8) : Scan :=
  if s.quoted then
    if s.skip > 0 then {s with skip := s.skip - 1}
    else if b = 92 then
      {s with escaped := true, skip := if next = some 117 then 5 else 1, width := s.width + 1}
    else if b = 34 then
      {s with
        quoted := false, escaped := false, width := 0
        reverse := .string s.width (s.escaped || next != some 58) :: s.reverse}
    else {s with width := s.width + 1}
  else if b = 34 then {s with quoted := true}
  else if b = 123 ∨ b = 91 then
    let n := s.containers + 1
    let child := if next = some (if b = 123 then 125 else 93) then 0 else 1
    {s with
      containers := n, deepest := max s.deepest (n + child)
      count := child, reverse := [], stack := (s.count,s.reverse) :: s.stack}
  else if b = 44 then {s with count := s.count + 1}
  else if b = 125 ∨ b = 93 then
    match s.stack with
    | [] => s
    | (n,parent)::rest =>
      {s with
        containers := s.containers - 1, count := n, stack := rest
        reverse := s.reverse ++ (.container s.count :: parent)}
  else s

private def scan : Scan → Bytes → Json
  | s,[] => ⟨s.deepest-1,s.reverse.reverse⟩
  | s,b::bs => scan (advance s b bs.head?) bs

def measure (bs : Bytes) : Json := scan {} bs

/-- Resource and allocator checks do not debit the counters. In particular
a fallible reservation follows the charge it can refuse. -/
inductive Event where
  | check (ok : Bool)
  | field (n : Nat)
  | count (n : Nat)
  | depth (n : Nat)
  | allocate (n : Nat)
  | pay (d : Debit)

def field (n : Nat) : List Event := [.field n,.pay (.bytes,n)]

/-- Vec::try_reserve on an empty vector grows to at least four slots for
both element sizes. The decoder charges the requested count, even zero. -/
def vector (count size : Nat) : List Event :=
  let requested := count * size
  let capacity := if count = 0 then 0 else max 4 count
  [.check (requested < 2^64),.pay (.bytes,requested),.allocate (capacity * size)]

def visit : Token → List Event
  | .container n => [.count n,.pay (.elements,n),.pay (.bytes,n)]
  | .string n owns => .field n :: (if owns then [.pay (.bytes,n),.allocate n] else [])

def name (key : String) : Bytes := key.toUTF8.data.toList

def span (x : Entry) := (ReplayFields.entry x).length

/-- Each tuple is a nested canonical field. Both of its members run
under a third guard. JSON preflights the entire depth before charging
any string destinations. Its number and container visitors build no tree. -/
def member (x : Entry) : List Event :=
  let k := name x.1
  let m := measure x.2
  [.field (span x),.depth 2] ++ field (wrap k).length ++
  [.depth 3,.field k.length,.check (k.length ≤ 255),.pay (.bytes,k.length),
   .pay (.bytes,scratch x.1)] ++
  field (wrap (wrap x.2)).length ++
  [.depth 3,.field (wrap x.2).length,.field x.2.length,
   .check (x.2.length ≤ 1048576),.check (m.nested ≤ 32),.depth (3 + m.nested)] ++
  m.tokens.flatMap visit ++
  [.pay (.bytes,x.2.length),.allocate x.2.length,.pay (.bytes,shell),.allocate shell]

/-- The vector plan checks and charges *all* outer spans before it
reserves the tuple destination. Only then are tuples decoded in order.
The B-tree allocation estimate is charged once after the last tuple. -/
def program (xs : List Entry) : List Event :=
  let n := xs.length
  [.field (ReplayFields.encode xs).length,.depth 1,.count n,
    .pay (.elements,n),.pay (.bytes,n)] ++ vector n spanSize ++
    xs.flatMap (fun x => field (span x)) ++ vector n pairSize ++
    xs.flatMap member ++ [.check (tree n < 2^64),.pay (.bytes,tree n)]

def emitted : Event → List Debit
  | .pay d => [d]
  | _ => []

def trace (xs : List Entry) := (program xs).flatMap emitted

def attempts (bs : Bytes) : List Debit := ((ReplayFields.parse bs).map trace).getD []

theorem typed {bs xs} (h : ReplayFields.parse bs = some xs) : attempts bs = trace xs := by
  simp only [attempts,h,Option.map_some,Option.getD_some]

def tokenBytes : Token → Nat
  | .container n => n
  | .string n owns => if owns then n else 0

def tokenCount : Token → Nat
  | .container n => n
  | .string .. => 0

def entryCount (x : Entry) := ((measure x.2).tokens.map tokenCount).sum

def entryBytes (x : Entry) :=
  let k := name x.1
  span x + (wrap k).length + k.length + scratch x.1 + (wrap (wrap x.2)).length +
    ((measure x.2).tokens.map tokenBytes).sum + x.2.length + shell

def price (xs : List Entry) : Cost :=
  let n := xs.length
  ⟨n + (xs.map entryCount).sum,n + n * spanSize + n * pairSize + (xs.map entryBytes).sum + tree n⟩

private def sum (ops : List Event) := total (ops.flatMap emitted)

private theorem sum_append (xs ys : List Event) :
    sum (xs ++ ys) = CompoundDebit.add (sum xs) (sum ys) := by
  have cat (as bs : List Debit) :
      total (as ++ bs) = CompoundDebit.add (total as) (total bs) := by
    induction as with
    | nil => simp [total,CompoundDebit.add]
    | cons d ds ih => simp [total,ih,CompoundDebit.add,Nat.add_assoc]
  rw [sum,List.flatMap_append,cat]
  rfl

private theorem sum_tokens (ts : List Token) :
    sum (ts.flatMap visit) = ⟨(ts.map tokenCount).sum,(ts.map tokenBytes).sum⟩ := by
  induction ts with
  | nil => rfl
  | cons t ts ih =>
    rw [List.flatMap_cons,sum_append,ih]
    cases t with
    | container n => simp [sum,visit,emitted,total,CompoundDebit.add,CompoundDebit.cost,
        tokenCount,tokenBytes]
    | string n owns => cases owns <;> simp [sum,visit,emitted,total,CompoundDebit.add,
        CompoundDebit.cost,tokenCount,tokenBytes]

private theorem sum_vector (n size : Nat) : sum (vector n size) = ⟨0,n*size⟩ := by
  simp [sum,vector,emitted,total,CompoundDebit.add,CompoundDebit.cost]

private theorem sum_field (n : Nat) : sum (field n) = ⟨0,n⟩ := by
  simp [sum,field,emitted,total,CompoundDebit.add,CompoundDebit.cost]

private theorem sum_member (x : Entry) :
    sum (member x) = ⟨entryCount x,entryBytes x - span x⟩ := by
  simp only [member,sum_append,sum_field,sum_tokens,entryCount,entryBytes]
  simp [sum,emitted,total,CompoundDebit.add,CompoundDebit.cost]
  omega

private theorem sum_members (xs : List Entry) :
    CompoundDebit.add (sum (xs.flatMap fun x => field (span x))) (sum (xs.flatMap member)) =
      ⟨(xs.map entryCount).sum,(xs.map entryBytes).sum⟩ := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have lower : span x ≤ entryBytes x := by simp only [entryBytes]; omega
    rw [List.flatMap_cons,List.flatMap_cons,sum_append,sum_append,sum_field,sum_member]
    simp only [CompoundDebit.add,Cost.mk.injEq,List.map_cons,List.sum_cons] at ih ⊢
    omega

theorem total_trace (xs : List Entry) : total (trace xs) = price xs := by
  have terms := sum_members xs
  change sum (program xs) = _
  simp only [program,sum_append,sum_vector]
  simp only [CompoundDebit.add,Cost.mk.injEq] at terms ⊢
  simp only [price,Cost.mk.injEq]
  have header : sum [.field (ReplayFields.encode xs).length,.depth 1,.count xs.length,
      .pay (.elements,xs.length),.pay (.bytes,xs.length)] = ⟨xs.length,xs.length⟩ := by
    simp [sum,emitted,total,CompoundDebit.cost,CompoundDebit.add]
  have last : sum [.check (tree xs.length < 2^64),.pay (.bytes,tree xs.length)] =
      ⟨0,tree xs.length⟩ := by
    simp [sum,emitted,total,CompoundDebit.cost,CompoundDebit.add]
  simp only [header,last]
  omega

theorem total_typed {bs xs} (h : ReplayFields.parse bs = some xs) :
    total (attempts bs) = price xs := by
  rw [typed h,total_trace]


/-- The grant answers fallible requests in bytes, including the allocator's
minimum Vec capacity. Text retention and the shared JSON shell are exact.
Neither borrowing the source nor checking a ceiling invokes the allocator. -/
def check (bases : Bases) (grant : Nat → Bool) (s : Tls) : Event → Bool
  | .check b => b
  | .field n => decide (n ≤ SignatureCharge.limit s)
  | .count n => decide (n ≤ SignatureCharge.ceiling s.thread.store (Runtime.visible s.active.chain))
  | .depth n => PaymentScalars.depth bases n s
  | .allocate n => SignatureCharge.allowed grant n
  | .pay _ => true

/-- A byte-aligned archived marker borrows at any representable pointer.
The outer reader owns the slice geometry. -/
def valid (bases : Bases) (grant : Nat → Bool) (_ptr : Nat) (bs : Bytes) (s : Tls) : Bool :=
  (ReplayFields.parse bs).any fun xs => (program xs).all (check bases grant s)

/-- Stop at the first failed check or refused debit. Runtime.reserve
retains the prefix of active owners already charged inside the last debit. -/
def execute (test : Event → Bool) (ids : List Address) : List Event → Store → Bool × Store
  | [],st => (true,st)
  | e::es,st =>
    if test e then
      let r := run (emitted e) st ids
      if r.1 then execute test ids es r.2 else r
    else (false,st)

def effect (bases : Bases) (grant : Nat → Bool) (_ptr : Nat) (bs : Bytes) (s : Tls) :
    Bool × Store :=
  match ReplayFields.parse bs with
  | none => (false,s.thread.store)
  | some xs => execute (check bases grant s) s.active.ids (program xs) s.thread.store

variable {test : Event → Bool} {st t : Store} {ids : List Address} {ops : List Event}
  {bases : Bases} {grant : Nat → Bool} {ptr : Nat} {bs : Bytes} {s : Tls}

private theorem cat (xs ys : List Debit) (st : Store) (ids : List Address) :
    run (xs ++ ys) st ids =
      let r := run xs st ids
      if r.1 then run ys r.2 ids else r := by
  induction xs generalizing st with
  | nil => rfl
  | cons d ds ih =>
    simp only [List.cons_append,run]
    split
    · exact ih _
    · rfl

/-- Prefix accounting also describes refusals. Only debits before the
first failed stateless check can run. The earlier cumulative limit may
stop this prefix still sooner. -/
theorem prefix_run (test : Event → Bool) (ops : List Event) (st : Store) (ids : List Address) :
    execute test ids ops st =
      let r := run ((ops.takeWhile test).flatMap emitted) st ids
      (r.1 && ops.all test,r.2) := by
  induction ops generalizing st with
  | nil => rfl
  | cons e es ih =>
    cases h : test e with
    | false => simp [execute,h,run]
    | true =>
      simp only [execute,h,List.takeWhile_cons,List.flatMap_cons,List.all_cons,
        Bool.true_and,↓reduceIte,cat]
      cases hr : run (emitted e) st ids with
      | mk yes u =>
        cases yes
        · rfl
        · exact ih u

private theorem take_all {xs : List Event} (h : xs.all test = true) :
    xs.takeWhile test = xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    obtain ⟨head,tail⟩ := Bool.and_eq_true_iff.mp h
    simp only [List.takeWhile_cons,head,↓reduceIte,ih tail]

theorem execute_iff : execute test ids ops st = (true,t) ↔
    run (ops.flatMap emitted) st ids = (true,t) ∧ ops.all test = true := by
  rw [prefix_run]
  by_cases h : ops.all test = true
  · simp only [take_all h,h,Bool.and_true,and_true]
  · simp [h]

theorem success : effect bases grant ptr bs s = (true,t) ↔
    run (attempts bs) s.thread.store s.active.ids = (true,t) ∧ valid bases grant ptr bs s = true := by
  cases h : ReplayFields.parse bs with
  | none => simp [effect,valid,h]
  | some xs => simp only [effect,valid,h,Option.any_some,typed h,trace,execute_iff]

theorem accepted : (effect bases grant ptr bs s).1 = true ↔
    CompoundDebit.Fits (total (attempts bs)) s.thread.store s.active.ids ∧
    valid bases grant ptr bs s = true := by
  have uniq : s.active.ids.Nodup := Runtime.layers_nodup _ _
  rw [← CompoundDebit.run_iff uniq]
  constructor
  · intro h
    obtain ⟨run_ok,guards⟩ := success.mp (Prod.ext h rfl)
    exact ⟨congrArg Prod.fst run_ok,guards⟩
  · rintro ⟨paid,guards⟩
    exact congrArg Prod.fst (success.mpr ⟨Prod.ext paid rfl,guards⟩)

/-- A failed guard leaves the preceding paid prefix. A refused debit
also preserves all owners paid before the first blocked one within it. -/
theorem refused {xs} (typedInput : ReplayFields.parse bs = some xs)
    (bad : effect bases grant ptr bs s = (false,t)) :
    let before := ((program xs).takeWhile (check bases grant s)).flatMap emitted
    let ids := s.active.ids
    (valid bases grant ptr bs s = false ∧ run before s.thread.store ids = (true,t)) ∨
    ∃ pre d rest u seen blocked tail,
      before = pre ++ d :: rest ∧ ids = seen ++ blocked :: tail ∧
      CompoundDebit.aggregate (total pre) s.thread.store ids = (true,u) ∧
      Runtime.reserve d.1 d.2 u seen = (true,t) ∧
      Runtime.charge (Runtime.account d.1 (t blocked)) d.2 = none := by
  simp only [effect,typedInput,prefix_run] at bad
  cases eq : run (((program xs).takeWhile (check bases grant s)).flatMap emitted)
      s.thread.store s.active.ids with
  | mk yes u =>
    rw [eq] at bad
    obtain ⟨stop,rfl⟩ := Prod.mk.inj bad
    cases yes
    · exact Or.inr (CompoundDebit.refusal (Runtime.layers_nodup _ _) eq)
    · exact Or.inl ⟨by simpa only [valid,typedInput,Option.any_some,Bool.true_and] using stop,eq⟩

/-- The original payload reader gives the metadata parse used by the
resource plan, including its original order and exact UTF-8 spellings. -/
theorem payload {raw x} (ok : PayloadWire.parse raw = some x) (small : raw.length < 2^64) :
    ReplayFields.parse (ReplayFields.encode x.entries) = some x.entries := by
  have read := (PayloadWire.fields ok small).1
  have got := (PayloadWire.parse_iff.mp ok).1
  simp only [PayloadWire.inspect,read,PayloadWire.parts] at got
  obtain ⟨parts,eq,got⟩ := Option.bind_eq_some_iff.mp got
  obtain rfl := Option.some.inj eq
  obtain ⟨_,_,got⟩ := Option.bind_eq_some_iff.mp got
  obtain ⟨life,_,got⟩ := Option.bind_eq_some_iff.mp got
  cases life with
  | none => contradiction
  | some ttl =>
    obtain ⟨_,_,got⟩ := Option.bind_eq_some_iff.mp got
    obtain ⟨_,_,got⟩ := Option.bind_eq_some_iff.mp got
    obtain ⟨entries,decoded,last⟩ := Option.bind_eq_some_iff.mp got
    have same := congrArg PayloadWire.Fields.entries (Option.some.inj last)
    change entries = x.entries at same
    rw [same] at decoded
    exact decoded

/-- The string reader borrows plain keys. Each JSON container reserves
one element and one byte for each immediate child. -/
def tokenDebits : Token → List Debit
  | .container n => [(.elements,n),(.bytes,n)]
  | .string n true => [(.bytes,n)]
  | .string _ false => []

def entryDebits (x : Entry) : List Debit :=
  let k := name x.1
  [(.bytes,(wrap k).length),(.bytes,k.length),(.bytes,scratch x.1),
    (.bytes,(wrap (wrap x.2)).length)] ++
    (measure x.2).tokens.flatMap tokenDebits ++ [(.bytes,x.2.length),(.bytes,shell)]

private theorem token_order (ts : List Token) :
    (ts.flatMap visit).flatMap emitted = ts.flatMap tokenDebits := by
  induction ts with
  | nil => rfl
  | cons t ts ih =>
    rw [List.flatMap_cons,List.flatMap_append,ih,List.flatMap_cons]
    cases t with
    | container _ => rfl
    | string _ owns => cases owns <;> rfl

private theorem entry_order (x : Entry) : (member x).flatMap emitted = entryDebits x := by
  simp only [member,List.flatMap_append,token_order,entryDebits]
  rfl

/-- Erasing successful checks preserves the order of *every* debit,
including zero-length reservations. In particular the span pass precedes
all deferred tuple decoding, even when the first tuple is nonempty. -/
theorem ordered (xs : List Entry) : trace xs =
    [(.elements,xs.length),(.bytes,xs.length),(.bytes,xs.length*spanSize)] ++
      xs.map (fun x => (.bytes,span x)) ++ [(.bytes,xs.length*pairSize)] ++
      xs.flatMap entryDebits ++ [(.bytes,tree xs.length)] := by
  have widths : (xs.flatMap (fun x => field (span x))).flatMap emitted =
      xs.map (fun x => (.bytes,span x)) := by
    induction xs with
    | nil => rfl
    | cons x xs ih =>
      rw [List.flatMap_cons,List.flatMap_append,ih,List.map_cons]
      rfl
  have entries : (xs.flatMap member).flatMap emitted = xs.flatMap entryDebits := by
    clear widths
    induction xs with
    | nil => rfl
    | cons x xs ih =>
      rw [List.flatMap_cons,List.flatMap_append,ih,entry_order,List.flatMap_cons]
  simp only [trace,program,List.flatMap_append,widths,entries]
  rfl

/-- Inherited depth uses each owner's original base. Metadata itself
costs one level. A nonempty entry reaches three plus the JSON nesting
beyond the root. The independent lexical cap is 33 including the root. -/
theorem depth_bounds {xs} (parsed : ReplayFields.parse bs = some xs)
    (ok : valid bases grant ptr bs s = true) :
    PaymentScalars.depth bases 1 s = true ∧
    ∀ x ∈ xs, (measure x.2).nested ≤ 32 ∧
      PaymentScalars.depth bases (3 + (measure x.2).nested) s = true := by
  simp only [valid,parsed,Option.any_some,List.all_eq_true] at ok
  refine ⟨ok (.depth 1) (by simp [program]),?_⟩
  intro x mem
  have visit_ok (e : Event) (inMember : e ∈ member x) : check bases grant s e = true := by
    have path : e ∈ xs.flatMap member := List.mem_flatMap.mpr ⟨x,mem,inMember⟩
    apply ok
    simp only [program,List.mem_append]
    exact Or.inl (Or.inr path)
  refine ⟨of_decide_eq_true ?_,visit_ok (.depth (3 + (measure x.2).nested)) (by simp [member])⟩
  exact visit_ok (.check ((measure x.2).nested ≤ 32)) (by simp [member])

end Fastpq.Security.MetadataDebit
