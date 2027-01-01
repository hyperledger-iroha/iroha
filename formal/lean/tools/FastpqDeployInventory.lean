import Fastpq.Security.SourceAdmission

/-! From the optional ordered transaction hash in State to every finalized
quantity leaf. The journal is read twice. Its census includes empty rows,
whereas the statement index advances only for nonempty rows. A successful
dense pass must agree with the serial pass.

The input entries are the validator's reconciled invocation list, including
any internal and protocol suffix. The journal and permission seal are
observations of that same immutable inventory. Digest encoding can fail.
TODO: derive those observations and the successful quota, allocation and
custody checks from the applying producer. Establish thread and memory
behavior for the join that returns the parallel rows in index order. -/

-- Rust: crates/iroha_core/src/state/fastpq_source_inventory.rs::fn finalize_fastpq_source_inventory_from(
-- Rust: crates/iroha_core/src/state/fastpq_source_inventory.rs::fn build_owned_fastpq_source_inventory(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn prepare(block:
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn prepare_leaves(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn dense_leaf(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn dense_original(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn leaf(
namespace Fastpq.Security.DeployInventory
open SourceAdmission (Hash Source Entry Leaf)
set_option maxHeartbeats 450000
set_option maxRecDepth 8192

structure Row where
  source : Source
  entry : Entry
  count : UInt32
  digest : Option Hash

structure State where
  source : Source
  entries : List Entry
  journal : Hash → Option Row
  journalSize : Nat
  createdMs : UInt64
  permissionRoot : Hash
  finalized : Bool
  poisoned : Bool
  /-- Pool with more than one thread and root codec scope. -/
  pool : Bool
  /-- Worker has the required codec scope at this position. -/
  worker : Nat → Bool

def slot (ms : UInt64) : UInt64 :=
  UInt64.ofNat (min (2^64-1) (ms.toNat * 1000000))

def valid (x : State) (e : Entry) : Bool :=
  match x.journal e.hash with
  | none => true
  | some r => decide (r.source = x.source ∧ r.entry = e)

def present (x : State) (e : Entry) : Bool := (x.journal e.hash).isSome

def active (x : State) (e : Entry) : Option Row := do
  let r ← x.journal e.hash
  if r.count = 0 then none else some r

def rank (x : State) (es : List Entry) : Nat :=
  (es.filter fun e => (active x e).isSome).length

/-- The inventory can be finalized only once. The hash must exist and
differ from the all-zero byte array. The source count and the journal
census are checked before projecting any leaf. -/
def collect (x : State) (tx : Option Hash) : Option Hash := do
  if x.finalized || x.poisoned then none else
    let h ← tx
    if h = Vector.replicate 32 0 then none
    else if x.entries.length < 2^32 ∧ (x.entries.map Entry.hash).Nodup ∧
        x.entries.all (valid x) = true ∧
        (x.entries.filter (present x)).length = x.journalSize then some h else none

theorem sealed {x tx h} : collect x tx = some h ↔
    x.finalized = false ∧ x.poisoned = false ∧ tx = some h ∧ h ≠ Vector.replicate 32 0 ∧
    x.entries.length < 2^32 ∧ (x.entries.map Entry.hash).Nodup ∧
    (∀ e ∈ x.entries, valid x e = true) ∧
    (x.entries.filter (present x)).length = x.journalSize := by
  cases tx <;> simp only [collect,bind,Option.bind_none,Option.bind_some,
    Bool.or_eq_true,List.all_eq_true] <;> grind

def leaf (x : State) (h : Hash) (i j : Nat) (r : Row) : Option Leaf := do
  if i < 2^32 ∧ j < 2^32 then
    let digest ← r.digest
    return ⟨x.source,UInt32.ofNat j,UInt32.ofNat i,r.count,r.entry,digest,
      slot x.createdMs,x.permissionRoot,h⟩
  else none

def serial (x : State) (h : Hash) : Nat → Nat → List Entry → Option (List Leaf)
  | _, _, [] => some []
  | i, j, e::es =>
    match active x e with
    | none => serial x h (i+1) j es
    | some r => do
      let l ← leaf x h i j r
      return l :: (← serial x h (i+1) (j+1) es)

/-- Indexed writes by the worker pool after joining. The first slot
is populated by the caller. A failed attempt discards all writes. -/
def dense (x : State) (h : Hash) : Nat → List Entry → Option (List Leaf)
  | _, [] => some []
  | i, e::es => do
    if (i = 0 ∨ x.worker i = true) ∧ valid x e = true then
      let r ← active x e
      let l ← leaf x h i i r
      return l :: (← dense x h (i+1) es)
    else none

theorem agrees {x h i es ls} (ok : dense x h i es = some ls) :
    serial x h i i es = some ls := by
  induction es generalizing i ls with
  | nil => simpa only [dense,serial] using ok
  | cons e es ih =>
    rw [dense] at ok
    split at ok
    · obtain ⟨r,found,tail⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨l,made,rest⟩ := Option.bind_eq_some_iff.mp tail
      obtain ⟨ys,more,last⟩ := Option.bind_eq_some_iff.mp rest
      rw [serial,found]
      simp only [made,ih more,bind,Option.bind_some]
      exact last
    · cases ok

def eligible (x : State) : Prop :=
  x.pool = true ∧ 16384 ≤ rank x x.entries ∧ rank x x.entries = x.entries.length ∧
    x.entries.length = x.journalSize

instance (x : State) : Decidable (eligible x) := by unfold eligible; infer_instance

def project (x : State) (h : Hash) : Option (List Leaf) :=
  if eligible x then
    match dense x h 0 x.entries with
    | some ls => some ls
    | none => serial x h 0 0 x.entries
  else serial x h 0 0 x.entries

theorem uniform (x : State) (h : Hash) : project x h = serial x h 0 0 x.entries := by
  unfold project
  split
  · cases result : dense x h 0 x.entries with
    | none => rfl
    | some ls => exact (agrees result).symm
  · rfl

def prepare (x : State) (tx : Option Hash) : Option (List Leaf) :=
  (collect x tx).bind (project x)

theorem traversed {x tx ls} (ok : prepare x tx = some ls) :
    ∃ h, collect x tx = some h ∧ serial x h 0 0 x.entries = some ls := by
  obtain ⟨h,get,run⟩ := Option.bind_eq_some_iff.mp ok
  exact ⟨h,get,by rw [← uniform]; exact run⟩


theorem kept {x e r} : active x e = some r ↔
    x.journal e.hash = some r ∧ r.count ≠ 0 := by
  simp only [active,bind,Option.bind_eq_some_iff]
  constructor
  · rintro ⟨a,found,pass⟩
    split at pass
    · cases pass
    · cases Option.some.inj pass
      exact ⟨found,by assumption⟩
  · rintro ⟨found,pos⟩
    exact ⟨_,found,by simp [pos]⟩

theorem stamped {x h i j r l} (ok : leaf x h i j r = some l) :
    l.txSetHash = h ∧ l.index.toNat = j ∧ l.entryIndex.toNat = i ∧
    l.source = x.source ∧ l.entry = r.entry ∧ l.count = r.count ∧
    r.digest = some l.digest ∧ l.permissionRoot = x.permissionRoot ∧
    l.slot = slot x.createdMs := by
  unfold leaf at ok
  split at ok
  · next fit =>
    obtain ⟨digest,get,made⟩ := Option.bind_eq_some_iff.mp ok
    cases Option.some.inj made
    exact ⟨rfl,by rw [UInt32.toNat_ofNat',Nat.mod_eq_of_lt fit.2],
      by rw [UInt32.toNat_ofNat',Nat.mod_eq_of_lt fit.1],rfl,rfl,rfl,get,rfl,rfl⟩
  · cases ok

theorem next {x h i j e es ls r} (get : active x e = some r)
    (ok : serial x h i j (e::es) = some ls) :
    ∃ l ys, leaf x h i j r = some l ∧ serial x h (i+1) (j+1) es = some ys ∧
      ls = l::ys := by
  rw [serial,get] at ok
  obtain ⟨l,made,rest⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨ys,tail,last⟩ := Option.bind_eq_some_iff.mp rest
  exact ⟨l,ys,made,tail,(Option.some.inj last).symm⟩

theorem cardinality {x h i j es ls} (ok : serial x h i j es = some ls) :
    ls.length = rank x es := by
  induction es generalizing i j ls with
  | nil =>
    rw [serial] at ok
    cases ok
    rfl
  | cons e es ih =>
    cases found : active x e with
    | none =>
      rw [serial,found] at ok
      simpa only [rank,List.filter_cons,found,Option.isSome_none,Bool.false_eq_true,
        ↓reduceIte] using ih ok
    | some r =>
      obtain ⟨l,ys,_,run,rfl⟩ := next found ok
      rw [List.length_cons,ih run]
      simp [rank,found]

/-- Each statement has a unique source position recorded in its own
entry index. Its statement index counts the preceding nonempty rows. -/
theorem trace {x h i j es ls k l} (ok : serial x h i j es = some ls) (hit : ls[k]? = some l) :
    ∃ n e r, es[n]? = some e ∧ active x e = some r ∧
      rank x (es.take n) = k ∧ leaf x h (i+n) (j+k) r = some l := by
  induction es generalizing i j ls k with
  | nil =>
    rw [serial] at ok
    cases ok
    simp at hit
  | cons e es ih =>
    cases found : active x e with
    | none =>
      rw [serial,found] at ok
      obtain ⟨n,a,r,entry,activeRow,before,made⟩ := ih ok hit
      refine ⟨n+1,a,r,by rw [List.getElem?_cons_succ,entry],activeRow,?_,?_⟩
      · rw [List.take_succ_cons]
        simpa [rank,List.filter_cons,found] using before
      · rw [show i + (n+1) = i+1+n by omega]
        exact made
    | some r =>
      obtain ⟨a,ys,first,run,rfl⟩ := next found ok
      cases k with
      | zero =>
        rw [List.getElem?_cons_zero] at hit
        cases Option.some.inj hit
        exact ⟨0,e,r,rfl,found,rfl,first⟩
      | succ k =>
        rw [List.getElem?_cons_succ] at hit
        obtain ⟨n,b,row,entry,enabled,before,made⟩ := ih run hit
        refine ⟨n+1,b,row,by rw [List.getElem?_cons_succ,entry],enabled,?_,?_⟩
        · rw [List.take_succ_cons]
          simp only [rank,List.filter_cons,found,Option.isSome_some,↓reduceIte,List.length_cons]
          exact congrArg Nat.succ before
        · rw [show i + (n+1) = i+1+n by omega,show j + (k+1) = j+1+k by omega]
          exact made

theorem atLeaf {x tx ls i l} (ok : prepare x tx = some ls) (hit : ls[i]? = some l) :
    tx = some l.txSetHash ∧ l.index.toNat = i ∧ x.entries[l.entryIndex.toNat]? = some l.entry ∧
    rank x (x.entries.take l.entryIndex.toNat) = i ∧
    l.source = x.source ∧ l.slot = slot x.createdMs ∧ l.permissionRoot = x.permissionRoot ∧
    l.count ≠ 0 ∧ x.journal l.entry.hash = some ⟨l.source,l.entry,l.count,some l.digest⟩ := by
  obtain ⟨h,frozen,run⟩ := traversed ok
  obtain ⟨_,_,txeq,_,_,_,checks,_⟩ := sealed.mp frozen
  obtain ⟨n,e,r,entry,used,before,made⟩ := trace run hit
  rw [Nat.zero_add,Nat.zero_add] at made
  obtain ⟨read,nonempty⟩ := kept.mp used
  have verified := checks e (List.mem_of_getElem? entry)
  rw [valid,read] at verified
  obtain ⟨src,key⟩ : r.source = x.source ∧ r.entry = e := of_decide_eq_true verified
  obtain ⟨hashEq,position,index,source,who,count,digest,root,time⟩ := stamped made
  refine ⟨by rw [hashEq,txeq],position,by rw [index,who,key,entry],
    by rw [index,before],source,time,root,by rw [count]; exact nonempty,?_⟩
  rw [who,show r.entry.hash = e.hash by rw [key],read,source,← src,count,← digest]

theorem propagated {x tx ls l} (ok : prepare x tx = some ls) (hit : l ∈ ls) :
    tx = some l.txSetHash := by
  obtain ⟨i,atRow⟩ := List.mem_iff_getElem?.mp hit
  exact (atLeaf ok atRow).1

/-- A nonempty original row cannot be skipped. Its position in the output
is obtained by counting the nonempty rows strictly before this source. -/
theorem included {x h i j es ls n e r} (ok : serial x h i j es = some ls)
    (entry : es[n]? = some e) (used : active x e = some r) :
    ∃ l, ls[rank x (es.take n)]? = some l ∧ l.entryIndex.toNat = i+n := by
  induction es generalizing i j ls n with
  | nil => simp at entry
  | cons a as ih =>
    cases n with
    | zero =>
      rw [List.getElem?_cons_zero] at entry
      cases Option.some.inj entry
      obtain ⟨l,ys,first,_,rfl⟩ := next used ok
      exact ⟨l,rfl,(stamped first).2.2.1⟩
    | succ m =>
      rw [List.getElem?_cons_succ] at entry
      rw [List.take_succ_cons]
      cases found : active x a with
      | none =>
        rw [serial,found] at ok
        obtain ⟨l,hit,eq⟩ := ih ok entry
        refine ⟨l,?_,by omega⟩
        simpa [rank,List.filter_cons,found] using hit
      | some row =>
        obtain ⟨l,ys,_,run,rfl⟩ := next found ok
        obtain ⟨u,hit,eq⟩ := ih run entry
        refine ⟨u,?_,by omega⟩
        simp only [rank,List.filter_cons,found,Option.isSome_some,↓reduceIte,List.length_cons,
          List.getElem?_cons_succ]
        exact hit

theorem emitted {x tx ls n e r} (ok : prepare x tx = some ls)
    (entry : x.entries[n]? = some e) (read : x.journal e.hash = some r)
    (nonempty : r.count ≠ 0) :
    ∃ l, ls[rank x (x.entries.take n)]? = some l ∧ l.entryIndex.toNat = n ∧
      l.entry = e ∧ l.count = r.count ∧ r.digest = some l.digest ∧ tx = some l.txSetHash := by
  obtain ⟨_,_,run⟩ := traversed ok
  obtain ⟨l,hit,index⟩ := included run entry (kept.mpr ⟨read,nonempty⟩)
  rw [Nat.zero_add] at index
  obtain ⟨txeq,_,pos,_,_,_,_,_,original⟩ := atLeaf ok hit
  rw [index,entry] at pos
  have eq := (Option.some.inj pos).symm
  rw [eq,read] at original
  cases Option.some.inj original
  exact ⟨l,hit,index,eq,rfl,rfl,txeq⟩

#print axioms sealed
#print axioms agrees
#print axioms uniform
#print axioms traversed
#print axioms kept
#print axioms stamped
#print axioms next
#print axioms cardinality
#print axioms trace
#print axioms atLeaf
#print axioms propagated
#print axioms included
#print axioms emitted
end Fastpq.Security.DeployInventory
