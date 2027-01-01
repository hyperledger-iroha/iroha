import Fastpq.Security.PaymentOrigin

/-! Compare the two result vectors of committed_transaction_heights with
the independent admission predicates. Each ordinary or revealed transaction
has one prepared signed identity. Other carriers consume no signed row.

The reader collects every key first and asks the history once. Its keys and
places are computed here. The ordered search inside one sorted run is an input:
`locate` must find the entry of each key that the run holds. -/

-- Rust: crates/iroha_core/src/block.rs::fn committed_transaction_heights<'b>(
-- Rust: crates/iroha_core/src/block.rs::fn validate_static_with_snapshot<
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn get_each(&self, keys: &[Key], _pool:
-- Rust: crates/iroha_core/src/state/storage_transactions.rs::fn get_each(&self, keys: &[Key], pool:
-- Rust: crates/iroha_core/src/state/storage_transactions/runs.rs::pub(super) fn heights_at_cut(
-- Rust: crates/iroha_core/src/state/storage_transactions/runs.rs::fn locate(
-- Rust: crates/iroha_core/src/state/storage_transactions/runs.rs::fn lower_bound_from(
-- Rust: crates/iroha_core/src/state/storage_transactions/runs.rs::fn spacing(
-- Rust: crates/iroha_core/src/block.rs::fn signed_transaction_from_entrypoint(
-- Rust: crates/iroha_core/src/block.rs::fn collect_external_signed_transactions(
-- Rust: crates/iroha_core/src/block.rs::fn prepare_external_transactions_and_digests<'b>(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn matches_inputs<'owner>(
-- Rust: crates/iroha_core/src/tx.rs::pub(crate) fn owners(&self) -> Vec<Option<PreparedSigned<'b>>>
-- Rust: crates/iroha_core/src/tx.rs::fn check_input(
-- Rust: crates/iroha_core/src/state/output_network.rs::pub(super) fn execute_network_sources(
-- Rust: crates/iroha_core/src/state/output_network.rs::fn freeze_network_sources(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory.rs::fn build_owned_fastpq_source_inventory(
-- Rust: crates/iroha_core/src/fastpq/source_context.rs::pub(crate) fn capture_transcript(
-- Rust: crates/iroha_data_model/src/block/payload.rs::pub fn external_entrypoints_slice(
-- Rust: crates/iroha_data_model/src/block/payload.rs::pub fn network_entrypoint_at(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn execution_call_hash(&self) -> HashOf<Self>
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct SignedTransaction {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub struct TransactionPayload {
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::impl<'a> norito::core::DecodeFromSlice<'a> for model::TransactionPayload {

namespace Fastpq.Security.BlockReader
open PaymentOrigin
open SourceAdmission (Hash)
open TransactionAuth (Environment)
set_option maxRecDepth 4096
set_option maxHeartbeats 900000

inductive Row where
  | external (key : Hash)
  | reveal (outer inner : Hash)
  | other (key : Hash)

def key : Row → Hash
  | .external k | .other k | .reveal k _ => k

def intent : Row → Option Hash
  | .external k | .reveal _ k => some k
  | .other _ => none

def prepare (env : Environment) (r : Input) : Row :=
  match r with
  | .ordinary _ _ _ => .external (carrier env r)
  | .reveal k p _ => .reveal k (TransactionAuth.hash env (TransactionAuth.external p))
  | .other k => .other k

theorem prepared (env : Environment) (r : Input) :
    key (prepare env r) = carrier env r ∧ intent (prepare env r) = signed env r := by
  cases r <;> exact ⟨rfl,rfl⟩

abbrev Height := Option UInt64
abbrev Lookup := Hash → Height

/-- Consume the next signed height for external transactions. The outer
identity of a reveal has its own lookup. A missing cached height is a
valid observation, distinct from exhausting the iterator. -/
def collect (lookup : Lookup) : List Row → List Height → List Height × List Height
  | [], suffix => ([],suffix)
  | r::rs, hs =>
    let next := match r with
      | .external k => (hs.headD (lookup k),hs.tail)
      | .reveal k _ => (lookup k,hs.tail)
      | .other k => (lookup k,hs)
    let rest := collect lookup rs next.2
    (next.1 :: rest.1,rest.2)

def cache (lookup : Lookup) (rows : List Row) := (rows.filterMap intent).map lookup

theorem exact_consumption (lookup : Lookup) (rows : List Row) (suffix : List Height) :
    collect lookup rows (cache lookup rows ++ suffix) =
      (rows.map (fun r => lookup (key r)),suffix) := by
  induction rows with
  | nil => rfl
  | cons r rs ih =>
    unfold cache at ih ⊢
    rw [List.filterMap_cons]
    cases r <;> simp [collect,key,intent,ih,List.headD]

def vectors (lookup : Lookup) (rows : List Row) :=
  let hs := cache lookup rows
  (hs,(collect lookup rows hs).1)

theorem aligned (env : Environment) (lookup : Lookup) (rows : List Input) :
    vectors lookup (rows.map (prepare env)) =
      ((rows.filterMap (signed env)).map lookup,(rows.map (carrier env)).map lookup) := by
  have h := exact_consumption lookup (rows.map (prepare env)) []
  rw [List.append_nil] at h
  have first : (rows.map (prepare env)).filterMap intent = rows.filterMap (signed env) := by
    clear h
    induction rows with
    | nil => rfl
    | cons r rs ih =>
      simp only [List.map_cons,List.filterMap_cons,(prepared env r).2,ih]
  simp only [vectors,h]
  simp only [cache,first,List.map_map,Function.comp_def,(prepared env _).1]

/-- Carriers after the signed rows of the block have their places. An external
carrier takes the next signed place, a reveal skips one, and every other key
gets a new place at the end. -/
def place : List Row → List Nat → List Hash → List Nat × List Hash
  | [], _, keys => ([],keys)
  | .external k::rs, [], keys =>
    let rest := place rs [] (keys ++ [k])
    (keys.length::rest.1,rest.2)
  | .external _::rs, p::ps, keys =>
    let rest := place rs ps keys
    (p::rest.1,rest.2)
  | .reveal k _::rs, ps, keys =>
    let rest := place rs ps.tail (keys ++ [k])
    (keys.length::rest.1,rest.2)
  | .other k::rs, ps, keys =>
    let rest := place rs ps (keys ++ [k])
    (keys.length::rest.1,rest.2)

/-- One `get_each` answers all collected keys in input order. Rust indexes its
answers, so a place outside the list would panic. -/
def batched (each : List Hash → List Height) (rows : List Row) :
    List (Option Height) × List (Option Height) :=
  let signed := rows.filterMap intent
  let places := List.range signed.length
  let carriers := place rows places signed
  let heights := each carriers.2
  (places.map (heights[·]?),carriers.1.map (heights[·]?))

theorem place_exact (lookup : Lookup) (rows : List Row) (ps : List Nat) (keys : List Hash)
    (known : ∀ p ∈ ps, p < keys.length) :
    (∃ more, (place rows ps keys).2 = keys ++ more) ∧
    (place rows ps keys).1.map (((place rows ps keys).2.map lookup)[·]?) =
      (collect lookup rows (ps.filterMap ((keys.map lookup)[·]?))).1.map some := by
  induction rows generalizing ps keys with
  | nil => exact ⟨⟨[],(List.append_nil _).symm⟩,rfl⟩
  | cons r rs ih =>
    have old : ∀ (more : List Hash) p, p < keys.length →
        ((keys ++ more).map lookup)[p]? = (keys.map lookup)[p]? := by
      intro more p small
      rw [List.map_append,List.getElem?_append_left (by simpa using small)]
    have held : ∀ (more : List Hash) (qs : List Nat), (∀ p ∈ qs, p < keys.length) →
        qs.filterMap (((keys ++ more).map lookup)[·]?) = qs.filterMap ((keys.map lookup)[·]?) := by
      intro more qs small
      induction qs with
      | nil => rfl
      | cons q qs step =>
        rw [List.filterMap_cons,List.filterMap_cons,old more q (small q List.mem_cons_self),
          step fun p mem => small p (List.mem_cons_of_mem _ mem)]
    have grown : ∀ k, ∀ qs : List Nat, (∀ p ∈ qs, p < keys.length) →
        ∀ p ∈ qs, p < (keys ++ [k]).length := by
      intro k qs small p mem
      have := small p mem
      simp only [List.length_append,List.length_singleton]
      omega
    have fresh : ∀ k (more : List Hash),
        ((keys ++ [k] ++ more).map lookup)[keys.length]? = some (lookup k) := by
      intro k more
      simp
    cases r with
    | external k =>
      cases ps with
      | nil =>
        obtain ⟨⟨more,grew⟩,same⟩ := ih [] (keys ++ [k]) (by simp)
        refine ⟨⟨k::more,by simp [place,grew]⟩,?_⟩
        simp only [place,List.map_cons,same]
        rw [grew,fresh]
        simp [collect]
      | cons p ps =>
        have rest : ∀ q ∈ ps, q < keys.length := fun q mem => known q (List.mem_cons_of_mem _ mem)
        have here := known p List.mem_cons_self
        obtain ⟨⟨more,grew⟩,same⟩ := ih ps keys rest
        refine ⟨⟨more,by simp [place,grew]⟩,?_⟩
        have found : (keys.map lookup)[p]? = some (lookup keys[p]) := by simp [here]
        simp only [place,List.map_cons,same]
        rw [grew,old more p here,List.filterMap_cons,found]
        rfl
    | reveal k inner =>
      have rest : ∀ q ∈ ps.tail, q < keys.length := fun q mem => known q (List.mem_of_mem_tail mem)
      obtain ⟨⟨more,grew⟩,same⟩ := ih ps.tail (keys ++ [k]) (grown k _ rest)
      refine ⟨⟨k::more,by simp [place,grew]⟩,?_⟩
      have next : (ps.filterMap ((keys.map lookup)[·]?)).tail =
          ps.tail.filterMap ((keys.map lookup)[·]?) := by
        cases ps with
        | nil => rfl
        | cons p ps =>
          have here := known p List.mem_cons_self
          have found : (keys.map lookup)[p]? = some (lookup keys[p]) := by simp [here]
          rw [List.filterMap_cons,found]
          rfl
      simp only [place,List.map_cons,same]
      rw [grew,fresh,held [k] _ rest,← next]
      rfl
    | other k =>
      obtain ⟨⟨more,grew⟩,same⟩ := ih ps (keys ++ [k]) (grown k _ known)
      refine ⟨⟨k::more,by simp [place,grew]⟩,?_⟩
      simp only [place,List.map_cons,same]
      rw [grew,fresh,held [k] _ known]
      simp [collect]

theorem range_read {α : Type} : ∀ xs : List α, (List.range xs.length).map (xs[·]?) = xs.map some
  | [] => rfl
  | x::xs => by
    rw [List.length_cons,List.range_succ_eq_map,List.map_cons,List.map_map]
    exact congrArg (some x :: ·) (range_read xs)

/-- Both batched vectors are the single lookups of `vectors`, with every index
in range. `exact` is the meaning of `get_each`: each key alone, in input order. -/
theorem batched_vectors (each : List Hash → List Height) (lookup : Lookup) (rows : List Row)
    (exact : ∀ keys, each keys = keys.map lookup) :
    batched each rows =
      ((vectors lookup rows).1.map some,(vectors lookup rows).2.map some) := by
  have inRange : ∀ p ∈ List.range (rows.filterMap intent).length,
      p < (rows.filterMap intent).length := fun _ => List.mem_range.mp
  obtain ⟨⟨more,grew⟩,same⟩ := place_exact lookup rows _ _ inRange
  have read : (List.range (rows.filterMap intent).length).map ((cache lookup rows)[·]?) =
      (cache lookup rows).map some := by
    have h := range_read (cache lookup rows)
    rwa [cache,List.length_map] at h
  have all : (List.range (rows.filterMap intent).length).filterMap ((cache lookup rows)[·]?) =
      cache lookup rows := by
    have h := congrArg (List.filterMap id) read
    simpa only [List.filterMap_map,Function.comp_def,id,List.filterMap_some] using h
  have first : (List.range (rows.filterMap intent).length).map
      (((rows.filterMap intent ++ more).map lookup)[·]?) = (cache lookup rows).map some := by
    rw [← read]
    apply List.map_congr_left
    intro p mem
    rw [cache,List.map_append,List.getElem?_append_left (by simpa using inRange p mem)]
  simp only [batched,exact,vectors,same]
  rw [grew,first]
  exact congrArg (fun hs => ((cache lookup rows).map some,(collect lookup rows hs).1.map some)) all

/-- History is a list of sorted runs, newest first. The newest run holding a key
decides its height, `heights_at_cut` keeps the heights below the tip and the keys
of the tip come last. The answer is the membership read of each key alone. -/
def atCut (tip : Tip) (runs : List (List (Hash × UInt64))) (k : Hash) : Height :=
  if tip.keys.contains k then some tip.height
  else (runs.findSome? (List.lookup k)).filter (· < tip.height)

theorem atCut_eq (tip : Tip) (runs : List (List (Hash × UInt64))) (k : Hash) :
    atCut tip runs k = membership ⟨some tip,runs.flatten⟩ false k := by
  have newest : runs.findSome? (List.lookup k) = runs.flatten.lookup k := by
    induction runs with
    | nil => rfl
    | cons run runs ih =>
      rw [List.findSome?_cons,List.flatten_cons,List.lookup_append,← ih]
      cases run.lookup k <;> rfl
  simp [atCut,membership,newest]

def clean (n : UInt64) (hs : List Height) := !(hs.any fun h => h.any (· < n))

theorem clean_map (index : Index) (n : UInt64) (keys : List Hash) :
    clean n (keys.map (membership index false)) = !(keys.any (earlier index n)) := by
  induction keys with
  | nil => rfl
  | cons k ks ih =>
    simp only [clean,List.map_cons,List.any_cons,Bool.not_or] at ih ⊢
    rw [ih]
    rfl

theorem admission (c : PaymentOrigin.Context) (env : Environment) (rows : List Input) :
    let hs := vectors (membership c.index false) (rows.map (prepare env))
    let n := c.funded.fees.height
    (clean n hs.2 && clean n hs.1 && distinct (rows.filterMap (signed env)) &&
      rows.all (prior c.funded.fees.timeMs)) = PaymentOrigin.batch c env rows := by
  simp only [aligned,clean_map,PaymentOrigin.batch]
  have same : ((rows.map (carrier env)).any (earlier c.index c.funded.fees.height)) =
      rows.any (fun r => earlier c.index c.funded.fees.height (carrier env r)) := by
    induction rows with
    | nil => rfl
    | cons r rs ih => simp only [List.map_cons,List.any_cons,ih]
  rw [same]

/-- A signed key can select at most one row, even if two different
carriers present the same underlying intent. -/
theorem unique {α β : Type} [DecidableEq β] (f : α → Option β) {rows : List α}
    (separate : (rows.filterMap f).Nodup) {a : α} (present : a ∈ rows)
    {k : β} (name : f a = some k) :
    rows.filter (fun b => decide (f b = some k)) = [a] := by
  induction rows with
  | nil => contradiction
  | cons b bs ih =>
    rcases List.mem_cons.mp present with eq|rest
    · subst b
      simp only [List.filterMap_cons,name,List.nodup_cons] at separate
      have absent : bs.filter (fun b => decide (f b = some k)) = [] := by
        apply List.eq_nil_iff_forall_not_mem.mpr
        intro b hb
        obtain ⟨mem,hit⟩ := List.mem_filter.mp hb
        exact separate.1 (List.mem_filterMap.mpr ⟨b,mem,of_decide_eq_true hit⟩)
      simp [name,absent]
    · have hit : k ∈ bs.filterMap f := List.mem_filterMap.mpr ⟨a,rest,name⟩
      cases h : f b with
      | none =>
        simp only [List.filterMap_cons,h] at separate
        simp [h,ih separate rest]
      | some x =>
        simp only [List.filterMap_cons,h,List.nodup_cons] at separate
        have diff : x ≠ k := fun e => separate.1 (e.symm ▸ hit)
        simp [h,diff,ih separate.2 rest]

/-- Admission recovers exactly the submitted row by the archived entry
hash, and both prepared height arrays satisfy the block replay rule. -/
theorem recovered {c text raw d x s} (g : PaymentOrigin.admitted c text raw d x s) :
    ∃ rows, c.inputs d.block.hash = some rows ∧
      rows.filter (fun row => decide (signed d.env row = some d.origin.tape.entry.hash)) =
        [selected raw d] ∧
      let hs := vectors (membership c.index false) (rows.map (prepare d.env))
      clean c.funded.fees.height hs.2 = true ∧ clean c.funded.fees.height hs.1 = true := by
  obtain ⟨_,_,_,_,_,_,rows,found,member,valid⟩ := (check_iff ..).mp g.1
  obtain ⟨_,_,_,_,_,_,_,_,entry,_⟩ := facts g
  have keyEq : signed d.env (selected raw d) = some d.origin.tape.entry.hash :=
    congrArg some entry
  have passed := (batch_iff ..).mpr valid
  rw [← admission] at passed
  simp only [Bool.and_eq_true] at passed
  exact ⟨rows,found,unique _ valid.2.2.1 member keyEq,passed.1.1⟩

open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
open TransferAdmission (Request)
open FieldRealization FixedAirInputs

/-- Only the fields used by the cross-transaction checks. The signed
objects come from the gated block. The selected transaction additionally
undergoes the full signature and payment checks in PaymentOrigin. -/
def payloadTime (wire : Bytes) : Option (Bytes × UInt64) := do
  if wire.head? ≠ some 1 then none else
  let fields ← CompactFields.read 4 wire.tail
  let p ← fields[1]?
  let parts ← CompactFields.read 9 p
  let clock ← parts[2]?
  let n ← CompactFields.fixed 8 clock
  return (p,n.toUInt64)

def Framed (wire payload : Bytes) (created : UInt64) : Prop :=
  ∃ fields parts, wire.head? = some 1 ∧
    fields.length = 4 ∧ CompactFields.Sized fields ∧ wire.tail = CompactFields.pack fields ∧
    fields[1]? = some payload ∧
    parts.length = 9 ∧ CompactFields.Sized parts ∧ payload = CompactFields.pack parts ∧
    parts[2]? = some (DecoderRefinement.writeLE 8 created.toNat)

theorem payloadTime_iff {wire payload created} :
    payloadTime wire = some (payload,created) ↔ Framed wire payload created := by
  unfold payloadTime
  split
  · next h => simp [Framed,h]
  · next h =>
    have version := Decidable.of_not_not h
    constructor
    · intro ok
      obtain ⟨fields,read,rest⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨p,middle,rest⟩ := Option.bind_eq_some_iff.mp rest
      obtain ⟨parts,pieces,rest⟩ := Option.bind_eq_some_iff.mp rest
      obtain ⟨time,clock,rest⟩ := Option.bind_eq_some_iff.mp rest
      obtain ⟨n,hn,last⟩ := Option.bind_eq_some_iff.mp rest
      change some (p,n.toUInt64) = some (payload,created) at last
      cases last
      obtain ⟨a,b,c⟩ := CompactFields.read_iff.mp read
      obtain ⟨d,e,f⟩ := CompactFields.read_iff.mp pieces
      obtain ⟨lt,rfl⟩ := CompactFields.fixed_iff.mp hn
      refine ⟨fields,parts,version,a,b,c,middle,d,e,f,?_⟩
      have small : n < 2^64 := lt
      simpa only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt small] using clock
    · rintro ⟨fields,parts,_,a,b,c,middle,d,e,f,clock⟩
      have read := CompactFields.read_iff.mpr ⟨a,b,c⟩
      have pieces := CompactFields.read_iff.mpr ⟨d,e,f⟩
      have size : created.toNat < 256^8 := created.toNat_lt
      have fixed := CompactFields.fixed_iff.mpr ⟨size,rfl⟩
      simp only [read,bind,Option.bind,middle,pieces,clock,fixed,pure,Nat.toUInt64,
        UInt64.ofNat_toNat]

/-- The address is the identity of the borrowed SignedTransaction within
this validation attempt. Sealed and anonymous outer identities are supplied
by their typed Rust carriers. No signed input has a supplied payload hash. -/
inductive Carrier where
  | external (address : UInt64) (wire : Bytes)
  | reveal (outer : Hash) (address : UInt64) (wire : Bytes)
  | other (outer : Hash)

structure Slot where
  input : Carrier
  lane : UInt32
  dataSpace : UInt64

abbrev Lanes := List (UInt32 × Option Hash)

/-- Gated verdicts and actual prepared owner addresses are observations
of separate vectors. Failure to measure or a held refusal is represented
by a missing length. This reader takes only the successful block branch. -/
structure Block where
  slots : List Slot
  gates : List (UInt64 × Option Nat)
  owners : List (Option UInt64)
  lanes : Lanes

def borrow (s : Slot) : Option (UInt64 × Bytes) :=
  match s.input with
  | .external ptr wire | .reveal _ ptr wire => some (ptr,wire)
  | .other _ => none

def measured (a : UInt64 × Bytes) := (a.1,some (40 + (a.2.length - 1)))

def Aligned (b : Block) : Prop :=
  let signed := b.slots.filterMap borrow
  b.gates = signed.map measured ∧ b.owners = signed.map (fun a => some a.1) ∧
    ∀ a ∈ signed, 40 + (a.2.length - 1) < 2^64

def covered (b : Block) : Bool :=
  let signed := b.slots.filterMap borrow
  decide (b.gates = signed.map measured) &&
  decide (b.owners = signed.map (fun a => some a.1)) &&
  signed.all fun a => decide (40 + (a.2.length - 1) < 2^64)

theorem covered_iff (b) : covered b = true ↔ Aligned b := by
  simp only [covered,Aligned,Bool.and_eq_true,decide_eq_true_eq,List.all_eq_true,and_assoc]

def input : Carrier → Option Input
  | .external _ wire => (payloadTime wire).map fun p => .ordinary wire p.1 p.2
  | .reveal k _ wire => (payloadTime wire).map fun p => .reveal k p.1 p.2
  | .other k => some (.other k)

structure Frozen where
  row : Input
  lane : UInt32
  incarnation : Hash
  dataSpace : UInt64

def freeze (lanes : Lanes) (s : Slot) : Option Frozen := do
  let row ← input s.input
  let inc ← (lanes.lookup s.lane).join
  return ⟨row,s.lane,inc,s.dataSpace⟩

def decode (b : Block) : Option (List Frozen) :=
  if covered b then b.slots.mapM (freeze b.lanes) else none

theorem decode_iff {b rows} : decode b = some rows ↔
    Aligned b ∧ b.slots.mapM (freeze b.lanes) = some rows := by
  simp only [decode,← covered_iff]
  split <;> simp_all

theorem mapped_at {α β : Type} {xs : List α} {ys : List β} {f : α → Option β}
    (ok : xs.mapM f = some ys) {i : Nat} {y : β} (found : ys[i]? = some y) :
    ∃ x, xs[i]? = some x ∧ f x = some y := by
  induction xs generalizing ys i with
  | nil => simp at ok; subst ys; simp at found
  | cons x xs ih =>
    rw [List.mapM_cons] at ok
    obtain ⟨b,hb,rest⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨bs,hbs,last⟩ := Option.bind_eq_some_iff.mp rest
    change some (b :: bs) = some ys at last
    cases last
    cases i with
    | zero => exact ⟨x,rfl,hb.trans found⟩
    | succ n => exact ih hbs (i:=n) found

/-- The prepared index counts only signed inputs strictly before the
network entry. It need not equal either the network or the leaf index. -/
theorem filtered_at {α β : Type} {xs : List α} {f : α → Option β}
    {i : Nat} {x : α} {y : β} (found : xs[i]? = some x) (ok : f x = some y) :
    (xs.filterMap f)[((xs.take i).filterMap f).length]? = some y := by
  induction xs generalizing i with
  | nil => simp at found
  | cons z zs ih =>
    cases i with
    | zero =>
      have e : z = x := Option.some.inj found
      simp [e,ok]
    | succ n =>
      have next := ih (i:=n) found
      cases h : f z <;> simp [h,next]

def ordinal (b : Block) (i : Nat) := ((b.slots.take i).filterMap borrow).length

theorem prepared_at {b : Block} (ok : Aligned b) {i : Nat} {s : Slot}
    (atSlot : b.slots[i]? = some s) {a} (owner : borrow s = some a) :
    b.gates[ordinal b i]? = some (measured a) ∧
    b.owners[ordinal b i]? = some (some a.1) ∧ 40 + (a.2.length - 1) < 2^64 := by
  have hit := filtered_at atSlot owner
  refine ⟨?_,?_,ok.2.2 a (List.mem_iff_getElem?.mpr ⟨_,hit⟩)⟩ <;>
    simp only [ordinal,ok.1,ok.2.1,List.getElem?_map,hit,Option.map_some]

def entry (env : Environment) (row : Frozen) : SourceAdmission.Entry :=
  ⟨(signed env row.row).getD (carrier env row.row),.executionCall,
    some (row.lane,row.incarnation),row.dataSpace⟩

/-- Read the gated objects for the authenticated block and the routes
frozen before execution. Actual block ownership, borrowed addresses and
the frozen policy table are inputs from the block reader. -/
structure Context where
  origin : PaymentOrigin.Context
  material : Hash → Option Block

def specialize (c : Context) : PaymentOrigin.Context :=
  { c.origin with inputs := fun k => ((c.material k).bind decode).map (List.map Frozen.row) }

theorem independent (c : Context) (other : Hash → Option (List Input)) :
    specialize { c with origin := { c.origin with inputs := other } } = specialize c := rfl

/-- Input order determines the entire network prefix. Later internal
calls and protocol effects also participate in the uniqueness check. -/
def binding (c : Context) (d : Evidence) : Bool :=
  ((c.material d.block.hash).bind decode).any fun rows =>
    decide (d.archive.inventory.take rows.length = rows.map (entry d.env)) &&
    distinct (d.archive.inventory.map SourceAdmission.Entry.hash)

def Bound (c : Context) (d : Evidence) : Prop :=
  ∃ b rows, c.material d.block.hash = some b ∧ Aligned b ∧
    b.slots.mapM (freeze b.lanes) = some rows ∧
    d.archive.inventory.take rows.length = rows.map (entry d.env) ∧
    (d.archive.inventory.map SourceAdmission.Entry.hash).Nodup

theorem binding_iff (c d) : binding c d = true ↔ Bound c d := by
  simp only [binding,Bound,Option.any_eq_true,Option.bind_eq_some_iff,Bool.and_eq_true,
    decide_eq_true_eq,decode_iff,distinct_iff]
  constructor
  · rintro ⟨rows,⟨b,hb,ok,m⟩,rest⟩
    exact ⟨b,rows,hb,ok,m,rest⟩
  · rintro ⟨b,rows,hb,ok,m,rest⟩
    exact ⟨rows,⟨b,hb,ok,m⟩,rest⟩

def admitted (c : Context) (text : Payment.Text) (raw : Bytes) (d : Evidence) (x : Request)
    (s : StatementBinding.Source) :=
  binding c d = true ∧ PaymentOrigin.admitted (specialize c) text raw d x s

variable {c : Context} {text : Payment.Text} {raw : Bytes} {d : Evidence} {x : Request}
  {v : Verifier.Profile Base Extension} {p : AirEvaluator.Program n}
  {sheet : ConcreteAir.Sheet} {s : StatementBinding.Source} {r : LedgerRows.Columns}

def Position (c : Context) (raw : Bytes) (d : Evidence) : Prop :=
  let i := d.origin.leaf.entryIndex.toNat
  ∃ b ptr lane inc space,
    c.material d.block.hash = some b ∧
    b.slots[i]? = some ⟨.external ptr raw,lane,space⟩ ∧
    b.lanes.lookup lane = some (some inc) ∧
    d.origin.tape.entry = ⟨TransactionAuth.hash d.env (TransactionAuth.external d.tx.payloadBytes),
      .executionCall,some (lane,inc),space⟩ ∧
    Framed raw d.tx.payloadBytes d.tx.payload.createdMs ∧
    b.gates[ordinal b i]? = some (ptr,some (40 + (raw.length - 1))) ∧
    b.owners[ordinal b i]? = some (some ptr) ∧ 40 + (raw.length - 1) < 2^64

theorem ordinary_iff (carrier : Carrier) (wire payload : Bytes) (created : UInt64) :
    input carrier = some (.ordinary wire payload created) ↔
      (∃ ptr, carrier = .external ptr wire) ∧ Framed wire payload created := by
  rw [← payloadTime_iff]
  cases carrier with
  | other => simp [input]
  | reveal => simp [input,Option.map_eq_some_iff]
  | external a bs =>
    cases h : payloadTime bs with
    | none => simp [input,h]; grind
    | some p => simp [input,h]; grind

/-- A call identity in the network prefix locates at most one inventory
position, including when a suffix of internal invocations is present. -/
theorem locate {env : Environment} {rows : List Frozen} {inventory : List SourceAdmission.Entry}
    {e : SourceAdmission.Entry} {row : Frozen} {i : Nat}
    (prefixEq : inventory.take rows.length = rows.map (entry env))
    (separate : (inventory.map SourceAdmission.Entry.hash).Nodup)
    (atEntry : inventory[i]? = some e)
    (found : row ∈ rows) (keyEq : (entry env row).hash = e.hash) :
    rows[i]? = some row ∧ e = entry env row := by
  obtain ⟨j,hj⟩ := List.mem_iff_getElem?.mp found
  have bound : j < rows.length := (List.getElem?_eq_some_iff.mp hj).choose
  have hit : inventory[j]? = some (entry env row) := by
    rw [← List.getElem?_take_of_lt bound,prefixEq,List.getElem?_map,hj]; rfl
  have same {xs : List Hash} (ok : xs.Nodup) (left : xs[i]? = some e.hash)
      (right : xs[j]? = some e.hash) : i = j := by
    obtain ⟨hi,ei⟩ := List.getElem?_eq_some_iff.mp left
    obtain ⟨hj,ej⟩ := List.getElem?_eq_some_iff.mp right
    have pairs := List.pairwise_iff_getElem.mp (List.nodup_iff_pairwise_ne.mp ok)
    rcases Nat.lt_trichotomy i j with lt|eq|gt
    · exact False.elim (pairs i j hi hj lt (ei.trans ej.symm))
    · exact eq
    · exact False.elim (pairs j i hj hi gt (ej.trans ei.symm))
  have eq : i = j := same separate (by rw [List.getElem?_map,atEntry]; rfl)
    (by rw [List.getElem?_map,hit,Option.map_some,keyEq])
  subst j
  exact ⟨hj,Option.some.inj (atEntry.symm.trans hit)⟩

theorem position (g : admitted c text raw d x s) : Position c raw d := by
  obtain ⟨b,rows,hb,ok,m,network,separate⟩ := (binding_iff ..).mp g.1
  obtain ⟨_,_,_,_,_,_,xs,read,member,_⟩ := (PaymentOrigin.check_iff ..).mp g.2.1
  obtain ⟨_,_,_,_,_,_,_,_,keyEq,_⟩ := PaymentOrigin.facts g.2
  have prep := ((Bool.and_eq_true ..).mp g.2.2.1.1.2).1
  have checked := ((Bool.and_eq_true ..).mp ((Bool.and_eq_true ..).mp prep).1).1
  have inv := (AuthenticatedExecution.origin checked).2.1
  change d.archive.inventory[d.origin.leaf.entryIndex.toNat]? = some d.origin.tape.entry at inv
  change ((c.material d.block.hash).bind decode).map (List.map Frozen.row) = some xs at read
  rw [hb,Option.bind_some,decode_iff.mpr ⟨ok,m⟩,Option.map_some] at read
  obtain rfl := Option.some.inj read
  obtain ⟨row,found,selectedEq⟩ := List.mem_map.mp member
  have hashEq : (entry d.env row).hash = d.origin.tape.entry.hash := by
    unfold entry
    rw [selectedEq]
    exact keyEq
  obtain ⟨atRow,entryEq⟩ := locate network separate inv found hashEq
  obtain ⟨⟨carrier,lane,space⟩,atSlot,frozen⟩ := mapped_at m atRow
  obtain ⟨u,hu,rest⟩ := Option.bind_eq_some_iff.mp frozen
  obtain ⟨inc,hi,last⟩ := Option.bind_eq_some_iff.mp rest
  change some (Frozen.mk u lane inc space) = some row at last
  cases last
  change u = selected raw d at selectedEq
  subst u
  obtain ⟨⟨ptr,rfl⟩,framed⟩ := (ordinary_iff carrier raw _ _).mp hu
  have laneEq : b.lanes.lookup lane = some (some inc) := by
    change (b.lanes.lookup lane).join = some inc at hi
    cases h : b.lanes.lookup lane <;> simp [h] at hi
    exact congrArg some hi
  have matchOwner : borrow ⟨.external ptr raw,lane,space⟩ = some (ptr,raw) := rfl
  exact ⟨b,ptr,lane,inc,space,hb,atSlot,laneEq,entryEq,framed,prepared_at ok atSlot matchOwner⟩

def Corresponds (c : Context) (text : Payment.Text) (raw : Bytes) (d : Evidence) (x : Request)
    (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n) (sheet : ConcreteAir.Sheet)
    (s : StatementBinding.Source) (r : LedgerRows.Columns) :=
  PaymentOrigin.Corresponds (specialize c) text raw d x v p sheet s r ∧
    Bound c d ∧ Position c raw d

theorem promote (bound : binding c d = true)
    (h : PaymentOrigin.Corresponds (specialize c) text raw d x v p sheet s r) :
    Corresponds c text raw d x v p sheet s r :=
  ⟨h,(binding_iff ..).mp bound,
    position ⟨bound,(PaymentOrigin.every_witness.mpr h).1⟩⟩

theorem every_witness :
    admitted c text raw d x s ∧ LedgerRows.Witness v p sheet s.fixed.statement r ↔
      Corresponds c text raw d x v p sheet s r := by
  constructor
  · rintro ⟨g,w⟩
    exact promote g.1 (PaymentOrigin.every_witness.mp ⟨g.2,w⟩)
  · rintro ⟨h,bound,_⟩
    obtain ⟨g,w⟩ := PaymentOrigin.every_witness.mpr h
    exact ⟨⟨(binding_iff ..).mpr bound,g⟩,w⟩

theorem pointwise (g : admitted c text raw d x s) :
    ConcreteAir.Pointwise v p sheet s.fixed.statement ↔
      ∃ r, Corresponds c text raw d x v p sheet s r := by
  rw [LedgerRows.witness_iff]
  exact exists_congr fun _ => (and_iff_right g).symm.trans every_witness

end Fastpq.Security.BlockReader
