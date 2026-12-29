import FastpqLedgerReplay

/-! Rust membership reads and the canonical source visitor. The local
grammar covers successful typed identity calls. Only the optional identity,
optional authenticated alias and data returned by the read view are
observable here. The two projections are passed to the extracted visitor.
TODO: verify the extractor, the read view implementation, the origin of
sealed authentication and the compiler lowering of these fragments. -/
namespace Fastpq.Security.LedgerSource
open LedgerHistory
open LedgerReplay (Action State)
open PaymentOrigin (Index Tip)
open SourceAdmission (Hash)
set_option maxRecDepth 4096

section
-- Expressions used in the logical view and visitor. Projections of an
-- immutable reference have the value of the corresponding copied field.
declare_syntax_cat rsLedger
local syntax ident : rsLedger
local syntax:max "Some" "(" rsLedger ")" : rsLedger
local syntax:max "carrier_outer_identity" "(" ident ")" "?" : rsLedger
local syntax:max "authenticated_signed_replay_alias" "(" ident "," ident "," ident ")" "?" : rsLedger
local syntax:100 rsLedger:100 ".height" : rsLedger
local syntax:100 rsLedger:100 ".transactions" : rsLedger
local syntax:100 rsLedger:100 ".contains" "(" ident ")" : rsLedger
local syntax:100 rsLedger:100 ".get" "(" ident ")" : rsLedger
local syntax:100 rsLedger:100 ".copied" "(" ")" : rsLedger
local syntax:100 rsLedger:100 ".filter" "(" "|" ident "|" rsLedger ")" : rsLedger
local syntax:90 "!" rsLedger:90 : rsLedger
local syntax:90 "*" rsLedger:90 : rsLedger
local syntax:50 rsLedger:51 " < " rsLedger:51 : rsLedger
local syntax:50 rsLedger:51 " != " rsLedger:51 : rsLedger
local syntax:40 rsLedger:40 " && " rsLedger:41 : rsLedger
local syntax "ledger!" "{" rsLedger "}" : term

local macro_rules
  | `(ledger!{ $x:ident }) => `($x)
  | `(ledger!{ Some($a:rsLedger) }) => `(some (ledger!{ $a }))
  | `(ledger!{ carrier_outer_identity($e:ident) ? }) => `(outer $e)
  | `(ledger!{ authenticated_signed_replay_alias($w:ident,$h:ident,$e:ident) ? }) =>
    `($w $h $e)
  | `(ledger!{ $t:rsLedger .height }) => `(Tip.height (ledger!{ $t }))
  | `(ledger!{ $t:rsLedger .transactions }) => `(Tip.keys (ledger!{ $t }))
  | `(ledger!{ $t:rsLedger .contains($i:ident) }) => `(List.contains (ledger!{ $t }) $i)
  | `(ledger!{ $m:rsLedger .get($i:ident) }) => `(List.lookup $i (ledger!{ $m }))
  | `(ledger!{ $v:rsLedger .copied() }) => `(ledger!{ $v })
  | `(ledger!{ $v:rsLedger .filter(|$i:ident| $p:rsLedger) }) =>
    `(Option.filter (fun $i => ledger!{ $p }) (ledger!{ $v }))
  | `(ledger!{ !$a:rsLedger }) => `(!(ledger!{ $a }))
  | `(ledger!{ *$a:rsLedger }) => `(ledger!{ $a })
  | `(ledger!{ $a:rsLedger < $b:rsLedger }) => `(decide ((ledger!{ $a }) < (ledger!{ $b })))
  | `(ledger!{ $a:rsLedger != $b:rsLedger }) => `((ledger!{ $a }) != (ledger!{ $b }))
  | `(ledger!{ $a:rsLedger && $b:rsLedger }) => `((ledger!{ $a }) && (ledger!{ $b }))

local syntax "cut!" "{" "let" ident "=" ident "?" ";"
   "if" rsLedger "{" rsLedger "}" "else" "{" rsLedger "}" "}" : term

local macro_rules
  | `(cut!{ let $x:ident = $v:ident ?;
       if $cond:rsLedger { $yes:rsLedger } else { $no:rsLedger } }) =>
    `(Option.bind $v fun $x => if ledger!{ $cond } then ledger!{ $yes } else ledger!{ $no })

local syntax "visitor!" "{" "for" ident "in" ident "{"
    "let" "Some" "(" ident ")" "=" rsLedger "else" "{" "continue" ";" "}" ";"
    "let" ident "=" rsLedger ";"
    ident "(" ident "," ident ")" ";" "}" "Ok" "(" "(" ")" ")" "}" : term
