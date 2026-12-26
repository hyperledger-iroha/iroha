import Iroha.Isi.Account.AliasEnsure
import Iroha.Isi.Witness.AccountAlias

/-! Base of the declarative alias setup witnesses.

Two functions of the model do not reduce in Lean's kernel: `String.trimAscii`, which the forward
data space lookup applies to the name `dsp`, and `List.mergeSort` on two or more SNS rows.
`trim_dsp` evaluates the first by its equations. `persist'` sorts two rows by one comparison and is
equal to the registered `Acquire.persist`, so the kernel evaluates `created`, the program that a
new lease runs, instead of `exec`. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Alias Iroha.Isi.Account.Alias.Ensure

/-! ### Trimming `dsp` -/

private def untrimmed : String.Slice := "dsp".toSlice.sliceFrom "dsp".toSlice.startPos

private theorem no_leading : String.Slice.Pattern.ForwardPattern.skipPrefix? Char.isWhitespace
    ("dsp".toSlice.sliceFrom "dsp".toSlice.startPos) = none := by decide +kernel

private theorem no_trailing : String.Slice.Pattern.BackwardPattern.skipSuffix? Char.isWhitespace
    (untrimmed.sliceTo untrimmed.endPos) = none := by decide +kernel

private theorem start_stays : "dsp".toSlice.trimAsciiStart = untrimmed := by
  unfold String.Slice.trimAsciiStart String.Slice.dropWhile String.Slice.skipPrefixWhile
  rw [String.Slice.Pos.skipWhile, no_leading]
  rfl

private theorem end_stays : untrimmed.trimAsciiEnd = untrimmed.sliceTo untrimmed.endPos := by
  unfold String.Slice.trimAsciiEnd String.Slice.dropEndWhile String.Slice.skipSuffixWhile
  rw [String.Slice.Pos.revSkipWhile, no_trailing]

theorem trim_dsp : "dsp".trimAscii.toString = "dsp" := by
  show "dsp".toSlice.trimAsciiStart.trimAsciiEnd.toString = "dsp"
  rw [start_stays, end_stays]
  decide +kernel

/-- `Directory.forward` of `dsp`, without the trimming. -/
def forward' (d : Directory) : Check (Option DataSpaceId) := do
  let text ← need (d.canonicalLabel "dsp") .malformed
  let stat := d.byName text
  let row ← d.record ⟨1, ds, text⟩
  let mut dynId := none
  if let some r := row then
    if r.effective d.now == .active then dynId := some (← d.recordId r)
  if let some s := stat then check (dynId.all (· == s))
  let some id := stat.orElse (fun _ => dynId) | return none
  let rev ← d.reverse id
  let some rev := rev | return none
  check (rev == text)
  return some id

theorem forward_eq (d : Directory) : d.forward "dsp" = forward' d := by
  unfold Directory.forward forward'
  rw [trim_dsp]
  rfl

def validate' (d : Directory) (t : Target) : Check Bool := do
  match ← forward' d with
  | some id => check (id == t.id); return true
  | none =>
    check (t.kind == .dataspace) .notFound
    check ((← d.derived t.space) == t.id)
    check ((← d.reverse t.id).isNone)
    return false

theorem validate_eq {d : Directory} {t : Target} (h : t.space = "dsp") : d.validate t = validate' d t := by
  unfold Directory.validate validate'
  rw [h, forward_eq]
  rfl

/-- `classify` with the outcome of the namespace check as an argument. -/
def classifyWith (valid : Check Bool) (w : World Ensure.State) (i : Intent) : Check Disposition := do
  let t := i.target
  let owner := i.owner
  let createAccount := match i with | .account _ _ c _ => c | _ => false
  check (createAccount || w.ledger.account owner) .notFound
  let _ ← valid
  validateParent w.fam t
  let sel ← w.fam.dir.selector t
  let existing ← w.fam.dir.record sel
  if let some row := existing then
    check (row.effective w.fam.dir.now == .active)
    check (row.owner == owner)
    let controller ← need (w.fam.controller owner) .malformed
    check (row.controllers == [controller])
    check (row.otherMetadata.isEmpty && row.spaceMeta == (if t.kind = .dataspace then some (some t.id) else none))
  if existing.isNone && t.kind == .dataspace then bootstrap w.fam t sel owner
  let repair ← match i with
    | .dataspace .. => pure false
    | .domain n s _ a => domainRepair w.fam (n,s) a
    | .account r a create primary => accountRepair w r.label a create primary
  if existing.isNone then return .create
  if repair || !(bundle i).all ((w.authz.direct owner).contains ·) then return .repair
  return .exact

