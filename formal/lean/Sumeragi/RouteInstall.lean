import Sumeragi.RouteCertificate
import Sumeragi.TipWindow
import Sumeragi.RouteOrigin

/-! Certificate inputs at the commit and recovery calls. Peer delivery starts
after the intake handler has dispatched a QC. Sync starts at the current
buffer head. R5 starts with records returned by R1. The scheduled committee,
verified round attachments, body custody and cache projection are inputs. -/
namespace Sumeragi.RouteInstall

open CommitInstall (State Tip Env Installed Applied)
open RouteCertificate (Packet Validator Binds)
open RouteOrigin (Trust Authenticated Reached)
open VotePool (QC)
open VotePoolAgreement (Domain)

inductive Peer where | wire | parent | status
  deriving DecidableEq

def Peer.via : Peer → CommitInstall.Via
  | .wire => .qc
  | .parent => .parentQC
  | .status => .status

theorem Peer.untrusted (source : Peer) : source.via.trusted = false := by cases source <;> rfl

variable {c : Committee} {h : History c} {d : Domain}

def peer (env : Env) (s : State) (v : Validator c d) (source : Peer)
    (awaiting active : Bool) (p : Packet) :=
  CommitInstall.commitHeight env s awaiting d.height source.via (v.cached active p) p.qc

structure SyncEntry where
  packet : Packet
  parent : Value
  headerEpoch : Nat

/-- Use the original carrier's QC. Deferred donors change acquisition only.
A missing body stops this pass before commit_height. The current height check
is repeated by commit_height on the trusted sync route. -/
def sync (env : Env) (s : State) (v : Validator c d) (awaiting halted : Bool)
    (e : SyncEntry) : Option Installed := do
  guard (!awaiting && !halted && d.height == TipWindow.sat s.tip.height 1)
  guard (e.parent == s.tip.value && e.headerEpoch == d.epoch && v.accept e.packet)
  guard ((s.blocks e.packet.qc.fields.value.blockHash).isSome)
  CommitInstall.commitHeight env s awaiting d.height .sync false e.packet.qc

/-- Projections of records that passed R1, in their per-key iteration order. -/
structure Record where
  height : UInt64
  parent : Option Packet
  hasRoundCerts : Bool
  roundConfigPresent : Bool
  roundVerified : Bool

def candidate (records : List (Option Record)) (tip : UInt64) : Option Record := do
  let target ← AppliedNotice.ahead tip 2
  records.findSome? (fun r => r.filter (fun x => x.height == target))

/-- Installation projection only. Both a skipped recommit and an error
produce no installation. R1 has already bound record.instance to the node. -/
def restart (env : Env) (s : State) (v : Validator c d) (nextConfig : Bool)
    (records : List (Option Record)) : Option (Packet × Installed) := do
  let r ← candidate records s.tip.height
  guard ((r.roundConfigPresent || !r.hasRoundCerts) && r.roundVerified && nextConfig)
  let p ← r.parent
  let applied ← CommitInstall.recommit env s (some p.qc) v.covers
    (fun _ => RouteCertificate.verify c d v.backend p)
  return (p,applied)

