import FastpqCaptureLoading

/-! Fetch the arm64 bundle caller from the process that holds the
iterator and the verifier entry. The object relocations supply the
caller text. Only bytes outside the captured code remain arbitrary. -/

namespace Fastpq.Security.BundleWindows
open BundleCall (Block window)
open IteratorMapping (Completion Process)
open CaptureLoading (Mapped instruction disk)
set_option maxRecDepth 32768
set_option maxHeartbeats 6000000
noncomputable section

/-- Install the six earlier blocks. The two blocks that end in BL
are already present in `CaptureLoading.disk`. -/
def earlier : List Block := [.axt0,.axt246,.axt367,.effect0,.effect392,.effect590]

def blocks : List Block := earlier ++ [.axt394,.effect618]

def earlierByte (p : Nat) : Option UInt8 :=
  earlier.findSome? fun b => do
    guard ((window b).base ≤ p ∧ p < (window b).base + 4*(window b).raw.length)
    let bs ← BundleCall.load b
    bs[p - (window b).base]?

def overlay (rest : Completion) (p : Nat) : UInt8 :=
  (earlierByte p).getD (rest p)

def sparse (p : Nat) : Option UInt8 :=
  BundleLoad.fileByte p <|> BundleCall.callerFile .transfer p <|>
    BundleCall.callerFile .effect p <|> earlierByte p

theorem readable {p : Nat} {v : UInt8} (rest : Completion) (hit : sparse p = some v) :
    disk (overlay rest) p = v := by
  unfold sparse at hit
  unfold disk overlay
  cases h : BundleLoad.fileByte p <;> simp [h] at hit ⊢
  · cases h' : BundleCall.callerFile .transfer p <;> simp [h'] at hit ⊢
    · cases h'' : BundleCall.callerFile .effect p <;> simp [h''] at hit ⊢
      · rw [hit]; rfl
      · exact hit
    · exact hit
  · exact hit

def words (m : Process) (slide : UInt64) (b : Block) : Option (List Nat) :=
  let w := window b
  let reads := (List.range w.live.length).map fun i =>
    (instruction m (UInt64.ofNat (w.base + 4*i) + slide)).map UInt32.toNat
  reads.mapM id

def lastByteExclusive (b : Block) := (window b).base + 4*(window b).live.length

/-- A caller block cannot be shadowed by a wrapper slot or another
caller block, even if the bytes at an overlap would happen to match. -/
theorem contained (b : Block) :
    1736 ≤ (window b).base ∧ (window b).base % 4 = 0 ∧ lastByteExclusive b ≤ 3902940 ∧
    (window b).raw.length = (window b).live.length ∧ b ∈ blocks ∧
    (blocks.all fun c => decide (b = c ∨ lastByteExclusive b ≤ (window c).base ∨
      lastByteExclusive c ≤ (window b).base)) = true ∧
    (Link.LoadedImage.segments.all fun s => decide (lastByteExclusive b ≤ Link.address s ∨
      Link.address s + Link.LoadedImage.extent s ≤ (window b).base)) = true := by
  cases b <;> decide +kernel

def fromDisk (b : Block) (i : Nat) : Option Nat :=
  (BundleLoad.word sparse ((window b).base + 4*i)).map UInt32.toNat

theorem captured (b : Block) :
    (List.range (window b).live.length).map (fromDisk b) = (window b).live.map some := by
  cases b <;> decide +kernel

theorem captured_at (b : Block) (i : Nat) (hi : i < (window b).live.length) :
    fromDisk b i = some ((window b).live[i]) := by
  have hs := congrArg (fun xs => xs[i]?) (captured b)
  simp [hi] at hs
  exact hs

theorem fetched {rest : Completion} {m : Process} {slide : UInt64}
    (map : Mapped slide (overlay rest) m) (hs : Link.NativeLoading.placement slide)
    (b : Block) : words m slide b = some (window b).live := by
  have finish (xs : List Nat) : (xs.map some).mapM id = some xs := by
    induction xs with
    | nil => rfl
    | cons h t ih => simp [List.mapM_cons,ih]
  rw [← finish (window b).live,← captured b]
  unfold words
  apply congrArg (fun xs : List (Option Nat) => xs.mapM id)
  apply List.map_congr_left
  intro i hi
  have size := List.mem_range.mp hi
  obtain ⟨lo,align,hi,_⟩ := contained b
  unfold lastByteExclusive at hi
  rw [CaptureLoading.translated map hs
    (BundleLoad.translate slide hs ((window b).base + 4*i) (by omega) (by omega) (by omega))]
  obtain ⟨w,hit,_⟩ := Option.map_eq_some_iff.mp (captured_at b i size)
  obtain ⟨a,ha,hit⟩ := Option.bind_eq_some_iff.mp hit
  obtain ⟨c,hc,hit⟩ := Option.bind_eq_some_iff.mp hit
  obtain ⟨d,hd,hit⟩ := Option.bind_eq_some_iff.mp hit
  obtain ⟨e,he,_⟩ := Option.bind_eq_some_iff.mp hit
  simp only [fromDisk, BundleLoad.word, readable rest ha, readable rest hc,
    readable rest hd, readable rest he, ha, hc, hd, he]

end
end Fastpq.Security.BundleWindows
