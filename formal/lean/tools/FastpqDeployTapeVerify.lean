import FastpqDeployTapeNative
import FastpqDeployTapeHeap

/-! From a complete D7 read to the post-manifest loop. The linked
selector receives one address space and the result of a traversal of
that address space. The digest and the effects length are computed
at the same pointer. The loop test checks every statement, including
rows whose execution index differs from their statement index.

TODO: refine the manifest-building call, effect operation borrows, hash
callback and error ABI from their linked implementations. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_core/src/fastpq/lane/source.rs::fn prepare_owned<'a>(
namespace Fastpq.Security.DeployTapeVerify
open DeployResult (Image)
open DeployContext (read read64 encode readWritten)
open DeployTapeStorage (same Separate view)
open DeployTapeHeader (atByte)
open DeployTapeHeap (State regions memory record)
open DeployArchiveRead (Full Tape Media)
open DeployArchiveRecord (Limits)
open SourceAdmission (Leaf Entry)
open DeployPrepare (maxWord)
set_option maxHeartbeats 950000
set_option maxRecDepth 16384
noncomputable section

theorem leafFields {x : Image} {l : Leaf} (ok : same x (DeployArchiveMemory.fields l) 240) :
    read x 228 4 = l.entryIndex.toNat ∧ read x 232 4 = l.count.toNat ∧
    DeployTapeNative.hash x 120 = l.digest := by
  refine ⟨readWritten _ _ _ _ ?_ l.entryIndex.toNat_lt,
    readWritten _ _ _ _ ?_ l.count.toNat_lt,DeployTapeLoop.loaded ?_⟩
  · intro i hi
    rw [ok _ (by omega)]
    have h : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 := by omega
    rcases h with rfl | rfl | rfl | rfl <;> rfl
  · intro i hi
    rw [ok _ (by omega)]
    have h : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 := by omega
    rcases h with rfl | rfl | rfl | rfl <;> rfl
  · intro i hi
    rw [ok _ (by omega)]
    simp only [DeployArchiveMemory.fields,Nat.add_sub_cancel_left,
      show ¬236 ≤ 120+i by omega,show ¬232 ≤ 120+i by omega,show ¬228 ≤ 120+i by omega,
      show ¬224 ≤ 120+i by omega,show ¬192 ≤ 120+i by omega,show ¬160 ≤ 120+i by omega,
      show ¬152 ≤ 120+i by omega,show 120 ≤ 120+i by omega,↓reduceIte]

theorem context {x y : Image} {e : Entry}
    (a : same (atByte x 24) (DeployTapeHeader.entry e) 88)
    (b : same y (DeployTapeHeader.entry e) 88) :
    DeployTapeNative.hash x 64 = DeployTapeNative.hash y 40 ∧
    read x 104 1 = read y 80 1 ∧ DeployTapeNative.route x y ∧ read64 x 96 = read64 y 72 := by
  have eq : same (atByte x 24) y 88 := fun i lt => (a i lt).trans (b i lt).symm
  have loads (off width : Nat) (h : off+width ≤ 88) :
      read x (24+off) width = read y off width := by
    rw [← DeployTapeHeader.shift]
    exact DeployTapeStorage.load eq h
  have hashes (off : Nat) (h : off+32 ≤ 88) :
      DeployTapeNative.hash x (24+off) = DeployTapeNative.hash y off := by
    change DeployTapeLoop.hash x (24+off) = DeployTapeLoop.hash y off
    rw [← DeployTapeHeader.shiftHash]
    exact DeployTapeLoop.hashes eq h
  exact ⟨hashes 40 (by decide),loads 80 1 (by decide),
    ⟨loads 0 4 (by decide),fun _ => ⟨loads 36 4 (by decide),hashes 4 (by decide)⟩⟩,
    loads 72 8 (by decide)⟩

theorem network {x : Image} {s : SourceAdmission.Source}
    (a : same (atByte x 112) (DeployTapeHeader.source s) 40) :
    read64 x 144 = read64 (DeployTapeHeader.source s) 32 ∧
      DeployTapeNative.hash x 112 = DeployTapeNative.hash (DeployTapeHeader.source s) 0 := by
  have height := DeployTapeStorage.load a (off := 32) (w := 8) (by decide)
  have identity := DeployTapeLoop.hashes a (a := 0) (by decide)
  rw [DeployTapeHeader.shift] at height
  rw [DeployTapeHeader.shiftHash] at identity
  exact ⟨height,identity⟩

