import FastpqDeployTapeIdentity

/-! The two identity checks compare one tag, the slice address, the
length and four little-endian digest words. A missing identity exposes
only its discriminant. Digest equality here says nothing about uniqueness
of the preimage. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::source: Option<(usize, usize, Hash)>,
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::context_source: Option<(usize, usize, Hash)>,
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::let identity = (bytes.as_ptr() as usize, bytes.len(), Hash::new(bytes));
namespace Fastpq.Security.DeployTapeIdentityWords
open DeployResult (Image)
open DeployContext (read read64 encode readWritten)
open DeployTapeIdentity (Identity conflict)
open SourceAdmission (Hash)
set_option maxHeartbeats 640000
set_option maxRecDepth 12288

def digest (h : Hash) : Image := fun j => h.toList[j]?
def word (h : Hash) (j : Nat) := read64 (digest h) j

theorem unpack (x y : Image) (a b n : Nat) (eq : read x a n = read y b n) :
    ∀ i, i < n → (x (a+i)).getD 0 = (y (b+i)).getD 0 := by
  induction n generalizing a b with
  | zero => intro i lt;omega
  | succ n ih =>
    rw [DeployContext.read,DeployContext.read] at eq
    have left := ((x a).getD 0).toNat_lt
    have right := ((y b).getD 0).toNat_lt
    have low : (x a).getD 0 = (y b).getD 0 := UInt8.toNat_inj.mp (by omega)
    have high : read x (a+1) n = read y (b+1) n := by omega
    intro i lt
    cases i with
    | zero => exact low
    | succ i =>
      rw [show a+(i+1) = a+1+i by omega,show b+(i+1) = b+1+i by omega]
      exact ih _ _ high i (by omega)

theorem words (x y : Hash) :
    (∀ i : Fin 4, word x (8*i.val) = word y (8*i.val)) ↔ x = y := by
  refine ⟨fun h => ?_,by rintro rfl _;rfl⟩
  apply Vector.ext
  intro j hi
  let i : Fin 4 := ⟨j/8,by omega⟩
  have eq := unpack (digest x) (digest y) _ _ 8 (h i) (j%8) (by omega)
  rw [show 8*i.val+j%8 = j by dsimp [i];omega] at eq
  simpa [digest,hi] using eq

def memory (id : Option Identity) : Image := fun j =>
  if j < 8 then encode (if id.isSome then 1 else 0) j else
  match id with
  | none => none
  | some x =>
    if j < 16 then encode x.ptr (j-8)
    else if j < 24 then encode x.size (j-16)
    else digest x.hash (j-24)

def Fits (id : Option Identity) :=
  ∀ x, id = some x → x.ptr < 2^64 ∧ x.size < 2^64

theorem tag (id : Option Identity) :
    read64 (memory id) 0 = if id.isSome then 1 else 0 := by
  apply readWritten _ _ _ _ _ (by split <;> decide)
  intro j hj
  simp only [memory,Nat.zero_add,hj,↓reduceIte]

theorem present (x : Identity) (ptr : x.ptr < 2^64) (size : x.size < 2^64) :
    read64 (memory (some x)) 8 = x.ptr ∧
    read64 (memory (some x)) 16 = x.size ∧
    ∀ i : Fin 4, read64 (memory (some x)) (24+8*i.val) = word x.hash (8*i.val) := by
  refine ⟨readWritten _ _ _ _ ?_ ptr,readWritten _ _ _ _ ?_ size,?_⟩
  · intro j hj
    simp only [memory,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split
  · intro j hj
    simp only [memory,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split
  · intro i
    apply DeployCustody.sameRead
    intro j hj
    rw [Nat.add_assoc]
    simp only [memory,Nat.add_sub_cancel_left]
    repeat' first | rfl | omega | split

def Test (rd : Nat → Nat) (off : Nat) (x : Identity) :=
  rd off ≠ 1 ∨ (rd (off+8) = x.ptr ∧ rd (off+16) = x.size ∧
    ∀ i : Fin 4, rd (off+24+8*i.val) = word x.hash (8*i.val))

theorem agree (rd : Nat → Nat) (off : Nat) (old : Option Identity) (x : Identity)
    (live : Fits old)
    (loaded : ∀ j, j+8 ≤ 56 → rd (off+j) = read64 (memory old) j) :
    Test rd off x ↔ conflict old x = false := by
  have first := loaded 0 (by decide)
  rw [Nat.add_zero,tag] at first
  cases old with
  | none => simp [Test,first,conflict]
  | some a =>
    obtain ⟨p,n⟩ := live a rfl
    obtain ⟨ptr,len,hash⟩ := present a p n
    have dig (i : Fin 4) : rd (off+24+8*i.val) = word a.hash (8*i.val) := by
      rw [Nat.add_assoc,loaded _ (by omega),hash]
    simp only [Test,first,Option.isSome_some,↓reduceIte,ne_eq,not_true_eq_false,
      false_or,loaded 8 (by decide),loaded 16 (by decide),ptr,len,dig,words]
    cases a;cases x
    simp [conflict]

#print axioms unpack
#print axioms words
#print axioms tag
#print axioms present
#print axioms agree
end Fastpq.Security.DeployTapeIdentityWords
