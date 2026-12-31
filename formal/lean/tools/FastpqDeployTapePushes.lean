import FastpqDeployTapePairs
import FastpqDeployTapeFinalVisit

/-! Effect and custody arrays after both charged buffers are reserved.
A trace lists callbacks actually entered, possibly across multiple
attempts. Each fresh callback receives its field-walk result, including
the partial destination on failure. A retry of a cached index can update
its transient parser but cannot append or replace an effect or a charge.
The final move consumes the owner and drops only the transient parsers.

TODO: derive the callback order, field observations, source-identity
gate and terminal phase from the enclosing sequence decoder. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct QuantityDestination {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectCustody {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub struct PendingFastpqEffectsDecodeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::impl DecodeField<1, Vec<FastpqExecutionEffectV1>> for PendingFastpqEffectsDecodeV1 {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::effects.push_reserved(effect.value);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::ledger.push_reserved(effect.custody);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::pub fn finish(&mut self) -> Result<AllocatedFastpqEffectsV1, Error> {
-- Rust: crates/iroha_allocation/src/allocation/buffer.rs::pub fn push_reserved(&mut self, value: T)
namespace Fastpq.Security.DeployTapePushes
open FundedTape (Effect Op)
open DeployTapeRetained (Visit recheck close)
open DeployTapePairs (Charges Owners Destination fresh filled kind complete finish finished)
open DeployTapePrefix (base)
open DeployTapeEncode (quantity)
set_option maxHeartbeats 620000
set_option maxRecDepth 8192

structure Custody where
  parser : Option Destination
  charges : Charges

structure Pending where
  effects : List Effect
  ledger : List Custody
  current : Destination

def empty : Pending := ⟨[],[],fresh⟩

structure Callback where
  index : Nat
  decoded : Effect
  /-- The uncached field walk retains its updated scratch on refusal. -/
  fields : Destination → Destination × Bool
  /-- Cached balances, scalar fields and enclosing consumption checks. -/
  otherChecks : Bool
  probes : Fin 5 → Visit
  /-- A fixed retired asset may have been read before a later failure. -/
  readAsset : Bool

structure Reply where
  state : Pending
  success : Bool
  added : List DeployTapePairs.Row

def refused (s : Pending) : Reply := ⟨s,false,[]⟩

/-- The two pushes have no intervening fallible call. The original
parser moves into the ledger and current is replaced by a new one. -/
def push (s : Pending) (r : DeployTapePairs.Row) (parser : Destination) : Reply :=
  let effects := s.effects ++ [r.effect]
  let ledger := s.ledger ++ [⟨some parser,r.charges⟩]
  ⟨⟨effects,ledger,fresh⟩,true,[r]⟩

def create (s : Pending) (a : Callback) : Reply :=
  let (d,ok) := a.fields s.current
  if ok then
    match finish a.decoded d with
    | none => refused {s with current := d}
    | some (r,rest) => push s r rest
  else refused {s with current := d}

/-- For an existing row only the account IDs are compared by the
balance destination. Cached numeric fields repeat the canonical probe,
without replacing their earlier charge or comparing the new scale. -/
def accounts : Op → Op → Bool
  | .transfer _ l _ r _, .transfer _ l' _ r' _ =>
    l.account == l'.account && r.account == r'.account
  | .mint _ l _, .mint _ l' _ | .burn _ l _, .burn _ l' _ => l.account == l'.account
  | .retire _, .retire _ => true
  | _,_ => false

def checks (e : Effect) (a : Callback) : Bool :=
  accounts e.op a.decoded.op &&
  (if base e.op < 440 then
    (List.finRange 5).all fun k => (recheck (a.probes k)).toOption.isSome
   else a.readAsset) && a.otherChecks

def refresh (d : Destination) (a : Callback) : Destination :=
  match a.decoded.op with
  | .retire asset => if a.readAsset then {d with retired := some asset} else d
  | _ => d

def cached (s : Pending) (a : Callback) (e : Effect) : Reply :=
  if kind e.op != kind a.decoded.op then refused s else
  match s.ledger[a.index]? with
  | some ⟨some d,q⟩ =>
    let cell : Custody := ⟨some (refresh d a),q⟩
    ⟨{s with ledger := s.ledger.set a.index cell},checks e a,[]⟩
  | _ => refused s

/-- Both capacities equal cap on entry to the sequence callback. -/
def step (cap : Nat) (s : Pending) (a : Callback) : Reply :=
  if s.effects.length ≠ s.ledger.length then refused s
  else if a.index = s.effects.length then
    if s.effects.length < cap then create s a else refused s
  else match s.effects[a.index]? with
    | some e => cached s a e
    | none => refused s

def observed (c : Custody) := (c.parser.isSome,c.charges)
def expected (r : DeployTapePairs.Row) := (true,r.charges)

structure Paired (cap : Nat) (s : Pending) (rows : List DeployTapePairs.Row) : Prop where
  effects : s.effects = rows.map DeployTapePairs.Row.effect
  ledger : s.ledger.map observed = rows.map expected
  room : rows.length ≤ cap

variable {s : Pending} {rows : List DeployTapePairs.Row} {cap : Nat} {a : Callback}

theorem initial (cap : Nat) : Paired cap empty [] := ⟨rfl,rfl,Nat.zero_le _⟩

theorem lengths (h : Paired cap s rows) :
    s.effects.length = rows.length ∧ s.ledger.length = rows.length := by
  have ledger := congrArg List.length h.ledger
  simp only [List.length_map] at ledger
  exact ⟨by rw [h.effects,List.length_map],ledger⟩

theorem refreshOnly {cs : List Custody} {i : Nat} {d : Destination} {q : Charges}
    (hit : cs[i]? = some ⟨some d,q⟩) (next : Destination) :
    (cs.set i ⟨some next,q⟩).map observed = cs.map observed := by
  induction cs generalizing i with
  | nil => simp at hit
  | cons c cs ih =>
    cases i with
    | zero =>
      have hc : c = ⟨some d,q⟩ := Option.some.inj hit
      subst c
      rfl
    | succ i =>
      exact congrArg (List.cons (observed c)) (ih (i:=i) hit)

theorem cache (s : Pending) (a : Callback) (e : Effect) :
    (cached s a e).state.effects = s.effects ∧
    (cached s a e).state.ledger.map observed = s.ledger.map observed ∧
    (cached s a e).state.current = s.current ∧ (cached s a e).added = [] := by
  unfold cached
  split
  · exact ⟨rfl,rfl,rfl,rfl⟩
  split
  · exact ⟨rfl,refreshOnly (by assumption) _,rfl,rfl⟩
  · exact ⟨rfl,rfl,rfl,rfl⟩

theorem append (h : Paired cap s rows) (room : s.effects.length < cap)
    (r : DeployTapePairs.Row) (parser : Destination) :
    Paired cap (push s r parser).state (rows ++ [r]) := by
  have len := (lengths h).1
  constructor
  · simp [push,h.effects]
  · simp [push,h.ledger,observed,expected]
  · simp only [List.length_append,List.length_cons,List.length_nil]; omega

theorem retain (h : Paired cap s rows) (a : Callback) :
    Paired cap (step cap s a).state (rows ++ (step cap s a).added) := by
  have eq := (lengths h).1.trans (lengths h).2.symm
  simp only [step,eq,ne_eq,not_true_eq_false,↓reduceIte]
  split
  · rw [← eq]
    split
    · rename_i room
      simp only [create]
      split
      · split
        · simpa [refused] using (show Paired cap {s with current := (a.fields s.current).1} rows
            from ⟨h.effects,h.ledger,h.room⟩)
        · exact append h room _ _
      · simpa [refused] using (show Paired cap {s with current := (a.fields s.current).1} rows
          from ⟨h.effects,h.ledger,h.room⟩)
    · simpa [refused] using h
  · split
    · rename_i e _
      obtain ⟨status,charges,_,skipped⟩ := cache s a e
      rw [skipped,List.append_nil]
      exact ⟨status.trans h.effects,charges.trans h.ledger,h.room⟩
    · simpa [refused] using h

/-- Callbacks are supplied in observation order. The next callback
after a refusal can re-enter at any earlier index. -/
def run (cap : Nat) : Pending → List Callback → Pending × List DeployTapePairs.Row
  | s, [] => (s,[])
  | s, a :: rest =>
    let out := step cap s a
    let tail := run cap out.state rest
    (tail.1,out.added ++ tail.2)

theorem history (h : Paired cap s rows) (more : List Callback) :
    Paired cap (run cap s more).1 (rows ++ (run cap s more).2) := by
  induction more generalizing s rows with
  | nil => simpa [run] using h
  | cons a more ih =>
    have next := ih (retain h a)
    rw [List.append_assoc] at next
    exact next

theorem skipped (h : Paired cap s rows) (late : s.effects.length < a.index) :
    step cap s a = refused s := by
  have eq := (lengths h).1.trans (lengths h).2.symm
  have miss : s.effects[a.index]? = none := List.getElem?_eq_none (by omega)
  simp [step,miss,eq,show a.index ≠ s.ledger.length by omega]

theorem previously (h : Paired cap s rows) {e : Effect}
    (hit : s.effects[a.index]? = some e) : step cap s a = cached s a e := by
  have eq := (lengths h).1.trans (lengths h).2.symm
  have lt := (List.getElem?_eq_some_iff.mp hit).choose
  simp [step,eq,hit,show a.index ≠ s.ledger.length by omega]

theorem inserted (h : Paired cap s rows) (atEnd : a.index = s.effects.length)
    (room : s.effects.length < cap) {x : Owners}
    (fields : a.fields s.current = (filled a.decoded x,true)) :
    step cap s a = push s (complete a.decoded x) fresh := by
  have eq := (lengths h).1.trans (lengths h).2.symm
  simp only [step,atEnd,eq,ne_eq,not_true_eq_false,↓reduceIte,
    show s.ledger.length < cap by omega,create,fields,finished]

structure Output where
  effects : List Effect
  ledger : List Custody

def clear (c : Custody) : Custody := ⟨none,c.charges⟩
def retired (r : DeployTapePairs.Row) : Custody := ⟨none,r.charges⟩

def moveOut (s : Pending) : Output := ⟨s.effects,s.ledger.map clear⟩

/-- The pending and completed constructors project is_complete, including
the context and buffer presence checks. Taken owns neither buffer. -/
inductive Owner where
  | pending (s : Pending)
  | completed (s : Pending)
  | taken

def take : Owner → Owner × Option Output
  | .completed s => (.taken,some (moveOut s))
  | old => (old,none)

theorem once (s : Pending) :
    take (.pending s) = (.pending s,none) ∧
    take (.completed s) = (.taken,some (moveOut s)) ∧
    take (take (.completed s)).1 = (.taken,none) := ⟨rfl,rfl,rfl⟩

theorem moved (h : Paired cap s rows) :
    moveOut s = ⟨rows.map DeployTapePairs.Row.effect,rows.map retired⟩ := by
  have aux := congrArg (List.map (fun p : Bool × Charges => Custody.mk none p.2)) h.ledger
  rw [List.map_map,List.map_map] at aux
  change s.ledger.map clear = rows.map retired at aux
  rw [moveOut,h.effects,aux]

/-- A previously installed pair is unchanged after any subsequent
callbacks. Only the transient parser disappears from the completed tape. -/
theorem preserved (h : Paired cap s rows) {i : Nat} {r : DeployTapePairs.Row}
    (hit : rows[i]? = some r) (more : List Callback) :
    let out := moveOut (run cap s more).1
    out.effects[i]? = some r.effect ∧ out.ledger[i]? = some ⟨none,r.charges⟩ := by
  have lt := (List.getElem?_eq_some_iff.mp hit).choose
  simp only [moved (history h more),List.getElem?_map,List.getElem?_append_left lt,
    hit,Option.map_some,retired,and_self]

def valueAt (e : Effect) (k : Fin 5) :=
  quantity e.op (base e.op + 40*k.val)

def Visits (e : Effect) (x : Owners) :=
  ∀ k : Fin 5, base e.op < 440 →
    ∃ vs, close vs = some (x k) ∧ EffectQuantity.Valid (valueAt e k) ∧
      DeployTapeFinalVisit.Observed vs (valueAt e k)

theorem value {e : Effect} {x : Owners} (seen : Visits e x) :
    (complete e x).effect = e := by
  apply DeployTapePairs.effect
  intro k present
  obtain ⟨_,accepted,valid,obs⟩ := seen k present
  exact DeployTapeFinalVisit.value accepted valid obs

/-- At the append index, every active ledger cell holds the exact grant
of the first retained digits. Retirement has no grants. The conclusion
survives later rechecks, failures, retries and the final parser clear. -/
theorem delivered (h : Paired cap s rows) (atEnd : a.index = s.effects.length)
    (room : s.effects.length < cap) {x : Owners}
    (fields : a.fields s.current = (filled a.decoded x,true))
    (seen : Visits a.decoded x) (more : List Callback) :
    let out := moveOut (run cap s (a :: more)).1
    out.effects[a.index]? = some a.decoded ∧
    out.ledger[a.index]? = some ⟨none,(complete a.decoded x).charges⟩ ∧
    ∀ k : Fin 5,
      (complete a.decoded x).charges k =
        (if base a.decoded.op < 440 then some (x k).lease else none) ∧
      (base a.decoded.op < 440 → DeployTapeDigitGrant.acquire (x k).request
        (DeployTapeDigits.pack (valueAt a.decoded k)).length = .ok (x k).lease) := by
  have pos : a.index = rows.length := atEnd.trans (lengths h).1
  have hit : (rows ++ [complete a.decoded x])[a.index]? = some (complete a.decoded x) := by
    rw [pos,List.getElem?_append_right (Nat.le_refl _),Nat.sub_self]
    rfl
  have pair := preserved (append h room (complete a.decoded x) fresh) hit more
  rw [value seen] at pair
  simp only [run,inserted h atEnd room fields]
  refine ⟨pair.1,pair.2,?_⟩
  intro k
  refine ⟨DeployTapePairs.charges _ _ _,?_⟩
  intro present
  obtain ⟨_,accepted,valid,obs⟩ := seen k present
  exact DeployTapeFinalVisit.grant accepted valid obs

#print axioms cache
#print axioms retain
#print axioms history
#print axioms skipped
#print axioms previously
#print axioms inserted
#print axioms once
#print axioms moved
#print axioms preserved
#print axioms delivered
end Fastpq.Security.DeployTapePushes
