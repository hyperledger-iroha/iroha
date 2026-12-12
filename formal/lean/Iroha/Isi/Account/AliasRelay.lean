import Iroha.Isi.Account.AliasBindings

/-! Kaigi's retained relay-home guard used by a change of primary alias. The history graph
contains only controller-rekey edges. Alias reassignment breaks the live predecessor suffix. -/
namespace Iroha.Isi.Account.Alias.RelayHome

abbrev Edges := List (AccountId × AccountId)

def neighbours (edges : Edges) (a : AccountId) : List AccountId :=
  (edges.filterMap (fun (x,y) => if x = a then some y else if y = a then some x else none)).eraseDups

def component (edges : Edges) (a : AccountId) : List AccountId :=
  (List.range edges.length).foldl
    (fun found _ => (found ++ found.flatMap (neighbours edges)).eraseDups) [a]

def historyEdges (h : History) : Edges :=
  ((h.previous.zip (h.previous.drop 1 ++ [h.active])).zip h.provenance).filterMap
    (fun (edge,isRekey) => if isRekey then some edge else none)

structure Walk where
  edges : Edges := []
  labels : List Label := []
  work : Nat := 0

def expand (s : Bindings) (a : AccountId) (g : Walk) (k : Label) : Check Walk := do
  if g.labels.contains k then return g
  let h ← need (s.history k)
  let work := g.work + h.previous.length + 1
  check (work ≤ 4096)
  check (h.label == k)
  check (h.previous.length == h.provenance.length)
  let ids := h.previous ++ [h.active]
  check (ids.contains a)
  check (ids.all (fun who => (s.byHistory who).contains k))
  let edges := historyEdges h
  let members := component edges a
  let mut out := g.edges
  for (x,y) in edges do
    if members.contains x then
      check (x != y && out.all (fun (u,v) => (u != x || v == y) && (v != y || u == x)))
      out := ListSet.insert out (x,y)
  return ⟨out,k::g.labels,work⟩

/-- At most 4096 edge occurrences can be charged. Each visited vertex queues each
incident edge once, so one seed plus twice the work limit bounds all pops. -/
def visit (s : Bindings) : Nat → List AccountId → List AccountId → Walk → Check Walk
  | _, [], _, g => .ok g
  | 0, _::_, _, _ => .error .policy
  | fuel+1, a::rest, visited, g => do
    if visited.contains a then visit s fuel rest visited g
    else
      let g ← (s.byHistory a).foldlM (expand s a) g
      let more := ((neighbours g.edges a).mergeSort (fun x y => x.id ≤ y.id)).reverse
      visit s fuel (more ++ rest) (a::visited) g

def terminal (edges : Edges) : Nat → AccountId → Check AccountId
  | 0, _ => .error .policy
  | fuel+1, a => match edges.find? (·.1 == a) with
    | none => .ok a
    | some (_,b) => terminal edges fuel b

def graph (s : Bindings) (a : AccountId) : Check Edges := do
  let g ← visit s 8194 [a] [] {}
  for (start,_) in g.edges do
    let _ ← terminal g.edges (g.edges.length+1) start
  return g.edges

def activeAlias (w : World Bindings) (k : Label) : Check (Option AccountId) := do
  let d := w.fam.directory
  let some name ← d.reverse k.space | return none
  let t := (Resolved.mk k name).target
  let sel ← d.selector t
  let some r ← d.record sel | return none
  if r.effective d.now != .active then return none
  let some a := w.fam.owner k | return none
  let some h := w.fam.history k | return none
  if a != h.active || a != r.owner || !w.ledger.account a then return none
  return some r.owner

def liveSuffix (w : World Bindings) (k : Label) : Check (Option History) := do
  let some a ← activeAlias w k | return none
  let h ← need (w.fam.history k)
  check (h.label == k && h.active == a)
  return some h

def live (w : World Bindings) (a : AccountId) : Check (Option AccountId) := do
  let mut result := if w.ledger.account a then some a else none
  let mut work := 0
  for k in w.fam.byHistory a do
    work := work + 1
    check (work ≤ 4096)
    if let some h ← liveSuffix w k then
      work := work + h.previous.length
      check (work ≤ 4096)
      check (h.previous.length == h.provenance.length)
      let preds := ((h.previous.zip h.provenance).reverse.takeWhile Prod.snd).map Prod.fst
      check (preds.Nodup && preds.all (fun p => p != h.active && !w.ledger.account p))
      if a == h.active || preds.contains a then
        check (result.all (· == h.active))
        result := some h.active
  return result

def successor (w : World Bindings) (edges : Edges) (a : AccountId) : Check (Option AccountId) := do
  let active ← live w a
  let tailId ← terminal edges (edges.length+1) a
  let registered := (component edges a).filter w.ledger.account
  if registered.isEmpty then return active
  check (registered == [tailId])
  check (active.all (· == tailId))
  return some tailId

def dependency (s : Bindings) (a : AccountId) (dep : Dependency) : Check Unit := do
  check (s.domainExists dep.domain) .notFound
  if dep.kind == 0 then
    let r ← need (← need (s.relayRegistration dep.domain dep.key)) .malformed
    check ((← need (s.relayRegistrationKey r.relay) .malformed) == dep.key)
    check (s.hpkeValid r.hpke) .verification
    check (r.bandwidth != 0)
    check (r.relay == a)
  else
    let (size,bytes) ← need (s.relayFeedback dep.domain dep.key)
    check (size ≤ 1024*1024)
    let (relay,notes) ← need bytes .malformed
    check ((← need (s.relayFeedbackKey relay) .malformed) == dep.key)
    check (notes.all (fun n => n.length ≤ 512))
    check (relay == a)

def allowed (w : World Bindings) (a : AccountId) (old : Domain) (next : Option Domain) : Check Unit := do
  if next == some old then return
  let edges ← graph w.fam a
  for id in (component edges a).mergeSort (fun x y => x.id ≤ y.id) do
    for dep in (w.fam.kaigiDependencies id).takeWhile (·.kind < 2) do
      dependency w.fam id dep
      if dep.domain == old then
        let left ← successor w edges a
        let right ← successor w edges id
        check (!left.isSome || left != right)

end Iroha.Isi.Account.Alias.RelayHome
