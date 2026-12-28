import FastpqTransitionRows

/-! Touched-tree roots in `materialize/funded_tree.rs`. The tree stores
the same occupied prefixes as the sorted level ranges. Level zero holds
leaves. Each missing subtree contributes that level's own pad. A branch
caches its digest. Initialization retains only the first old value and
seeds the occupied parents once. Updates replace one leaf and rehash its
32 ancestors from the leaf to the root, in ordinal and then leg order.
TODO: connect the level slices, native binary searches, capacity checks
and allocation failures to this sparse representation. -/
namespace Fastpq.Security.TransitionTree
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open FundedTape (Tape Result prepare)
open FundedLeaf (tag)
open PaymentDigest (payment)
open TransitionWire (Transition)
open TransitionRows (rows position side transition)
set_option maxHeartbeats 1700000
set_option maxRecDepth 12288

def pad (level : Nat) := HashWriter.newFromChunks payment
  [tag "fastpq:v1:smt:pad|",DecoderRefinement.writeLE 8 level]

def node (left right : Hash) := HashWriter.newFromChunks payment
  [tag "fastpq:v1:smt:node|",left.toList,right.toList]

def leaf (k v : Bytes) :=
  let value := HashWriter.newFromChunks payment [tag "fastpq:quantity:v1:smt:value|",v]
  HashWriter.newFromChunks payment [tag "fastpq:v1:smt:leaf|",(FundedLeaf.key k).toList,value.toList]

structure Update where
  path : UInt32
  before : Hash
  after : Hash

def update (x : Transition) (p : UInt32) : Update := ⟨p,leaf x.key x.pre,leaf x.key x.post⟩

def Update.publicData (x : Update) : SmtFixedRows.Update :=
  ⟨FundedLeaf.limbs x.before,FundedLeaf.limbs x.after,x.path⟩

abbrev Pair := Update × Update

def pair (t : Tape) (o : Result) (i : Nat) : Option Pair := do
  let u ← o.rows[i]?
  let a ← (rows t o)[position t i 0]?
  let b ← (rows t o)[position t i 1]?
  return (update a u.first.path,update b u.second.path)

def pairs (t : Tape) (o : Result) := (List.range t.length).mapM (pair t o)

inductive Tree where
  | empty
  | leaf (h : Hash)
  | branch (h : Hash) (left right : Tree)

def child (t : Tree) (bit : Bool) : Tree :=
  match t with
  | .branch _ l r => if bit then r else l
  | _ => .empty

def root (n : Nat) : Tree → Hash
  | .empty => pad n
  | .leaf h | .branch h _ _ => h

def get : Nat → Tree → UInt32 → Option Hash
  | 0, .leaf h, _ => some h
  | 0, _, _ => none
  | n+1, t, p => get n (child t (p.toNat.testBit n)) p

abbrev Join := Nat → Tree → Tree → Tree

def blank (n : Nat) (l r : Tree) := Tree.branch (pad (n+1)) l r
def join (n : Nat) (l r : Tree) := Tree.branch (node (root n l) (root n r)) l r

def put (combine : Join) (p : UInt32) (value : Hash) : Nat → Tree → Tree
  | 0, _ => .leaf value
  | n+1, t =>
    if p.toNat.testBit n then combine n (child t false) (put combine p value n (child t true))
    else combine n (put combine p value n (child t false)) (child t true)

def seed : Nat → Tree → Tree
  | 0, t => t
  | _+1, .empty => .empty
  | n+1, t => join n (seed n (child t false)) (seed n (child t true))

def touch (t : Tree) (x : Update) :=
  if (get 32 t x.path).isSome then t else put blank x.path x.before 32 t

def first (ps : List Pair) :=
  ps.foldl (fun t p => touch (touch t p.1) p.2) Tree.empty

def applyOne (t : Tree) (x : Update) : Option Tree :=
  if get 32 t x.path = some x.before then some (put join x.path x.after 32 t) else none

/-- Record the root only after both chronological updates of an effect. -/
def run : Tree → List Pair → Option (Tree × List Hash)
  | t, [] => some (t,[])
  | t, p::ps => do
    let mid ← applyOne t p.1
    let next ← applyOne mid p.2
    let (last,rest) ← run next ps
    return (last,root 32 next :: rest)

structure Roots where
  oldRoot : Hash
  intermediate : List Hash
  newRoot : Hash
  deriving DecidableEq

def build (ps : List Pair) : Option Roots := do
  guard (!ps.isEmpty)
  let start := seed 32 (first ps)
  let (last,rs) ← run start ps
  return ⟨root 32 start,rs.dropLast,root 32 last⟩

