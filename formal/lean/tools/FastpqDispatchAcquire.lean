import FastpqDispatchPublication
import FastpqDispatchWarm

/-! Read a published external identity. There is one immutable transaction
per history. The reads-from index is per byte, so neither 16-byte data
load is presumed atomic. The initialization exchange and the zero test
refer to the same control word. The four ordering edges below express
store-before-release, release-to-acquire, acquire-before-load and the
per-location from-read edge. They are required to be acyclic.

TODO: derive the event histories and these ordering constraints for the
linked node on the target processor. This model concerns one publication
and its readers, not all of Arm's memory model or Rust's aliasing rules. -/

-- Rust: crates/iroha_data_model/src/transaction/signed.rs::fn memoized_entrypoint_hash(
-- Rust: crates/iroha_data_model/src/transaction/signed.rs::pub fn install(self) {
namespace Fastpq.Security.DispatchAcquire
open DispatchPublication (Cell Path Payload new sound stable published)
open DispatchCopy (Bytes word)
open DispatchCompare (read Contract)
open AuthenticatedExecution (Evidence)
open SourceAdmission (Hash)
open DispatchNative (Data)
open DispatchOriginLayout (Raw)
open DispatchHandoff (Words)
set_option maxRecDepth 8192
set_option maxHeartbeats 170000

inductive Event where
  | store (i : Fin 32)
  | release
  | acquire
  | load (i : Fin 32)

/-- Source index zero denotes the newest store. A read of any older
version has a from-read edge to the newest store at that byte. -/
inductive Edge (src : Fin 32 → Nat) : Event → Event → Prop
  | release (i) : Edge src (.store i) .release
  | observed : Edge src .release .acquire
  | acquire (i) : Edge src .acquire (.load i)
  | prior (i) (older : 0 < src i) : Edge src (.load i) (.store i)

def Ordered (src : Fin 32 → Nat) :=
  ∃ rank : Event → Nat, ∀ {x y}, Edge src x y → rank x < rank y

theorem order_iff (src : Fin 32 → Nat) : Ordered src ↔ ∀ i, src i = 0 := by
  constructor
  · rintro ⟨rank,before⟩ i
    by_cases diff : src i = 0
    · exact diff
    have a := before (.release i)
    have b := before .observed
    have c := before (.acquire i)
    have d := before (.prior i (by omega))
    omega
  · intro all
    let rank : Event → Nat
      | .store _ => 0
      | .release => 1
      | .acquire => 2
      | .load _ => 3
    refine ⟨rank,?_⟩
    intro x y edge
    cases edge with
    | prior i older => rw [all i] at older; omega
    | _ => simp [rank]

/-- Every loaded byte comes from a version actually stored to this
object. No relation to the expected digest appears in this interface.
A miss places no conditions on any payload byte. -/
structure Sample (s : Cell) (m : Bytes) (tx : Nat) : Prop where
  control : word m (tx+504) = s.control
  bytes : s.control = 0 → ∃ src, Ordered src ∧
    ∀ i : Fin 32, ∃ h, s.history[src i]? = some h ∧ m (tx+472+i.val) = h[i.val]

variable {b : Payload} {tx : Nat} {s u : Cell} {noise : Hash} {m n : Bytes}

private theorem last_read {value : Hash} (sample : Sample s m tx)
    (ready : s.control = 0) (latest : s.history.head? = some value) :
    read m (tx+472) = value := by
  obtain ⟨src,order,bytes⟩ := sample.bytes ready
  apply Vector.ext
  intro i hi
  let j : Fin 32 := ⟨i,hi⟩
  obtain ⟨h,atVersion,data⟩ := bytes j
  rw [(order_iff src).mp order j] at atVersion
  rw [List.head?_eq_getElem?] at latest
  have eq : h = value := Option.some.inj (atVersion.symm.trans latest)
  rw [eq] at data
  simpa only [DispatchCompare.read,Vector.getElem_ofFn,j] using data

theorem load (before : Path b tx (new noise) s) (sample : Sample s m tx)
    (ready : s.control = 0) : read m (tx+472) = ExecutorEntry.entry b :=
  last_read sample ready (published before ready)

theorem observed (before : Path b tx (new noise) s) (sample : Sample s m tx) :
    DispatchMemo.Observed b m tx := by
  apply (DispatchMemo.observed_iff ..).mpr
  intro ready
  rw [sample.control] at ready
  exact load before sample ready

/-- The ordering condition permits a concrete read of every published
state. Use the actual 32 bytes in the newest version and store the zero
control word immediately after them. -/
private theorem witness {v : Hash} (latest : s.history.head? = some v) (ready : s.control = 0)
    (scratch : Bytes) :
    ∃ memory, Sample s memory tx ∧ word memory (tx+504) = 0 := by
  let data := DispatchDigest.result scratch (tx+472) v
  let mem := DispatchCopy.store data (tx+504) 0
  have zero : word mem (tx+504) = 0 := by rw [DispatchCopy.word_store]
  have bytes : read data (tx+472) = v := DispatchDigest.written ..
  refine ⟨mem,⟨zero.trans ready.symm,?_⟩,zero⟩
  intro _
  refine ⟨fun _ => 0,(order_iff _).mpr (fun _ => rfl),?_⟩
  intro i
  refine ⟨v,?_,?_⟩
  · simpa only [List.head?_eq_getElem?] using latest
  · unfold mem
    rw [DispatchCopy.byte_store_other _ _ _ _ (by omega)]
    have eq := congrArg (fun h : Hash => h[i.val]) bytes
    simpa only [DispatchCompare.read,Vector.getElem_ofFn] using eq

theorem available (before : Path b tx (new noise) s) (ready : s.control = 0)
    (scratch : Bytes) :
    ∃ memory, Sample s memory tx ∧ word memory (tx+504) = 0 :=
  witness (published before ready) ready scratch

theorem append (before : Path b tx (new noise) s) (after : Path b tx s u) :
    Path b tx (new noise) u := by
  induction after with
  | start => exact before
  | next _ step ih => exact .next ih step

/-- The second reader can have a different private frame and see an
arbitrarily long continuation of the queue history. Once the first
load has seen completion, the second cannot see a miss. -/
theorem successive (before : Path b tx (new noise) s) (after : Path b tx s u)
    (first : Sample s m tx) (second : Sample u n tx) (hit : word m (tx+504) = 0) :
    DispatchMemo.Observed b m tx ∧ DispatchMemo.Observed b n tx ∧ word n (tx+504) = 0 ∧
    read m (tx+472) = read n (tx+472) := by
  have ready := first.control.symm.trans hit
  have done := stable (sound before) ready after
  subst u
  exact ⟨observed before first,observed before second,second.control.trans ready,
    (load before first ready).trans (load before second ready).symm⟩

/-- Instantiate the same meter and chosen origin. Only the first
zero test is required. Neither hash reply nor its bytes are supplied. -/
theorem trace {d : Evidence} {l : Nat} {r a stack scratch : Words}
    {mem privateStack : Bytes} {spill stale : Nat} {out : Raw} {x : Data}
    (route : DispatchGuards.Trace d l tx r a stack scratch mem privateStack spill stale out x)
    (layout : DispatchWarm.Layout tx (l+176))
    (before : Path d.tx.payloadBytes tx (new noise) s)
    (after : Path d.tx.payloadBytes tx s u)
    (first : Sample s m tx) (second : Sample u n tx) (hit : word m (tx+504) = 0) :
    let sp := l+176
    ∃ original y fallback path left right,
      DispatchGuards.call (l+608) r a stack (word mem) = some original ∧
      original.reg 1 = tx ∧
      DispatchDecision.Saved sp (DispatchNative.put original 30 (DispatchCapture.originCallPC+36)) y ∧
      DispatchWarm.entry m tx sp = some left ∧ DispatchWarm.transaction n tx sp = some right ∧
      (∀ cmp, Contract cmp → DispatchGuards.select sp mem y privateStack
        ⟨fun _ => read left (sp+133),fun _ => read right (sp+296)⟩ cmp = some path) ∧
      DispatchProvenance.Chosen path sp
        (DispatchNative.put original 30 (DispatchCapture.originCallPC+36)) y stale fallback
        (DispatchOriginLayout.read mem (l+608+6452)) out := by
  obtain ⟨h,k,ready,_⟩ := successive before after first second hit
  exact DispatchWarm.trace route layout h k hit ready

#print axioms order_iff
#print axioms load
#print axioms observed
#print axioms available
#print axioms append
#print axioms successive
#print axioms trace
end Fastpq.Security.DispatchAcquire