/-- Each constructor is a reached Rust installation in this domain. Sync
and R5 supply their own independent authentication before bypassing the
ordinary peer-cache gate. -/
inductive Route (h : History c) (d : Domain) (env : Env) (s : State) : QC → Installed → Prop where
  | formed (f : VoteOrigin.Formation h d) (site : CertifiedApply.Site f)
      (state : site.state = s) (owner : site.env = env) : Route h d env s f.qc site.installed
  | received (v : Validator c d) (reached : Reached) (trust : Trust v h reached) (source : Peer)
      (awaiting active : Bool) (p : Packet) (binds : Binds v.cache p)
      (seen : RouteCertificate.hit v.cache p = false →
        reached (RouteCertificate.keys c p) (VotePreimage.encode p.fields) p.signature) {result}
      (installed : peer env s v source awaiting active p = some result) : Route h d env s p.qc result
  | buffered (v : Validator c d) (reached : Reached) (trust : Trust v h reached) (awaiting halted : Bool)
      (e : SyncEntry) (binds : Binds v.cache e.packet)
      (seen : RouteCertificate.hit v.cache e.packet = false →
        reached (RouteCertificate.keys c e.packet) (VotePreimage.encode e.packet.fields) e.packet.signature)
      {result} (installed : sync env s v awaiting halted e = some result) : Route h d env s e.packet.qc result
  | restored (v : Validator c d) (reached : Reached) (trust : Trust v h reached) (nextConfig : Bool)
      (next : d.height.toNat = s.tip.height.toNat + 1) (records : List (Option Record)) {p result}
      (seen : reached (RouteCertificate.keys c p) (VotePreimage.encode p.fields) p.signature)
      (installed : restart env s v nextConfig records = some (p,result)) : Route h d env s p.qc result

theorem Route.provenance {env s q result} (r : Route h d env s q result) :
    d.matches q.fields ∧ q.fields.kind = .commit ∧ HonestCommitQC h q.fields.view.toNat q.fields.value ∧
    result = CommitInstall.install env s q := by
  have finish {q : QC} (auth : Authenticated h d q) (kind : q.fields.kind = .commit) :
      d.matches q.fields ∧ q.fields.kind = .commit ∧ HonestCommitQC h q.fields.view.toNat q.fields.value := by
    exact ⟨auth.1,kind,by simpa [VotePoolAgreement.event,kind,HonestCommitQC] using auth.2⟩
  cases r with
  | formed f site same owner =>
    obtain ⟨dom,kind,cert⟩ := finish (RouteOrigin.formed f) site.kind
    exact ⟨dom,kind,cert,by rw [← same,← owner]; rfl⟩
  | received v reached trust source awaiting active p binds seen installed =>
    obtain ⟨_,kind,height,passed,eq⟩ := CommitInstall.commits_iff.mp installed
    rw [source.untrusted] at passed
    have auth := trust.fromCache binds height seen (passed.resolve_left (by decide))
    exact ⟨auth.1,kind,(finish auth kind).2.2,eq⟩
  | buffered v reached trust awaiting halted e binds seen installed =>
    simp only [sync,guard] at installed
    split at installed <;> try contradiction
    split at installed <;> try contradiction
    rename_i link
    split at installed <;> try contradiction
    obtain ⟨_,kind,height,_,eq⟩ := CommitInstall.commits_iff.mp installed
    have auth := trust.accepted binds height seen (Bool.and_eq_true_iff.mp link).2
    exact ⟨auth.1,kind,(finish auth kind).2.2,eq⟩
  | restored v reached trust cfg next records seen installed =>
    cases rec : candidate records s.tip.height with
    | none => simp [restart,rec] at installed
    | some record =>
      cases parent : record.parent with
      | none =>
        simp [restart,rec,parent,guard] at installed
      | some packet =>
        cases out : CommitInstall.recommit env s (some packet.qc) v.covers
            (fun _ => RouteCertificate.verify c d v.backend packet) with
        | none =>
          simp [restart,rec,parent,out,guard] at installed
        | some recovered =>
          simp [restart,rec,parent,out,guard] at installed
          split at installed <;> try contradiction
          simp only [Option.bind_some,Option.some.injEq,Prod.mk.injEq] at installed
          obtain ⟨rfl,rfl⟩ := installed
          obtain ⟨qc,eq,kind,height,_,valid,same⟩ := CommitInstall.recommit_iff.mp out
          cases eq
          have auth := trust.direct (UInt64.toNat_inj.mp (height.trans next.symm)) seen valid
          exact ⟨auth.1,kind,(finish auth kind).2.2,same⟩

