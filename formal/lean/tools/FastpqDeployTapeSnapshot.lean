import FastpqDeployTapeUnified

/-! Read both the comparison loop and the caller's word, image and byte
interfaces from the complete allocation image. Installing the owner and
the pushed leaves preserves all three views at every offset. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
namespace Fastpq.Security.DeployTapeSnapshot
open DeployTapeHeap (State regions record withMemory)
open DeployTapeStorage (view word bare same)
open DeployTapeDigitPool (Requests)
open DeployTapeUnified (Ready)
open DeployContext (read64 readWritten encode)
open DeployArchiveMount (addr mount)
open DeployArchiveRead (Full Tape Media)
open DeployTapeHeader (atByte)
open DeployArchiveRecord (Limits)
open DeployPrepare (maxWord)
open SourceAdmission (Entry Leaf)
open DeployTapeVerify (leafFields Handles network context)
set_option maxHeartbeats 820000
set_option maxRecDepth 16384
noncomputable section

def heap (s : State) (r : Full) (x : Requests) :=
  DeployTapeOverlay.memory (regions s r) x s.initial

def plan (s : State) (r : Full) (x : Requests) := withMemory s (heap s r x)
def node (s : State) (r : Full) (x : Requests) := mount (plan s r x) r

variable {s : State} {r : Full} {x : Requests} {i : Nat} {t : Tape}
    {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
    {lim : Limits} {file : Media}

theorem preserved {rs : List DeployTapeStorage.Region} {b width : Nat}
    {y : DeployResult.Image} (h : Ready rs x) (m : DeployTapeStorage.Memory)
    (mem : bare b width y ∈ rs) :
    same (view (DeployTapeOverlay.memory rs x m) b) y width := by
  intro j lt
  exact DeployTapeOverlay.blank h.ok h.whole h.live m mem (fun _ => rfl) (i := j) lt

theorem owned (h : Ready (regions s r) x) :
    same (view (heap s r x) (addr s.plan)) (DeployTapeHeap.owner s) 13984 :=
  preserved h s.initial (show bare (addr s.plan) 13984 (DeployTapeHeap.owner s) ∈ regions s r
    by simp [regions])

theorem entry (h : Ready (regions s r) x) {e : Entry} (hit : r.entries[i]? = some e) :
    same (view (heap s r x) (s.entries+88*i)) (DeployTapeHeader.entry e) 88 :=
  DeployTapeOverlay.plain h.ok h.whole h.live s.initial
    (show DeployTapeHeap.entryTable s r ∈ regions s r by simp [regions]) hit

theorem leaf (h : Ready (regions s r) x) {l : Leaf} (hit : r.leaves[i]? = some l) :
    same (view (heap s r x) (s.plan.leaves.base+240*i)) (DeployArchiveMemory.fields l) 240 :=
  DeployTapeOverlay.plain h.ok h.whole h.live s.initial
    (show DeployTapeHeap.leafTable s r ∈ regions s r by simp [regions]) hit

theorem tape (h : Ready (regions s r) x) (hit : r.tapes[i]? = some t) :
    same (view (heap s r x) (s.plan.tapes+232*i)) (DeployTapeHeap.funded s i t) 232 :=
  DeployTapeOverlay.plain h.ok h.whole h.live s.initial
    (show DeployTapeHeap.tapeTable s r ∈ regions s r by simp [regions]) hit

theorem header (h : Ready (regions s r) x) (hit : r.tapes[i]? = some t) :
    same (view (heap s r x) (s.plan.tapes+232*i)) (DeployTapeHeader.tape (s.nested i) t) 152 := by
  intro j lt
  exact (tape h hit j (by omega)).trans (by simp only [DeployTapeHeap.funded,lt,↓reduceIte])

theorem words (h : Ready (regions s r) x) : (node s r x).m = word (heap s r x) :=
  DeployTapeHeap.loaded s (heap s r x) r (owned h)

theorem pushes {m : DeployTapeStorage.Memory}
    (matchLeaf : ∀ {i : Nat} {l : Leaf}, r.leaves[i]? = some l →
      same (view m (s.plan.leaves.base+240*i)) (DeployArchiveMemory.fields l) 240) :
    (mount (withMemory s m) r).image = view m := by
  funext a j
  change (if s.plan.leaves.base ≤ a+j ∧ a+j < s.plan.leaves.base+240*r.leaves.length then
    DeployArchiveMemory.push r.leaves s.plan.leaves.base m.bytes (a+j)
    else view m a j) = _
  split
  · rename_i inside
    let k := (a+j-s.plan.leaves.base)/240
    let off := (a+j-s.plan.leaves.base)%240
    have lt : k < r.leaves.length := by unfold k;omega
    have byte : off < 240 := by unfold off;omega
    have eq : a+j = s.plan.leaves.base+240*k+off := by unfold k off;omega
    have hit := List.getElem?_eq_getElem lt
    unfold view
    rw [eq]
    exact (DeployArchiveMemory.initialized _ _ hit _ byte).trans (matchLeaf hit _ byte).symm
  · rfl

theorem images (h : Ready (regions s r) x) : (node s r x).image = view (heap s r x) :=
  pushes (s := s) (r := r) (m := heap s r x) (fun hit => leaf h hit)

theorem byte (m : DeployTapeStorage.Memory) (a off : Nat) :
    (view m a off).getD 0 = (mount (withMemory s m) r).bytes (a+off) := rfl

theorem coherence (h : Ready (regions s r) x) (a off : Nat) :
    read64 ((node s r x).image a) off = (node s r x).m (a+off) ∧
      ((node s r x).image a off).getD 0 = (node s r x).bytes (a+off) := by
  rw [images h,words h]
  exact ⟨DeployTapeStorage.views _ _ _,byte (s := s) (r := r) _ _ _⟩

theorem hashed (h : Ready (regions s r) x) (hit : r.tapes[i]? = some t)
    (pos : 0 < t.effects.length) :
    DeployTapeHeader.digest (heap s r x) (s.plan.tapes+232*i) = DeployArchiveRecord.hashTape t :=
  DeployTapeUnified.digest h s.initial (header h hit) (DeployTapeHeap.effects hit) pos

theorem retained (h : Ready (regions s r) x) {i : Nat} {t : Tape}
    (hit : r.tapes[i]? = some t) (pos : 0 < t.effects.length) :
    let x := view (heap s r x) (s.plan.tapes+232*i)
    read64 x 8 = s.nested i ∧ read64 x 16 = t.effects.length ∧
    same (atByte x 24) (DeployTapeHeader.entry t.entry) 88 ∧
    same (atByte x 112) (DeployTapeHeader.source t.source) 40 := by
  obtain ⟨_,_,fit,short⟩ := h.ok.2 _ (DeployTapeHeap.effects (s := s) hit)
  simp only [DeployTapeLoop.buffer,DeployTapeStorage.array] at fit short
  exact DeployTapeHeader.header (header h hit) (by omega) (by omega)

theorem acceptedRow (h : Ready (regions s r) x) (handles : Handles s r)
    (success : DeployArchiveRead.recover c lim file = some r) (size : lim.effects < 2^64)
    {i : Nat} {l : Leaf} (hit : r.leaves[i]? = some l) :
    DeployTapeNative.atIndex (view (heap s r x)) (DeployTapeHeader.result (heap s r x))
      (record s) (DeployTapeHeader.source r.manifest.source) (encode lim.effects) i = maxWord := by
  have v := (DeployArchiveRead.accepted.mp success).verified
  obtain ⟨t,tape,src,entry,lookup,_,_,_,lt,pos,count,limit,hash⟩ :=
    DeployArchiveRecord.selected v hit
  obtain ⟨idx,num,digest⟩ := leafFields (leaf h hit)
  have ep := DeployTapeHeap.entryBound h.ok lookup
  have tp := DeployTapeHeap.tapeBound h.ok tape
  have lp := DeployTapeHeap.leafBound h.ok hit
  have cap : read64 (encode lim.effects) 0 = lim.effects :=
    readWritten _ _ _ _ (fun i _ => by rw [Nat.zero_add]) size
  rw [DeployTapeNative.linear _ _ _ _ _ _
      (by rw [handles.tapes];exact tp) (by rw [handles.leaves];exact lp)
      (by rw [handles.entries,handles.leaves,idx];exact ep),
      handles.tapes,handles.leaves,handles.entries,idx,handles.size,cap,DeployTapeNative.row_iff]
  have positive : 0 < t.effects.length := by
    rw [count]
    exact Nat.pos_of_ne_zero fun eq => pos (UInt32.toNat_inj.mp eq)
  obtain ⟨_,length,e,n⟩ := retained h tape positive
  rw [entry] at e
  rw [src] at n
  obtain ⟨height,networkEq⟩ := network n
  obtain ⟨id,kind,route,ds⟩ := context e (DeployTapeSnapshot.entry h lookup)
  obtain ⟨tag,hashEq⟩ := DeployTapeHeader.success ((hashed h tape positive).trans hash)
  exact ⟨by rw [idx]; exact lt,height,networkEq,id,kind,route,ds,(length.trans count).trans num.symm,
    by rw [length];exact limit,tag,hashEq.trans digest.symm⟩

def run (s : State) (r : Full) (x : Requests) (lim : Limits) :=
  DeployTapeNative.run (view (heap s r x)) (DeployTapeHeader.result (heap s r x))
    (record s) (DeployTapeHeader.source r.manifest.source) (encode lim.effects)

theorem allRows (h : Ready (regions s r) x) (handles : Handles s r)
    (success : DeployArchiveRead.recover c lim file = some r) (size : lim.effects < 2^64) :
    run s r x lim = maxWord := by
  have v := DeployArchiveRecord.verify_iff.mp (DeployArchiveRead.accepted.mp success).verified
  have id := DeployTapeHeader.identity (x := DeployTapeHeader.source r.manifest.source) (s := r.manifest.source) (fun _ _ => rfl)
  rw [run,DeployTapeNative.run_iff,handles.height,handles.total,handles.count,id.2,v.lengths]
  exact ⟨rfl,rfl,fun _ lt => acceptedRow h handles success size (List.getElem?_eq_getElem lt)⟩

#print axioms preserved
#print axioms pushes
#print axioms byte
#print axioms owned
#print axioms entry
#print axioms leaf
#print axioms tape
#print axioms header
#print axioms words
#print axioms images
#print axioms coherence
#print axioms hashed
#print axioms retained
#print axioms acceptedRow
#print axioms allRows
end
end Fastpq.Security.DeployTapeSnapshot
