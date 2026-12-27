import FastpqDigest

/-! The root-only application Merkle algorithm in iroha_crypto/src/merkle.rs.
The 64 slots run from least to most significant. An occupied slot goes on
the left of a carry. The proof relates the bounded implementation to a
tree carrying the original inputs, including every ragged right suffix. -/

namespace Fastpq.Security.ManifestTree
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open PaymentDigest (payment)
set_option maxHeartbeats 500000

def tag (s : String) := s.toUTF8.data.toList ++ [0]
def leaf (h : Hash) := HashWriter.newFromChunks payment
  [tag "iroha:merkle:leaf:v1",h.toList]
def pair (l r : Hash) := HashWriter.newFromChunks payment
  [tag "iroha:merkle:internal:v1",l.toList,r.toList]

variable {α : Type}
abbrev Slots (α : Type) := List (Option α)

def carry (join : α → α → α) : Slots α → α → Option (Slots α)
  | [], _ => none
  | none :: tail, x => some (some x :: tail)
  | some y :: tail, x => (carry join tail (join y x)).map (none :: ·)

def fill (join : α → α → α) (s : Slots α) : List α → Option (Slots α)
  | [] => some s
  | x :: xs => (carry join s x).bind (fun t => fill join t xs)

def close (join : α → α → α) : Slots α → Option α → Option α
  | [], r => r
  | none :: tail, r => close join tail r
  | some l :: tail, none => close join tail (some l)
  | some l :: tail, some r => close join tail (some (join l r))

def root (hs : List Hash) : Option Hash :=
  (fill pair (List.replicate 64 none) (hs.map leaf)).bind (fun t => close pair t none)

def used : Slots α → Nat
  | [] => 0
  | none :: t => 2 * used t
  | some _ :: t => 2 * used t + 1

theorem fits (join : α → α → α) (s : Slots α) (x : α)
    (space : used s + 1 < 2 ^ s.length) :
    ∃ t, carry join s x = some t ∧ t.length = s.length ∧ used t = used s + 1 := by
  induction s generalizing x with
  | nil => simp [used] at space
  | cons o s ih =>
    cases o with
    | none => exact ⟨_,rfl,rfl,rfl⟩
    | some l =>
      rw [List.length_cons,Nat.pow_succ,used] at space
      obtain ⟨t,ok,len,inc⟩ := ih (join l x) (by omega)
      exact ⟨none :: t,by rw [carry,ok];rfl,by simp [len],by rw [used,used,inc];omega⟩

theorem capacity (join : α → α → α) (s : Slots α) (xs : List α)
    (space : used s + xs.length < 2 ^ s.length) :
    ∃ t, fill join s xs = some t ∧ used t = used s + xs.length := by
  induction xs generalizing s with
  | nil => exact ⟨s,rfl,rfl⟩
  | cons x xs ih =>
    rw [List.length_cons] at space
    obtain ⟨u,first,len,inc⟩ := fits join s x (by omega)
    obtain ⟨t,rest,final⟩ := ih u (by rw [len,inc];omega)
    exact ⟨t,by rw [fill,first];exact rest,by rw [final,inc,List.length_cons];omega⟩

inductive Tree where
  | tip (h : Hash)
  | fork (l r : Tree)

def inputs : Tree → List Hash
  | .tip h => [h]
  | .fork l r => inputs l ++ inputs r

def value : Tree → Hash
  | .tip h => leaf h
  | .fork l r => pair (value l) (value r)

def unpack (o : Option Tree) := o.toList.flatMap inputs
def contents : Slots Tree → List Hash
  | [] => []
  | o :: s => contents s ++ unpack o

def project (s : Slots Tree) := s.map (Option.map value)