theorem classify_eq {w : World Ensure.State} {i : Intent} (h : i.target.space = "dsp") :
    classify w i = classifyWith (validate' w.fam.dir i.target) w i := by
  rw [← validate_eq h]
  rfl

/-! ### Sorting at most two rows -/

def sortRows {α : Type} (le : α → α → Bool) : List α → List α
  | [] => []
  | [a] => [a]
  | [a, b] => if le a b then [a, b] else [b, a]
  | l => l.mergeSort le

theorem sortRows_eq {α : Type} (le : α → α → Bool) (l : List α) : l.mergeSort le = sortRows le l := by
  match l with
  | [] => simp [sortRows]
  | [a] => simp [sortRows]
  | [a, b] => simp [sortRows, List.mergeSort]; by_cases h : le a b = true <;> simp [h]
  | _ :: _ :: _ :: _ => rfl

def storeRecord' (d : Directory) (r : Record) : Directory :=
  let key := d.key r.selector
  let rows := (key,some r) :: d.rows.filter (fun e => e.1 != key)
  {d with rows := sortRows (fun a b => a.1.1 < b.1.1 || (a.1.1 == b.1.1 && a.1.2 ≤ b.1.2)) rows}

theorem storeRecord_eq : Rent.storeRecord = storeRecord' := by
  funext d r
  simp only [Rent.storeRecord, storeRecord', sortRows_eq]

def persist' (s : Rent.State) (target : Target) (owner : AccountId) (controller : Nat)
    (acq : Acquisition) (paid : Rent.Quote) : Check Rent.State := do
  let d := s.leases.directory
  let sel ← Rent.canonicalMutable s paid.selector
  let p ← Policy.read s.leases sel.suffix
  check p.active
  Acquire.reserved p sel owner d.now
  check ((d.rows.find? (·.1 == d.key sel)).isNone) .alreadyExists
  let t ← Acquire.pick p sel (some paid.tier)
  let q ← Rent.makeQuote s.leases sel p t acq.years d.now
  check (q.asset == paid.asset && q.amount ≤ paid.amount)
  let next := storeRecord' d (Acquire.row d target owner controller t q)
  return {s with leases := {s.leases with directory := next}}

theorem persist_eq : Acquire.persist = persist' := by
  funext s target owner controller acq paid
  simp only [Acquire.persist, persist', storeRecord_eq]

def purchase' (a : AccountId) (i : Intent) (acq : Acquisition) (g : Rent.Guard) :
    Prog Ensure.State Unit := do
  let w ← view
  let rw := World.mk w.ledger w.authz w.fam.rent
  readResult (Rent.pinned rw i.target.selector.suffix)
  let (_,q) ← readResult (Acquire.quote w.fam.rent i.target i.owner acq)
  readResult (Rent.guardQuote w.fam.rent.leases q g)
  let controller ← expect (w.fam.controller i.owner) .malformed
  (Rent.charge a q).lift rentLens
  let m ← view
  let s ← readResult (persist' m.fam.rent i.target i.owner controller acq q)
  setFam {m.fam with rent := s}

theorem purchase_eq : purchase = purchase' := by
  funext a i acq g
  simp only [purchase, purchase', persist_eq]

/-- What `exec` runs after it has classified the intent as a new lease. -/
def created (a : AccountId) (i : Intent) (acq : Acquisition) (g : Rent.Guard)
    (w : World Ensure.State) : Prog Ensure.State Unit := do
  require (canEnsure w a i) .unauthorized
  purchase' a i acq g
  repair i

theorem exec_created {a i acq g} {w : World Ensure.State} (h : classify w i = .ok .create) :
    (exec a i acq g).run w = (created a i acq g w).run w := by
  unfold exec created
  simp only [run_bind, run_view, h, readResult, run_pure, purchase_eq]

/-- The classification is a new lease. -/
def createsLease (w : World Ensure.State) (i : Intent) : Bool :=
  match classifyWith (validate' w.fam.dir i.target) w i with
  | .ok d => d == .create
  | .error _ => false

theorem classify_create {w : World Ensure.State} {i : Intent} (hs : i.target.space = "dsp")
    (hc : createsLease w i = true) : classify w i = .ok .create := by
  rw [classify_eq hs]
  unfold createsLease at hc
  split at hc
  next d hd => rw [hd, eq_of_beq hc]
  next => simp at hc

theorem succeeds_created {a i acq g} {w : World Ensure.State} (hs : i.target.space = "dsp")
    (hc : createsLease w i = true) (h : (created a i acq g w).succeeds w = true) :
    (exec a i acq g).succeeds w = true := by
  unfold Prog.succeeds at h ⊢
  rw [exec_created (classify_create hs hc)]
  exact h

end Iroha.Isi.Witness.Account
