import FastpqDigest

/-! The root-only application Merkle algorithm: `root` in
iroha_crypto/src/merkle/batch.rs, called by `root_from_typed_leaves`.
The 64 slots run from least to most significant. An occupied slot goes on
the left of a carry. The proof relates the bounded implementation to a
tree carrying the original inputs, including every ragged right suffix.

`root` below carries one leaf at a time, as the Rust code does on a processor
without a vector kernel. With a kernel, the Rust code reduces each group of
32 leaves to one node and carries that node into the frontier at level 5. The
leaves of an incomplete last group are carried one at a time. `Batch.root`
describes both paths, and `Batch.same_root` proves that they give `root`.

Two things are taken as given. A kernel returns the same digests as the scalar
hash. Each level is a list here, without its offset in the Rust array. The
cached tree of `MerkleTree` is not described. -/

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

/-! Both paths of iroha_crypto/src/merkle/batch.rs, with the names used there.
`step` and `single` are its two loops over leaves. -/
namespace Batch

/-- Leaves in one group. -/
def SUBTREE := 32

/-- Carry `node` into the frontier from slot `level` upwards. -/
def push (join : α → α → α) (frontier : Slots α) (level : Nat) (node : α) : Option (Slots α) :=
  if h : level < frontier.length then
    match frontier[level] with
    | none => some (frontier.set level (some node))
    | some left => push join (frontier.set level none) (level+1) (join left node)
  else none
termination_by frontier.length - level
decreasing_by rw [List.length_set]; omega

/-- One level up. A last child without a sibling is promoted. -/
def parents (join : α → α → α) : List α → List α
  | [] => []
  | [x] => [x]
  | l :: r :: rest => join l r :: parents join rest

/-- One reduction for each halving of `width`. -/
def levels (join : α → α → α) (width : Nat) (nodes : List α) : List α :=
  if 1 < width then levels join (width/2) (parents join nodes) else nodes
termination_by width

def serial (join : α → α → α) (nodes : List α) := levels join nodes.length.nextPowerOfTwo nodes
def wrap (nodes : List Hash) := nodes.map leaf

/-- One turn of the grouped loop: the frontier and the leaves that wait in `nodes`. -/
def step (state : Slots Hash × List Hash) (h : Hash) : Option (Slots Hash × List Hash) :=
  let nodes := state.2 ++ [h]
  if nodes.length = SUBTREE then
    ((serial pair (wrap nodes))[0]?.bind (push pair state.1 SUBTREE.log2)).map (·,[])
  else some (state.1,nodes)

/-- Leaf by leaf, each one at level 0. -/
def single (frontier : Slots Hash) (hs : List Hash) : Option (Slots Hash) :=
  hs.foldlM (fun s h => push pair s 0 (leaf h)) frontier

/-- `scalar` is true on a processor without a vector kernel. -/
def root (scalar : Bool) (hs : List Hash) : Option Hash :=
  (if scalar then single (List.replicate 64 none) hs
    else (hs.foldlM step (List.replicate 64 none,[])).bind (fun s => single s.1 s.2)).bind
      (fun t => close pair t none)

theorem push_carry (join : α → α → α) (low high : Slots α) (x : α) :
    push join (low ++ high) low.length x = (carry join high x).map (low ++ ·) := by
  induction high generalizing low x with
  | nil => rw [push]; simp [carry]
  | cons o s ih =>
    rw [push]
    cases o with
    | none => simp [carry]
    | some l =>
      have h := ih (low ++ [none]) (join l x)
      simp only [List.append_assoc,List.length_append,List.length_singleton,
        List.singleton_append] at h
      simp [carry,h,Function.comp_def]

theorem push_zero (join : α → α → α) (s : Slots α) (x : α) :
    push join s 0 x = carry join s x := by
  have h := push_carry join [] s x
  simpa using h

theorem single_fill (s : Slots Hash) (hs : List Hash) :
    single s hs = fill pair s (hs.map leaf) := by
  induction hs generalizing s with
  | nil => rfl
  | cons h hs ih =>
    rw [single,List.foldlM_cons,push_zero,List.map_cons,fill]
    exact congrArg _ (funext ih)

