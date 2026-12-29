import FastpqDeployTapeHeader

/-! Put the owner, entries, leaves, funded tapes and each nested effects
buffer in a single address space. The memory is the retained snapshot at
an invocation, after any prior cursor advances. Every load in the mounted
context is a view of the same stored bytes.

TODO: prove that actual allocations give the required nonoverlap and
that this memory persists between installation and the durable call. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
namespace Fastpq.Security.DeployTapeHeap
open DeployResult (Image)
open DeployContext (read read64)
open DeployArchiveRead (Full Tape)
open DeployArchiveMount (Plan addr destination mount)
open DeployTapeStorage (Memory Region Separate same view word bare array store slot)
open SourceAdmission (Leaf Entry)
set_option maxRecDepth 16384
set_option maxHeartbeats 950000
noncomputable section

structure State where
  plan : Plan
  entries : Nat
  nested : Nat → Nat
  ledger : Nat → Image
  initial : Memory

def record (s : State) := DeployCustody.record (destination s.plan)
def owner (s : State) := DeployCustody.owner s.plan.reader (record s)

def funded (s : State) (i : Nat) (t : Tape) : Image := fun j =>
  if j < 152 then DeployTapeHeader.tape (s.nested i) t j else s.ledger i (j-152)

def entryTable (s : State) (r : Full) :=
  array s.entries 88 r.entries (fun _ e => DeployTapeHeader.entry e)
def leafTable (s : State) (r : Full) :=
  array s.plan.leaves.base 240 r.leaves (fun _ l => DeployArchiveMemory.fields l)
def tapeTable (s : State) (r : Full) := array s.plan.tapes 232 r.tapes (funded s)

def regions (s : State) (r : Full) : List Region :=
  bare (addr s.plan) 13984 (owner s) :: entryTable s r :: leafTable s r :: tapeTable s r ::
    r.tapes.zipIdx.map (fun v => DeployTapeLoop.buffer (s.nested v.2) v.1.effects)

def memory (s : State) (r : Full) := store (regions s r) s.initial

/-- Route the materializer's word loads and the verifier's byte loads
through the same backing, including unaligned accesses. -/
def withMemory (s : State) (m : Memory) : Plan :=
  {s.plan with
    prior := {s.plan.prior with m := word m, image := view m, bytes := fun i => (m.bytes i).getD 0}
    heap := m.bytes}

def plan (s : State) (r : Full) := withMemory s (memory s r)

def node (s : State) (r : Full) := mount (plan s r) r

variable {s : State} {r : Full}

theorem effects {i : Nat} {t : Tape} (row : r.tapes[i]? = some t) :
    DeployTapeLoop.buffer (s.nested i) t.effects ∈ regions s r := by
  have h := List.mk_mem_zipIdx_iff_getElem?.mpr row
  exact List.mem_cons_of_mem _ (List.mem_cons_of_mem _ (List.mem_cons_of_mem _
    (List.mem_cons_of_mem _ (List.mem_map.mpr ⟨(t,i),h,rfl⟩))))

theorem owned (ok : Separate (regions s r)) :
    same (view (memory s r) (addr s.plan)) (owner s) 13984 := by
  intro i lt
  exact (DeployTapeStorage.stored (r := bare (addr s.plan) 13984 (owner s))
    ok.1 (by simp [regions]) s.initial (i := i) lt).1

theorem entry (ok : Separate (regions s r)) {i : Nat} {e : Entry}
    (hit : r.entries[i]? = some e) :
    same (view (memory s r) (s.entries+88*i)) (DeployTapeHeader.entry e) 88 :=
  DeployTapeStorage.slot ok.1 s.initial (show entryTable s r ∈ regions s r by simp [regions]) hit

theorem leaf (ok : Separate (regions s r)) {i : Nat} {l : Leaf}
    (hit : r.leaves[i]? = some l) :
    same (view (memory s r) (s.plan.leaves.base+240*i)) (DeployArchiveMemory.fields l) 240 :=
  DeployTapeStorage.slot ok.1 s.initial (show leafTable s r ∈ regions s r by simp [regions]) hit

theorem tape (ok : Separate (regions s r)) {i : Nat} {t : Tape}
    (hit : r.tapes[i]? = some t) :
    same (view (memory s r) (s.plan.tapes+232*i)) (funded s i t) 232 :=
  DeployTapeStorage.slot ok.1 s.initial (show tapeTable s r ∈ regions s r by simp [regions]) hit

theorem header (ok : Separate (regions s r)) {i : Nat} {t : Tape}
    (hit : r.tapes[i]? = some t) :
    same (view (memory s r) (s.plan.tapes+232*i)) (DeployTapeHeader.tape (s.nested i) t) 152 := by
  intro j lt
  rw [tape ok hit _ (by omega)]
  simp only [funded,lt,↓reduceIte]

theorem ledger (ok : Separate (regions s r)) {i : Nat} {t : Tape}
    (hit : r.tapes[i]? = some t) (j : Nat) (lt : j < 80) :
    view (memory s r) (s.plan.tapes+232*i) (152+j) = s.ledger i j := by
  rw [tape ok hit _ (by omega)]
  simp only [funded,show ¬ 152+j < 152 by omega,↓reduceIte,Nat.add_sub_cancel_left]

theorem digest (ok : Separate (regions s r)) {i : Nat} {t : Tape}
    (hit : r.tapes[i]? = some t) :
    DeployTapeHeader.digest (memory s r) (s.plan.tapes+232*i) =
      DeployArchiveRecord.hashTape t :=
  DeployTapeHeader.computed ok (header ok hit) (effects hit)