def derive (t : Tape) (o : Result) : Option Roots := (pairs t o).bind build

def checked (t : Tape) (o : Result) (oldRoot newRoot : Hash) : Option Roots := do
  if t.isEmpty then
    guard (o.rows.isEmpty && oldRoot == newRoot)
    return ⟨oldRoot,[],newRoot⟩
  let r ← derive t o
  guard (r.oldRoot == oldRoot && r.newRoot == newRoot)
  return r

theorem run_length {ps : List Pair} {t out : Tree} {rs : List Hash}
    (ok : run t ps = some (out,rs)) : rs.length = ps.length := by
  induction ps generalizing t rs with
  | nil => cases ok; rfl
  | cons p ps ih =>
    rw [run] at ok
    obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨⟨last,rest⟩,next,ok⟩ := Option.bind_eq_some_iff.mp ok
    cases ok
    exact congrArg Nat.succ (ih next)

private theorem traversed {α β : Type} {f : α → Option β} {xs : List α} {ys : List β}
    (ok : xs.mapM f = some ys) : ys.length = xs.length := by
  induction xs generalizing ys with
  | nil => cases ok; rfl
  | cons x xs ih =>
    rw [List.mapM_cons] at ok
    obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨_,h,ok⟩ := Option.bind_eq_some_iff.mp ok
    cases ok
    exact congrArg Nat.succ (ih h)

theorem count {t o r} (ok : derive t o = some r) : r.intermediate.length + 1 = t.length := by
  obtain ⟨ps,found,ok⟩ := Option.bind_eq_some_iff.mp ok
  have size : ps.length = t.length := by
    unfold pairs at found
    have h := traversed found
    simpa using h
  unfold build at ok
  obtain ⟨_,nonempty,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨⟨last,rs⟩,ran,ok⟩ := Option.bind_eq_some_iff.mp ok
  cases ok
  change rs.dropLast.length + 1 = _
  rw [List.length_dropLast,run_length ran]
  cases ps with
  | nil => contradiction
  | cons p ps => simpa using size

open EffectExecution (Entry)

def original (o : Result) (r : EffectExecution.Row) : Update :=
  let key := (o.table.raw r.path.toNat).getD []
  ⟨r.path,leaf key (FundedLeaf.quantity r.before),leaf key (FundedLeaf.quantity r.afterValue)⟩

def entry (o : Result) (u : Entry) : Pair := (original o u.first,original o u.second)

variable {t : Tape} {lim : FundedTape.Limits} {o : Result} {i : Nat}
    {e : FundedTape.Effect} {u : Entry}

