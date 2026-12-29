import FastpqBundleRootStore
import FastpqBundleRootBytes

/-! The execution-effect caller requests space for one commitment per
segment. Use two disjoint ranges in the local reservation, beyond the
iterator stack and cursor. After each successful work update, the
initialized prefix contains the corresponding bytes from the input
frames. The current iterator process supplies all other bytes.

TODO: derive the two addresses and allocation outcome from the host.
The chosen offsets witness a legal layout in the memory model. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.BundleRootVector
open IteratorMapping (Process)
open IteratorAdmission (Input Prepared)
open ProcessPlacement (Placed)
open BundleRootStore (Layout Stored initialized push pushed transport)
open ReturnBytes (Memory Has)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open FieldRealization FixedAirInputs
set_option maxHeartbeats 1600000
set_option maxRecDepth 16384
noncomputable section

-- The provider returns with SP restored to sp+112. The call sites
-- address the Vec header at offset 0xd08 from this stack pointer.
def slot (sp : Nat) := sp+112+0xd08
def data (sp : Nat) := sp+16384
def digest (bs : Bytes) := (bs.drop 41).take 32

def owned (sp cap p : Nat) :=
  (slot sp ≤ p ∧ p < slot sp+24) ∨ (data sp ≤ p ∧ p < data sp+32*cap)

def merge (sp cap : Nat) (saved : Memory) (m : Process) : Memory := fun p =>
  if (slot sp ≤ p ∧ p < slot sp+24) ∨ (data sp ≤ p ∧ p < data sp+32*cap)
  then saved p else IteratorProcess.byte m p

variable {sp cap i b : Nat} {u : Input} {t : Prepared} {m : Process}
    {saved : Memory} {frames : List Bytes} {state next : BundleWork.State}

/-- At the maximum count the vector occupies 4096 bytes. -/
theorem layout (place : Placed u t sp) (limit : cap ≤ 128) :
    Layout (slot sp) (data sp) cap := by
  have align := place.image.aligned
  have top := place.image.room
  unfold slot data
  constructor <;> first | omega | unfold ReturnBytes.Apart; omega

/-- The ranges are outside the provider, caller, local stack and cursor,
and every input location accessed by the iterator and verifier. -/
def Separated (u : Input) (t : Prepared) (b sp : Nat) :=
  ∀ p, owned sp t.wire.frames.length p →
    (p < b ∨ b+65536 ≤ p) ∧ (p < u.slide.toNat ∨ u.slide.toNat+13533184 ≤ p) ∧
    IteratorProcess.Outside (IteratorProcess.localArea sp (sp+112)) p ∧
    ¬ ProcessContinuity.Data u t p

theorem separate (place : Placed u t sp) (limit : t.wire.frames.length ≤ 128)
    (provider : b+65536 ≤ sp)
    (caller : ReturnBytes.Apart sp 65536 u.slide.toNat 13533184) : Separated u t b sp := by
  intro p hit
  unfold owned slot data at hit
  unfold ReturnBytes.Apart at caller
  refine ⟨by omega,by omega,?_,?_⟩
  · intro a ha
    unfold IteratorProcess.localArea at ha
    omega
  · intro used
    have := place.separate p used
    omega

structure Prefix (saved : Memory) (sp : Nat) (frames : List Bytes) (i : Nat)
    (state : BundleWork.State) : Prop where
  stored : Stored saved (slot sp) (data sp) frames.length state.roots
  length : state.roots.length = i
  exactBytes : state.roots.flatMap (writeLE 32) = (frames.take i).flatMap digest

def start (m : Process) (sp cap : Nat) :=
  BundleRootStore.initialize (IteratorProcess.byte m) (slot sp) (data sp) cap

theorem start_ok (m : Process) (place : Placed u t sp) (limit : frames.length ≤ 128) :
    Prefix (start m sp frames.length) sp frames 0 BundleWork.initial :=
  ⟨initialized _ (layout place limit),rfl,rfl⟩

theorem outside (off : ¬ owned sp cap i) :
    merge sp cap saved m i = IteratorProcess.byte m i := by
  unfold owned at off
  simp only [merge,off,↓reduceIte]

theorem merged (ok : Prefix saved sp frames i state) (m : Process) :
    Prefix (merge sp frames.length saved m) sp frames i state := by
  refine ⟨transport ok.stored ?_,ok.length,ok.exactBytes⟩
  intro p hit
  simp only [merge,hit,↓reduceIte]

/-- Changes are confined to the length word and one fresh element. -/
def Writes (sp i : Nat) (before after : Memory) :=
  ∀ p, (p < slot sp+16 ∨ slot sp+24 ≤ p) →
    (p < data sp+32*i ∨ data sp+32*(i+1) ≤ p) → after p = before p

theorem appended {v : Verifier.Profile Base Extension} {ctx : Nat → IteratorLoop.Context}
    {l : Codegen.Segment} {bs : Bytes} {receipt : Nat × VerifierSchedule.Receipt}
    (ok : Prefix saved sp frames i state) (m : Process) (found : frames[i]? = some bs)
    (decision : IteratorLoop.decision v ctx l i bs = some receipt)
    (add : BundleWork.append state (IteratorLoop.report v ctx l i bs receipt) = some next) :
    ∃ after, push (merge sp frames.length saved m) (slot sp) receipt.1 = some after ∧
      Writes sp i (merge sp frames.length saved m) after ∧
      Prefix after sp frames (i+1) next := by
  obtain ⟨same,fit,bytes⟩ := BundleRootBytes.accepted decision
  obtain ⟨live,get⟩ := List.getElem?_eq_some_iff.mp found
  have room : state.roots.length < frames.length := ok.length.symm ▸ live
  obtain ⟨after,step,store,off⟩ := pushed (merged ok m).stored room fit
  have roots : next.roots = state.roots ++ [receipt.1] := by
    obtain ⟨_,_,rest⟩ := Option.bind_eq_some_iff.mp add
    obtain ⟨_,_,last⟩ := Option.bind_eq_some_iff.mp rest
    cases last
    exact congrArg (fun x => state.roots ++ [x]) same
  rw [ok.length] at off
  refine ⟨after,step,off,?_,?_,?_⟩
  · rw [roots]; exact store
  · simp only [roots,List.length_append,List.length_singleton,ok.length]
  · rw [roots,List.flatMap_append,List.flatMap_singleton,ok.exactBytes,bytes,
      List.take_succ_eq_append_getElem live,get,List.flatMap_append,List.flatMap_singleton]
    rfl

def Returned (sp : Nat) (frames : List Bytes) (state : BundleWork.State)
    (saved : Memory) (m : Process) :=
  let z := merge sp frames.length saved m
  Stored z (slot sp) (data sp) frames.length state.roots ∧
  state.roots.length = frames.length ∧ Has z (data sp) (frames.flatMap digest) ∧
  ∀ p, ¬ owned sp frames.length p → z p = IteratorProcess.byte m p

theorem finished (ok : Prefix saved sp frames i state) (last : i = frames.length)
    (m : Process) : Returned sp frames state saved m := by
  have out := merged ok m
  have result := out.exactBytes
  rw [last,List.take_length] at result
  refine ⟨out.stored,out.length.trans last,?_,fun _ off => outside off⟩
  rw [← result]
  exact out.stored.prefix

end
end Fastpq.Security.BundleRootVector
