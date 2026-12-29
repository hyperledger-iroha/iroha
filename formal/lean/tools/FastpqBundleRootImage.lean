import FastpqBundleWindows
import FastpqBundleRootCall
import FastpqBundleRootVector

/-! Fetch the successful caller and getter from the verifier image.
The caller supplies a typed result. Its return passes the spill to
the external push stub, modeled by the within-capacity Vec operation. -/

-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
namespace Fastpq.Security.BundleRootImage
open IteratorMapping (Completion Process)
open CaptureLoading (Mapped instruction disk)
open BundleRootCall (caller getter)
open ReturnBytes (Memory)
set_option maxRecDepth 32768
set_option maxHeartbeats 3000000
noncomputable section

inductive Site where
  | call | body
  deriving DecidableEq

def addr : Site → Nat
  | .call => 0x18e584
  | .body => 0x19bf40

def code : Site → List Nat
  | .call => caller
  | .body => getter

def extra (p : Nat) : Option UInt8 :=
  [Site.call,.body].findSome? fun s => do
    guard (addr s ≤ p ∧ p < addr s + 4*(code s).length)
    ((code s).flatMap Link.LoadedImage.little)[p-addr s]?

def overlay (rest : Completion) : Completion :=
  BundleWindows.overlay fun p => (extra p).getD (rest p)

def sparse (p : Nat) := BundleWindows.sparse p <|> extra p

private theorem present {p : Nat} {v : UInt8} (rest : Completion) (hit : sparse p = some v) :
    disk (overlay rest) p = v := by
  unfold sparse at hit
  cases h : BundleWindows.sparse p with
  | some b =>
    rw [h] at hit
    cases hit
    exact BundleWindows.readable _ h
  | none =>
    rw [h] at hit
    change extra p = some v at hit
    simp [BundleWindows.sparse] at h
    simp [disk,overlay,BundleWindows.overlay,hit,h]

def words (m : Process) (slide : UInt64) (s : Site) :=
  ((List.range (code s).length).map fun i =>
    (instruction m (UInt64.ofNat (addr s + 4*i) + slide)).map UInt32.toNat).mapM id

def atFile (s : Site) (i : Nat) :=
  (BundleLoad.word sparse (addr s + 4*i)).map UInt32.toNat

theorem captured (s : Site) :
    1736 ≤ addr s ∧ addr s % 4 = 0 ∧ addr s + 4*(code s).length ≤ 3902940 ∧
    (List.range (code s).length).map (atFile s) = (code s).map some := by
  cases s <;> decide +kernel

variable {rest : Completion} {m : Process} {slide : UInt64}

theorem fetched (map : Mapped slide (overlay rest) m)
    (hs : Link.NativeLoading.placement slide) (s : Site) : words m slide s = some (code s) := by
  have finish (xs : List Nat) : (xs.map some).mapM id = some xs := by
    induction xs with
    | nil => rfl
    | cons h t ih => simp [List.mapM_cons,ih]
  rw [← finish (code s),← (captured s).2.2.2]
  unfold words
  apply congrArg (fun xs : List (Option Nat) => xs.mapM id)
  apply List.map_congr_left
  intro i hi
  have size := List.mem_range.mp hi
  obtain ⟨lo,align,hi,_⟩ := captured s
  rw [CaptureLoading.translated map hs
    (BundleLoad.translate slide hs (addr s + 4*i) (by omega) (by omega) (by omega))]
  have read : atFile s i = some ((code s)[i]) := by
    simpa [size] using congrArg (fun xs => xs[i]?) (captured s).2.2.2
  obtain ⟨w,hit,_⟩ := Option.map_eq_some_iff.mp read
  obtain ⟨a,ha,hit⟩ := Option.bind_eq_some_iff.mp hit
  obtain ⟨c,hc,hit⟩ := Option.bind_eq_some_iff.mp hit
  obtain ⟨d,hd,hit⟩ := Option.bind_eq_some_iff.mp hit
  obtain ⟨e,he,_⟩ := Option.bind_eq_some_iff.mp hit
  simp only [atFile, BundleLoad.word, present rest ha, present rest hc,
    present rest hd, present rest he, ha, hc, hd, he]

def append (m : Process) (slide : UInt64) (sp root : Nat) (before : Memory) := do
  let a ← words m slide .call
  let b ← words m slide .body
  let (header,value) ← BundleRootCall.execute a b (sp+112) root before
  BundleRootStore.push before header value

theorem appended (map : Mapped slide (overlay rest) m)
    (hs : Link.NativeLoading.placement slide) {sp root : Nat}
    (room : sp+65536 ≤ 2^64) (fit : root < 2^256) (before : Memory) :
    append m slide sp root before = BundleRootStore.push before (BundleRootVector.slot sp) root := by
  have done := BundleRootCall.issued (sp+112) root (by omega) fit before
  simp only [append,fetched map hs,code,bind,Option.bind_some,done,BundleRootVector.slot]

end
end Fastpq.Security.BundleRootImage
