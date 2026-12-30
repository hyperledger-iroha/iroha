import Iroha.Isi.Registry.MetadataCommon

/-! Canonical moderation policy and appeal validation used by definition retention.
Fields that only enter a hash are retained in the typed hash input. -/
namespace Iroha.Isi.Registry.LifecycleModeration

def grace : Nat := 86400000
def bound (n a b : Nat) : Bool := a ≤ n && n ≤ b

def identifier (s : String) : Bool :=
  !s.isEmpty && s.utf8ByteSize ≤ 256 && s.toList.all
    (fun c => c.toNat < 128 && (c.isAlphanum || "-_.:/@".toList.contains c))

def uri (u : Option String) : Bool :=
  u.all fun s => !s.isEmpty && s.utf8ByteSize ≤ 2048 && s.toList.all (fun c => 32 < c.toNat && c.toNat < 127)

/-- Accounts compared by `to_string()` are represented by their canonical address spelling. -/
abbrev Address := String
def ordered (xs : List String) : Bool := (xs.zip xs.tail).all (fun (x,y) => x < y)

structure Policy where
  version : Nat
  revision : Nat
  previous : Option Nat
  currency : AssetDefId
  bond : Nat
  slashBps : Nat
  graceMs : Nat
  escrow : AccountId
  slash : AccountId
  panel : Nat
  candidates : Nat
  waitlist : Nat
  exclusions : Nat
  window : Nat
  challenges : Nat
  missingPenalty : Nat
  unrevealedPenalty : Nat

def Policy.valid (p : Policy) : Bool :=
  p.version == 1 && p.revision != 0 && (if p.revision == 1 then p.previous.isNone else p.previous.any (· != 0)) &&
  p.bond == 150 * 10^maxScale && p.slashBps == 2500 && p.graceMs == grace &&
  bound p.panel 1 128 && bound p.candidates p.panel 1024 && p.waitlist ≤ 128 && bound p.exclusions 1 256 &&
  bound p.window (grace + 1) (90 * grace) && bound p.challenges 1 128 &&
  bound p.missingPenalty 1 1000000 && bound p.unrevealedPenalty 1 1000000

structure Deadlines where
  commit : Nat
  submit : Nat
  resolve : Nat
  reveal : Nat

def Deadlines.valid (t : Deadlines) : Bool :=
  t.commit < t.submit && t.resolve == t.submit + grace && t.resolve < t.reveal

structure Intake where
  version : Nat
  caseId : String
  round : String
  finance : String
  reference : String
  appellant : Address
  decisionDigest : Nat
  proofDigest : Nat
  evidence : Nat
  deposit : Nat
  policyDigest : Nat
  evidenceUri : Option String
  panel : Nat
  waitlist : Nat
  quorum : Nat
  excluded : List Address
  registration : Nat
  acceptance : Nat
  deadlines : Deadlines

def Intake.valid (i : Intake) : Bool :=
  i.version == 1 && [i.caseId,i.round,i.finance,i.reference].all identifier &&
  [i.decisionDigest,i.proofDigest,i.evidence,i.deposit,i.policyDigest].all (· != 0) &&
  uri i.evidenceUri && bound i.panel 1 128 && i.waitlist ≤ 128 && bound i.quorum 1 i.panel &&
  bound i.excluded.length 1 256 && ordered i.excluded && i.excluded.contains i.appellant &&
  i.registration < i.acceptance && i.acceptance < i.deadlines.commit && i.deadlines.valid

structure Snapshot where
  issuerPolicy : Nat
  commitmentRoot : Nat
  revocationRoot : Nat
  auditHead : Nat
  commitmentVersion : Nat
  revocationVersion : Nat
  auditSequence : Nat
  captureTime : Nat

def Snapshot.valid (s : Snapshot) : Bool :=
  [s.issuerPolicy,s.commitmentRoot,s.revocationRoot,s.auditHead,s.commitmentVersion,
    s.revocationVersion,s.auditSequence,s.captureTime].all (· != 0)

structure Anchor where
  height : Nat
  hash : Nat
  time : Nat

structure Selection where
  randomness : Nat
  seed : Nat
  sortition : Nat
  jurors : List Address
  waitlist : List Address
  selectedAt : Nat

