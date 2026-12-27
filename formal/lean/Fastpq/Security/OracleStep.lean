import Fastpq.Security.Compiled

/-! Appendix C.3. Recovery from the calls in a verifier record. A prefix
lists commitments newest first. Its tape labels identify whole raw byte
strings, including bytes unused by the decoder. We follow each digest
back to its typed preimage and stop at the zero anchor. The last tape has
no link. Position labels include the tree, level and node index. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn chain(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(

namespace Fastpq.Security.OracleStep
open Oracle

variable {d : Table} {ctx : Nat}

/-- Every recorded output resolves to the recorded frame when the
output labels are unique within their respective oracles. -/
private theorem locate (unique : (d.map output).Nodup) {z : Cell} (hz : z ∈ d) :
    d.find? (fun c => decide (output c = output z)) = some z := by
  induction d with
  | nil => contradiction
  | cons c d ih =>
    obtain ⟨fresh,nd⟩ := List.nodup_cons.mp unique
    rcases List.mem_cons.mp hz with rfl | mem
    · simp
    · have ne : output c ≠ output z :=
        fun h => fresh (List.mem_map.mpr ⟨z,mem,h.symm⟩)
      rw [List.find?_cons_of_neg (by simp [ne])]
      exact ih nd mem

theorem resolve (unique : (d.map output).Nodup) {a : Address} {y round : Nat}
    (mem : (a,y) ∈ d) (early : earlier round (tag a) = true) (n : Nat) :
    recover d round (n+1) (tag a,y) =
      .node a ((refs a).map (recover d round n)) := by
  have found : d.find? (fun c => decide (output c = (tag a,y))) = some (a,y) :=
    locate unique mem
  rw [recover]
  simp only [early, if_true, found]

structure Link where
  raw : Nat
  root : Nat
  digest : Nat

def headDigest : List Link → Nat
  | [] => 0
  | l::_ => l.digest

def draw (ctx : Nat) (ls : List Link) : Address :=
  .draw ctx (ls.length+1) (headDigest ls)

/-- These cells are produced by the two framing operations per link.
Read number ten is handled separately. -/
def cells (ctx : Nat) : List Link → Table
  | [] => []
  | l::ls =>
    (.chain ctx (ls.length+1) l.raw l.root,l.digest) :: (draw ctx ls,l.raw) :: cells ctx ls

/-- The anchor is a value, never another lookup. A genuine digest with
value zero in the table cannot extend the chain at round one. -/
def decode (ctx : Nat) : Nat → Nat → View → Option (List (Link × View))
  | 0, s, _ => if s = 0 then some [] else none
  | n+1, s, .node (.chain c i t r) [.node (.draw c' j prior) [v], tree] =>
    if c = ctx ∧ c' = ctx ∧ i = n+1 ∧ j = n+1 then
      (decode ctx n prior v).map ((⟨t,r,s⟩,tree) :: ·)
    else none
  | _+1, _, _ => none

/-- The views obtained by descending directly from the recorded roots
with the same depth budget as the prefix parser. -/
def roots (d : Table) (round : Nat) : List Link → Nat → List (Link × View)
  | [], _ => []
  | l::ls, n => (l,recover d round (n-1) (.digest,l.root)) :: roots d round ls (n-2)

theorem extract (unique : (d.map output).Nodup) {ls : List Link}
    (recorded : cells ctx ls ⊆ d) {round fuel : Nat}
    (before : ls.length < round) (room : 2*ls.length ≤ fuel) :
    decode ctx ls.length (headDigest ls)
      (recover d round fuel (.digest,headDigest ls)) = some (roots d round ls fuel) := by
  induction ls generalizing fuel with
  | nil => simp [decode,headDigest,roots]
  | cons l ls ih =>
    rw [List.length_cons] at before room ⊢
    obtain ⟨n,rfl⟩ : ∃ n, fuel = n+2 := ⟨fuel-2,by omega⟩
    rw [cells] at recorded
    have dig := resolve unique (recorded (.head _)) (round := round) rfl (n+1)
    have tape := resolve unique (recorded (.tail _ (.head _))) (round := round)
      (by simpa [draw,tag,earlier] using before) n
    have prev := ih (fun _ h => recorded (.tail _ (.tail _ h))) (fuel := n)
      (by omega) (by omega)
    simp only [tag,refs,draw,List.map_cons,List.map_nil] at dig tape
    rw [headDigest,dig,tape]
    simp [decode,prev,roots]

theorem prefix_recovery (unique : (d.map output).Nodup) {ls : List Link}
    (recorded : cells ctx ls ⊆ d) (size : ls.length ≤ 9) :
    decode ctx ls.length (headDigest ls) (previous d (draw ctx ls)) =
      some (roots d (ls.length+1) ls 44) :=
  extract unique recorded (Nat.lt_succ_self _) (by omega)

/-- Each turn records the expected parent position and whether the
authenticated child is the right child. An unqueried sibling requires
no preimage. A leaf at depth zero also covers the OOD answer frame. -/
abbrev Route := List (Nat × Bool)

inductive Authenticated (d : Table) (ctx pos data : Nat) : Nat → Route → Prop where
  | leaf {y} (cell : (.leaf ctx pos data,y) ∈ d) : Authenticated d ctx pos data y []
  | left {p l r y path} (cell : (.parent ctx p l r,y) ∈ d)
      (below : Authenticated d ctx pos data l path) :
      Authenticated d ctx pos data y ((p,false)::path)
  | right {p l r y path} (cell : (.parent ctx p l r,y) ∈ d)
      (below : Authenticated d ctx pos data r path) :
      Authenticated d ctx pos data y ((p,true)::path)

def readLeaf (ctx pos : Nat) : Route → View → Option Nat
  | [], .node (.leaf c p x) [] => if c = ctx ∧ p = pos then some x else none
  | (q,b)::path, .node (.parent c p _ _) [l,r] =>
    if c = ctx ∧ p = q then readLeaf ctx pos path (if b then r else l) else none
  | _, _ => none

theorem descend (unique : (d.map output).Nodup) {root pos data : Nat} {path : Route}
    (checked : Authenticated d ctx pos data root path) (round : Nat) {fuel : Nat}
    (room : path.length < fuel) :
    readLeaf ctx pos path (recover d round fuel (.digest,root)) = some data := by
  induction checked generalizing fuel with
  | leaf cell =>
    obtain ⟨n,rfl⟩ : ∃ n, fuel = n+1 := ⟨fuel-1,by omega⟩
    have h := resolve unique cell (round := round) rfl n
    simp only [tag,refs,List.map_nil] at h
    rw [h]
    simp [readLeaf]
  | left cell _ ih | right cell _ ih =>
    obtain ⟨n,rfl⟩ : ∃ n, fuel = n+1 := ⟨fuel-1,by omega⟩
    have h := resolve unique cell (round := round) rfl n
    simp only [tag,refs,List.map_cons,List.map_nil] at h
    rw [h]
    simp only [readLeaf,and_self,if_true,Bool.false_eq_true,if_false]
    exact ih (by simpa using room)

private theorem available (unique : (d.map output).Nodup) {ls : List Link} {l : Link}
    (mem : l ∈ ls) {pos data : Nat} {path : Route}
    (checked : Authenticated d ctx pos data l.root path) (round : Nat) {fuel : Nat}
    (room : 2*ls.length + path.length ≤ fuel) :
    ∃ v, (l,v) ∈ roots d round ls fuel ∧ readLeaf ctx pos path v = some data := by
  induction ls generalizing fuel with
  | nil => contradiction
  | cons x xs ih =>
    rw [List.length_cons] at room
    rw [roots]
    rcases List.mem_cons.mp mem with rfl | m
    · exact ⟨_, .head _, descend unique checked round (by omega)⟩
    · obtain ⟨v,h,e⟩ := ih m (fuel := fuel-2) (by omega)
      exact ⟨v,.tail _ h,e⟩

/-- In every q77 prefix, zero completion of missing values preserves
every authenticated opening, even on a deepest path of the oldest tree. -/
theorem opened (unique : (d.map output).Nodup) {ls : List Link}
    (recorded : cells ctx ls ⊆ d) (size : ls.length ≤ 9) {l : Link} (mem : l ∈ ls)
    {pos data : Nat} {path : Route} (checked : Authenticated d ctx pos data l.root path)
    (height : path.length ≤ 23) :
    ∃ views v, decode ctx ls.length (headDigest ls) (previous d (draw ctx ls)) = some views ∧
      (l,v) ∈ views ∧ (readLeaf ctx pos path v).getD 0 = data := by
  obtain ⟨v,m,ok⟩ := available unique mem checked (ls.length+1) (fuel := 44) (by omega)
  exact ⟨_,v,prefix_recovery unique recorded size,m,by rw [ok]; rfl⟩

variable {o : Alphabet} {a : Address}

/-- Assign the next rate by the number of commitments already made.
Off-schedule inputs do not occur on the verifier path. -/
def schedule (n : Nat) (f : Frontier o a) : Frontier o a :=
  match eq : Game.costs.drop n with
  | [] => f
  | e :: rest => { f with e, rest, budget := List.drop_subset n Game.costs (eq.symm ▸ List.mem_cons_self) }

theorem rates (n : Nat) (f : Frontier o a) (small : n ≤ 9) :
    (schedule n f).e :: (schedule n f).rest = Game.costs.drop n := by
  unfold schedule
  split
  next h =>
    have size := congrArg List.length h
    rw [List.length_drop, show Game.costs.length = 10 by rfl,List.length_nil] at size
    omega
  next h => exact h.symm

/-- The semantic interpreter chooses the continuation predicate and raw
decoding, using just the parsed prefix. It receives no table access. -/
abbrev Interpreter (o : Alphabet) :=
  (a : Address) → Option (List (Link × View)) → Frontier o a

def parse (f : Interpreter o) : Parser o
  | .draw ctx i s, v => schedule (i-1) (f (.draw ctx i s) (decode ctx (i-1) s v))
  | a, _ => f a none

def direct (f : Interpreter o) (d : Table) (ctx : Nat) (ls : List Link) :=
  schedule ls.length (f (draw ctx ls) (some (roots d (ls.length+1) ls 44)))

theorem agrees (f : Interpreter o) (unique : (d.map output).Nodup) {ls : List Link}
    (recorded : cells ctx ls ⊆ d) (size : ls.length ≤ 9) :
    current (parse f) d (draw ctx ls) = direct f d ctx ls := by
  have h := prefix_recovery unique recorded size
  change schedule (ls.length+1-1) (f (draw ctx ls) (decode ctx (ls.length+1-1)
    (headDigest ls) (previous d (draw ctx ls)))) = _
  simp only [Nat.add_sub_cancel,h,direct]

/-- Semantic obligations for a successful verifier record, stated on
the committed roots, independently of backward parsing. Each verifier
extension permits all legal continuations after that commitment. -/
structure Semantics (f : Interpreter o) (d : Table) (ctx : Nat) (ls : List Link)
    (final : Nat) (initial : History → Prop) : Prop where
  start : ∀ y ∈ o.values (draw ctx []), ∀ u, (direct f d ctx []).legal y u → initial u
  extend : ∀ l prev, l::prev <:+ ls → ∀ k, (direct f d ctx (l::prev)).choices k →
    (direct f d ctx prev).legal l.raw ((direct f d ctx (l::prev)).ask k)
  accept : (direct f d ctx ls).legal final (.stop true)

def transcript (ctx : Nat) (ls : List Link) (final : Nat) : Table :=
  (draw ctx ls,final) :: cells ctx ls

theorem path {f : Interpreter o} {ls : List Link} {final : Nat} {initial : History → Prop}
    (unique : (d.map output).Nodup) (size : ls.length = 9)
    (recorded : transcript ctx ls final ⊆ d)
    (possible : ∀ z ∈ transcript ctx ls final, z.2 ∈ o.values z.1)
    (sem : Semantics f d ctx ls final initial) :
    Path (parse f) d (draw ctx []) := by
  have walk (h : List Link) (sub : h <:+ ls) (mem : cells ctx h ⊆ transcript ctx ls final)
      (tail : Path (parse f) d (draw ctx h)) : Path (parse f) d (draw ctx []) := by
    induction h with
    | nil => exact tail
    | cons l h ih =>
      have small := sub.length_le
      rw [size,List.length_cons] at small
      have next := agrees f unique (List.Subset.trans mem recorded) small
      have prev : h <:+ ls := (List.suffix_cons l h).trans sub
      rw [cells] at mem
      have rest : cells ctx h ⊆ transcript ctx ls final :=
        fun _ m => mem (.tail _ (.tail _ m))
      have prior := agrees f unique (List.Subset.trans rest recorded) (by omega)
      have cell : (draw ctx h,l.raw) ∈ transcript ctx ls final := mem (.tail _ (.head _))
      apply ih prev rest
      refine .follow (recorded cell) (possible _ cell) ?_ ?_ tail
      · rw [prior,next]
        unfold direct
        rw [List.length_cons,rates _ _ small,← List.tail_drop]
        exact congrArg List.tail (rates _ (f (draw ctx h) (some _)) (show h.length ≤ 9 by omega))
      · rw [prior,next]
        exact sem.extend l h sub
  have mem : cells ctx ls ⊆ transcript ctx ls final := fun _ m => .tail _ m
  apply walk ls (List.suffix_refl _) mem
  have cell : (draw ctx ls,final) ∈ transcript ctx ls final := .head _
  refine .endAt (recorded cell) (possible _ cell) ?_
  rw [agrees f unique (List.Subset.trans mem recorded) (by omega)]
  exact sem.accept

open Lean.Grind OpeningPrivacy FixedAirInputs QuerySampler CompressedRecord
variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [DecidableEq K]
  {f : Interpreter o} {ls : List Link} {final : Nat}

/-- Use the false AIR instance at the zero anchor. This theorem derives
the recovered path and schedule from the typed verifier calls. The
remaining semantics concern the AIR and legality of the interactive
continuations on the committed words. -/
theorem recovered (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    {pub : PublicData K} (bad : ¬ Compiled.Satisfiable m pub) {g : K}
    (size : ls.length = 9) (recorded : transcript ctx ls final ⊆ d)
    (possible : ∀ z ∈ transcript ctx ls final, z.2 ∈ o.values z.1)
    (sem : (d.map output).Nodup → Semantics f d ctx ls final (Compiled.Continuation m pub g)) :
    FiatShamir.Recovered (Tapes.canonical 4 (Tapes.fp4 g))
      (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g))) (Compiled.points m) (parse f) d := by
  apply Compiled.recovered m σ fixed
  intro unique
  have ok := sem unique
  refine ⟨ctx,pub,bad,path unique size recorded possible ok,?_⟩
  have anchor := agrees (ctx := ctx) (ls := []) f unique (by simp [cells]) (by simp)
  change current (parse f) d (.draw ctx 1 0) = _ at anchor
  rw [anchor]
  exact ⟨rates 0 _ (by decide),ok.start⟩

variable {R : Type} [CommRing R]

def answers (fs : List (Factor R o)) : Table :=
  fs.map (fun x => (x.address,x.answer))

theorem rebuild_selected (d : Table) (fs : List (Factor R o)) :
    FiatShamir.rebuild d fs (selected fs) = answers fs ++ d := by
  induction fs with
  | nil => rfl
  | cons x xs ih =>
    change (x.address,x.answer) :: FiatShamir.rebuild d xs (selected xs) =
      (x.address,x.answer) :: (answers xs ++ d)
    rw [ih]

/-- Each selected factor already contains the membership proof for its
own alphabet. The remaining table can contain unrelated contexts. -/
theorem verified (m : Map B K) (σ : Map K K)
    (fixed : ∀ x, σ.apply x = x ↔ ∃ b, m.apply b = x)
    {pub : PublicData K} (bad : ¬ Compiled.Satisfiable m pub) {g : K}
    (fs : List (Factor R o)) (input : Index → R)
    (distinct : (d.map Prod.fst ++ fs.map Factor.address).Nodup)
    (count : fs.length ≤ Quantum.calls) (size : ls.length = 9)
    (recorded : transcript ctx ls final ⊆ answers fs)
    (sem : ((answers fs ++ d).map output).Nodup →
      Semantics f (answers fs ++ d) ctx ls final (Compiled.Continuation m pub g)) :
    FiatShamir.Verified (Tapes.canonical 4 (Tapes.fp4 g))
      (Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g))) (Compiled.points m) (parse f)
      (CompressedRecord.record fs input (FiatShamir.check (parse f) d fs)) := by
  refine ⟨d,fs,distinct,count,rfl,?_⟩
  rw [rebuild_selected]
  apply recovered m σ fixed bad size (List.Subset.trans recorded (List.subset_append_left _ _)) _ sem
  intro z hz
  obtain ⟨x,_,rfl⟩ := List.mem_map.mp (recorded hz)
  exact x.mem

end Fastpq.Security.OracleStep
