import FastpqDeployTapeStorage

/-! Inner journal traversal in the linked conversion routine. The
allocation stride is 512. Authority, purpose and ordinal are loaded
from the last 72 bytes. The operation payload remains a typed borrow
at the base of that same element. The scan stops at the first refusal.

TODO: derive the variant-specific borrowed payload, the LazyLock
initialization and the return of the two hash calls from their bodies. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect.rs::pub struct FastpqExecutionEffectV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::impl TryFrom<&FastpqExecutionEffectsV1> for FastpqExecutionEffectCommitmentV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/commitment.rs::pub fn append_measured(
namespace Fastpq.Security.DeployTapeLoop
open DeployTapeStorage (Memory Region same view)
open DeployResult (Image)
open DeployContext (read read64 encode readWritten)
open FundedTape (Effect)
open SourceAdmission (Hash)
open EffectJournal (Journal)
set_option maxHeartbeats 600000
set_option maxRecDepth 8192

def hash (m : Image) (a : Nat) : Hash :=
  Vector.ofFn fun i => (m (a+i.val)).getD 0

theorem loaded {m : Image} {a : Nat} {h : Hash}
    (bytes : ∀ i, i < 32 → m (a+i) = h.toList[i]?) : hash m a = h := by
  apply Vector.ext
  intro i hi
  simp [hash,bytes i hi,hi]

theorem hashes {x y : Image} {n a : Nat} (eq : same x y n) (h : a+32 ≤ n) :
    hash x a = hash y a := by
  apply Vector.ext
  intro i hi
  simp [hash,eq (a+i) (by omega)]

/-- Only the common fields have a byte representation in this model.
The first 440 bytes are consumed at their typed addresses. -/
def body (_ : Nat) (e : Effect) : Image := fun i =>
  if i < 440 then none
  else if i < 472 then e.authority.toList[i-440]?
  else if i < 504 then e.purpose.toList[i-472]?
  else if i < 508 then encode e.ordinal.toNat (i-504)
  else none

def op (e : Effect) := some e.op
def buffer (a : Nat) (xs : List Effect) := DeployTapeStorage.array a 512 xs body op

def borrow (m : Memory) (a : Nat) : Option Effect := do
  let kind ← m.operation a
  let src := view m a
  return ⟨(read src 504 4).toUInt32,hash src 440,hash src 472,kind⟩

theorem common {x : Image} {i : Nat} {e : Effect} (eq : same x (body i e) 512) :
    read x 504 4 = e.ordinal.toNat ∧ hash x 440 = e.authority ∧ hash x 472 = e.purpose := by
  refine ⟨readWritten _ _ _ _ ?_ e.ordinal.toNat_lt,loaded ?_,loaded ?_⟩
  all_goals
    intro j h
    rw [eq _ (by omega)]
    simp only [body,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

theorem element {rs : List Region} {a i : Nat} {xs : List Effect} {e : Effect}
    (ok : rs.Pairwise DeployTapeStorage.apart) (m : Memory)
    (mem : buffer a xs ∈ rs) (hit : xs[i]? = some e) :
    borrow (DeployTapeStorage.store rs m) (a+512*i) = some e := by
  have typed := DeployTapeStorage.payload ok m mem hit (by decide)
  obtain ⟨ord,auth,purpose⟩ := common (DeployTapeStorage.slot ok m mem hit)
  simp only [borrow,typed,op,bind,Option.bind_some,ord,auth,purpose,UInt32.ofNat_toNat]
  rfl

/-- At the end of the last iteration the next-row pointer is not
advanced. The loop compares x21 to the byte size in x23. -/
def back (n pc : Nat) :=
  let endOffset := (n*2^9) % 2^64
  let advanced := (pc+512) % 2^64
  (advanced,decide (advanced ≠ endOffset))

theorem backEdge (n j : Nat) (lt : j < n) (short : 512*n < 2^63) :
    back n (512*j) = (512*(j+1),decide (j+1 < n)) := by
  simp only [back,show (2:Nat)^9 = 512 from rfl,Nat.mul_comm n 512,
    Nat.mod_eq_of_lt (show 512*n < 2^64 by omega),
    Nat.mod_eq_of_lt (show 512*j+512 < 2^64 by omega),
    show 512*j+512 ≠ 512*n ↔ j+1 < n by omega,Nat.mul_succ]

/-- Structural fuel is the number of elements left. The base address
does not change when the offset advances. -/
def scan (m : Memory) (base : Nat) : Nat → Nat → Journal → Option Journal
  | 0,_,j => some j
  | fuel+1,off,j => do
    let e ← borrow m ((base+off)%2^64)
    let next ← EffectJournal.append EffectWire.frame j e
    scan m base fuel (off+512) next

theorem scanned (m : Memory) (a off : Nat) (xs : List Effect) (j : Journal)
    (rows : ∀ i e, xs[i]? = some e → borrow m ((a+(off+512*i))%2^64) = some e) :
    scan m a xs.length off j = EffectJournal.scan EffectWire.frame j xs := by
  induction xs generalizing j off with
  | nil => rfl
  | cons e es ih =>
    have head := rows 0 e rfl
    simp only [Nat.mul_zero,Nat.add_zero] at head
    rw [List.length_cons,scan,head,EffectJournal.scan]
    simp only [bind,Option.bind_some]
    cases applied : EffectJournal.append EffectWire.frame j e with
    | none => rfl
    | some next =>
      apply ih
      intro i v hit
      rw [show off+512+512*i = off+512*(i+1) by omega]
      exact rows (i+1) v hit

theorem iterate {rs : List Region} {a : Nat} {xs : List Effect}
    (ok : DeployTapeStorage.Separate rs) (m : Memory) (mem : buffer a xs ∈ rs) (j : Journal) :
    scan (DeployTapeStorage.store rs m) a xs.length 0 j =
      EffectJournal.scan EffectWire.frame j xs := by
  apply scanned
  intro i e hit
  have fits : a+512*i < 2^64 :=
    (DeployTapeStorage.addressable ok mem hit 0 (by decide)).1
  rw [Nat.zero_add,Nat.mod_eq_of_lt fits]
  exact element ok.1 m mem hit

#print axioms loaded
#print axioms hashes
#print axioms common
#print axioms element
#print axioms backEdge
#print axioms scanned
#print axioms iterate
end Fastpq.Security.DeployTapeLoop
