import FastpqEffectContext
import FastpqEffectWire
import FastpqEffectJournal

/-! The compact FastpqExecutionEffectsV1 tape embeds bare records.
Its execution commitment hashes the separate canonical context and
effect frames. The wire count has eight bytes. The journal has a
32-bit count and additionally checks that ordinals are contiguous. -/
namespace Fastpq.Security.EffectTape
open NoritoProof (Bytes)
open FundedTape (Tape)
open StatementBinding (field)
open TransferWire (splitField split_append split_single)
open DecoderRefinement (little writeLE)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

/-- The identifier for iroha_data_model::fastpq::FastpqExecutionEffectsV1. -/
def schema : Bytes := [82,118,126,85,227,217,84,76,133,118,108,252,48,1,209,157]

def records : Tape → Bytes
  | [] => []
  | e :: es => field (EffectWire.body e) ++ records es

def sequence (es : Tape) := writeLE 8 es.length ++ records es

def readMany : Nat → Bytes → Option Tape
  | 0,bs => if bs.isEmpty then some [] else none
  | n+1,bs => do
    let (head,tail) := splitField bs
    let e ← EffectWire.read head
    let es ← readMany n tail
    return e :: es

theorem many {es : Tape} (ok : ∀ e ∈ es, FundedBinding.valid e = true) :
    readMany es.length (records es) = some es := by
  induction es with
  | nil => rfl
  | cons e es ih =>
    have good := ok e List.mem_cons_self
    have tail := ih (fun x mem => ok x (List.mem_cons_of_mem e mem))
    simp [records,readMany,split_append,EffectWire.recover good,tail]

theorem available (es : Tape) : es.length ≤ (records es).length := by
  induction es with
  | nil => exact Nat.zero_le _
  | cons e es ih =>
    have pos : 0 < (EffectWire.body e).length := by
      simp only [EffectWire.body,field,List.length_append,TransferWire.written]
      omega
    rw [records,List.length_append,field,List.length_append,List.length_cons]
    omega

def readSequence (raw : Bytes) : Option Tape :=
  let n := little (raw.take 8)
  let bs := raw.drop 8
  if n < 2^32 ∧ n ≤ bs.length then readMany n bs else none

theorem sequence_eq {es : Tape} (bound : es.length < 2^32)
    (ok : ∀ e ∈ es, FundedBinding.valid e = true) :
    readSequence (sequence es) = some es := by
  have head : (sequence es).take 8 = writeLE 8 es.length :=
    TransferWire.written 8 es.length ▸
      List.take_left (l₁ := writeLE 8 es.length) (l₂ := records es)
  have tail : (sequence es).drop 8 = records es :=
    TransferWire.written 8 es.length ▸
      List.drop_left (l₁ := writeLE 8 es.length) (l₂ := records es)
  have fit : es.length < 256^8 := by omega
  simp only [readSequence,head,tail,TransferWire.load _ _ fit,bound,available,
    and_self,↓reduceIte,many ok]

structure Data where
  context : EffectContext.Context
  effects : Tape

def Valid (d : Data) : Prop :=
  d.effects.length < 2^32 ∧ ∀ e ∈ d.effects, FundedBinding.valid e = true

instance (d : Data) : Decidable (Valid d) := by unfold Valid; infer_instance

def body (d : Data) := field (EffectContext.body d.context) ++ field (sequence d.effects)
def frame (d : Data) := StatementBinding.frame schema (body d)

def project (raw : Bytes) : Option Data := do
  let pair := splitField raw
  let ctx ← EffectContext.read pair.1
  let es ← readSequence (splitField pair.2).1
  return ⟨ctx,es⟩

theorem project_eq {d : Data} (ok : Valid d) : project (body d) = some d := by
  have ctx : EffectContext.read (EffectContext.body d.context) = some d.context :=
    EffectContext.read_iff.mpr rfl
  simp [project,body,split_append,split_single,ctx,sequence_eq ok.1 ok.2]

def read (raw : Bytes) : Option Data := do
  let d ← project raw
  if Valid d ∧ raw = body d then some d else none

theorem recover {d : Data} (ok : Valid d) : read (body d) = some d := by
  simp [read,project_eq ok,ok]

theorem read_iff {raw : Bytes} {d : Data} :
    read raw = some d ↔ Valid d ∧ raw = body d := by
  constructor
  · intro pass
    obtain ⟨_,_,keep⟩ := Option.bind_eq_some_iff.mp pass
    split at keep
    · cases keep;assumption
    · contradiction
  · rintro ⟨ok,rfl⟩
    exact recover ok

def readFrame (raw : Bytes) : Option Data := do
  let d ← read (raw.drop 40)
  if raw = frame d then some d else none

theorem unframe (d : Data) : (frame d).drop 40 = body d := by
  have width : (StatementBinding.header schema (body d)).length = 40 := by
    simp only [StatementBinding.header,List.length_append,TransferWire.written]
    rfl
  rw [frame,StatementBinding.frame,← width,List.drop_left]

theorem recover_frame {d : Data} (ok : Valid d) : readFrame (frame d) = some d := by
  simp [readFrame,unframe,recover ok]

theorem frame_iff {raw : Bytes} {d : Data} :
    readFrame raw = some d ↔ Valid d ∧ raw = frame d := by
  constructor
  · intro pass
    obtain ⟨_,bodyOk,keep⟩ := Option.bind_eq_some_iff.mp pass
    split at keep
    · cases keep;exact ⟨(read_iff.mp bodyOk).1,by assumption⟩
    · contradiction
  · rintro ⟨ok,rfl⟩
    exact recover_frame ok

theorem body_eq {d f : Data} (left : Valid d) (right : Valid f) :
    body d = body f ↔ d = f := by
  constructor
  · intro eq
    exact Option.some.inj ((recover left).symm.trans ((congrArg read eq).trans (recover right)))
  · rintro rfl
    rfl

theorem frame_eq {d f : Data} (left : Valid d) (right : Valid f) :
    frame d = frame f ↔ d = f := by
  constructor
  · intro eq
    exact (body_eq left right).mp ((unframe d).symm.trans ((congrArg (List.drop 40) eq).trans (unframe f)))
  · rintro rfl
    rfl

def digest (d : Data) :=
  EffectJournal.commit EffectWire.frame (EffectContext.frame d.context) d.effects

theorem digest_iff {d : Data} (ok : Valid d) :
    (digest d).isSome = true ↔ EffectJournal.Contiguous 0 d.effects := by
  simp only [digest,EffectJournal.commit,Option.isSome_map,EffectJournal.build,
    EffectJournal.succeeds,EffectJournal.new,UInt32.toNat_zero,Nat.zero_add,ok.1,and_true]

theorem committed {raw : Bytes} {d : Data} {lim out} (wire : readFrame raw = some d)
    (prepared : FundedTape.prepare d.effects lim = some out) :
    digest d = some (EffectJournal.source EffectWire.frame (EffectContext.frame d.context) d.effects) := by
  obtain ⟨_,_,_,_,_,commit⟩ := EffectJournal.prepared EffectWire.frame
    (EffectContext.frame d.context) prepared ((frame_iff.mp wire).1.1)
  exact commit

end Fastpq.Security.EffectTape