theorem agreement {env₁ env₂ s₁ s₂ q₁ q₂ a b} (rules : HonestMemberRules h)
    (left : Route h d env₁ s₁ q₁ a) (right : Route h d env₂ s₂ q₂ b) :
    a.tip.value = b.tip.value := by
  obtain ⟨_,_,cert₁,rfl⟩ := left.provenance
  obtain ⟨_,_,cert₂,rfl⟩ := right.provenance
  exact honestAgreement rules cert₁ cert₂

/-- One authenticated authority prefix fixes the committee, epoch and signing
history at each height. Its native reconstruction is an external interface. -/
structure Schedule where
  committee : UInt64 → Committee
  history : (height : UInt64) → History (committee height)
  instanceId : Nat
  epoch : UInt64 → Nat

def Schedule.domain (a : Schedule) (k : UInt64) : Domain := ⟨a.instanceId,a.epoch k,k⟩

def after (s : State) (tip : Tip) (r : CommitInstall.Result) : State :=
  {s with tip, pending := r.pending, blocks := r.blocks}

private theorem partition (blocks : CommitInstall.Store) (pending : List CommitInstall.Entry) :
    let r := CommitInstall.flush blocks pending
    pending.map CommitInstall.Entry.qc = r.emitted.map Applied.qc ++ r.pending.map CommitInstall.Entry.qc := by
  obtain ⟨pre,split,output,_⟩ := CommitInstall.flushSafety blocks pending
  have ids := congrArg (List.map CommitInstall.Entry.qc) split
  simp only [List.map_append,List.map_map] at ids
  dsimp only
  rw [output,List.map_map]
  exact ids

/-- The cumulative installation and delivery logs are outputs of the
constructors. A route appends one certified entry. A body event may flush
a prefix without installing. A change of the held store can stutter. -/
inductive Run (a : Schedule) : State → List QC → List Applied → Prop where
  | boot (tip : Tip) (blocks : CommitInstall.Store) : Run a ⟨tip,[],blocks⟩ [] []
  | install {s qs jobs env q result} (prior : Run a s qs jobs) (custody : CommitInstall.Stored (fun _ => True) s.blocks) (k : UInt64)
      (via : Route (a.history k) (a.domain k) env s q result) :
      Run a (after s result.tip result.result) (qs ++ [q]) (jobs ++ result.result.emitted)
  | flush {s qs jobs} (prior : Run a s qs jobs) (blocks : CommitInstall.Store)
      (custody : CommitInstall.Stored (fun _ => True) blocks) :
      Run a (after s s.tip (CommitInstall.flush blocks s.pending)) qs
        (jobs ++ (CommitInstall.flush blocks s.pending).emitted)
  | store {s qs jobs} (prior : Run a s qs jobs) (blocks : CommitInstall.Store) :
      Run a {s with blocks} qs jobs

/-- The same QC cannot disappear between install and dispatch, or pass an
older QC, regardless of how many flushes stop for missing/mismatched bodies. -/
theorem Run.fifo {a s qs jobs} (r : Run a s qs jobs) :
    qs = jobs.map Applied.qc ++ s.pending.map CommitInstall.Entry.qc := by
  induction r with
  | boot => rfl
  | @install s qs jobs env q result prior custody k via ih =>
    obtain ⟨_,_,_,rfl⟩ := via.provenance
    have part := partition s.blocks (s.pending ++ [CommitInstall.Entry.forQC s.tip q])
    simp only [List.map_append, List.map_singleton] at part
    rw [ih,List.append_assoc]
    simp only [List.map_append,List.append_assoc,after,CommitInstall.install]
    exact congrArg (jobs.map Applied.qc ++ ·) part
  | @flush s qs jobs prior blocks custody ih =>
    rw [ih,partition blocks s.pending]
    simp [after,List.append_assoc]
  | store _ _ ih => exact ih

private def EntryBound (e : CommitInstall.Entry) :=
  e.height = e.qc.fields.height ∧ e.blockHash = e.qc.fields.value.blockHash

