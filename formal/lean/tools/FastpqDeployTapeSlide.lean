import FastpqDeployContext

/-! Relocation of the serializer method word in an arm64 Mach-O image.
The projection handles the positive ADRP displacements and unshifted ADDs
at the registered sites. Memory addresses in the rebase list are unslid.
A site computes a process pointer and the final load uses that pointer.

TODO: derive the fixup list from the entire loader execution and prove that
each dynamic call receives its recorded vtable during serialization. -/

-- Rust: crates/iroha_primitives/src/numeric.rs::impl SerializePayload for Quantity {
-- Rust: crates/iroha_primitives/src/bigint.rs::impl SerializePayload for BigInt {
namespace Fastpq.Security.DeployTapeSlide
set_option maxHeartbeats 300000
set_option maxRecDepth 8192

structure Site where
  pc : Nat
  adrp : Nat
  add : Nat
  reg : Nat
  table : Nat
  packed : Nat
  target : Nat

def pages (s : Site) := (s.adrp/32%2^19)*4 + s.adrp/2^29%4
def low (s : Site) := s.add/1024%4096
def page (pc : Nat) := pc-pc%4096
def word (s : Site) := s.packed / 2^192 % 2^64

def check (s : Site) : Bool :=
  decide (s.adrp / 2^31 = 1 ∧ s.adrp / 2^24 % 32 = 16 ∧ s.reg < 31 ∧
    s.adrp % 32 = s.reg ∧ pages s < 2^20 ∧
    s.add / 2^22 = 0x244 ∧ s.add / 32 % 32 = s.reg ∧ s.add % 32 = s.reg ∧
    page s.pc + 4096 * pages s + low s = s.table ∧ word s = s.target)

def address (s : Site) (slide : Nat) :=
  ((page (s.pc+slide) + 4096*pages s) % 2^64 + low s) % 2^64

theorem decoded {s : Site} (ok : check s = true) :
    page s.pc + 4096 * pages s + low s = s.table ∧ word s = s.target := by
  simp only [check,decide_eq_true_eq] at ok
  exact ok.2.2.2.2.2.2.2.2

theorem shifted {s : Site} {slide : Nat} (ok : check s = true) (aligned : slide%4096 = 0)
    (bound : s.table+slide+32 ≤ 2^64) : address s slide = s.table+slide := by
  have eq := (decoded ok).1
  have pg : page (s.pc+slide) = page s.pc+slide := by unfold page;omega
  rw [address,pg,Nat.mod_eq_of_lt (show page s.pc + slide + 4096 * pages s < 2^64 by omega),
    Nat.mod_eq_of_lt (by omega)]
  omega

abbrev Words := Nat → Option Nat

def update (slide a : Nat) (m : Words) : Words := fun p =>
  if p = a then (m p).map (fun x => (x+slide)%2^64) else m p

def applyFixups (slide : Nat) (m : Words) (slots : List Nat) :=
  slots.foldl (fun before p => update slide p before) m

theorem untouched {p : Nat} {slots : List Nat} (no : p ∉ slots) (slide : Nat) (m : Words) :
    applyFixups slide m slots p = m p := by
  induction slots generalizing m with
  | nil => rfl
  | cons a rest ih =>
    simp only [List.mem_cons,not_or] at no
    change applyFixups slide (update slide a m) rest p = _
    rw [ih no.2]
    simp only [update,no.1,↓reduceIte]

theorem once {p : Nat} {slots : List Nat} (one : slots.count p = 1)
    (slide : Nat) (m : Words) :
    applyFixups slide m slots p = (m p).map (fun x => (x+slide)%2^64) := by
  induction slots generalizing m with
  | nil => cases one
  | cons a rest ih =>
    change applyFixups slide (update slide a m) rest p = _
    by_cases h : p = a
    · subst a
      simp only [List.count_cons_self,Nat.succ.injEq] at one
      have missing : p ∉ rest := List.count_eq_zero.mp (by omega)
      rw [untouched missing]
      simp only [update,↓reduceIte]
    · have tail : rest.count p = 1 := by simpa [List.count_cons,Ne.symm h,h] using one
      rw [ih tail]
      simp only [update,h,↓reduceIte]

def fetch (s : Site) (slide : Nat) (m : Words) (slots : List Nat) :=
  applyFixups slide m slots (address s slide + 24 - slide)

theorem dispatch {s : Site} {slide : Nat} {m : Words} {slots : List Nat}
    (ok : check s = true) (aligned : slide%4096 = 0)
    (pc : s.pc + slide + 8 ≤ 2^64) (table : s.table + slide + 32 ≤ 2^64)
    (target : s.target + slide < 2^64)
    (atRest : m (s.table+24) = some (word s)) (one : slots.count (s.table+24) = 1) :
    s.pc+slide < 2^64 ∧ address s slide + 24 + 8 ≤ 2^64 ∧
      fetch s slide m slots = some (s.target+slide) := by
  have eq := shifted ok aligned table
  refine ⟨by omega,by omega,?_⟩
  rw [fetch,eq,show s.table+slide+24-slide = s.table+24 by omega,once one,atRest,
    (decoded ok).2,Option.map_some,Nat.mod_eq_of_lt target]

/-- Other relocations in the same word image may be interleaved
arbitrarily. Restrict the stream only to prove the one-write property. -/
theorem restrict (slots : List Nat) (keep : Nat → Bool) {x : Nat} (hit : keep x = true) :
    (slots.filter keep).count x = slots.count x := by
  induction slots with
  | nil => rfl
  | cons a rest ih =>
    rw [List.filter_cons]
    split
    · simp only [List.count_cons,ih]
    · rename_i miss
      have neq : a ≠ x := by intro eq;rw [eq] at miss;exact miss hit
      simp [neq,ih]

#print axioms restrict
#print axioms decoded
#print axioms shifted
#print axioms untouched
#print axioms once
#print axioms dispatch
end Fastpq.Security.DeployTapeSlide