theorem entryBound (ok : Separate (regions s r)) {i : Nat} {e : Entry}
    (hit : r.entries[i]? = some e) : s.entries+88*i < 2^64 :=
  (DeployTapeStorage.addressable ok (show entryTable s r ∈ regions s r by simp [regions])
    hit 0 (by decide)).1

theorem tapeBound (ok : Separate (regions s r)) {i : Nat} {t : Tape}
    (hit : r.tapes[i]? = some t) : s.plan.tapes+232*i < 2^64 :=
  (DeployTapeStorage.addressable ok (show tapeTable s r ∈ regions s r by simp [regions])
    hit 0 (by decide)).1

theorem leafBound (ok : Separate (regions s r)) {i : Nat} {l : Leaf}
    (hit : r.leaves[i]? = some l) : s.plan.leaves.base+240*i < 2^64 :=
  (DeployTapeStorage.addressable ok (show leafTable s r ∈ regions s r by simp [regions])
    hit 0 (by decide)).1

/-- Establish agreement before substituting the concrete table stores.
This also covers word loads whose windows cross either endpoint. -/
theorem overlay {p : Plan} {m : Memory} {base : Nat} {data : Image}
    (loc : addr p = base) (values : p.prior.m = word m)
    (obj : DeployCustody.owner p.reader (DeployCustody.record (destination p)) = data)
    (ok : same (view m base) data 13984) : DeployArchiveMount.load p = word m := by
  funext a
  by_cases inside : addr p ≤ a ∧ a+8 ≤ addr p+13984
  · let off := a-addr p
    have eq : a = addr p+off := by unfold off;omega
    have bound : off+8 ≤ 13984 := by unfold off;omega
    have storeEq : read64 (view m base) off = read64 data off :=
      DeployTapeStorage.load ok bound
    have index : base+off = a := by omega
    exact (congrArg (DeployArchiveMount.load p) eq).trans
      ((DeployArchiveMount.word p off bound).trans
        ((congrArg (fun x => read64 x off) obj).trans
          (storeEq.symm.trans ((DeployTapeStorage.views m base off).trans
            (congrArg (word m) index)))))
  · simp only [DeployArchiveMount.load,inside,↓reduceIte,values]

theorem destinationEq (s : State) (m : Memory) :
    destination (withMemory s m) = destination s.plan := by
  funext i
  simp only [destination,withMemory]

theorem loaded (s : State) (m : Memory) (r : Full)
    (ok : same (view m (addr s.plan)) (owner s) 13984) :
    (mount (withMemory s m) r).m = word m :=
  (DeployArchiveMount.loads (withMemory s m) r).trans
    (overlay (p := withMemory s m) (base := addr s.plan) (data := owner s) (m := m)
      (by simp only [addr,withMemory]) (by simp only [withMemory])
      (congrArg (fun d => DeployCustody.owner s.plan.reader (DeployCustody.record d))
        (destinationEq s m)) ok)

theorem words (ok : Separate (regions s r)) : (node s r).m = word (memory s r) :=
  loaded s (memory s r) r (owned ok)

/-- The push loop and the address-space construction agree at every
initialized leaf byte. No assumption about the previous heap is used. -/
theorem pushed (ok : Separate (regions s r)) (a : Nat)
    (lo : s.plan.leaves.base ≤ a) (hi : a < s.plan.leaves.base+240*r.leaves.length) :
    DeployArchiveMemory.push r.leaves s.plan.leaves.base (memory s r).bytes a =
      (memory s r).bytes a := by
  let i := (a-s.plan.leaves.base)/240
  let j := (a-s.plan.leaves.base)%240
  have lt : i < r.leaves.length := by unfold i;omega
  have byte : j < 240 := by unfold j;omega
  have eq : a = s.plan.leaves.base+240*i+j := by unfold i j;omega
  have hit := List.getElem?_eq_getElem lt
  apply Eq.trans (b := DeployArchiveMemory.fields r.leaves[i] j)
  · conv => lhs;rw [eq]
    exact DeployArchiveMemory.initialized _ _ hit _ byte
  · conv => rhs;rw [eq]
    exact (leaf ok hit _ byte).symm

theorem images (ok : Separate (regions s r)) : (node s r).image = view (memory s r) := by
  funext a i
  change (if s.plan.leaves.base ≤ a+i ∧ a+i < s.plan.leaves.base+240*r.leaves.length then
    DeployArchiveMemory.push r.leaves s.plan.leaves.base (memory s r).bytes (a+i)
    else view (memory s r) a i) = _
  split
  · rename_i h
    exact pushed ok _ h.1 h.2
  · rfl

theorem coherence (ok : Separate (regions s r)) (a off : Nat) :
    read64 ((node s r).image a) off = (node s r).m (a+off) ∧
    (((node s r).image a) off).getD 0 = (node s r).bytes (a+off) := by
  rw [images ok,words ok]
  exact ⟨DeployTapeStorage.views _ _ _,rfl⟩

#print axioms effects
#print axioms owned
#print axioms entry
#print axioms leaf
#print axioms tape
#print axioms header
#print axioms ledger
#print axioms digest
#print axioms entryBound
#print axioms tapeBound
#print axioms leafBound
#print axioms overlay
#print axioms destinationEq
#print axioms loaded
#print axioms words
#print axioms pushed
#print axioms images
#print axioms coherence
end
end Fastpq.Security.DeployTapeHeap