def BodyBound (job : Applied) :=
  job.body.height = job.qc.fields.height ∧ job.body.hash = job.qc.fields.value.blockHash

private theorem flushed {pending blocks} (custody : CommitInstall.Stored (fun _ => True) blocks)
    (bound : ∀ e ∈ pending, EntryBound e) :
    (∀ e ∈ (CommitInstall.flush blocks pending).pending, EntryBound e) ∧
    (∀ job ∈ (CommitInstall.flush blocks pending).emitted, BodyBound job) := by
  obtain ⟨pre,part,_,_⟩ := CommitInstall.flushSafety blocks pending
  constructor
  · intro e member
    exact bound e (by rw [part]; exact List.mem_append_right _ member)
  · intro job emitted
    obtain ⟨e,mem,same,hash,height,_,_⟩ := CommitInstall.emittedBody custody emitted
    obtain ⟨h,b⟩ := bound e mem
    exact ⟨height.trans (same ▸ h),hash.trans (same ▸ b)⟩

private theorem Run.bound {a s qs jobs} (r : Run a s qs jobs) :
    (∀ e ∈ s.pending, EntryBound e) ∧ (∀ job ∈ jobs, BodyBound job) := by
  have extend {jobs next : List Applied}
      (before : ∀ j ∈ jobs, BodyBound j) (extra : ∀ j ∈ next, BodyBound j) :
      ∀ j ∈ jobs ++ next, BodyBound j := by
    intro j member
    exact (List.mem_append.mp member).elim (before j) (extra j)
  induction r with
  | boot => simp
  | @install s qs jobs env q result prior custody k via ih =>
    obtain ⟨_,_,_,rfl⟩ := via.provenance
    have bound : ∀ e ∈ s.pending ++ [CommitInstall.Entry.forQC s.tip q], EntryBound e := by
      intro e member
      rcases List.mem_append.mp member with old | fresh
      · exact ih.1 e old
      · obtain rfl := List.mem_singleton.mp fresh
        exact ⟨rfl,rfl⟩
    obtain ⟨pending,sent⟩ := flushed custody bound
    exact ⟨pending,extend ih.2 sent⟩
  | flush prior blocks custody ih =>
    obtain ⟨pending,sent⟩ := flushed custody ih.1
    exact ⟨pending,extend ih.2 sent⟩
  | store _ _ ih => exact ih

theorem Run.bodyBound {a s qs jobs} (r : Run a s qs jobs) {job : Applied} (out : job ∈ jobs) :
    BodyBound job := r.bound.2 job out

theorem Run.certificates {a s qs jobs} (r : Run a s qs jobs) :
    ∀ q ∈ qs, (a.domain q.fields.height).matches q.fields ∧ q.fields.kind = .commit ∧
      HonestCommitQC (a.history q.fields.height) q.fields.view.toNat q.fields.value := by
  induction r with
  | boot => simp
  | install prior custody k via ih =>
    intro q member
    obtain old | singleton := List.mem_append.mp member
    · exact ih q old
    obtain rfl := List.mem_singleton.mp singleton
    obtain ⟨domain,kind,cert,_⟩ := via.provenance
    have same : q.fields.height = k := domain.2.2
    rw [same]
    exact ⟨domain,kind,cert⟩
  | flush _ _ _ ih | store _ _ ih => exact ih

theorem Run.emitted {a s qs jobs} (r : Run a s qs jobs) {job : Applied} (out : job ∈ jobs) :
    (a.domain job.qc.fields.height).matches job.qc.fields ∧ job.qc.fields.kind = .commit ∧
    HonestCommitQC (a.history job.qc.fields.height) job.qc.fields.view.toNat job.qc.fields.value := by
  apply r.certificates
  rw [r.fifo]
  exact List.mem_append_left _ (List.mem_map.mpr ⟨job,out,rfl⟩)