inductive Status where | registering | awaiting | ballot | insufficient | exhausted | finalized

structure Appeal where
  intake : Intake
  policy : Policy
  snapshot : Snapshot
  submittedBy : Address
  intakeDigest : Nat
  snapshotDigest : Nat
  submittedAt : Nat
  anchor : Option Anchor
  eligible : List Address
  accepted : List Address
  selection : Option Selection
  replacements : List (Address × Address)
  status : Status
  activated : Option Nat
  finalized : Option Nat

structure Hashes where
  policy : Policy → Option Nat
  intake : Intake → Option Nat
  snapshot : Snapshot → Option Nat
  seed : Nat → Nat → Nat → Nat
  sortition : Nat → Nat → List Address → List Address → Nat → Nat
  roster : List Address → Nat → Nat

def selectionValid (h : Hashes) (a : Appeal) : Bool :=
  match a.selection with
  | none => a.accepted.isEmpty && a.replacements.isEmpty
  | some s =>
    s.randomness != 0 && a.anchor.any (fun b => s.randomness == b.hash && b.time ≤ s.selectedAt) &&
    s.seed != 0 && s.seed == h.seed a.intakeDigest a.snapshotDigest s.randomness &&
    s.jurors.length == a.intake.panel && s.waitlist.length ≤ a.intake.waitlist &&
    s.jurors.Nodup && s.waitlist.Nodup && s.jurors.all (!s.waitlist.contains ·) &&
    (s.jurors ++ s.waitlist).all a.eligible.contains &&
    a.intake.registration < s.selectedAt && s.selectedAt ≤ a.intake.acceptance &&
    s.sortition == h.sortition a.snapshotDigest s.seed s.jurors s.waitlist a.intake.quorum &&
    a.accepted.all s.jurors.contains

def lifecycle (a : Appeal) : Bool :=
  let missing := a.selection.elim [] (fun s => s.jurors.filter (!a.accepted.contains ·))
  let reserve := a.selection.elim [] Selection.waitlist
  let matched := a.replacements == missing.zip reserve
  let exhausted := a.selection.isSome && missing.length > reserve.length
  match a.status with
  | .registering => a.selection.isNone && a.accepted.isEmpty && a.replacements.isEmpty &&
      a.activated.isNone && a.finalized.isNone
  | .awaiting => a.selection.isSome && a.replacements.isEmpty && a.activated.isNone && a.finalized.isNone
  | .ballot => a.selection.isSome && !exhausted && matched &&
      a.activated.any (fun t => a.intake.acceptance < t && t < a.intake.deadlines.commit) && a.finalized.isNone
  | .insufficient => a.selection.isNone && a.anchor.isSome && a.activated.isNone && a.finalized.isNone
  | .exhausted => a.selection.isSome && exhausted && matched && a.activated.isNone && a.finalized.isNone
  | .finalized => a.selection.isSome && !exhausted && matched && a.activated.isSome &&
      a.finalized.any (fun t => a.intake.deadlines.reveal < t && a.activated.any (· < t))

def Appeal.valid (a : Appeal) (h : Hashes) (caseId round : String) : Bool :=
  let i := a.intake
  i.valid && a.policy.valid && a.snapshot.valid && h.intake i == some a.intakeDigest &&
    h.snapshot a.snapshot == some a.snapshotDigest &&
    i.caseId == caseId && i.round == round && i.appellant == a.submittedBy &&
    h.policy a.policy == some i.policyDigest && a.submittedAt != 0 && a.submittedAt == a.snapshot.captureTime &&
    a.submittedAt < i.registration && a.anchor.all (fun b => b.height != 0 && b.hash != 0 && i.registration < b.time) &&
    a.eligible.length ≤ a.policy.candidates && ordered a.eligible && ordered a.accepted &&
    a.eligible.all (!i.excluded.contains ·) && a.accepted.all a.eligible.contains && selectionValid h a &&
    (a.replacements.map Prod.fst).Nodup && (a.replacements.map Prod.snd).Nodup &&
    a.replacements.all (fun (x,y) => x != y && a.selection.any (fun s => s.jurors.contains x && s.waitlist.contains y)) &&
    lifecycle a

end Iroha.Isi.Registry.LifecycleModeration
