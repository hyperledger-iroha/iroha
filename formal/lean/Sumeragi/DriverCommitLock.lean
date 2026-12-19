import Sumeragi.CommitSelection
import Sumeragi.SafetyWitness
import Sumeragi.DriverFileWorker

/-! The fixed-height lock projection of Core::on_qc and the full safety record
emitted before a Commit cast. A PrepareQC is authenticated in this instance,
epoch and height, either directly or by its verified container or formation.
A single Commit share can precede a higher PrepareQC for a different value;
quorum agreement is used only when a CommitQC exists. -/
namespace Sumeragi.DriverCommitLock
open DriverPersistence DriverPipeline DriverRecordOrigin DriverTimeoutRelease

/-- Keep an identity for the entire QC in addition to the fields used for voting. -/
structure Cert where
  candidate : CommitSelection.Candidate
  proofId : Nat
  deriving DecidableEq

def Certified {C : Committee} (h : History C) (q : Cert) :=
  PrepareQC h q.candidate.view.val q.candidate.value

private inductive Comparison where | strict | inclusive
private def Comparison.test : Comparison → Nat → Nat → Bool
  | .strict, x,y => decide (x > y)
  | .inclusive, x,y => decide (x ≥ y)
private def Comparison.rust : Comparison → String
  | .strict => ">"
  | .inclusive => ">="
private def newer := Comparison.strict

/-- After a lock exists, this is the normal-build update for an admitted
PrepareQC. A rejected or wrong-height certificate cannot enter this branch. -/
def install (old incoming : Cert) :=
  if newer.test incoming.candidate.view.val old.candidate.view.val then incoming else old

def installRust := "if self.high_pqc.as_ref().is_none_or(|q| view " ++ newer.rust ++
  " q.view) || cfg!(sumeragi_mutation = \"MS7\") {
    self.high_pqc = Some(c.clone()); self.prune_bodies(); }"

def Extends (a b : Cert) := a.candidate.view.val < b.candidate.view.val ∨ a = b

private theorem Extends.trans {a b d : Cert} (ab : Extends a b) (bd : Extends b d) : Extends a d := by
  rcases ab with ab | rfl <;> rcases bd with bd | rfl
  · exact Or.inl (Nat.lt_trans ab bd)
  · exact Or.inl ab
  · exact Or.inl bd
  · exact Or.inr rfl

theorem installPreserves {C : Committee} {h : History C} {old incoming : Cert}
    (held : Certified h old) (verified : Certified h incoming) :
    Certified h (install old incoming) ∧ Extends old (install old incoming) := by
  by_cases higher : old.candidate.view.val < incoming.candidate.view.val
  · have step : install old incoming = incoming := by simp [install,newer,Comparison.test,higher]
    rw [step]
    exact ⟨verified, Or.inl higher⟩
  · simp [install,newer,Comparison.test,higher,held,Extends]

structure Projection where
  key : Key
  /-- The extra argument identifies the remaining safety record fields. -/
  encode : Nat → Cert → Nat
  decode : Nat → Option Cert
  roundTrip : ∀ x q, decode (encode x q) = some q

/-- A Commit cast begins just after routing its full record and the gated
vote action. Other local actions, body traffic and worker outcomes can
interleave with later verified QC installations and persistence. -/
inductive Trace {C : Committee} (h : History C) (p : Projection) (stored : Entry → Prop)
    (old : Cert) (origin : Nat) (a : DriverBarrier.Action) : Cert → State → Prop where
  | start {s} (prior : Reached stored s) (extra : Nat) (cert : Certified h old)
      (room : s.writes.last + 1 < 2^64) (seq : origin = s.writes.last+1)
      (fresh : ∀ x ∈ s.barrier.held, x.2 ≠ a) :
      Trace h p stored old origin a old (routeHeld (routeRecord s p.key (p.encode extra old)) a).1
  | learn {q s} (past : Trace h p stored old origin a q s) (c : Cert) (verified : Certified h c) :
      Trace h p stored old origin a (install q c) s
  | persist {q s} (past : Trace h p stored old origin a q s) (extra : Nat) (room : s.writes.last+1 < 2^64) :
      Trace h p stored old origin a q (routeRecord s p.key (p.encode extra q))
  | otherKey {q s} (past : Trace h p stored old origin a q s) (k : Key) (other : k ≠ p.key)
      (v : Nat) (room : s.writes.last+1 < 2^64) : Trace h p stored old origin a q (routeRecord s k v)
  | body {q s} (past : Trace h p stored old origin a q s) (height value : Nat) (room : s.writes.last+1 < 2^64) :
      Trace h p stored old origin a q {s with writes := push s.writes (.body height value)}
  | prune {q s} (past : Trace h p stored old origin a q s) (height : Nat) (room : s.writes.last+1 < 2^64) :
      Trace h p stored old origin a q {s with writes := push s.writes (.prune height)}
  | release {q s} (past : Trace h p stored old origin a q s) (height value : Nat) (room : s.writes.last+1 < 2^64) :
      Trace h p stored old origin a q {s with writes := push s.writes (.release height value)}
  | offer {q s} (past : Trace h p stored old origin a q s) (other : DriverBarrier.Action) :
      Trace h p stored old origin a q (routeHeld s other).1
  | poll {q s} (past : Trace h p stored old origin a q s) (now : Time) :
      Trace h p stored old origin a q (DriverPipeline.poll s now).1
  | ok {q s} (past : Trace h p stored old origin a q s) (seq : Nat)
      (write : ∀ e, accepted s.writes seq = some e → stored e) :
      Trace h p stored old origin a q (completeOk s seq).1
  | err {q s} (past : Trace h p stored old origin a q s) (seq : Nat) (w : Write) (now : Time)
      (back : ReturnedWrite s.writes seq w) : Trace h p stored old origin a q (completeErr s seq w now)

