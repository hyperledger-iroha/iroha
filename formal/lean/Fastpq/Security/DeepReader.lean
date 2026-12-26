import Fastpq.Security.DeepMessages
import Fastpq.Security.DeepTables
import Fastpq.Security.LeafReader

/-! Interpret the partial messages of the oracle parser as q77 words.
Each route selects one typed payload. Missing and undecodable payloads
have fixed zero completions. A successful authenticated read agrees with
the decoded value regardless of what was recovered at every other leaf.
The association of route labels and canonical byte decoders to Rust is
an input to this field-level model. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(

namespace Fastpq.Security.DeepReader
open Lean.Grind QueryPathsAlgebra OpeningPrivacy FixedView
open OracleStep (Link Authenticated)
open LeafReader (Key Message fixed)
open QuerySampler (modulus)
noncomputable section
variable {A B K : Type}

/-- Positions include the oracle and round. Each route has at most 23
turns. The OOD frame and the entire terminal each have a single key. -/
structure Keys where
  row : Fin 8388608 → Key
  pair : Fin 8388608 → Key
  ood : Key
  group : (s : Stage) → Fin s.width → Key
  terminal : Key

/-- Each decoder accepts just one complete payload label. -/
structure Decoders (B K : Type) where
  row : Nat → Option (Fin 301 → B)
  pair : Nat → Option (DeepTables.Pair K)
  ood : Nat → Option (OodAnswers K)
  group : (s : Stage) → Nat → Option (Fin s.arity → K)
  terminal : Nat → Option (Fin 128 → K)

def fetch (msg : Message) (key : Key) (decode : Nat → Option A) (zero : A) :=
  ((msg key).bind decode).getD zero

theorem missing {msg : Message} {key : Key} (decode : Nat → Option A) (zero : A)
    (absent : msg key = none) : fetch msg key decode zero = zero := by
  rw [fetch,absent]
  rfl

/-- The route authenticates the very payload that the typed decoder reads. -/
def Opened (ctx : Nat) (d : Oracle.Table) (l : Link) (key : Key)
    (decode : Nat → Option A) (value : A) : Prop :=
  ∃ payload, Authenticated d ctx key.pos payload l.root key.path ∧ decode payload = some value

variable {ctx : Nat} {d : Oracle.Table} {l : Link}
  (unique : (d.map Oracle.output).Nodup)

include unique in
theorem fetched {key : Key} {decode : Nat → Option A} {value : A}
    (ok : Opened ctx d l key decode value) (zero : A) :
    fetch (fixed ctx d l) key decode zero = value := by
  obtain ⟨payload,path,decoded⟩ := ok
  rw [fetch,LeafReader.authenticated (l := l) (k := key) unique path,
    Option.bind_some,decoded,Option.getD_some]

variable [Field B] [Field K] (keys : Keys) (dec : Decoders B K)

def rows (msg : Message) : DeepTables.Rows B :=
  fun i => fetch msg (keys.row i) dec.row (fun _ => 0)

def pairs (msg : Message) : DeepTables.Pairs K :=
  fun i => fetch msg (keys.pair i) dec.pair ⟨0,0,0⟩

def groups (s : Stage) (msg : Message) : DeepTables.Table s K :=
  fun i => fetch msg (keys.group s i) (dec.group s) (fun _ => 0)

def terminal (msg : Message) : Fin 128 → K :=
  fetch msg keys.terminal dec.terminal (fun _ => 0)

/-- The two quotient chunks and their mask share one decoded leaf. A
whole FRI group and all 128 terminal entries are also read atomically. -/
def reader : DeepScript.Reader Message B K where
  base msg := DeepTables.row (rows keys dec msg)
  quotient msg := (DeepTables.commit (pairs keys dec msg) (fun _ _ => none)).quotient
  mask msg := (DeepTables.commit (pairs keys dec msg) (fun _ _ => none)).mask
  opened msg := fetch msg keys.ood dec.ood ⟨fun _ => 0,fun _ => 0,(0,0)⟩
  word s msg := DeepTables.word s (groups keys dec s msg)
  terminal msg j := if bound : j < 128 then terminal keys dec msg ⟨j,bound⟩ else 0

include unique in
theorem ood {o : OodAnswers K} (ok : Opened ctx d l keys.ood dec.ood o) :
    (reader keys dec).opened (fixed ctx d l) = o := fetched unique ok _

include unique in
theorem terminal_vector {v : Fin 128 → K}
    (ok : Opened ctx d l keys.terminal dec.terminal v) :
    DeepPaths.vector ((reader keys dec).terminal (fixed ctx d l)) = List.ofFn v := by
  have eq : terminal keys dec (fixed ctx d l) = v := fetched unique ok _
  apply List.ext_getElem
    (by rw [DeepPaths.vector,List.length_map,List.length_range,List.length_ofFn])
  intro j _ hj
  rw [List.length_ofFn] at hj
  simp only [DeepPaths.vector,List.getElem_map,List.getElem_range,reader,dif_pos hj,eq,
    List.getElem_ofFn]

variable [IsCharP K modulus]

include unique in
theorem group (s : Stage) (i : Fin s.width) {v : Fin s.arity → K}
    (ok : Opened ctx d l (keys.group s i) (dec.group s) v) :
    (nodes s i.val).map ((reader keys dec).word s (fixed ctx d l)) = List.ofFn v := by
  have eq : groups keys dec s (fixed ctx d l) i = v := fetched unique ok _
  exact (DeepTables.leaf s _ i).trans (congrArg List.ofFn eq)

include unique in
theorem fold (s : Stage) (i : Fin s.width) {v : Fin s.arity → K}
    (ok : Opened ctx d l (keys.group s i) (dec.group s) v) (β : K) :
    batch (DeepGeometry.words s ((reader keys dec).word s (fixed ctx d l))) β
        (point (s.stride*s.arity) i.val) =
      (oracle s [] β (fun _ => true)).fold i.val (List.ofFn v) := by
  rw [DeepGeometry.fold _ _ _ i.isLt,group unique keys dec s i ok]

variable [IsCharP B modulus] (m : Map B K)

include unique in
theorem row (i : Fin 8388608) {v : Fin 301 → B}
    (ok : Opened ctx d l (keys.row i) dec.row v) :
    (reader keys dec).base (fixed ctx d l) ((DeepVerifier.start m).position i.val) = v := by
  have eq : rows keys dec (fixed ctx d l) i = v := fetched unique ok _
  exact (DeepTables.row_at m (rows keys dec (fixed ctx d l)) i).trans eq

include unique in
theorem pair (i : Fin 8388608) {v : DeepTables.Pair K}
    (ok : Opened ctx d l (keys.pair i) dec.pair v) :
    let r := reader keys dec
    let msg := fixed ctx d l
    let x := (DeepVerifier.start m).position i.val
    r.quotient msg x = (v.low,v.high) ∧ r.mask msg x = v.mask := by
  have eq : pairs keys dec (fixed ctx d l) i = v := fetched unique ok _
  rw [← eq]
  exact DeepTables.pair_at m (pairs keys dec (fixed ctx d l)) (fun _ _ => none) i

include unique in
/-- Three authenticated messages determine the complete incoming value
for one start. Each opening can be obtained from a different commitment. -/
theorem initial_value {lr lp lo : Link} (i : Fin 8388608) {v : Fin 301 → B}
    {q : DeepTables.Pair K} {o : OodAnswers K}
    (hr : Opened ctx d lr (keys.row i) dec.row v)
    (hp : Opened ctx d lp (keys.pair i) dec.pair q)
    (ho : Opened ctx d lo keys.ood dec.ood o) (z zNext r : K) :
    let read := reader keys dec
    let w := DeepScript.join read (DeepScript.row m read (fixed ctx d lr)) (fixed ctx d lp)
    let x := (DeepVerifier.start m).position i.val
    DeepColumns.value w z zNext (read.opened (fixed ctx d lo)) r x =
      q.mask + CompositionView.batched z zNext r x (fun j => m.apply (v j)) (q.low,q.high) o := by
  have er : rows keys dec (fixed ctx d lr) i = v := fetched unique hr _
  have ep : pairs keys dec (fixed ctx d lp) i = q := fetched unique hp _
  dsimp only
  rw [ood unique keys dec ho,← er,← ep]
  exact DeepTables.initial_value m (rows keys dec (fixed ctx d lr))
    (pairs keys dec (fixed ctx d lp)) (fun _ _ => none) (fun _ _ => none) z zNext o r i

end
end Fastpq.Security.DeepReader