local macro_rules
  | `(visitor!{ for $x:ident in $xs:ident {
      let Some($k:ident) = $opt:rsLedger else { continue; };
      let $a:ident = $alias:rsLedger;
      $f:ident($i:ident,$j:ident);
    } Ok(()) }) =>
    `(List.foldl (fun acc $x =>
        match ledger!{ $opt } with
        | none => acc
        | some $k =>
          let $a := ledger!{ $alias }
          $f acc $i $j) [] $xs)

-- BEGIN ledger-source
def membership_at_cut (latest : Option Tip) (history : List (Hash × UInt64))
    (undo_latest : Bool) (key : Hash) : Option UInt64 := cut!{
    let latest = latest ?;
    if !undo_latest && latest .transactions .contains(key) {
        Some(latest .height)
    } else {
        history
            .get(key)
            .copied()
            .filter(|height| *height < latest .height)
    }
}

def for_each_canonical_carrier_membership_hash
    (world : UInt64 → Carrier → Option Hash) (height : UInt64) (entrypoints : List Carrier)
    (visit : List Hash → Hash → Option Hash → List Hash) : List Hash := visitor!{
    for entrypoint in entrypoints {
        let Some(carrier) = carrier_outer_identity(entrypoint) ? else {
            continue;
        };
        let alias = authenticated_signed_replay_alias(world, height, entrypoint) ?
            .filter(|hash| *hash != carrier);
        visit(carrier, alias);
    }
    Ok(())
}
-- END ledger-source

end

def read (i : Index) := membership_at_cut i.latest i.history

theorem membership (i : Index) (undo : Bool) (k : Hash) :
    read i undo k = PaymentOrigin.membership i undo k := rfl

def push (ks : List Hash) (k : Hash) (a : Option Hash) := ks ++ [k] ++ a.toList

def collect (n : UInt64) (xs : List Carrier) :=
  for_each_canonical_carrier_membership_hash (fun _ => aliasKey) n xs push

theorem collect_eq (n : UInt64) (xs : List Carrier) : collect n xs = xs.flatMap visit := by
  obtain ⟨ys,rfl⟩ : ∃ ys : List Carrier, xs = ys.reverse := ⟨xs.reverse,(List.reverse_reverse xs).symm⟩
  induction ys with
  | nil => rfl
  | cons x xs ih =>
    rw [List.reverse_cons]
    unfold collect for_each_canonical_carrier_membership_hash at ih ⊢
    rw [List.foldl_append,List.foldl_cons,List.foldl_nil,ih,List.flatMap_append,
      List.flatMap_singleton]
    cases h : outer x <;> simp [visit,h,push]

def stagedKeys (n : UInt64) (b : Block) :=
  ((collect n b.entries).mergeSort (fun x y => decide (x.toList ≤ y.toList))).eraseDups

theorem staged_eq (n : UInt64) (b : Block) : stagedKeys n b = keys b := by
  rw [stagedKeys,collect_eq]; rfl

def before (s : State) (a : Action) :=
  let hs := BlockReader.vectors (read s.2 false) (a.block.entries.map row)
  BlockReader.clean a.height hs.2 && BlockReader.clean a.height hs.1

def run (s : State) (a : Action) : Option State := do
  guard (0 < a.height.toNat)
  guard (a.height.toNat = expected s.1 a.replace)
  guard (before s a)
  let i ← publish s.2 a.replace ⟨a.height,stagedKeys a.height a.block⟩
  return (LedgerHistory.retained s.1 a.replace ++ [a.block],i)

theorem run_eq : run = LedgerReplay.step := by
  funext s a
  unfold run
  simp only [staged_eq]
  rfl

def replay (actions : List Action) := actions.foldlM run ([],index [])

theorem replay_eq (actions : List Action) : replay actions = LedgerReplay.replay actions := by
  rw [replay,run_eq]; rfl

theorem fresh {actions bs i c raw s d}
    (prior : replay actions = some (bs,i))
    (ok : PaymentInput.admit (LedgerReplay.install bs c) raw s = some d) :
    i = index bs ∧ Fresh (LedgerHistory.retained bs c.origin.origin.replacing)
      (signed d.tx.payloadBytes) := by
  rw [replay_eq] at prior
  exact LedgerReplay.replay_fresh prior ok

end Fastpq.Security.LedgerSource