structure Handles (s : State) (r : Full) : Prop where
  entries : read64 (record s) 8 = s.entries
  size : read64 (record s) 16 = r.entries.length
  height : read64 (record s) 200 = r.manifest.source.height.toNat
  leaves : read64 (record s) 64 = s.plan.leaves.base
  count : read64 (record s) 72 = r.leaves.length
  tapes : read64 (record s) 120 = s.plan.tapes
  total : read64 (record s) 128 = r.tapes.length

variable {s : State} {r : Full} {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
  {lim : Limits} {file : Media}

theorem retained (ok : Separate (regions s r)) {i : Nat} {t : Tape}
    (hit : r.tapes[i]? = some t) (pos : 0 < t.effects.length) :
    let x := view (memory s r) (s.plan.tapes+232*i)
    read64 x 8 = s.nested i ∧ read64 x 16 = t.effects.length ∧
    same (atByte x 24) (DeployTapeHeader.entry t.entry) 88 ∧
    same (atByte x 112) (DeployTapeHeader.source t.source) 40 := by
  obtain ⟨_,_,fit,short⟩ := ok.2 _ (DeployTapeHeap.effects (s := s) hit)
  simp only [DeployTapeLoop.buffer,DeployTapeStorage.array] at fit short
  exact DeployTapeHeader.header (DeployTapeHeap.header ok hit) (by omega) (by omega)

theorem acceptedRow (ok : Separate (regions s r)) (handles : Handles s r)
    (success : DeployArchiveRead.recover c lim file = some r) (size : lim.effects < 2^64)
    {i : Nat} {l : Leaf} (hit : r.leaves[i]? = some l) :
    DeployTapeNative.atIndex (view (memory s r)) (DeployTapeHeader.result (memory s r))
      (record s) (DeployTapeHeader.source r.manifest.source) (encode lim.effects) i = maxWord := by
  have v := (DeployArchiveRead.accepted.mp success).verified
  obtain ⟨t,tape,src,entry,lookup,_,_,_,lt,pos,count,limit,hash⟩ :=
    DeployArchiveRecord.selected v hit
  obtain ⟨idx,num,digest⟩ := leafFields (DeployTapeHeap.leaf ok hit)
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
  obtain ⟨_,length,e,n⟩ := retained ok tape positive
  rw [entry] at e
  rw [src] at n
  obtain ⟨height,networkEq⟩ := network n
  obtain ⟨id,kind,route,ds⟩ := context e (DeployTapeHeap.entry ok lookup)
  obtain ⟨tag,hashEq⟩ := DeployTapeHeader.success ((DeployTapeHeap.digest ok tape).trans hash)
  exact ⟨by rw [idx]; exact lt,height,networkEq,id,kind,route,ds,(length.trans count).trans num.symm,
    by rw [length];exact limit,tag,hashEq.trans digest.symm⟩

def run (s : State) (r : Full) (lim : Limits) :=
  DeployTapeNative.run (view (memory s r)) (DeployTapeHeader.result (memory s r))
    (record s) (DeployTapeHeader.source r.manifest.source) (encode lim.effects)

theorem allRows (ok : Separate (regions s r)) (handles : Handles s r)
    (success : DeployArchiveRead.recover c lim file = some r) (size : lim.effects < 2^64) :
    run s r lim = maxWord := by
  have v := DeployArchiveRecord.verify_iff.mp (DeployArchiveRead.accepted.mp success).verified
  have id := DeployTapeHeader.identity (x := DeployTapeHeader.source r.manifest.source) (s := r.manifest.source) (fun _ _ => rfl)
  rw [run,DeployTapeNative.run_iff,handles.height,handles.total,handles.count,id.2,v.lengths]
  exact ⟨rfl,rfl,fun _ lt => acceptedRow ok handles success size (List.getElem?_eq_getElem lt)⟩

#print axioms leafFields
#print axioms context
#print axioms network
#print axioms retained
#print axioms acceptedRow
#print axioms allRows
end
end Fastpq.Security.DeployTapeVerify
