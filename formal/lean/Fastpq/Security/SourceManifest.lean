import Fastpq.Security.SourceAdmission

/-! Reconstruct the inputs to the complete ordinary manifest in source
order. The digest, application tree and final frame writer are parameters.
A successful scan identifies each selected entry in the original list,
including sparse inventories where some calls produced no effects. -/

-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::fn build_manifest(
-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::fn statement_tree(
-- Rust: crates/iroha_data_model/src/fastpq/source_statement.rs::pub struct FastpqOrdinarySourceStatementManifestV1 {
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn manifest(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn dense_leaf(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source.rs::fn dense_original(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture/commitment_journal/finalized_source/witness.rs::fn verify_source_binding(

namespace Fastpq.Security.SourceManifest
open SourceAdmission (Hash Entry Leaf Source)
open NoritoProof (Bytes)

structure Codec where
  inventory : List Entry → Option Hash
  tree : List Leaf → Option Hash
  emptyRoot : Hash
  encodeComplete : Source → UInt32 → Hash → UInt32 → Hash → Option Bytes

def scan (s : Source) (entries : List Entry) : Nat → Nat → List Leaf → Bool
  | _,_,[] => true
  | i,lo,l::ls =>
    decide (l.source = s) && decide (l.index.toNat = i) &&
    decide (l.entryIndex.toNat < entries.length) && decide (l.count ≠ 0) &&
    decide (entries[l.entryIndex.toNat]? = some l.entry) &&
    decide (lo ≤ l.entryIndex.toNat) && scan s entries (i+1) (l.entryIndex.toNat+1) ls

def Located (s : Source) (entries : List Entry) (i lo : Nat) (l : Leaf) :=
  l.source = s ∧ l.index.toNat = i ∧ l.entryIndex.toNat < entries.length ∧
  l.count ≠ 0 ∧ entries[l.entryIndex.toNat]? = some l.entry ∧ lo ≤ l.entryIndex.toNat

theorem located {s entries i lo ls} (ok : scan s entries i lo ls = true)
    {j : Nat} {l : Leaf} (atIndex : ls[j]? = some l) :
    Located s entries (i+j) (lo+j) l := by
  induction ls generalizing i lo j with
  | nil => simp at atIndex
  | cons a ls ih =>
    simp only [scan,Bool.and_eq_true,decide_eq_true_eq] at ok
    obtain ⟨⟨⟨⟨⟨⟨hs,hp⟩,bound⟩,count⟩,entry⟩,lower⟩,rest⟩ := ok
    cases j with
    | zero =>
      have eq : a = l := Option.some.inj atIndex
      subst l
      exact ⟨hs,hp,bound,count,entry,lower⟩
    | succ j =>
      obtain ⟨s₁,i₁,b₁,c₁,e₁,l₁⟩ := ih rest (j := j) atIndex
      exact ⟨s₁,by omega,b₁,c₁,e₁,by omega⟩

theorem increasing {s entries i lo ls} (ok : scan s entries i lo ls = true) :
    ls.Pairwise (fun a b => a.entryIndex.toNat < b.entryIndex.toNat) := by
  induction ls generalizing i lo with
  | nil => exact .nil
  | cons a ls ih =>
    have rest := (Bool.and_eq_true _ _).mp ok |>.2
    apply List.pairwise_cons.mpr
    refine ⟨?_,ih rest⟩
    intro l mem
    obtain ⟨j,h⟩ := List.mem_iff_getElem?.mp mem
    have bound := (located rest h).2.2.2.2.2
    omega

def root (c : Codec) (ls : List Leaf) :=
  if ls.isEmpty then some c.emptyRoot else c.tree ls

/-- State supplies the entry count as both limits. All conversions
precede use of the truncated values. -/
def build (c : Codec) (s : Source) (es : List Entry) (ls : List Leaf) : Option Bytes := do
  guard (s.height ≠ 0 ∧ es.length < 2^32 ∧ ls.length ≤ es.length)
  guard (scan s es 0 0 ls)
  let inventory ← c.inventory es
  let tree ← root c ls
  c.encodeComplete s es.length.toUInt32 inventory ls.length.toUInt32 tree

def Sealed (c : Codec) (s : Source) (es : List Entry) (ls : List Leaf) (bytes : Bytes) :=
  s.height ≠ 0 ∧ es.length < 2^32 ∧ ls.length ≤ es.length ∧ scan s es 0 0 ls = true ∧
  ∃ inventory tree, c.inventory es = some inventory ∧ root c ls = some tree ∧
    c.encodeComplete s es.length.toUInt32 inventory ls.length.toUInt32 tree = some bytes

theorem build_iff (c s es ls bytes) : build c s es ls = some bytes ↔ Sealed c s es ls bytes := by
  by_cases ok : s.height ≠ 0 ∧ es.length < 2^32 ∧ ls.length ≤ es.length
  · by_cases good : scan s es 0 0 ls = true
    · simp [build,Sealed,guard,ok.1,ok.2.1,ok.2.2,good,Option.bind_eq_some_iff]
    · simp [build,Sealed,guard,ok.1,ok.2.1,ok.2.2,good]
      exact fun h => nomatch h
  · have bad : ¬ Sealed c s es ls bytes := fun h => ok ⟨h.1,h.2.1,h.2.2.1⟩
    rw [iff_false_intro bad,iff_false]
    unfold build
    simp only [guard, if_neg ok]
    exact fun h => nomatch h

theorem selected {c s es ls bytes} (ok : build c s es ls = some bytes)
    {i : Nat} {l : Leaf} (h : ls[i]? = some l) :
    Located s es i i l ∧ (ls.length.toUInt32).toNat = ls.length ∧
    (es.length.toUInt32).toNat = es.length := by
  obtain ⟨_,fit,count,valid,_⟩ := (build_iff ..).mp ok
  have item := located valid h
  simp only [Nat.zero_add] at item
  exact ⟨item,by rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt (by omega)],
    by rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt fit]⟩

end Fastpq.Security.SourceManifest
