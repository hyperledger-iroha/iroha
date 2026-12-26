import Iroha.Isi.Registry.LifecycleNamespace

/-! Persisted Kaigi rekey history consulted even for a new account with no label. A history
mixes alias reassignments and account-ID replacements. Only replacements create graph edges,
but all occurrences must be present in the reverse index. Malformed history is `.malformed`. Well-formed
history that is too long, or that gives one ID two successors or predecessors, is `.policy`. -/

namespace Iroha.Isi.Registry.LifecycleAccountHistory
open Iroha.Isi.Registry.LifecycleNamespace (ensureE someE)

abbrev Label := Nat
abbrev Edge := AccountId × AccountId

structure Record where
  label : Label
  previous : List AccountId
  active : AccountId
  isRekey : List Bool

structure History where
  /-- Both association lists present unique keys, as in the two Rust trees. -/
  rows : List (Label × Record)
  reverse : List (AccountId × List Label)

def neighbours (edges : List Edge) (a : AccountId) : List AccountId :=
  (edges.flatMap fun (l,r) =>
    (if l == a then [r] else []) ++ (if r == a then [l] else [])).eraseDups

def connected (edges : List Edge) (a : AccountId) : List AccountId :=
  (List.range (edges.length + 1)).foldl (fun seen _ =>
    (seen ++ seen.flatMap (neighbours edges)).eraseDups) [a]

def edges (r : Record) : List Edge :=
  let pairs := r.previous.zip ((r.previous ++ [r.active]).drop 1)
  (pairs.zip r.isRekey).filterMap fun (pair, rekey) => if rekey then some pair else none

structure Scan where
  edges : List Edge := []
  work : Nat := 0
  expanded : List Label := []
  seen : List AccountId := []
  deriving Inhabited

def inspect (history : History) (account : AccountId) (s : Scan) (label : Label) :
    Except Err Scan := do
  if s.expanded.contains label then return s
  let recd ← someE (history.rows.lookup label) .malformed
  let people := recd.previous ++ [recd.active]
  let work := s.work + people.length
  ensureE (work ≤ 4096) .policy
  ensureE (recd.label == label) .malformed
  ensureE (recd.isRekey.length == recd.previous.length) .malformed
  ensureE (people.contains account) .malformed
  ensureE (people.all fun p => ((history.reverse.lookup p).getD []).contains label) .malformed
  let links := edges recd
  let localGroup := connected links account
  let newEdges ← links.foldlM (fun acc (edge : Edge) => do
    if !localGroup.contains edge.1 then return acc
    ensureE (edge.1 != edge.2) .malformed
    ensureE (acc.all (fun (l,r) =>
      (l != edge.1 || r == edge.2) && (r != edge.2 || l == edge.1))) .policy
    return if acc.contains edge then acc else acc ++ [edge]) s.edges
  return {s with edges := newEdges, work, expanded := label :: s.expanded}

def explore (history : History) : Nat → List AccountId → Scan → Except Err Scan
  | _, [], s => .ok s
  | 0, _ :: _, _ => .error .policy
  | fuel + 1, a :: rest, s => do
    let s ← ((history.reverse.lookup a).getD []).foldlM (inspect history a) s
    let seen := a :: s.seen
    -- BTreeSet is visited in reverse order by Rust's LIFO frontier. Filtering duplicate work
    -- preserves the order of first pops for accounts reachable through multiple records.
    let ns := ((neighbours s.edges a).mergeSort (fun l r => l.id ≥ r.id)).filter (!seen.contains ·)
    let next := (ns ++ rest).eraseDups.filter (!seen.contains ·)
    explore history fuel next {s with seen}

def acyclic (es : List Edge) : Bool :=
  es.all (fun (start, _) =>
    ((List.range es.length).foldl (fun cursor _ => cursor.bind (fun a => es.lookup a))
      (some start)).bind (fun a => es.lookup a) == none)

def graph (history : History) (seed : AccountId) : Except Err (List Edge) := do
  let s ← explore history (1 + history.reverse.length) [seed] {}
  ensureE (acyclic s.edges) .malformed
  return s.edges

def precheck (history : History) (a : AccountId) : Except Err Unit := do
  let links ← graph history a
  ensureE (!(links.lookup a).isSome) .policy

/-- `ensure_rekeyed_id_was_not_given_up`. Under a root that selects typed Kaigi calls, an ID that an
earlier rekey gave up cannot be rekeyed again: it would have two successors. An account whose history
cannot be followed can still replace its key. -/
def rekeyable (typedCalls : Bool) (history : History) (a : AccountId) : Except Err Unit :=
  if !typedCalls then .ok () else
    match graph history a with
    | .ok links => ensureE (!(links.lookup a).isSome) .policy
    | .error .policy => .ok ()
    | .error e => .error e

theorem given_up_not_rekeyable {h : History} {a next : AccountId} {links : List Edge}
    (followed : graph h a = .ok links) (gone : links.lookup a = some next) :
    rekeyable true h a = .error .policy := by
  simp [rekeyable, followed, gone, ensureE]

theorem fresh_precheck (h : History) (a : AccountId) (absent : h.reverse.lookup a = none) :
    precheck h a = .ok () := by
  simp [precheck, graph, Nat.add_comm 1, explore, absent, neighbours, acyclic, ensureE]
  rfl

end Iroha.Isi.Registry.LifecycleAccountHistory
