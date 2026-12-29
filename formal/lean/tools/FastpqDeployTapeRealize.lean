import FastpqDeployTapeSlots
import FastpqDeployTapeSelection

/-! Refine a snapshot by expanding typed operations into their Rust
slots. The reader uses account bytes and per-address quantity values.
The remaining prefix round trip is instantiated for each operation
by the concrete encoding module. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl<'a> From<&'a FastpqExecutionEffectV1> for FastpqExecutionEffectRefV1<'a> {
namespace Fastpq.Security.DeployTapeRealize
open DeployResult (Image)
open DeployTapeStorage (Region Memory store array view same Separate)
open DeployTapeSlots (Layout image quantity)
open DeployTapePayload (Storage source original projected)
open DeployContext (read64 read encode readWritten)
open DeployTapeHeader (atByte)
open DeployTapeHeap (State regions record)
open DeployArchiveRead (Full Tape Media)
open SourceAdmission (Entry Leaf)
open DeployArchiveRecord (Limits)
open FundedTape (Op Quantity Effect)
open DeployPrepare (maxWord)
open DeployTapeVerify (leafFields context network Handles)
set_option maxHeartbeats 480000
set_option maxRecDepth 16384

def bytes (x : Image) (q : Nat → Quantity) : Storage :=
  ⟨x,fun a => Vector.ofFn fun i => (x (a+i.val)).getD 0,q⟩

def Valid (l : Layout) : Prop :=
  ∀ {x : Image} {q : Nat → Quantity} {a : Nat} {op : Op},
    same (source (bytes x q) a) (l.bytes op) 440 →
    (∀ i, i < 440 → q (a+i) = l.quantity op i) →
    read64 (source (bytes x q) a) 0 ≤ 4 ∧ original (bytes x q) a = op

def material (l : Layout) (rs : List Region) (m : Memory) :=
  bytes (image l rs m) (quantity l rs)

def memory (l : Layout) (rs : List Region) (m : Memory) :=
  DeployTapePayload.memory (material l rs m)

variable {l : Layout} {rs : List Region} {a j : Nat} {xs : List Effect} {e : Effect}