theorem exact_pair (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (row : o.rows[i]? = some u) : pair t o i = some (entry o u) := by
  have a : o.table.raw u.first.path.toNat = some (FundedKey.encode e.op.ports.1) :=
    TransitionRows.path pass hit row 0
  have b : o.table.raw u.second.path.toNat = some (FundedKey.encode e.op.ports.2) :=
    TransitionRows.path pass hit row 1
  rw [pair,row,TransitionRows.at_position pass hit row 0,TransitionRows.at_position pass hit row 1]
  simp only [entry,original,a,b,Option.getD_some]
  rfl

theorem public_pair {p : Pair} (pass : prepare t lim = some o) (hit : t[i]? = some e)
    (row : o.rows[i]? = some u) (read : pair t o i = some p) :
    p.1.publicData = EffectExecution.pair (FundedDictionary.commitment o.table) u 0 ∧
    p.2.publicData = EffectExecution.pair (FundedDictionary.commitment o.table) u 1 := by
  rw [exact_pair pass hit row] at read
  cases read
  exact ⟨rfl,rfl⟩

private theorem range_map {α β : Type} (xs : List α) (f : α → β) (read : Nat → Option β)
    (atEach : ∀ i x, xs[i]? = some x → read i = some (f x))
    (n : Nat) (le : n ≤ xs.length) : (List.range n).mapM read = some ((xs.take n).map f) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    have lt : n < xs.length := le
    rw [List.range_succ,List.mapM_append,ih (by omega),List.mapM_cons,
      atEach n _ (List.getElem?_eq_getElem lt),List.take_succ_eq_append_getElem lt,List.map_append]
    rfl

theorem chronology (pass : prepare t lim = some o) : pairs t o = some (o.rows.map (entry o)) := by
  have len := (FundedTape.indexed (FundedTape.prepared pass).2).1
  have each : ∀ i u, o.rows[i]? = some u → pair t o i = some (entry o u) := by
    intro i u h
    have lt := (List.getElem?_eq_some_iff.mp h).choose
    exact exact_pair pass (List.getElem?_eq_getElem (by omega)) h
  rw [pairs,len,range_map o.rows (entry o) (pair t o) each _ (Nat.le_refl _),List.take_length]

def Split (f : Join) := ∀ n l r b, child (f n l r) b = if b then r else l

private theorem split_blank : Split blank := by unfold Split; intros; rfl
private theorem split_join : Split join := by unfold Split; intros; rfl

theorem read_back {f : Join} (shape : Split f) (p : UInt32) (v : Hash)
    (n : Nat) (a : Tree) : get n (put f p v n a) p = some v := by
  unfold Split at shape
  induction n generalizing a with
  | zero => rfl
  | succ n ih =>
    cases bit : p.toNat.testBit n <;> simp [get,put,bit,shape,ih]

private theorem agrees {f : Join} (shape : Split f) (p q : UInt32) (v : Hash)
    (n : Nat) (a : Tree) (ne : ¬ ∀ j < n, p.toNat.testBit j = q.toNat.testBit j) :
    get n (put f p v n a) q = get n a q := by
  unfold Split at shape
  induction n generalizing a with
  | zero => exact False.elim (ne fun j lt => by omega)
  | succ n ih =>
    by_cases last : p.toNat.testBit n = q.toNat.testBit n
    · have rest : ¬ ∀ j < n, p.toNat.testBit j = q.toNat.testBit j := by
        intro h
        apply ne
        intro j lt
        rcases Nat.lt_or_eq_of_le (Nat.le_of_lt_succ lt) with h'|rfl
        · exact h j h'
        · exact last
      cases bit : q.toNat.testBit n <;> simp [get,put,last,bit,shape,fun t => ih t rest]
    · cases x : p.toNat.testBit n <;> cases y : q.toNat.testBit n <;>
        simp [get,put,x,y,shape] at last ⊢

theorem frame {f : Join} (shape : Split f) {p q : UInt32} (ne : p ≠ q) (v : Hash) (a : Tree) :
    get 32 (put f p v 32 a) q = get 32 a q := by
  refine agrees shape p q v _ a fun h => ne (UInt32.toNat_inj.mp (Nat.eq_of_testBit_eq ?_))
  intro j
  by_cases lt : j < 32
  · exact h j lt
  · have bound : 2^32 ≤ 2^j := Nat.pow_le_pow_right (by decide) (by omega)
    rw [Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le p.toNat_lt bound),
      Nat.testBit_lt_two_pow (Nat.lt_of_lt_of_le q.toNat_lt bound)]

theorem vacant (n : Nat) (p : UInt32) : get n .empty p = none := by
  induction n with
  | zero => rfl
  | succ n ih => exact ih

theorem seeded (n : Nat) (a : Tree) (p : UInt32) : get n (seed n a) p = get n a p := by
  induction n generalizing a with
  | zero => rfl
  | succ n ih =>
    cases a with
    | empty => rfl
    | _ => cases bit : p.toNat.testBit n <;> simp [seed,get,bit,join,child,ih]

private theorem chosen {p : Prop} [Decidable p] (h : p) {α : Type} {x y : α} :
    (if p then x else y) = x := by simp [h]

private theorem skipped {p : Prop} [Decidable p] (h : ¬p) {α : Type} {x y : α} :
    (if p then x else y) = y := by simp [h]

theorem touched (a : Tree) (x : Update) (p : UInt32) :
    get 32 (touch a x) p = (get 32 a p).or (if p = x.path then some x.before else none) := by
  by_cases eq : p = x.path
  · subst p
    cases h : get 32 a x.path with
    | some k => simp only [touch,h,Option.isSome_some,ite_true,Option.or]
    | none =>
      simp only [touch,h,Option.isSome_none,Bool.false_eq_true,ite_false,ite_true,Option.or]
      exact read_back split_blank _ _ _ _
  · rw [skipped eq,Option.or_none,touch]
    split
    · rfl
    · exact frame split_blank (Ne.symm eq) _ _

def oldest : List Pair → UInt32 → Option Hash
  | [],_ => none
  | x::xs,p => if p = x.1.path then some x.1.before else
    if p = x.2.path then some x.2.before else oldest xs p

private theorem retained (ps : List Pair) (p : UInt32) (a : Tree) :
    get 32 (ps.foldl (fun t x => touch (touch t x.1) x.2) a) p =
      (get 32 a p).or (oldest ps p) := by
  induction ps generalizing a with
  | nil => simp [oldest]
  | cons x xs ih =>
    rw [List.foldl_cons,ih,touched,touched,oldest]
    by_cases h : p = x.1.path
    · rw [chosen h,chosen h]
      cases get 32 a p <;> rfl
    · rw [skipped h,skipped h]
      by_cases k : p = x.2.path
      · rw [chosen k,chosen k]
        cases get 32 a p <;> rfl
      · rw [skipped k,skipped k]
        cases get 32 a p <;> rfl