theorem pushed {s t : Slots Tree} {x} (ok : carry Tree.fork s x = some t) :
    contents t = contents s ++ inputs x ∧
      carry pair (project s) (value x) = some (project t) := by
  induction s generalizing t x with
  | nil => cases ok
  | cons o s ih =>
    cases o with
    | none =>
      simp only [carry,Option.some.injEq] at ok
      subst t
      exact ⟨by simp [contents,unpack],rfl⟩
    | some l =>
      rw [carry,Option.map_eq_some_iff] at ok
      obtain ⟨u,lower,rfl⟩ := ok
      obtain ⟨order,h⟩ := ih lower
      refine ⟨by simp [contents,unpack,order,inputs],?_⟩
      change (carry pair (project s) (value (.fork l x))).map (none :: ·) = _
      rw [h];rfl

theorem filled {s t : Slots Tree} {xs} (ok : fill Tree.fork s xs = some t) :
    contents t = contents s ++ xs.flatMap inputs ∧
      fill pair (project s) (xs.map value) = some (project t) := by
  induction xs generalizing s with
  | nil => cases ok; exact ⟨by simp,rfl⟩
  | cons x xs ih =>
    rw [fill,Option.bind_eq_some_iff] at ok
    obtain ⟨u,a,b⟩ := ok
    obtain ⟨order,step⟩ := pushed a
    obtain ⟨rest,done⟩ := ih b
    exact ⟨by rw [rest,order,List.flatMap_cons,List.append_assoc],
      by rw [List.map_cons,fill,step];exact done⟩

theorem closed (s : Slots Tree) (r : Option Tree) :
    unpack (close Tree.fork s r) = contents s ++ unpack r ∧
      close pair (project s) (r.map value) = (close Tree.fork s r).map value := by
  induction s generalizing r with
  | nil => exact ⟨by simp [contents,close],rfl⟩
  | cons o s ih =>
    cases o with
    | none => exact ⟨by rw [close,(ih r).1,contents,show unpack none = [] from rfl,List.append_nil],(ih r).2⟩
    | some l =>
      cases r with
      | none => exact ⟨by rw [close,(ih _).1,contents];simp [unpack],(ih (some l)).2⟩
      | some r =>
        exact ⟨by rw [close,(ih _).1,contents];simp [unpack,inputs],(ih (some (.fork l r))).2⟩

theorem empty_slots (n : Nat) :
    used (List.replicate n (none : Option Tree)) = 0 ∧
    contents (List.replicate n none) = [] := by
  induction n with
  | zero => exact ⟨rfl,rfl⟩
  | succ n ih => simp [List.replicate_succ,used,contents,unpack,ih]

theorem tips (hs : List Hash) : (hs.map Tree.tip).flatMap inputs = hs := by
  induction hs with
  | nil => rfl
  | cons h hs ih => rw [List.map_cons,List.flatMap_cons,ih];rfl

theorem ordered (hs : List Hash) (bound : hs.length < 2^64) (nonempty : hs ≠ []) :
    ∃ tree, inputs tree = hs ∧ root hs = some (value tree) := by
  obtain ⟨t,ok,_⟩ := capacity Tree.fork (List.replicate 64 none) (hs.map Tree.tip)
    (by rw [(empty_slots _).1,List.length_replicate,List.length_map,Nat.zero_add]; exact bound)
  obtain ⟨order,trace⟩ := filled ok
  rw [(empty_slots _).2,tips,List.nil_append] at order
  have initial : project (List.replicate 64 none) = List.replicate 64 none := by
    rw [project,List.map_replicate];rfl
  rw [initial,List.map_map] at trace
  obtain ⟨out,endval⟩ := closed t none
  rw [order,show unpack none = [] from rfl,List.append_nil] at out
  cases h : close Tree.fork t none with
  | none => rw [h] at out; exact (nonempty out.symm).elim
  | some v =>
    rw [h] at out endval
    refine ⟨v,by simpa [unpack] using out,?_⟩
    unfold root
    rw [show fill pair (List.replicate 64 none) (hs.map leaf) = some (project t) from trace]
    exact endval

end Fastpq.Security.ManifestTree
