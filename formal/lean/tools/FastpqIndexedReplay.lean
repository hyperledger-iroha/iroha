import FastpqFundedExecution

/-! Read the indexed allocation result directly from its root and slot
array. The emitted preorder matches the Rust `--tree` fixture, including
both nil edges and the stored height at each live node. Also audit the
free chain and slot ownership after each attempt. -/
namespace Fastpq.Security.IndexedReplay
open FundedArena (Arena sentinel follow)

structure Snapshot where
  image : String
  height : Nat
  ids : List Nat

/-- The depth budget bounds malformed cycles. For a genuine tree each
descent visits a new slot, so the initialized length suffices. -/
def walk (a : Arena) : Nat → Nat → Option Snapshot
  | 0, i => if i = sentinel then some ⟨"-",0,[]⟩ else none
  | depth + 1, i => do
    if i = sentinel then return ⟨"-",0,[]⟩
    let n ← a.nodes[i]?
    guard (n.start ≤ n.stop)
    let l ← walk a depth n.left
    let r ← walk a depth n.right
    guard (l.height ≤ r.height + 1 ∧ r.height ≤ l.height + 1)
    let h := max l.height r.height + 1
    guard (h = n.height.toNat)
    return ⟨s!"{n.start}:{n.stop}:{n.height},{l.image},{r.image}", h, l.ids ++ i :: r.ids⟩

def image (a : Arena) : Option String := do
  let count := a.nodes.length
  guard (count ≤ a.backing.capacity)
  let tree ← walk a count a.root
  let free ← follow a.nodes count a.free
  guard (tree.ids.length = a.live ∧ a.live + free.length = count)
  guard ((tree.ids ++ free).Nodup)
  for i in free do
    let n ← a.nodes[i]?
    guard (n = FundedArena.vacant n.left)
  let mut previous : Option UInt32 := none
  for i in tree.ids do
    let n ← a.nodes[i]?
    if let some hi := previous then guard (hi.toNat + 1 < n.start.toNat)
    previous := some n.stop
  return tree.image

def parse (s : String) : Option (Nat × List Nat) := do
  let cap :: a :: b :: more := s.splitOn " " | none
  let limit ← cap.toNat?
  guard (limit < 2^64)
  let keys := if b = "-" && more.isEmpty then [a] else a :: b :: more
  let bases ← keys.mapM (fun word => do
    let n ← word.toNat?
    guard (n < 2^32)
    return n)
  return (limit,bases)

def render (row ordinal steps : Nat) (path : String) (a : Arena) : IO Unit := do
  let some text := image a
    | throw (IO.userError s!"indexed arena invariant failed at row {row}, key {ordinal}")
  IO.println s!"{row} {ordinal} {steps} {path} {text}"

def replay (row : Nat) (line : String) : IO Unit := do
  let some (limit,bases) := parse line
    | throw (IO.userError s!"invalid indexed arena input at row {row}")
  -- The backing address is a symbolic identity. Each fixture grants
  -- exactly the storage required for its distinct ordered keys.
  let .ready initial 0 := FundedArena.reserve 0 0 bases.length (32 * bases.length) (some 64)
    | throw (IO.userError s!"indexed arena reservation failed at row {row}")
  let mut arena := initial
  let mut steps := 0
  for base in bases, ordinal in [:bases.length] do
    match FundedExecution.attempt arena base limit steps with
    | none => throw (IO.userError s!"invalid indexed operation at row {row}, key {ordinal}")
    | some (.error e) =>
      if e.cause != .limit then
        throw (IO.userError s!"unexpected indexed refusal at row {row}, key {ordinal}")
      render row ordinal e.steps "-" arena
      break
    | some (.ok (p,total,next)) =>
      if next.backing != initial.backing then
        throw (IO.userError s!"indexed backing changed at row {row}, key {ordinal}")
      arena := next
      steps := total
      render row ordinal steps (toString p) arena

def run : IO Unit := do
  let some file ← IO.getEnv "FASTPQ_TREE_ROWS" | return ()
  let lines ← IO.FS.lines file
  if lines.isEmpty then throw (IO.userError "empty indexed arena inputs")
  for line in lines, row in [:lines.size] do replay row line

#eval run
end Fastpq.Security.IndexedReplay
