import Iroha.Isi.Account.AliasRepair
import Iroha.Isi.Account.RekeyDirectory

/-! Register<Account>'s numeric-label authority, SNS lease read, stale binding purge and its
multi-seed Kaigi continuity check. This path reads the static catalog to render the label. -/
namespace Iroha.Isi.Registry.AccountCreation
open Iroha.Isi.Account.Alias
open Iroha.Isi.Account

structure LabelCodec where
  /-- Canonical alias permission encoding may fail due to a local codec refusal. -/
  encodes : Perm → Bool

def held (w : World Bindings) (who : AccountId) (p : Perm) : Bool :=
  (w.ledger.account who && (w.authz.direct who).contains p) ||
    (w.authz.roles who).any (fun r => ((w.authz.rolePerms r).getD []).contains p)

def manage (w : World Bindings) (codec : LabelCodec) (who : AccountId) (k : Label) : Check Bool := do
  let d := w.fam.directory
  if let some name := d.byId k.space then
    let t := (Resolved.mk k name).target
    if d.canonicalAccount t then
      let p := ⟨"CanManageAccountAlias",t.exactScope⟩
      check (codec.encodes p) .malformed
      if held w who p then return true
  let mut scope := [0,k.space.id]
  if let some dom := k.domain then
    let some name := d.byId k.space | return false
    if !w.fam.validDomain (dom,name) then return false
    scope := [1,atom dom,atom name]
  let p := ⟨"CanManageAccountAlias",scope⟩
  check (codec.encodes p) .malformed
  return held w who p

def requireLease (b : Bindings) (k : Label) (a : AccountId) : Check Unit := do
  let d := b.directory
  let name ← need (d.byId k.space) .malformed
  let t := (Resolved.mk k name).target
  let selector ← d.selector t
  let r ← need (← d.record selector)
  check (r.effective d.now == .active)
  check (r.owner == a)

def graphMany (b : Bindings) (seeds : List AccountId) : Check RelayHome.Edges := do
  let mut visited : List AccountId := []
  let mut edges : RelayHome.Edges := []
  let mut work := 0
  for seed in seeds do
    if !visited.contains seed then
      let g ← RelayHome.visit b 8194 [seed] [] ⟨edges,[],work⟩
      edges := g.edges
      work := g.work
      visited := (RelayHome.component edges seed) ++ visited
  for (start,_) in edges do
    let _ ← RelayHome.terminal edges (edges.length + 1) start
  return edges

def canPurge (w : World Bindings) (calls : Rekey.Directory.Kaigi) (k : Label) (h : History) : Check Unit := do
  check (h.label == k && h.previous.length == h.provenance.length)
  check (h.previous.length + 1 ≤ 4096)
  let seeds := ((RelayHome.historyEdges h).flatMap fun (a,b) => [a,b]).eraseDups
  if seeds.isEmpty then return
  let edges ← graphMany w.fam seeds
  let mut doneIds : List AccountId := []
  for representative in seeds do
    if !doneIds.contains representative then
      let members := (RelayHome.component edges representative).mergeSort (fun x y => x.id ≤ y.id)
      doneIds := doneIds ++ members
      for a in members do
        if let some dep := (w.fam.kaigiDependencies a).head? then
          Rekey.Directory.indexed w calls a dep
          let left ← RelayHome.successor w edges representative
          let right ← RelayHome.successor w edges a
          check (!left.isSome || left != right)

def purge (w : World Bindings) (calls : Rekey.Directory.Kaigi) (k : Label) : Check Bindings := do
  let b := w.fam
  let bound := b.owner k
  let hist := b.history k
  if bound.any w.ledger.account || hist.any (fun h => w.ledger.account h.active) then return b
  if let some h := hist then
    match canPurge w calls k h with
    | .error _ => throw .policy
    | .ok () => pure ()
  let mut b := b
  if let some a := bound then
    b := refresh {b with owner := put b.owner k none,
                         byOwner := put b.byOwner a ((b.byOwner a).erase k)} a (w.ledger.account a)
  if let some h := hist then
    let people := h.active :: h.previous
    b := {b with history := put b.history k none,
                 byHistory := fun a => if people.contains a then (b.byHistory a).erase k else b.byHistory a}
  return b

def prepareLabel (w : World Bindings) (codec : LabelCodec) (calls : Rekey.Directory.Kaigi)
    (a who : AccountId) (label : Option Label) : Check Bindings := do
  let some k := label | return w.fam
  check (!Ensure.pii k.name)
  -- Register<Account> reports a denied alias capability as an invariant violation.
  check (← manage w codec who k) .policy
  requireLease w.fam k a
  let b ← purge w calls k
  check ((b.owner k).isNone && (b.history k).isNone) .alreadyExists
  return b

theorem prepareLabel_authority (w : World Bindings) (cc : LabelCodec) (calls : Rekey.Directory.Kaigi)
    (a who : AccountId) (k : Label) (b : Bindings)
    (ok : prepareLabel w cc calls a who (some k) = .ok b) :
    manage w cc who k = .ok true ∧ requireLease w.fam k a = .ok () := by
  cases h : manage w cc who k with
  | error e => simp [prepareLabel,h,check,Bind.bind,Except.bind] at ok; split at ok <;> contradiction
  | ok v =>
    cases v <;> cases hl : requireLease w.fam k a <;>
      simp [prepareLabel,h,hl,check,Bind.bind,Except.bind] at ok ⊢ <;>
      split at ok <;> contradiction

end Iroha.Isi.Registry.AccountCreation