private def Source {C : Committee} (h : History C) (p : Projection) (old : Cert) (k : Key) (v : Nat) :=
  k = p.key → ∃ next, p.decode v = some next ∧ Certified h next ∧ Extends old next

private theorem sources {C : Committee} {h : History C} {p stored old origin a q s}
    (tr : Trace h p stored old origin a q s) :
    After stored p.key origin (· = a) (Source h p old) s ∧ Certified h q ∧ Extends old q := by
  induction tr with
  | start prior extra cert room seq fresh =>
    have same : Extends old old := Or.inr rfl
    have src : Source h p old p.key (p.encode extra old) := fun _ => ⟨old,p.roundTrip ..,cert,same⟩
    exact ⟨.offer (.start prior _ src seq room fresh) _,cert,same⟩
  | learn _ c verified ih =>
    obtain ⟨cert,kept⟩ := installPreserves ih.2.1 verified
    exact ⟨ih.1,cert,ih.2.2.trans kept⟩
  | persist _ extra room ih =>
    exact ⟨.record ih.1 _ _ (fun _ => ⟨_,p.roundTrip ..,ih.2⟩) room,ih.2⟩
  | otherKey _ k other v room ih => exact ⟨.record ih.1 k v (fun eq => (other eq).elim) room,ih.2⟩
  | body _ height value room ih => exact ⟨.body ih.1 height value room,ih.2⟩
  | prune _ height room ih => exact ⟨.prune ih.1 height room,ih.2⟩
  | release _ height value room ih => exact ⟨.release ih.1 height value room,ih.2⟩
  | offer _ a ih => exact ⟨.offer ih.1 a,ih.2⟩
  | poll _ now ih => exact ⟨.poll ih.1 now,ih.2⟩
  | ok _ seq write ih => exact ⟨.ok ih.1 seq write,ih.2⟩
  | err _ seq w now back ih => exact ⟨.err ih.1 seq w now back,ih.2⟩

/-- For a released occurrence, the newest same-key receipt has a certified
lock at the Commit cast view or higher. At an equal view it retains the
entire original QC. After quorum commitment every such lock agrees on both
the block hash and execution result, including at higher views. -/
theorem releasedLock {C : Committee} {h : History C} {p stored old origin a q s}
    (tr : Trace h p stored old origin a q s) {seq}
    (ack : ∀ e, accepted s.writes seq = some e → stored e) (released : a ∈ (completeOk s seq).2) :
    ∃ n contents next, origin ≤ n ∧ lastFile p.key (completeOk s seq).1.receipts = some ⟨n,.record p.key contents⟩ ∧
      stored ⟨n,.record p.key contents⟩ ∧ p.decode contents = some next ∧ Certified h next ∧
      old.candidate.view ≤ next.candidate.view ∧ (old.candidate.view = next.candidate.view → next = old) ∧
      (HonestRules h → CommitQC h old.candidate.view.val old.candidate.value →
        next.candidate.value = old.candidate.value) := by
  obtain ⟨n,contents,lo,file,written,src⟩ := receiptSource (sources tr).1 rfl (.released seq ack released)
  obtain ⟨next,decoded,cert,extends'⟩ := src rfl
  have bound : old.candidate.view.val ≤ next.candidate.view.val := by
    rcases extends' with gt | rfl
    · exact Nat.le_of_lt gt
    · exact Nat.le_refl _
  refine ⟨n,contents,next,lo,file,written,decoded,cert,bound,?_,?_⟩
  · intro same
    rcases extends' with gt | rfl
    · rw [same] at gt; exact (Nat.lt_irrefl _ gt).elim
    · rfl
  · exact fun rules qc => (preparedAfterCommit rules qc bound cert).symm

/-- A concrete four-validator execution admits a Commit and a subsequent
higher-view PrepareQC for the same value. A distinct certificate identity at
the *same* view cannot replace the installed lock even with valid signatures. -/
theorem crossViewExample :
    ∃ (C : Committee) (h : History C) (x : Value), HonestRules h ∧ CommitQC h 0 x ∧
      Certified h ⟨⟨1,x⟩,27⟩ ∧ install ⟨⟨0,x⟩,8⟩ ⟨⟨1,x⟩,27⟩ = ⟨⟨1,x⟩,27⟩ ∧
      install ⟨⟨1,x⟩,27⟩ ⟨⟨1,x⟩,32⟩ = ⟨⟨1,x⟩,27⟩ := by
  obtain ⟨C,h,x,_,_,rules,first,second⟩ := SafetyWitness.twoCommitViews
  exact ⟨C,h,x,rules,first,second.honestPrepare rules,rfl,rfl⟩

end Sumeragi.DriverCommitLock
