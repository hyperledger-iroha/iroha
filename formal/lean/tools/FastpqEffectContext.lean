import FastpqManifestIdentity
import FastpqFundedBinding

/-! The execution-effect context embeds a source and a bare entry. The
journal hashes its nominal frame. Recover both fields, including the two
nested integer wrappers, before accepting an exact encoding. -/
namespace Fastpq.Security.EffectContext
open SourceAdmission (Source Entry Kind Route)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open StatementBinding (field word wide)
open TransferWire (splitField split_append split_single fixed fixed_eq load)
set_option maxHeartbeats 1200000
set_option maxRecDepth 8192

abbrev Context := Source × Entry

def schema : Bytes := [155,222,229,147,113,242,86,110,103,9,33,6,64,64,212,251]

def body (c : Context) := ManifestCodec.source c.1 ++ field (ManifestCodec.fields c.2)
def frame (c : Context) := StatementBinding.frame schema (body c)

def route (raw : Bytes) : Route :=
  if raw = writeLE 4 0 then none else
  let pair := splitField (splitField (raw.drop 4)).1
  some ((little (splitField pair.1).1).toUInt32, fixed 32 (splitField pair.2).1)

theorem route_eq (r : Route) : route (ManifestCodec.route r) = r := by
  rcases r with _ | ⟨lane,inc⟩
  · simp [route,ManifestCodec.route]
  · have tag : ∀ s : Bytes, writeLE 4 1 ++ s ≠ writeLE 4 0 := by
      intro s h
      cases h
    have drop : ∀ s : Bytes, (writeLE 4 1 ++ s).drop 4 = s := by
      intro s
      change (writeLE 4 1 ++ s).drop (writeLE 4 1).length = s
      rw [List.drop_left]
    simp only [route,ManifestCodec.route,tag,ite_false,drop,word,split_single,
      split_append,fixed_eq,load 4 _ lane.toNat_lt]
    simp [Nat.toUInt32]

def kind (raw : Bytes) : Kind :=
  if raw = writeLE 4 0 then .executionCall else .protocolPurpose

theorem kind_eq (k : Kind) : kind (writeLE 4 (ManifestCodec.kind k)) = k := by
  cases k <;> decide

def unpack (raw : Bytes) : Context :=
  let p := splitField raw
  let src := splitField p.1
  let h := splitField (splitField p.2).1
  let k := splitField h.2
  let r := splitField k.2
  (⟨fixed 32 src.1,(little (splitField src.2).1).toUInt64⟩,
   ⟨fixed 32 h.1,kind k.1,route r.1,(little (splitField (splitField r.2).1).1).toUInt64⟩)

theorem recover (c : Context) : unpack (body c) = c := by
  rcases c with ⟨⟨net,height⟩,⟨entry,k,r,ds⟩⟩
  simp only [unpack,body,ManifestCodec.source,ManifestCodec.fields,word,wide,
    List.append_assoc,split_append,split_single,fixed_eq,kind_eq,route_eq,
    load 8 _ height.toNat_lt,load 8 _ ds.toNat_lt]
  simp [Nat.toUInt64]

def read (raw : Bytes) : Option Context :=
  let c := unpack raw
  if raw = body c then some c else none

theorem read_iff {raw c} : read raw = some c ↔ raw = body c := by
  constructor
  · simp only [read]
    split
    · intro h
      subst_vars
      simpa only [Option.some.inj h] using ‹raw = body (unpack raw)›
    · simp
  · rintro rfl
    simp [read,recover]

theorem injective {c d} (eq : body c = body d) : c = d := by
  simpa only [recover] using congrArg unpack eq

theorem inner {s : Bytes} (size : s.length = 16) (b : Bytes) :
    (StatementBinding.frame s b).drop 40 = b := by
  have len : (StatementBinding.header s b).length = 40 := by
    simp [StatementBinding.header,TransferWire.written,size]
  rw [StatementBinding.frame,← len,List.drop_left]

def readFrame (raw : Bytes) : Option Context :=
  let c := unpack (raw.drop 40)
  if raw = frame c then some c else none

theorem frame_iff {raw c} : readFrame raw = some c ↔ raw = frame c := by
  constructor
  · simp only [readFrame]
    split
    · intro h
      simpa only [Option.some.inj h] using ‹raw = frame (unpack (raw.drop 40))›
    · simp
  · rintro rfl
    simp only [readFrame,frame,inner (s:=schema) (by decide),recover,ite_true]

end Fastpq.Security.EffectContext
