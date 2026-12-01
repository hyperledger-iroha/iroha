import Iroha.Isi.Registry.MultisigIdentity

/-! Shared native multisig record and reverse signatory-index writes used by all three
controller mutations and by registration. Membership is decoded from the previous bytes,
then removed or inserted by subject. Empty postings are physically removed. -/
namespace Iroha.Isi.Registry.MultisigPersistence
open Metadata
open Multisig (Bytes)
open MultisigIdentity (Row Names AccountSpec)

structure Codecs extends MultisigIdentity.Codecs where
  encodeRow : Row → Option Bytes
  encodeSpec : AccountSpec → Bytes
  encodeHome : Option Nat → Bytes
  postingKey : AccountId → Nat
  decodePosting : Bytes → Option (List AccountId)
  encodePosting : List AccountId → Option Bytes

structure State where
  names : Names
  postings : Nat → Option Bytes

def members (r : Option Row) := (r.toList.flatMap (fun x => x.spec.members.map Prod.fst)).eraseDups

def keys (old : Option Row) (next : Row) :=
  ((members old ++ members (some next)).eraseDups).mergeSort (fun a b => a.id ≤ b.id)

def atPosting (c : Codecs) (s : State) (a : AccountId) : Option (List AccountId) :=
  match s.postings (c.postingKey a) with
  | none => some []
  | some bytes => c.decodePosting bytes

def edited (old : Option Row) (next : Row) (a : AccountId) (prior : List AccountId) : List AccountId :=
  let removed := if (members old).contains a then prior.filter (fun x => some x != old.map Row.account) else prior
  (if (members (some next)).contains a then next.account :: removed else removed).eraseDups.mergeSort
    (fun x y => x.id ≤ y.id)

def result (c : Codecs) (s : State) (old : Option Row) (next : Row) (a : AccountId) :=
  edited old next a ((atPosting c s a).getD [])

def postingChecks (c : Codecs) (s : State) (old : Option Row) (next : Row) (a : AccountId) : Guards :=
  let row := result c s old next a
  [((atPosting c s a).isSome,.malformed)] ++ if row.isEmpty then [] else [((c.encodePosting row).isSome,.malformed)]

def post (c : Codecs) (s : State) (old : Option Row) (next : Row) (a : AccountId) : State :=
  let r := result c s old next a
  {s with postings := put s.postings (c.postingKey a) (if r.isEmpty then none else c.encodePosting r)}

def sync (c : Codecs) (old : Option Row) (next : Row) : List AccountId → Prog State Unit
  | [] => pure ()
  | a :: rest => do
    let w ← view
    checks (postingChecks c w.fam old next a)
    setFam (post c w.fam old next a)
    sync c old next rest

def CanSync (c : Codecs) (old : Option Row) (next : Row) : List AccountId → State → Prop
  | [], _ => True
  | a :: rest, s => (∀ g ∈ postingChecks c s old next a, g.1 = true) ∧ CanSync c old next rest (post c s old next a)

def image (c : Codecs) (old : Option Row) (next : Row) (ls : List AccountId) (s : State) :=
  ls.foldl (fun t a => post c t old next a) s

theorem sync_ok (c old next ls) (w w' : World State) {u : Unit} :
    (sync c old next ls).run w = .ok (u,w') ↔ CanSync c old next ls w.fam ∧
    w' = {w with fam := image c old next ls w.fam} := by
  cases u
  induction ls generalizing w with
  | nil => isi_ok [sync, CanSync, image, List.foldl]
  | cons a rest ih => isi_ok [sync, CanSync, image, List.foldl, checks_ok, ih]

def record (c : Codecs) (s : State) (next : Row) : State :=
  let n := s.names
  {s with names := {n with rows := put n.rows (c.stateKey next.account) (c.encodeRow next)
                           metadataSpec := put n.metadataSpec next.account (some (c.encodeSpec next.spec))
                           metadataHome := put n.metadataHome next.account (some (c.encodeHome next.home))}}

def persist (c : Codecs) (old : Option Row) (next : Row) : Prog State Unit := do
  let w ← view
  require (w.ledger.account next.account) .notFound
  require (c.encodeRow next).isSome .malformed
  setFam (record c w.fam next)
  sync c old next (keys old next)

theorem persist_ok (c old next) (w w' : World State) {u : Unit} :
    (persist c old next).run w = .ok (u,w') ↔
      w.ledger.account next.account = true ∧ (c.encodeRow next).isSome = true ∧
      CanSync c old next (keys old next) (record c w.fam next) ∧
      w' = {w with fam := image c old next (keys old next) (record c w.fam next)} := by
  cases u; isi_ok [persist,sync_ok]

theorem sync_within (c old next ls) : (sync c old next ls).Within Effects.tables := by
  induction ls with
  | nil => exact Prog.Within.pure _
  | cons a rest ih => unfold sync; effects [checks_within, ih]

theorem persist_within (c old next) : (persist c old next).Within Effects.tables := by
  unfold persist; effects [sync_within]

/-- A signer listed on the new row gains exactly that membership. The previous owner is
removed only for its own former signer; every unrelated membership survives. -/
theorem exact_posting (old : Option Row) (next : Row) (a owner : AccountId) (prior : List AccountId) :
    owner ∈ edited old next a prior ↔
      (a ∈ members (some next) ∧ owner = next.account) ∨
      (owner ∈ prior ∧ (a ∉ members old ∨ some owner ≠ old.map Row.account)) := by
  by_cases h1 : a ∈ members old <;> by_cases h2 : a ∈ members (some next) <;> simp [edited,h1,h2]

end Iroha.Isi.Registry.MultisigPersistence