theorem first_value (ps : List Pair) (p : UInt32) :
    get 32 (seed 32 (first ps)) p = oldest ps p := by
  rw [seeded,first,retained,vacant]
  rfl

/-- The cached digest of every occupied parent agrees with its two children. -/
def Sound : Nat → Tree → Prop
  | 0, _ => True
  | _+1, .empty => True
  | _+1, .leaf _ => False
  | n+1, .branch h l r => h = node (root n l) (root n r) ∧ Sound n l ∧ Sound n r

theorem seed_sound (n : Nat) (a : Tree) : Sound n (seed n a) := by
  induction n generalizing a with
  | zero => trivial
  | succ n ih =>
    cases a with
    | empty => trivial
    | _ => exact ⟨rfl,ih _,ih _⟩

private theorem child_sound {n : Nat} {a : Tree} (sound : Sound (n+1) a) (b : Bool) :
    Sound n (child a b) := by
  cases a with
  | empty => cases n <;> trivial
  | leaf _ => exact False.elim sound
  | branch h l r =>
    cases b
    · exact sound.2.1
    · exact sound.2.2

theorem updated {n : Nat} {a : Tree} (sound : Sound n a) (p : UInt32) (v : Hash) :
    Sound n (put join p v n a) := by
  induction n generalizing a with
  | zero => trivial
  | succ n ih =>
    rw [put]
    split
    · exact ⟨rfl,child_sound sound false,ih (child_sound sound true)⟩
    · exact ⟨rfl,ih (child_sound sound false),child_sound sound true⟩

/-- Sibling hashes in increasing level order. At level j the address
is (p >> j) xor 1. Missing siblings use the pad of level j. -/
def siblings : Nat → Tree → UInt32 → List Hash
  | 0,_,_ => []
  | n+1,a,p =>
    let bit := p.toNat.testBit n
    siblings n (child a bit) p ++ [root n (child a (!bit))]

def ascend (p : UInt32) : Nat → Hash → List Hash → Hash
  | _,h,[] => h
  | j,h,s::ss => ascend p (j+1) (if p.toNat.testBit j then node s h else node h s) ss

theorem height (n : Nat) (a : Tree) (p : UInt32) : (siblings n a p).length = n := by
  induction n generalizing a with
  | zero => rfl
  | succ n ih => simp [siblings,ih]

private theorem extend (p : UInt32) (s : Hash) (ss : List Hash) (j : Nat) (x : Hash) :
    ascend p j x (ss ++ [s]) =
      if p.toNat.testBit (j + ss.length) then node s (ascend p j x ss)
      else node (ascend p j x ss) s := by
  induction ss generalizing j x with
  | nil => rfl
  | cons y ys ih =>
    rw [List.cons_append,ascend,ih,List.length_cons,ascend,show j+1+ys.length = j+(ys.length+1) by omega]

theorem witness {n : Nat} {a : Tree} {p : UInt32} {old : Hash}
    (sound : Sound n a) (read : get n a p = some old) (value : Hash) :
    ascend p 0 old (siblings n a p) = root n a ∧
    ascend p 0 value (siblings n a p) = root n (put join p value n a) := by
  induction n generalizing a with
  | zero =>
    cases a <;> cases read
    exact ⟨rfl,rfl⟩
  | succ n ih =>
    cases a with
    | empty => rw [vacant] at read; contradiction
    | leaf _ => exact False.elim sound
    | branch h l r =>
      obtain ⟨parent,left,right⟩ := sound
      subst h
      cases bit : p.toNat.testBit n
      · simp only [get,bit,child,Bool.false_eq_true,ite_false] at read
        obtain ⟨prior,next⟩ := ih left read
        simp [siblings,bit,child,extend,height,prior,next,root,put,join]
      · simp only [get,bit,child,ite_true] at read
        obtain ⟨prior,next⟩ := ih right read
        simp [siblings,bit,child,extend,height,prior,next,root,put,join]

theorem write (p q : UInt32) (x : Hash) (a : Tree) :
    get 32 (put join p x 32 a) q = if q = p then some x else get 32 a q := by
  by_cases eq : q = p
  · subst q
    rw [chosen rfl,read_back split_join]
  · rw [skipped eq,frame split_join (Ne.symm eq)]

