import FastpqDeployTapeLifetimes
import FastpqDeployTapeOverlay

/-! The retained charge arrays share the lifetime history of the record
and digit buffers. An ownership slot for each ledger, with a frame tag
above the archive tags, is enough to derive preservation through all
subsequent header and digit writes. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger: ChargedBuffer<EffectCustody>,
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger.push_reserved(effect.custody);
namespace Fastpq.Security.DeployTapePreserve
open DeployTapeStorage (Region Memory cover apart store Separate)
open DeployTapeLifetimes (Heap Reachable Retained safe apartOf acquired digitFrame)
open DeployTapeDigitPool (Requests ptr)
open DeployTapeLocations (Whole)
open DeployTapeOverlay (bytes initial)
open DeployTapeMagnitude (allocations)
set_option maxHeartbeats 620000
set_option maxRecDepth 8192

def Kept (rs ts : List Region) (h : Heap) : Prop :=
  ∀ i t, ts[i]? = some t → ∃ id, h id = some (.frame (rs.length+i) t.base t.size)

variable {rs ts : List Region} {h : Heap} {x : Requests} {t : Region} {p : Nat}

theorem apartTables (reach : Reachable h) (keep : Kept rs ts h) : ts.Pairwise apart := by
  have ok := safe reach
  apply List.pairwise_iff_getElem.mpr
  intro i j hi hj lt
  obtain ⟨a,left⟩ := keep i ts[i] (List.getElem?_eq_getElem hi)
  obtain ⟨b,right⟩ := keep j ts[j] (List.getElem?_eq_getElem hj)
  exact apartOf ok left right (by intro eq;injection eq with tags _ _;omega)
    (ok.issued _ _ left) (ok.issued _ _ right)

theorem outside (reach : Reachable h) (ret : Retained rs x h)
    (keep : Kept rs ts h) (mem : t ∈ ts) (pos : cover t p) :
    ∀ r ∈ rs, ¬ cover r p := by
  have ok := safe reach
  obtain ⟨i,left⟩ := List.mem_iff_getElem?.mp mem
  obtain ⟨_,source⟩ := keep i t left
  intro r hit
  obtain ⟨j,right⟩ := List.mem_iff_getElem?.mp hit
  obtain ⟨_,dest⟩ := ret.frames j r right
  have lt := (List.getElem?_eq_some_iff.mp right).choose
  have disj : apart t r := apartOf ok source dest (by intro eq;injection eq with tags _ _;omega)
    (ok.issued _ _ source) (ok.issued _ _ dest)
  exact DeployTapeStorage.exclusive disj pos

theorem original (free : ∀ r ∈ rs, ¬cover r p) : DeployTapeSlots.find p rs = none := by
  induction rs with
  | nil => rfl
  | cons r rest ih =>
    rw [List.forall_mem_cons] at free
    simp only [DeployTapeSlots.find,free.1,↓reduceIte,ih free.2]

theorem unoccupied (reach : Reachable h) (ret : Retained rs x h) (whole : Whole rs)
    (keep : Kept rs ts h) (mem : t ∈ ts) (pos : cover t p) :
    ∀ r ∈ allocations rs (ptr rs x), ¬cover r p := by
  have ok := safe reach
  intro r hit used
  obtain ⟨b,hb,hit⟩ := List.mem_flatMap.mp hit
  have onB := DeployTapeDigitPool.on hb
  change r ∈ [DeployTapeDigitPool.field rs x b,DeployTapeDigitPool.data rs x b] at hit
  simp at hit
  rcases hit with rfl|rfl
  · change b ≤ p ∧ p < b+40 at used
    obtain ⟨f,inRow,lo,hi⟩ := DeployTapeLocations.owned
      (DeployTapeLifetimes.separate reach ret) whole onB
    exact outside reach ret keep mem pos f inRow (by unfold cover;omega)
  · obtain ⟨i,left⟩ := List.mem_iff_getElem?.mp mem
    obtain ⟨_,source⟩ := keep i t left
    obtain ⟨_,w,digit,_,paid⟩ := acquired reach ret onB
    obtain ⟨shape,point,size,_⟩ := digitFrame paid
    have disj := apartOf ok source digit (by nofun) (ok.issued _ _ source) shape
    change t.base+t.size ≤ w.ptr ∨ w.ptr+w.bytes ≤ t.base at disj
    rw [point,size] at disj
    exact DeployTapeStorage.exclusive (s := DeployTapeDigitPool.data rs x b) disj pos used

theorem preserved (reach : Reachable h) (ret : Retained rs x h) (whole : Whole rs)
    (keep : Kept rs ts h) (mem : t ∈ ts) (pos : cover t p) (m : Memory) :
    bytes rs x m p = m.bytes p := by
  have free := outside reach ret keep mem pos
  have later := unoccupied reach ret whole keep mem pos
  have step := (DeployTapeStorage.untouched _ (initial rs m) p later).1
  refine step.trans ?_
  simp only [initial,DeployTapeSlots.image,original free]
  exact (DeployTapeStorage.untouched rs m p free).1

theorem slot {α : Type} {a stride j : Nat} {xs : List α} {v : α}
    {code : Nat → α → DeployResult.Image}
    (reach : Reachable h) (ret : Retained rs x h) (whole : Whole rs) (keep : Kept rs ts h)
    (mem : DeployTapeStorage.array a stride xs code ∈ ts)
    (hit : xs[j]? = some v) (m : Memory) (off : Nat) (lt : off < stride) :
    bytes rs x (store ts m) (a+stride*j+off) = code j v off := by
  have inside : cover (DeployTapeStorage.array a stride xs code) (a+stride*j+off) := by
    have small := DeployTapeStorage.within hit off lt
    simp only [cover,DeployTapeStorage.array]
    omega
  exact (preserved reach ret whole keep mem inside (store ts m)).trans
    (DeployTapeStorage.slot (apartTables reach keep) m mem hit off lt)

#print axioms apartTables
#print axioms outside
#print axioms original
#print axioms unoccupied
#print axioms preserved
#print axioms slot
end Fastpq.Security.DeployTapePreserve
