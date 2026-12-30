import FastpqDeployTapeDigitPool
import FastpqDeployTapePrefix

/-! Construct one byte image for the retained record, owned operations,
and native quantities. The only writes inside an effect slot are the
active forty-byte headers. Every native digit read is from that same
address space. No list of active addresses is used by the reader. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectDestination {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl<'a> From<&'a FastpqExecutionEffectV1> for FastpqExecutionEffectRefV1<'a> {
-- Rust: crates/iroha_primitives/src/numeric/prepared_quantity.rs::fn bind_complete(digits: ChargedBuffer<NativeBigDigit>, scale: u32) -> ChargedQuantity {
namespace Fastpq.Security.DeployTapeOverlay
open DeployResult (Image)
open DeployTapeStorage (Region Memory Separate array bare cover same view store)
open DeployTapeSlots (quantity find image)
open DeployTapeMagnitude (active allocations amount body starts)
open DeployTapeConcrete (layout)
open DeployTapeDigitPool (Requests ptr Live)
open DeployTapePrefix (width base)
open DeployTapeLocations (Whole)
open DeployTapePayload (Storage)
open FundedTape (Op Quantity Effect)
set_option maxRecDepth 16384
set_option maxHeartbeats 650000

def initial (rs : List Region) (m : Memory) : Memory :=
  ⟨image layout rs m,fun _ => none⟩

def bytes (rs : List Region) (x : Requests) (m : Memory) : Image :=
  (store (allocations rs (ptr rs x)) (initial rs m)).bytes

/-- Storage requires a total projection. Each active quantity read
below proves success of the partial load before taking this value. -/
def read (b : Image) : Storage :=
  DeployTapeEncode.fromBytes b (fun a => (amount b a).getD ⟨0,0⟩)

def material (rs : List Region) (x : Requests) (m : Memory) :=
  read (bytes rs x m)

def memory (rs : List Region) (x : Requests) (m : Memory) :=
  DeployTapePayload.memory (material rs x m)

variable {rs : List Region} {x : Requests} {a i : Nat} {op : Op} {r : Region}

theorem start (h : i ∈ starts op) : width op ≤ i ∧ i+40 ≤ 440 := by
  cases op <;> simp [width,starts,DeployTapeMagnitude.five] at h ⊢ <;> omega

theorem narrow (op : Op) : width op ≤ 440 := by cases op <;> simp [width]

theorem inside {j : Nat} (bound : j < 5) (qty : base op < 440) :
    base op + 40*j ∈ starts op := by
  cases op <;> simp [base,width,starts,DeployTapeMagnitude.five] at qty ⊢ <;> omega

def Protected (rs : List Region) (a : Nat) :=
  ∀ op i, find a rs = some (op,i) → i < width op

theorem unchanged (ok : Separate rs) (whole : Whole rs) (live : Live rs x)
    (m : Memory) (mem : r ∈ rs) (atAddr : cover r a) (safe : Protected rs a) :
    bytes rs x m a = image layout rs m a := by
  refine (DeployTapeStorage.untouched (allocations rs (ptr rs x)) (initial rs m) a ?_).1
  intro t hit used
  obtain ⟨b,hb,hit⟩ := List.mem_flatMap.mp hit
  have onB := DeployTapeDigitPool.on hb
  change t ∈ [DeployTapeDigitPool.field rs x b,DeployTapeDigitPool.data rs x b] at hit
  simp at hit
  rcases hit with rfl|rfl
  · change b ≤ a ∧ a < b+40 at used
    obtain ⟨op,i,_,pos,walk⟩ := DeployTapeLocations.extend ok.1 whole onB
    have value := walk (a-b) (by omega)
    rw [Nat.add_sub_of_le used.1] at value
    have := safe _ _ value
    have := (start pos).1
    omega
  · exact DeployTapeStorage.exclusive (live.external _ onB r mem) used atAddr

theorem blank (ok : Separate rs) (whole : Whole rs) (live : Live rs x)
    (m : Memory) (mem : r ∈ rs) (no : ∀ j, r.content.operation j = none) (lt : i < r.size) :
    bytes rs x m (r.base+i) = r.content.bytes i := by
  have safe : Protected rs (r.base+i) := by
    intro op j eq
    simp [DeployTapeSlots.located ok.1 mem lt,DeployTapeSlots.part,no] at eq
  exact (unchanged ok whole live m mem (by unfold cover;omega) safe).trans
    ((DeployTapeSlots.ordinary layout m ok.1 mem no lt).trans
      (DeployTapeStorage.stored ok.1 mem m lt).1)

theorem plain {α : Type} {b stride : Nat} {ys : List α} {code : Nat → α → Image}
    (ok : Separate rs) (whole : Whole rs) (live : Live rs x) (m : Memory)
    (mem : array b stride ys code ∈ rs) {y : α} (hit : ys[i]? = some y) :
    same (view (memory rs x m) (b+stride*i)) (code i y) stride := by
  have none : ∀ j, (array b stride ys code).content.operation j = none := by
    intro j
    simp only [array]
    split
    · cases ys[j/stride]? <;> rfl
    · rfl
  intro j lt
  change bytes rs x m (b+stride*i+j) = _
  rw [Nat.add_assoc]
  have h := blank ok whole live m mem none (i := stride*i+j)
    (DeployTapeStorage.within hit j lt)
  obtain ⟨div,rem⟩ := DeployTapeStorage.offsets stride i j lt
  exact h.trans (by simp only [array,div,rem,hit,Option.bind_some])

theorem numeric (ok : Separate rs) (whole : Whole rs) (live : Live rs x) (m : Memory)
    (onA : active rs a = true) (good : EffectQuantity.Valid (quantity layout rs a)) :
    let b := bytes rs x m
    let q := quantity layout rs a
    amount b a = some q ∧ body b a = some (EffectQuantity.body q) :=
  DeployTapeMagnitude.exactBytes (DeployTapeDigitPool.separate ok whole live)
    (initial rs m) onA (DeployTapeBacking.baseFits _ _) good

variable {b j : Nat} {xs : List Effect} {e : Effect}

theorem ordinary (ok : Separate rs) (whole : Whole rs) (live : Live rs x) (m : Memory)
    (mem : DeployTapeLoop.buffer b xs ∈ rs) (hit : xs[j]? = some e)
    (lt : i < 512) (safe : i < width e.op ∨ 440 ≤ i) :
    bytes rs x m (b+512*j+i) = image layout rs m (b+512*j+i) := by
  have bound := DeployTapeStorage.within hit i lt
  apply unchanged ok whole live m mem
  · change b ≤ b+512*j+i ∧ b+512*j+i < b+512*xs.length
    omega
  · intro op d h
    rw [DeployTapeSlots.offset ok.1 mem hit i lt] at h
    split at h
    · rename_i hi
      cases h
      omega
    · contradiction

theorem header (ok : Separate rs) (whole : Whole rs) (live : Live rs x) (m : Memory)
    (mem : DeployTapeLoop.buffer b xs ∈ rs) (hit : xs[j]? = some e) :
    same (DeployTapePayload.source (material rs x m) (b+512*j))
      (DeployTapeEncode.bytes e.op) (width e.op) := by
  intro i hi
  have := narrow e.op
  exact (ordinary ok whole live m mem hit (by omega) (.inl hi)).trans
    ((DeployTapeSlots.active layout m ok.1 mem hit).1 i (by omega))

#print axioms start
#print axioms narrow
#print axioms inside
#print axioms unchanged
#print axioms blank
#print axioms plain
#print axioms numeric
#print axioms ordinary
#print axioms header
end Fastpq.Security.DeployTapeOverlay