structure Step (a : Tree) (x : Update) (b : Tree) : Prop where
  read : get 32 a x.path = some x.before
  changed : get 32 b x.path = some x.after
  preserved : ∀ q, q ≠ x.path → get 32 b q = get 32 a q
  depth : (siblings 32 a x.path).length = 32
  oldRoot : ascend x.path 0 x.before (siblings 32 a x.path) = root 32 a
  newRoot : ascend x.path 0 x.after (siblings 32 a x.path) = root 32 b
  sound : Sound 32 b

theorem step {a b : Tree} {x : Update} (sound : Sound 32 a)
    (ok : applyOne a x = some b) : Step a x b := by
  unfold applyOne at ok
  split at ok
  next read =>
    cases ok
    obtain ⟨old,next⟩ := witness sound read x.after
    exact ⟨read,read_back split_join _ _ _ _,fun _ ne => frame split_join (Ne.symm ne) _ _,
      height _ _ _,old,next,updated sound _ _⟩
  next => contradiction

/-- Each observation is the root after the second leg. The state
passed to each leg includes all earlier writes, even at the same path. -/
inductive Chain : Tree → List Pair → Tree → List Hash → Prop
  | done {a : Tree} (sound : Sound 32 a) : Chain a [] a []
  | pair {a b c z : Tree} {p : Pair} {ps : List Pair} {rs : List Hash}
      (firstLeg : Step a p.1 b) (secondLeg : Step b p.2 c) (tail : Chain c ps z rs) :
      Chain a (p :: ps) z (root 32 c :: rs)

theorem chain {a z : Tree} {ps : List Pair} {rs : List Hash} (sound : Sound 32 a)
    (ok : run a ps = some (z,rs)) : Chain a ps z rs := by
  induction ps generalizing a rs with
  | nil => cases ok; exact .done sound
  | cons p ps ih =>
    rw [run] at ok
    obtain ⟨_,one,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨_,two,ok⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨⟨_,rest⟩,tail,ok⟩ := Option.bind_eq_some_iff.mp ok
    cases ok
    have left := step sound one
    have right := step left.sound two
    exact .pair left right (ih right.sound tail)

theorem ending {a z : Tree} {ps : List Pair} {rs : List Hash}
    (seq : Chain a ps z rs) (nz : ps ≠ []) : rs.dropLast ++ [root 32 z] = rs := by
  induction seq with
  | done => contradiction
  | @pair a b c z p ps rs _ _ tail ih =>
    cases ps with
    | nil => cases tail; rfl
    | cons q qs =>
      have nonempty : rs ≠ [] := by cases tail; simp
      rw [List.dropLast_cons_of_ne_nil nonempty,List.cons_append,ih (by simp)]

/-- All returned roots, including the final root, in chronological order.
Each step checks the old leaf and proves both roots from the same siblings. -/
theorem derived {r : Roots} (pass : prepare t lim = some o) (ok : derive t o = some r) :
    let ps := o.rows.map (entry o)
    let start := seed 32 (first ps)
    r.oldRoot = root 32 start ∧ ∃ z, r.newRoot = root 32 z ∧
      Chain start ps z (r.intermediate ++ [r.newRoot]) := by
  rw [derive,chronology pass,Option.bind_some] at ok
  unfold build at ok
  obtain ⟨_,nonempty,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨⟨z,rs⟩,ran,ok⟩ := Option.bind_eq_some_iff.mp ok
  cases ok
  have seq := chain (seed_sound _ _) ran
  have nz : o.rows.map (entry o) ≠ [] := by
    intro h
    rw [h] at nonempty
    contradiction
  exact ⟨rfl,z,rfl,(ending seq nz).symm ▸ seq⟩

private theorem existsGuard (p : Prop) [Decidable p] :
    (∃ x, (guard p : Option Unit) = some x) ↔ p := by
  unfold guard
  split
  next h => exact ⟨fun _ => h,fun _ => ⟨(),rfl⟩⟩
  next h => exact ⟨fun ⟨_,eq⟩ => by contradiction,fun ok => False.elim (h ok)⟩

theorem empty (o : Result) (x y : Hash) (r : Roots) :
    checked [] o x y = some r ↔ o.rows = [] ∧ x = y ∧ r = ⟨x,[],y⟩ := by
  simp [checked,Option.bind_eq_some_iff,existsGuard,and_assoc]
  exact fun _ _ => eq_comm

theorem checked_iff (nz : t ≠ []) (x y : Hash) (r : Roots) :
    checked t o x y = some r ↔ derive t o = some r ∧ r.oldRoot = x ∧ r.newRoot = y := by
  simp [checked,nz,Option.bind_eq_some_iff,existsGuard]

end Fastpq.Security.TransitionTree