theorem emittedAgreement {a s₁ s₂ qs₁ qs₂ jobs₁ jobs₂} (left : Run a s₁ qs₁ jobs₁) (right : Run a s₂ qs₂ jobs₂)
    {x y : Applied} (emitsX : x ∈ jobs₁) (emitsY : y ∈ jobs₂)
    (same : x.qc.fields.height = y.qc.fields.height)
    (rules : HonestMemberRules (a.history y.qc.fields.height)) : x.qc.fields.value = y.qc.fields.value := by
  have cert := (left.emitted emitsX).2.2
  rw [same] at cert
  exact honestAgreement rules cert (right.emitted emitsY).2.2

def rustRules : List (String × String) := [
  ("routeSyncCheck", r#"let linked = cfg!(sumeragi_mutation = "MS22")
                || (header.parent_hash == self.tip.block_hash
                    && header.parent_result == self.tip.result
                    && header.epoch == self.cfg.epoch.id);
            #[cfg(not(sumeragi_mutation = "MS15"))]
            let committee = &self.cfg.committee;
            #[cfg(sumeragi_mutation = "MS15")]
            let committee = &(self.config(self.tip.height).unwrap_or(&self.cfg)).committee;
            let verified = self
                .cert_cache
                .contains(&entry.commit_qc.digest(&*self.crypto))
                || crate::crypto::Verifier::new(
                    &*self.crypto,
                    &self.instance,
                    &self.cfg.epoch.id,
                    committee,
                )
                .verify_qc(&entry.commit_qc)
                .is_ok();
            if !linked || !verified {
                self.sync.buffer.clear();
                self.sync.buffer_bytes = 0;
                return;
            }"#),
  ("routeRecommitCandidate", r#"pub fn recommit_candidate(
    records: &[Option<SafetyRecord>],
    tip_height: u64,
) -> Option<&SafetyRecord> {
    let target = tip_height.checked_add(2)?;
    records
        .iter()
        .flatten()
        .find(|record| record.height == target)
}"#),
  ("routeRestoreCandidate", r#"if let Some(record) = recommit_candidate(&records, t)
            && (self.config(record.height).is_some()
                || !Self::record_has_round_certificates(record))
        {
            if !self.record_round_certificates_verify(record) {
                return self.halt(HaltReason::SafetyRecordInconsistent);
            }
            #[cfg(not(sumeragi_mutation = "MS15"))]
            let config_height = t.saturating_add(1);
            #[cfg(sumeragi_mutation = "MS15")]
            let config_height = t;
            let Some(config) = self.config(config_height) else {
                return self.halt(HaltReason::SafetyRecordInconsistent);
            };
            match check_recommit(&*self.crypto, &config.committee, &config.epoch, t, record) {
                Ok(qc) => {
                    let qc = qc.clone();
                    self.install_commit(qc);
                    if self.halted.is_some() {
                        return;
                    }
                }
                Err(reason) => return self.halt(reason),
            }
        }"#),
  ("routeRecommit", r#"pub fn check_recommit<'a>(
    crypto: &dyn Crypto,
    committee_next: &Committee,
    epoch_next: &EpochConfig,
    tip_height: u64,
    record: &'a SafetyRecord,
) -> Result<&'a Qc, HaltReason> {
    let qc = record
        .parent_commit_qc
        .as_ref()
        .ok_or(HaltReason::SafetyRecordInconsistent)?;
    let valid = qc.kind == VoteKind::Commit
        && Some(qc.height) == tip_height.checked_add(1)
        && epoch_next.contains(qc.height)
        && (cfg!(sumeragi_mutation = "MS32a")
            || crate::crypto::Verifier::new(
                crypto,
                &record.instance,
                &epoch_next.id,
                committee_next,
            )
            .verify_qc(qc)
            .is_ok());
    valid
        .then_some(qc)
        .ok_or(HaltReason::SafetyRecordInconsistent)
}"#)
]

end Sumeragi.RouteInstall
