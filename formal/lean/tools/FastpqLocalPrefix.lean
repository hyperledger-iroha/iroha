import FastpqLocalReceipt

/-! The binding's last strong release sees the exact bytes of the
submitted statement's absorbed prefix. Trace them across all header
stores, report writes, local frees and the first counter decrement. -/
namespace Fastpq.Security.LocalPrefix
open LocalRecords (Blocks Fits records)
open LocalFrame (encoded)
open LocalReceipt (Setup frame owner)
open BodyArguments (boundSP entrySP proofSlot)
open HeapBridge (dst)
open HeapPlan (Address)
open DecodedHeap (Request)
open ReturnBytes (Memory Has)
open PaymentDecision (Frame after)
noncomputable section
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

variable {x : Blocks} {n : Nat} {qs : List Request}

theorem unchanged (fit : Fits x n) (sep : ReturnBytes.Apart x.arc 448 x.encoded n)
    (m : Memory) {i} (hi : i < n) :
    LocalRecords.put m x n (x.encoded+i) = m (x.encoded+i) := by
  let j := x.encoded+i-(x.encoded+i)%8
  have high := fit.encoded.1
  have aligned : entrySP%8 = 0 := by decide
  have first : ¬j < entrySP := by unfold j; omega
  have noneAt : LocalRecords.cell x n j = none := by
    simp only [LocalRecords.cell,first,↓reduceIte]
    split
    · cases h : LocalRecords.counts x n (j-x.arc) with
      | none => rfl
      | some v =>
        have small := (LocalRecords.arc_shape x n h).2.1
        unfold ReturnBytes.Apart at sep
        unfold j at *
        omega
    · rfl
  unfold LocalRecords.put
  rw [noneAt]

theorem kept (fit : Fits x n) (safe : HeapGrants.Safe (records x n qs))
    (hdr : LocalRecords.Holds x n m) {i} (hi : i < n) :
    LocalExit.localExit m x (x.encoded+i) = m (x.encoded+i) := by
  let h := HeapWrite.alloc (records x n qs)
  have live := LocalOwner.live fit safe
  have head := (LocalExit.body fit live hdr).1
  have masked := HeapLifetime.mask_series head live.payload
  have first : boundSP+0x3b0 ≤ entrySP := by decide
  have above := Nat.le_trans (Nat.le_trans first fit.encoded.1) (Nat.le_add_right _ i)
  have off : (ReportDrop.consume (LocalOwner.start h x) x.encoded).unowned (x.encoded+i) := by
    intro p r got
    have original : h.live x.encoded = some (.allocation n 1) := by
      let box : Request := ⟨x.arc+16,1,1,⟨x.encoded,n,n⟩⟩
      have mem : box ∈ LocalRecords.locals x n :=
        .tail _ (.tail _ (.tail _ (.tail _ (.tail _ (.head _)))))
      have gotBox := safe.live box (List.mem_append_left _ mem) (by
        change 0 < n*1
        have positive := fit.size.1
        omega)
      rw [show box.bytes = n from Nat.mul_one n] at gotBox
      exact gotBox
    simp only [ReportDrop.consume,LocalOwner.start,SingleHeap.restrictAt] at got
    split at got
    · cases got
    · rename_i ne
      split at got
      · rename_i arc
        subst p
        cases got
        have sep := live.boxSep
        unfold ReturnBytes.Apart at sep
        change _ ∨ x.arc+8 ≤ _
        omega
      · have sep := safe.apart _ _ _ _ original got (Ne.symm ne)
        change ReturnBytes.Apart x.encoded n p r.size at sep
        unfold ReturnBytes.Apart at sep
        omega
  exact (ReportDrop.bound_frame _ _ _ _ above off _ _ masked).1

variable {p : NoritoProof.Bytes} {u : Implementation.Submission} {c : Frame}
  {a : Address} {d : ProofArrays.DeepProof}

theorem bytes (s : Setup p u c x a d) {m t}
    (done : after (PaymentHeap.construct p u (frame p u c x) a) t = some m) :
    Has (LocalExit.localExit m x) x.encoded (encoded p u) := by
  let box : Request := ⟨x.arc+16,1,1,⟨x.encoded,(encoded p u).length,(encoded p u).length⟩⟩
  have mem : box ∈ LocalRecords.locals x (encoded p u).length :=
    .tail _ (.tail _ (.tail _ (.tail _ (.tail _ (.head _)))))
  have sep : ReturnBytes.Apart x.encoded (encoded p u).length (a 8) 240 := by
    have sz : box.bytes = (encoded p u).length := Nat.mul_one _
    have apart := HeapGrants.Safe.cross (xs := LocalRecords.locals x (encoded p u).length)
      (ys := dst a d) s.safe box mem _ (HeapStack.parent_mem a d)
      (sz.symm ▸ s.fits.size.1) (show 0 < 240 by decide)
    rw [sz] at apart
    exact apart
  have hdr := LocalFrame.available p u c s.fits s.safe s.access s.wire done
  intro i b hb
  have hi := (List.getElem?_eq_some_iff.mp hb).choose
  have high := Nat.le_trans s.fits.encoded.1 (Nat.le_add_right _ i)
  have outside : ∀ q ∈ dst a d, ¬PaymentHeap.slotByte q (x.encoded+i) := by
    intro q mq hit
    have loc := HeapStack.location a d q mq _ hit
    have top : proofSlot+1096 ≤ entrySP := by decide
    unfold ReturnBytes.Apart at sep
    omega
  rw [kept s.fits s.safe hdr hi,
    PaymentHeap.copied _ (show PaymentDecision.Valid (HeapReceipt.frame p u (frame p u c x) a
        (LocalReceipt.views p u x a d)) from
      ⟨SingleHeap.clear (LocalExit.derived s.fits (LocalOwner.live s.fits s.safe) hdr)
        s.safe.clear,s.writable,s.access⟩) done _ (.inr high)]
  simp only [HeapReceipt.frame,PaymentHeap.construct,s.wire,PaymentHeap.other _ _ _ _ outside,
    frame,LocalFrame.make,unchanged s.fits (LocalOwner.live s.fits s.safe).boxSep _ hi]
  exact ReportMemory.placed _ _ _ i b hb

theorem same_source (s : Setup p u c x a d) {m t}
    (done : after (PaymentHeap.construct p u (frame p u c x) a) t = some m)
    (other : StatementBinding.Source)
    (got : ReturnBytes.load (LocalExit.localExit m x) x.encoded (encoded p u).length =
      some (StatementBinding.absorbed p other.encoded)) : u.source = other := by
  have eq := Option.some.inj (((ReturnBytes.load_has ..).mpr (bytes s done)).symm.trans got)
  exact (StatementBinding.label_eq (p := p)).mp (congrArg StatementBinding.name eq)

end
end Fastpq.Security.LocalPrefix