theorem element (v : Valid l) (ok : Separate rs) (m : Memory)
    (mem : DeployTapeLoop.buffer a xs ∈ rs) (hit : xs[j]? = some e) :
    let s := material l rs m
    read64 (source s (a+512*j)) 0 ≤ 4 ∧ projected s (a+512*j) = e ∧
      DeployTapeLoop.borrow (memory l rs m) (a+512*j) = some e := by
  let s := material l rs m
  obtain ⟨b,q⟩ := DeployTapeSlots.active l m ok.1 mem hit
  have good : read64 (source s (a+512*j)) 0 ≤ 4 ∧ original s (a+512*j) = e.op :=
    v (x := image l rs m) (q := quantity l rs) (a := a+512*j) (op := e.op) b q
  have bound := (DeployTapeStorage.addressable ok mem hit 511 (by decide)).1
  have fits : a+512*j+512 ≤ 2^64 := by omega
  obtain ⟨ord,auth,purpose⟩ := DeployTapeSlots.common l m ok.1 mem hit
  have ord' : read (source s (a+512*j)) 504 4 = e.ordinal.toNat := ord
  have auth' : DeployTapeLoop.hash (source s (a+512*j)) 440 = e.authority := auth
  have purpose' : DeployTapeLoop.hash (source s (a+512*j)) 472 = e.purpose := purpose
  have row : projected s (a+512*j) = e := by
    simp only [projected,DeployTapePayload.operation s _ good.1 fits,good.2,
      DeployTapePayload.build,ord',auth',purpose',UInt32.ofNat_toNat]
  exact ⟨good.1,row,(DeployTapePayload.correspondence s _ good.1 fits).trans (congrArg some row)⟩

theorem scan (v : Valid l) (ok : Separate rs) (m : Memory)
    (mem : DeployTapeLoop.buffer a xs ∈ rs) (journal : EffectJournal.Journal) :
    DeployTapeLoop.scan (memory l rs m) a xs.length 0 journal =
      EffectJournal.scan EffectWire.frame journal xs := by
  apply DeployTapeLoop.scanned
  intro i item hit
  have fit := (DeployTapeStorage.addressable ok mem hit 0 (by decide)).1
  rw [Nat.add_zero] at fit
  rw [Nat.zero_add,Nat.mod_eq_of_lt fit]
  exact (element v ok m mem hit).2.2

theorem digest (v : Valid l) (ok : Separate rs) (m : Memory) {p : Nat} {t : Tape}
    (head : same (view (memory l rs m) p) (DeployTapeHeader.tape a t) 152)
    (mem : DeployTapeLoop.buffer a t.effects ∈ rs) (pos : 0 < t.effects.length) :
    DeployTapeHeader.digest (memory l rs m) p = DeployArchiveRecord.hashTape t := by
  obtain ⟨_,_,fits,short⟩ := ok.2 _ mem
  simp only [DeployTapeLoop.buffer,array] at fits short
  obtain ⟨base,len,en,src⟩ := DeployTapeHeader.header head (by omega) (by omega)
  simp only [DeployTapeHeader.digest,base,len,DeployTapeHeader.decodedSource src,
    DeployTapeHeader.decodedEntry en,scan v ok m mem]
  rfl

noncomputable section
variable {s : State} {r : Full} {i : Nat} {t : Tape}
  {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P} {lim : Limits} {file : Media}

def heap (l : Layout) (s : State) (r : Full) := memory l (regions s r) s.initial

theorem entry (l : Layout) (ok : Separate (regions s r)) {en : Entry}
    (hit : r.entries[i]? = some en) :
    same (view (heap l s r) (s.entries+88*i)) (DeployTapeHeader.entry en) 88 :=
  DeployTapeSlots.unchanged l s.initial ok.1
    (show DeployTapeHeap.entryTable s r ∈ regions s r by simp [regions]) hit

theorem leaf (l : Layout) (ok : Separate (regions s r)) {x : Leaf}
    (hit : r.leaves[i]? = some x) :
    same (view (heap l s r) (s.plan.leaves.base+240*i)) (DeployArchiveMemory.fields x) 240 :=
  DeployTapeSlots.unchanged l s.initial ok.1
    (show DeployTapeHeap.leafTable s r ∈ regions s r by simp [regions]) hit

theorem header (l : Layout) (ok : Separate (regions s r)) (hit : r.tapes[i]? = some t) :
    same (view (heap l s r) (s.plan.tapes+232*i)) (DeployTapeHeader.tape (s.nested i) t) 152 := by
  have full := DeployTapeSlots.unchanged l s.initial ok.1
    (show DeployTapeHeap.tapeTable s r ∈ regions s r by simp [regions]) hit
  intro j lt
  exact (full j (by omega)).trans (by simp only [DeployTapeHeap.funded,lt,↓reduceIte])

theorem hashed (v : Valid l) (ok : Separate (regions s r)) (hit : r.tapes[i]? = some t)
    (pos : 0 < t.effects.length) :
    DeployTapeHeader.digest (heap l s r) (s.plan.tapes+232*i) = DeployArchiveRecord.hashTape t :=
  digest v ok s.initial (header l ok hit) (DeployTapeHeap.effects hit) pos

theorem retained (layout : Layout) (ok : Separate (regions s r)) {i : Nat} {t : Tape}
    (hit : r.tapes[i]? = some t) (pos : 0 < t.effects.length) :
    let x := view (heap layout s r) (s.plan.tapes+232*i)
    read64 x 8 = s.nested i ∧ read64 x 16 = t.effects.length ∧
    same (atByte x 24) (DeployTapeHeader.entry t.entry) 88 ∧
    same (atByte x 112) (DeployTapeHeader.source t.source) 40 := by
  obtain ⟨_,_,fit,short⟩ := ok.2 _ (DeployTapeHeap.effects (s := s) hit)
  simp only [DeployTapeLoop.buffer,DeployTapeStorage.array] at fit short
  exact DeployTapeHeader.header (header layout ok hit) (by omega) (by omega)

theorem acceptedRow {layout : Layout} (valid : Valid layout) (ok : Separate (regions s r)) (handles : Handles s r)
    (success : DeployArchiveRead.recover c lim file = some r) (size : lim.effects < 2^64)
    {i : Nat} {l : Leaf} (hit : r.leaves[i]? = some l) :
    DeployTapeNative.atIndex (view (heap layout s r)) (DeployTapeHeader.result (heap layout s r))
      (record s) (DeployTapeHeader.source r.manifest.source) (encode lim.effects) i = maxWord := by
  have v := (DeployArchiveRead.accepted.mp success).verified
  obtain ⟨t,tape,src,entry,lookup,_,_,_,lt,pos,count,limit,hash⟩ :=
    DeployArchiveRecord.selected v hit
  obtain ⟨idx,num,digest⟩ := leafFields (leaf layout ok hit)
  have ep := DeployTapeHeap.entryBound ok lookup
  have tp := DeployTapeHeap.tapeBound ok tape
  have lp := DeployTapeHeap.leafBound ok hit
  have cap : read64 (encode lim.effects) 0 = lim.effects :=
    readWritten _ _ _ _ (fun i _ => by rw [Nat.zero_add]) size
  rw [DeployTapeNative.linear _ _ _ _ _ _
      (by rw [handles.tapes];exact tp) (by rw [handles.leaves];exact lp)
      (by rw [handles.entries,handles.leaves,idx];exact ep),
      handles.tapes,handles.leaves,handles.entries,idx,handles.size,cap,DeployTapeNative.row_iff]
  have positive : 0 < t.effects.length := by
    rw [count]
    exact Nat.pos_of_ne_zero fun eq => pos (UInt32.toNat_inj.mp eq)
  obtain ⟨_,length,e,n⟩ := retained layout ok tape positive
  rw [entry] at e
  rw [src] at n
  obtain ⟨height,networkEq⟩ := network n
  obtain ⟨id,kind,route,ds⟩ := context e (DeployTapeRealize.entry layout ok lookup)
  obtain ⟨tag,hashEq⟩ := DeployTapeHeader.success ((hashed valid ok tape positive).trans hash)
  exact ⟨by rw [idx]; exact lt,height,networkEq,id,kind,route,ds,(length.trans count).trans num.symm,
    by rw [length];exact limit,tag,hashEq.trans digest.symm⟩

def run (layout : Layout) (s : State) (r : Full) (lim : Limits) :=
  DeployTapeNative.run (view (heap layout s r)) (DeployTapeHeader.result (heap layout s r))
    (record s) (DeployTapeHeader.source r.manifest.source) (encode lim.effects)

theorem allRows {layout : Layout} (valid : Valid layout) (ok : Separate (regions s r)) (handles : Handles s r)
    (success : DeployArchiveRead.recover c lim file = some r) (size : lim.effects < 2^64) :
    run layout s r lim = maxWord := by
  have v := DeployArchiveRecord.verify_iff.mp (DeployArchiveRead.accepted.mp success).verified
  have id := DeployTapeHeader.identity (x := DeployTapeHeader.source r.manifest.source) (s := r.manifest.source) (fun _ _ => rfl)
  rw [run,DeployTapeNative.run_iff,handles.height,handles.total,handles.count,id.2,v.lengths]
  exact ⟨rfl,rfl,fun _ lt => acceptedRow valid ok handles success size (List.getElem?_eq_getElem lt)⟩

#print axioms element
#print axioms scan
#print axioms digest
#print axioms entry
#print axioms leaf
#print axioms header
#print axioms hashed
#print axioms retained
#print axioms acceptedRow
#print axioms allRows
end
end Fastpq.Security.DeployTapeRealize
