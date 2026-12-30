import FastpqDeployTapeCombined

/-! Locate a tape directly in the file. The count and prefixes in the
sixth compact field determine the span, including its absolute position
after the 40-byte frame header. No recovered value is serialized by the
selector. The surrounding recover theorem supplies frame validation. -/

-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read/decode.rs::impl DecodeField<5, Vec<FastpqExecutionEffectsV1>> for SourceDestination {
-- Rust: crates/iroha_core/src/query/native_context_archive/fastpq_source/read.rs::fn verify_record(
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectSlice<'a>(&'a [FastpqExecutionEffectV1]);
namespace Fastpq.Security.DeployTapeWindow
open DeployArchiveWire (Span Record payload parts before arrayBase area prepare)
open DeployArchiveRead (Full Media Tape body bytes)
open DeployArchiveRecord (data)
open NoritoProof (Bytes)
open CompactFields (pack sequence)
set_option maxRecDepth 8192
set_option maxHeartbeats 700000

def locate (raw : Bytes) (i : Nat) : Option Span := do
  let fields ← CompactFields.read 6 (raw.drop 40)
  let ts ← fields[5]?
  let (table,used) ← prepare ts
  if used = ts.length then
    let rel ← table[i]?
    return rel.shift (raw.length - ts.length)
  else none

def tape (raw : Bytes) (i : Nat) := (locate raw i).bind fun s => s.get raw

variable {raw : Bytes} {r : Record} {i : Nat} {b : Bytes}

theorem offset (ok : DeployArchiveWire.unframe raw = some r) :
    raw.length - (sequence r.tapes).length = 40 + arrayBase r 5 r.tapes := by
  have eq := (DeployArchiveWire.frame_iff.mp ok).2
  have cut := DeployArchiveWire.splitPack (xs := parts r) (i := 5) (b := sequence r.tapes) rfl
  have empty : pack ((parts r).drop (5+1)) = [] := rfl
  rw [eq,DeployArchiveWire.frameLength,payload,cut,empty,List.append_nil,
    List.length_append,arrayBase]
  omega

theorem field (ok : DeployArchiveWire.unframe raw = some r) :
    CompactFields.read 6 (raw.drop 40) = some (parts r) := by
  obtain ⟨valid,same⟩ := DeployArchiveWire.exact.mp (DeployArchiveWire.inner ok)
  apply CompactFields.read_iff.mpr
  refine ⟨rfl,?_,same⟩
  have small := valid.1
  intro b mem
  obtain ⟨index,row⟩ := List.mem_iff_getElem?.mp mem
  unfold payload at small
  rw [DeployArchiveWire.splitPack row,List.length_append,List.length_append] at small
  omega

theorem address (ok : DeployArchiveWire.unframe raw = some r) (hit : r.tapes[i]? = some b) :
    locate raw i = some (((area 8 r.tapes i b).shift (arrayBase r 5 r.tapes)).shift 40) := by
  obtain ⟨table,built,_,idx,_⟩ := DeployArchiveWire.tapeSpan (DeployArchiveWire.inner ok) hit
  have column : (parts r)[5]? = some (sequence r.tapes) := rfl
  simp only [locate,field ok,bind,Option.bind_some,column,built,↓reduceIte,idx,offset ok]
  simp [Span.shift,Nat.add_assoc]

theorem slice (ok : DeployArchiveWire.unframe raw = some r) (hit : r.tapes[i]? = some b) :
    tape raw i = some b := by
  obtain ⟨_,_,_,_,_,original⟩ := DeployArchiveWire.tapeSpan (DeployArchiveWire.inner ok) hit
  rw [tape,address ok hit,Option.bind_some,DeployArchiveWire.frameSpan ok]
  exact original

theorem borrowed {P : Type} [DecidableEq P] {c : DeployArchiveRecord.Context P}
    {f : Full} {lim : DeployArchiveRecord.Limits} {file : Media} {t : Tape}
    (ok : DeployArchiveRead.recover c lim file = some f) (hit : f.tapes[i]? = some t) :
    tape file.raw i = some (bytes t) ∧ EffectTape.read (bytes t) = some (data t) := by
  have record : (body f).tapes[i]? = some (bytes t) := by
    simp only [body,List.getElem?_map,hit,Option.map_some]
  have valid := (DeployArchiveRead.decoded.mp (DeployArchiveRead.accepted.mp ok).parse).2.2.2
  exact ⟨slice (DeployArchiveRead.canonical ok) record,
    EffectTape.recover (valid t (List.mem_of_getElem? hit))⟩

#print axioms offset
#print axioms field
#print axioms address
#print axioms slice
#print axioms borrowed
end Fastpq.Security.DeployTapeWindow