theorem fill_append (join : α → α → α) (s : Slots α) (xs ys : List α) :
    fill join s (xs ++ ys) = (fill join s xs).bind (fun t => fill join t ys) := by
  induction xs generalizing s with
  | nil => rfl
  | cons x xs ih =>
    rw [List.cons_append,fill,fill,Option.bind_assoc]
    exact congrArg _ (funext ih)

/-- With an empty lowest slot, whole pairs enter the next slot as their parents. -/
theorem paired (join : α → α → α) (s : Slots α) (n : Nat) (xs : List α) (len : xs.length = 2*n) :
    (parents join xs).length = n ∧
      fill join (none :: s) xs = (fill join s (parents join xs)).map (none :: ·) := by
  induction n generalizing s xs with
  | zero => rw [List.eq_nil_of_length_eq_zero len]; exact ⟨rfl,rfl⟩
  | succ n ih =>
    match xs, len with
    | l :: r :: rest, len =>
      have half : rest.length = 2*n := by simp only [List.length_cons] at len; omega
      refine ⟨by rw [parents,List.length_cons,(ih s rest half).1],?_⟩
      rw [parents,fill,fill]
      change (carry join (some l :: s) r).bind _ = _
      rw [carry]
      cases carry join s (join l r) with
      | none => rfl
      | some t => exact (ih t rest half).2

/-- A perfect group of `2^k` nodes reduces to one node. When the lowest `k` slots
are empty, carrying the nodes one at a time carries that node at level `k`. -/
theorem perfect (join : α → α → α) (k : Nat) (s : Slots α) (xs : List α) (len : xs.length = 2^k) :
    ∃ node, levels join (2^k) xs = [node] ∧
      fill join (List.replicate k none ++ s) xs = push join (List.replicate k none ++ s) k node := by
  suffices h : ∃ node, levels join (2^k) xs = [node] ∧
      fill join (List.replicate k none ++ s) xs =
        (carry join s node).map (List.replicate k none ++ ·) by
    obtain ⟨node,one,same⟩ := h
    have at_level := push_carry join (List.replicate k none) s node
    rw [List.length_replicate] at at_level
    exact ⟨node,one,by rw [same,at_level]⟩
  induction k generalizing xs with
  | zero =>
    obtain ⟨x,rfl⟩ := List.length_eq_one_iff.mp len
    refine ⟨x,by rw [levels]; rfl,?_⟩
    rw [fill]
    simp [fill]
  | succ k ih =>
    rw [Nat.pow_succ,Nat.mul_comm] at len
    obtain ⟨half,pairs⟩ := paired join (List.replicate k none ++ s) (2^k) xs len
    obtain ⟨node,one,same⟩ := ih (parents join xs) half
    refine ⟨node,?_,?_⟩
    · have pos := Nat.two_pow_pos k
      rw [levels,if_pos (by rw [Nat.pow_succ]; omega),Nat.pow_succ,Nat.mul_div_cancel _ (by decide)]
      exact one
    · rw [List.replicate_succ,List.cons_append,pairs,same,Option.map_map]
      rfl

/-- The lowest five slots of the frontier are empty. -/
def Aligned (s : Slots α) := ∃ high, s = List.replicate SUBTREE.log2 none ++ high

theorem aligned_push {join : α → α → α} {s t : Slots α} {x : α} (h : Aligned s)
    (ok : push join s SUBTREE.log2 x = some t) : Aligned t := by
  obtain ⟨high,rfl⟩ := h
  have at_level := push_carry join (List.replicate SUBTREE.log2 none) high x
  rw [List.length_replicate,ok] at at_level
  obtain ⟨u,_,rfl⟩ := Option.map_eq_some_iff.mp at_level.symm
  exact ⟨u,rfl⟩

