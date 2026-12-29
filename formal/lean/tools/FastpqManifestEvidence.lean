import FastpqManifestCodec
import FastpqPaymentInput

/-! Relate a recovered payment to the one ordinary manifest write in
the captured execution. The full entry inventory and the sparse leaf
list have distinct positions. Both refer to the same signed payload. -/
namespace Fastpq.Security.ManifestEvidence
open NoritoProof (Bytes)
open PaymentInput (Context)
open AuthenticatedExecution (Evidence)
open ManifestCodec (codec inventory complete digest)
open SourceAdmission (Entry Leaf Source)
open PaymentDigest (payment)
set_option maxHeartbeats 1500000
set_option maxRecDepth 16384

def install (c : Context) : Context := {c with codec}

theorem independent (c : Context) (external : SourceManifest.Codec) :
    install {c with codec := external} = install c := rfl

def Stored (source : Source) (es : List Entry) (ls : List Leaf)
    (i : Nat) (l : Leaf) (capture : CapturedWire.Capture) : Prop :=
  ManifestCodec.Valid source es ls ∧
  SourceManifest.Located source es i i l ∧
  (ManifestCodec.chunks es).flatten.length < 2^64 ∧
  ∃ t, ManifestTree.inputs t = ls.map digest ∧
    (ManifestTree.inputs t)[i]? = some (digest l) ∧
    ManifestCodec.tree ls = some (ManifestTree.value t) ∧
    capture.manifestBytes = complete source es.length.toUInt32 (inventory es)
      ls.length.toUInt32 (ManifestTree.value t) ∧
    CapturedWire.family capture.wire.rest.writes = [(CapturedWire.key,capture.manifestBytes)]

theorem stored {s es ls i l} {capture : CapturedWire.Capture}
    (build : SourceManifest.build codec s es ls = some capture.manifestBytes)
    (atLeaf : ls[i]? = some l)
    (write : CapturedWire.family capture.wire.rest.writes = [(CapturedWire.key,capture.manifestBytes)]) :
    Stored s es ls i l capture := by
  obtain ⟨valid,r,root,bytes⟩ := ManifestCodec.exact_frame build
  have count := valid.2.1
  have num := valid.2.2.1
  have ne : ls ≠ [] := by rintro rfl; cases i <;> cases atLeaf
  obtain ⟨t,order,val⟩ := ManifestCodec.nonempty ne (by omega)
  have eq := Option.some.inj (root.symm.trans val)
  subst r
  have off : ls.isEmpty = false := by cases ls with
    | nil => exact (ne rfl).elim
    | cons => rfl
  rw [SourceManifest.root,off] at val
  exact ⟨valid,(SourceManifest.selected build atLeaf).1,ManifestCodec.count_bound _ count,
    t,order,by rw [order,List.getElem?_map,atLeaf];rfl,val,bytes,write⟩

theorem custody {d : Evidence} (installed : d.codec = codec)
    (ok : AuthenticatedExecution.custody d = true) :
    Stored d.block.source d.archive.inventory d.archive.leaves d.index d.origin.leaf d.capture ∧
    d.archive.inventory[d.origin.leaf.entryIndex.toNat]? = some d.origin.tape.entry ∧
    d.origin.tape.entry = d.origin.leaf.entry := by
  obtain ⟨_,idx,eq,_⟩ := AuthenticatedExecution.origin ok
  simp only [AuthenticatedExecution.custody,Bool.and_eq_true,decide_eq_true_eq,and_assoc,
    installed] at ok
  obtain ⟨check,_,build,selected,_⟩ := ok
  have written := ((CapturedWire.check_iff ..).mp check).1.2.2.2.2.2.2
  exact ⟨stored build (CapturedArchive.check_spec _ _ _ _ selected).2.1 written,idx,eq⟩

def Bound (c : Context) (raw : Bytes) (d : Evidence) :=
  Stored c.block.source c.archive.inventory c.archive.leaves c.index c.selection.leaf c.capture ∧
  c.archive.inventory[c.selection.leaf.entryIndex.toNat]? = some c.selection.tape.entry ∧
  c.selection.tape.entry = c.selection.leaf.entry ∧
  d.tx.payload.domain = some c.block.source.network ∧
  ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    c.selection.leaf.entry.hash = HashWriter.new payment (TransactionAuth.external e.payload)

noncomputable section

theorem bound {c raw s d} (input : PaymentInput.admit (install c) raw s = some d) :
    Bound c raw d := by
  obtain ⟨wire,gate⟩ := (PaymentInput.exact_gate ..).mp input
  let z := Payment.specialize raw
    (PaymentOrigin.specialize (BlockReader.specialize c.origin) d)
  have signed : SignedWire.admitted raw z c.request s := gate.2.2.1.1
  have prep := (Bool.and_eq_true ..).mp signed.2
  have checked := (Bool.and_eq_true ..).mp prep.1
  have held := (Bool.and_eq_true ..).mp checked.1
  obtain ⟨_,_,_,_,_,_,_,domain,_⟩ := AuthenticatedExecution.authenticated prep.1
  obtain ⟨e,decode,bytes,_,_,_,_,entry,_⟩ := PaymentInput.authenticated input
  obtain ⟨tx,_,next⟩ := Option.bind_eq_some_iff.mp wire
  obtain ⟨act,_,eq⟩ := Option.bind_eq_some_iff.mp next
  cases eq
  obtain ⟨evidence,atEntry,same⟩ := custody rfl held.1
  have link : c.selection.tape.entry = c.selection.leaf.entry := same
  change HashWriter.new payment (TransactionAuth.external e.payload) = c.selection.tape.entry.hash at entry
  rw [link] at entry
  have src : c.selection.tape.source = c.block.source :=
    (AuthenticatedExecution.origin held.1).2.2.2.1
  refine ⟨evidence,atEntry,link,?_,e,decode,bytes,entry.symm⟩
  rw [← src]
  exact domain

theorem refuse {c raw s} (fail : ∀ d, ¬ Bound c raw d) :
    PaymentInput.admit (install c) raw s = none := by
  cases ok : PaymentInput.admit (install c) raw s with
  | none => rfl
  | some d => exact (fail d (bound ok)).elim

end
end Fastpq.Security.ManifestEvidence