/-- One full group: the reduced node at level 5 is the same as 32 single leaves. -/
theorem group (s : Slots Hash) (nodes : List Hash) (aligned : Aligned s)
    (full : nodes.length = SUBTREE) :
    ∃ node, serial pair (wrap nodes) = [node] ∧
      fill pair s (nodes.map leaf) = push pair s SUBTREE.log2 node := by
  obtain ⟨high,rfl⟩ := aligned
  have len : (nodes.map leaf).length = 2^5 := by rw [List.length_map,full]; rfl
  obtain ⟨node,one,same⟩ := perfect pair 5 high (nodes.map leaf) len
  have width : (2^5).nextPowerOfTwo = 2^5 := by decide +kernel
  exact ⟨node,by rw [serial,wrap,len,width]; exact one,same⟩

/-- Every state of the loop: a group starts with empty lowest slots and never
holds 32 leaves, and the rest of the leaves gives the frontier of `fill`. -/
theorem stream (hs : List Hash) (s : Slots Hash) (nodes : List Hash) (aligned : Aligned s)
    (partly : nodes.length < SUBTREE) :
    (hs.foldlM step (s,nodes)).bind (fun t => single t.1 t.2) =
        fill pair s ((nodes ++ hs).map leaf) ∧
      ∀ t, hs.foldlM step (s,nodes) = some t → Aligned t.1 ∧ t.2.length < SUBTREE := by
  induction hs generalizing s nodes with
  | nil =>
    refine ⟨by rw [List.append_nil]; exact single_fill s nodes,fun t ok => ?_⟩
    cases ok
    exact ⟨aligned,partly⟩
  | cons h hs ih =>
    rw [List.foldlM_cons,List.append_cons,List.map_append,fill_append]
    by_cases full : (nodes ++ [h]).length = SUBTREE
    · obtain ⟨node,one,same⟩ := group s (nodes ++ [h]) aligned full
      have turn : step (s,nodes) h = (push pair s SUBTREE.log2 node).map (·,[]) := by
        simp only [step,full,one]; rfl
      rw [turn,same]
      cases next : push pair s SUBTREE.log2 node with
      | none => exact ⟨rfl,fun _ no => nomatch no⟩
      | some u => exact ih u [] (aligned_push aligned next) (by decide)
    · have turn : step (s,nodes) h = some (s,nodes ++ [h]) := by simp only [step,full]; rfl
      rw [turn,← fill_append,← List.map_append]
      exact ih s (nodes ++ [h]) aligned (by rw [List.length_append] at full ⊢; simp only [List.length_singleton] at full ⊢; omega)

theorem aligned_empty : Aligned (List.replicate 64 (none : Option α)) :=
  ⟨List.replicate 59 none,rfl⟩

/-- The five lowest slots are empty whenever a group starts. -/
theorem starts (hs : List Hash) {s : Slots Hash} {nodes : List Hash}
    (ok : hs.foldlM step (List.replicate 64 none,[]) = some (s,nodes)) :
    s.take 5 = List.replicate 5 none ∧ nodes.length < SUBTREE := by
  obtain ⟨⟨high,h⟩,partly⟩ := (stream hs _ [] aligned_empty (by decide)).2 _ ok
  exact ⟨by rw [show s = _ from h]; rfl,partly⟩

/-- Both paths of the Rust code give the root of the model above. -/
theorem same_root (scalar : Bool) (hs : List Hash) : root scalar hs = ManifestTree.root hs := by
  unfold root ManifestTree.root
  cases scalar with
  | true => rw [if_pos rfl,single_fill]
  | false =>
    rw [if_neg (by decide),(stream hs _ [] aligned_empty (by decide)).1,List.nil_append]

/-- `ordered` for the present code, with and without a vector kernel. -/
theorem ordered (scalar : Bool) (hs : List Hash) (bound : hs.length < 2^64) (nonempty : hs ≠ []) :
    ∃ tree, inputs tree = hs ∧ root scalar hs = some (value tree) := by
  rw [same_root]
  exact ManifestTree.ordered hs bound nonempty

end Batch

end Fastpq.Security.ManifestTree
