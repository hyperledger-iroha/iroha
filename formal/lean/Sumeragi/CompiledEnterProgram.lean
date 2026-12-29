import Sumeragi.HeightResume

/-! Generated from the reducer MIR. Control flow and projection of normal-return effects. -/
namespace Sumeragi.CompiledEnter

def contains (epoch : AppliedNotice.Epoch) (target : UInt64) : Bool :=
  (if (epoch.first ≤ target) then (if (target ≤ epoch.last) then (epoch.first < epoch.last) else false) else false)

inductive Gate where
  | wait | panic | admitted
  deriving DecidableEq, Repr

def gate (applied genesis target : UInt64) (slot : Option AppliedNotice.Slot) : Gate :=
  match slot with
  | some (.ready c) =>
    let epoch := c.epoch
    (if contains epoch target then (if genesis < epoch.first then (if applied.toNat < epoch.first.toNat - 1 then .wait else (if target ≤ TipWindow.sat applied 2 then .admitted else .panic)) else (if target ≤ TipWindow.sat applied 2 then .admitted else .panic)) else .wait)
  | _ => .wait

inductive Op where
  | write (field value : String)
  | call (name : String)
  | panic
  deriving DecidableEq, Repr

def entryOps (sameParent hasTopology halted hasRestore : Bool) : List Op :=
  ((if sameParent then ([.write "hint" "currentHint", .write "awaiting" "false", .write "height" "target", .write "view" "0", .call "reset_view", .write "late_entry" "late", .write "timeout_view" "none", .write "proposal" "none", .write "mine" "defaultMine", .call "clear_control_received", .call "clear_answered", .write "votes" "emptyPools", .write "timeouts" "emptyTimeouts", .write "high_pqc" "none", .write "high_tc" "none", .write "alternate_tc" "none", .call "clear_exec", .call "reset_cert_cache", .call "clear_reported", .write "cfg" "config"] ++ (if hasTopology then ([.write "topo" "newTopo", .write "rnd" "initialRound", .call "update_t_max", .call "retain_configs", .call "prune_probe", .call "select_keys", .call "prune_bodies", .call "take_restore"] ++ (if halted then [] else ((if hasRestore then [.call "restore_round"] else [.call "propose"])))) else ([.write "rnd" "initialRound", .call "update_t_max", .call "retain_configs", .call "prune_probe", .call "select_keys", .call "prune_bodies", .call "take_restore"] ++ (if halted then [] else ((if hasRestore then [.call "restore_round"] else [.call "propose"])))))) else ([.write "hint" "reconstructedHint", .write "awaiting" "false", .write "height" "target", .write "view" "0", .call "reset_view", .write "late_entry" "late", .write "timeout_view" "none", .write "proposal" "none", .write "mine" "defaultMine", .call "clear_control_received", .call "clear_answered", .write "votes" "emptyPools", .write "timeouts" "emptyTimeouts", .write "high_pqc" "none", .write "high_tc" "none", .write "alternate_tc" "none", .call "clear_exec", .call "reset_cert_cache", .call "clear_reported", .write "cfg" "config"] ++ (if hasTopology then ([.write "topo" "newTopo", .write "rnd" "initialRound", .call "update_t_max", .call "retain_configs", .call "prune_probe", .call "select_keys", .call "prune_bodies", .call "take_restore"] ++ (if halted then [] else ((if hasRestore then [.call "restore_round"] else [.call "propose"])))) else ([.write "rnd" "initialRound", .call "update_t_max", .call "retain_configs", .call "prune_probe", .call "select_keys", .call "prune_bodies", .call "take_restore"] ++ (if halted then [] else ((if hasRestore then [.call "restore_round"] else [.call "propose"]))))))))


structure Record where
  height : UInt64
  value : Nat
  deriving DecidableEq, Repr

structure Key where
  pk : Nat
  configured : Bool
  abstain : UInt64
  unanchored : Bool
  restore : Option Record
  deriving DecidableEq, Repr

structure Me where
  slot : Nat
  index : Nat
  signs : Bool
  deriving DecidableEq, Repr

inductive Choice where
  | observer
  | key (slot member : Nat)
  | conflict
  deriving DecidableEq, Repr

def selectKeys (choose : List (Nat × UInt64 × Bool) → List Nat → UInt64 → Choice)
    (keys : List Key) (committee : List Nat) (height : UInt64) : Option Me × Option Nat × Bool :=
  match (choose (((keys.zipIdx.filter (fun (k, slot) => (k).configured)).map (fun (k, slot) => (slot, ((k).pk, (k).abstain, (!(k).unanchored))))).map (fun (slot, triple) => triple)) committee height) with
  | .observer =>
    let selected : Option Me := ((((keys.zipIdx.filter (fun (k, slot) => (k).configured)).map (fun (k, slot) => (slot, ((k).pk, (k).abstain, (!(k).unanchored))))).findSome? (fun (slot, pk, abstain, anchored) => ((committee.idxOf? pk).map (fun i => (slot, i))))).map (fun (s, i) => (Me.mk s i false)))
    (selected, ((((selected.filter (fun m => (m).signs)).bind (fun m => (keys[(m).slot]?))).map (fun k => (k).pk)).map (fun pk => pk)), false)
  | .key slot member =>
    let selected : Option Me := (some (Me.mk (((((keys.zipIdx.filter (fun (k, slot) => (k).configured)).map (fun (k, slot) => (slot, ((k).pk, (k).abstain, (!(k).unanchored)))))[slot]?).map (fun (s, rest) => s)).getD slot) member true))
    (selected, ((((selected.filter (fun m => (m).signs)).bind (fun m => (keys[(m).slot]?))).map (fun k => (k).pk)).map (fun pk => pk)), false)
  | .conflict =>
    let selected : Option Me := none
    (selected, none, true)

def pruneKeys (keys : List Key) (height : UInt64) : List Key :=
  keys.map (fun k => (if (k.restore.any (fun record => ((record).height < height))) then { k with restore := none } else k))

def dueRecords (pruned : List Key) (height : UInt64) : List Record :=
  (pruned.filterMap (fun k => ((k).restore.filter (fun record => ((record).height == height)))))

def takeRestore (keys : List Key) (me : Option Me) (awaiting : Bool) (height : UInt64)
    (matchesTip : Record → Bool) : List Key × Bool × Option Record :=
  let pruned := pruneKeys keys height
  let due := dueRecords pruned height
  if due.all (fun record => (if matchesTip record then true else false)) then
    match (me.filter (fun m => (if m.signs then (!awaiting) else false))) with
    | none => (pruned, false, none)
    | some m =>
      match pruned[m.slot]? with
      | none => (pruned, false, none)
      | some k =>
        match k.restore.filter (fun record => ((record).height == height)) with
        | none => (pruned, false, none)
        | some r => (pruned.set m.slot { k with restore := none }, false, some r)
  else (pruned, true, none)


/-- Enumerated configured keys and the one candidate carried over a backedge. -/
def signerLoop (committee : List Nat) (height : UInt64) :
    List (Nat × UInt64 × Bool) → Nat → Option (Nat × Nat × UInt64 × Bool) → Choice
  | [], _, none => .observer
  | [], _, some (svSlot, svMember, svBelow, svAnchored) => (if svAnchored then (if height ≥ svBelow then .key svSlot svMember else .observer) else .observer)
  | (pk, below, anchored) :: tail, slot, none =>
    match committee.idxOf? pk with
    | none => signerLoop committee height tail (slot + 1) none
    | some member => signerLoop committee height tail (slot + 1) (some (slot, member, below, anchored))
  | (pk, below, anchored) :: tail, slot, some (svSlot, svMember, svBelow, svAnchored) =>
    match committee.idxOf? pk with
    | none => signerLoop committee height tail (slot + 1) (some (svSlot, svMember, svBelow, svAnchored))
    | some member => .conflict

/-- select_signer with canonical committee index lookup. -/
def choose (keys : List (Nat × UInt64 × Bool)) (committee : List Nat) (height : UInt64) : Choice :=
  signerLoop committee height keys 0 none


def timeoutView (timeout : Option UInt64) : Option UInt64 := timeout

def resumeView (proposal prepare timeout lock highTc : Option UInt64) : UInt64 :=
  ((([proposal, prepare, timeout, lock, (highTc.map fun v => (Sumeragi.TipWindow.sat v ((1 : UInt64).toNat)))] : List (Option UInt64)).filterMap id).max?).getD 0



/-- The writes made by reset_view, in order. -/
def resetOps : List Op :=
  [.write "t_enter" "core.now", .write "t_prop" "none", .write "t_body" "none", .write "asked" "false", .write "manifest_hint" "false", .write "stage" "core.hint", .write "t_ready" "none", .write "t_pqc" "none", .write "t_lastvote" "none", .write "retx" "tuple(none, none)", .write "build" "idle", .write "fresh_build" "none", .write "repropose" "false", .write "resend_recorded" "none", .write "proposal_admission" "none", .write "proposal_recovery" "none", .write "proposal_sent_at" "none", .write "repushed" "empty", .write "request_pushed" "empty"]

inductive EntryFault where
  | tooTight (required : UInt64)
  | conflict (height : UInt64)
  deriving Repr, DecidableEq

/-- Each tag identifies a write, a direct action push or a call on the given path. -/
inductive LeafOp where
  | setCap (effective : UInt64) | setReported (required : UInt64)
  | pushFault (f : EntryFault) | setHalted | pushHalt
  | schedule (atTime : UInt64) | requestBuild | proposeHeld | repropose | wantHeld
  deriving Repr, DecidableEq

def localFaultOps (fault : EntryFault) : List LeafOp := [.pushFault fault]

def haltOps (halted : Bool) : List LeafOp := (if !halted then [.setHalted] ++ [.pushHalt] else [])

/-- effective_t_max and t_req_nominal supply the effective and required values. -/
def budgetOps (effective oldCap required limit previous : UInt64) : List LeafOp :=
  (if effective != oldCap then (if required > limit then (if required != previous then [.setCap effective] ++ [.setReported required] ++ localFaultOps (.tooTight required) else [.setCap effective]) else [.setCap effective]) else (if required > limit then (if required != previous then [.setReported required] ++ localFaultOps (.tooTight required) else []) else []))

/-- Filter used for the certificate, including checked successor arithmetic. -/
def usableTC (high : Option UInt64) (view : UInt64) : Bool :=
  high.any fun tcView => (AppliedNotice.ahead tcView 1) == ((some view))

def usableLock : Bool := !false

/-- `hasLock` and `hasBody` are the certificate and store lookup results.
`scheduledAt` is the value returned by the pacemaker for this entry. -/
def proposalOps (eligible : Bool) (view scheduledAt : UInt64) (tcView : Option UInt64)
    (hasLock hasBody : Bool) : List LeafOp :=
  (if !eligible then [] else (if view == 0 then [.schedule scheduledAt] else (if (usableTC tcView view) then (if (hasLock && usableLock) then (if hasBody then [.proposeHeld] else [.repropose] ++ [.wantHeld]) else [.requestBuild]) else [])))


/-- Only the two body maps are filtered, using the results of needed_bodies in order. -/
def pruneBodyOps : List Op := [.write "blocks" "retain(contains(needed(true), hash))", .write "wants" "retain(contains(needed(false), hash))"]

/-- next is the configuration at the saturating tip-plus-two index. -/
def checkAnchoring (keys : List Key) (probe : List (Nat × UInt64)) (tip : UInt64)
    (next : Option AppliedNotice.Config) (probeEpoch : Option AppliedNotice.EpochId)
    (anchored : List Nat → (Nat → Bool) → List (Nat × UInt64) → UInt64 → Bool) :
    List Key × List (Nat × UInt64) :=
  let newFloor := TipWindow.sat tip 3
  let promoted := keys.map (fun k => (if k.unanchored then { k with unanchored := false, abstain := (max (k).abstain newFloor) } else k))
  match next with
  | none => (keys, probe)
  | some c => (if (keys.any (fun k => (k).unanchored)) then (if (probeEpoch != some c.epoch.id) then (keys, probe) else (if anchored c.committee (fun pk => ((keys.map (fun k => (k).pk)).contains pk)) probe tip then (promoted, []) else (keys, probe))) else (keys, probe))

def pruneProbe (keys : List Key) (probe : List (Nat × UInt64)) (tip : UInt64)
    (next : Option AppliedNotice.Config) (probeEpoch : Option AppliedNotice.EpochId)
    (anchored : List Nat → (Nat → Bool) → List (Nat × UInt64) → UInt64 → Bool) :
    List Key × List (Nat × UInt64) :=
  match next with
  | none => (if (keys.any (fun k => (k).unanchored)) then (keys, probe) else (keys, ([] : List (Nat × UInt64))))
  | some c => (if (keys.any (fun k => (k).unanchored)) then (if (probeEpoch != some c.epoch.id) then ((checkAnchoring keys (([] : List (Nat × UInt64)).filter (fun p => c.committee.contains p.1)) tip next probeEpoch anchored).1, (checkAnchoring keys (([] : List (Nat × UInt64)).filter (fun p => c.committee.contains p.1)) tip next probeEpoch anchored).2) else ((checkAnchoring keys (probe.filter (fun p => c.committee.contains p.1)) tip next probeEpoch anchored).1, (checkAnchoring keys (probe.filter (fun p => c.committee.contains p.1)) tip next probeEpoch anchored).2)) else (keys, ([] : List (Nat × UInt64))))


structure RestoreSignals where
  «matches» : Bool
  signer : Bool
  parentQC : Bool
  proposal : Option UInt64
  prepare : Option UInt64
  timeout : Option UInt64
  lock : Option UInt64
  highTc : Option UInt64
  oldView : UInt64
  setB : Bool
  signedPrepare : Bool
  builtTimeout : Bool
  recordedVote : Bool
  highAfterPrepare : Bool
  voteLive : Bool
  timeoutLive : Bool
  commitLive : Bool
  deriving DecidableEq, Repr

/-- Enter the supplied continuation after writing the stage hint; early returns omit it. -/
def restoreCheckpointWith (r : RestoreSignals) (stageTail : List Op) : List Op :=
  let resolved := resumeView r.proposal r.prepare r.timeout r.lock r.highTc
  let s0 : List Op := [.call "record_matches_tip"]
  let s1 : List Op := [.call "signer"]
  let s2 : List Op := [.call "timeout_digest"]
  let s3 : List Op := [.call "cache_timeout"]
  let s4 : List Op := [.call "resume_view"]
  let s5 : List Op := [.write "high_pqc" "record.lock"]
  let s6 : List Op := [.write "high_tc" "record.high_tc"]
  let s7 : List Op := [.write "alternate_tc" "record.alternate_tc"]
  let s8 : List Op := [.call "timeout_view"]
  let s9 : List Op := [.write "timeout_view" "timeoutView"]
  let s10 : List Op := [.write "view" "resumed"]
  let s11 : List Op := [.call "round"]
  let s12 : List Op := s10 ++ s11
  let s13 : List Op := [.write "rnd" "round"]
  let s14 : List Op := [.write "stage" "core.hint"]
  let s75 : List Op := s14 ++ stageTail
  let s76 : List Op := s13 ++ s75
  let s77 : List Op := s12 ++ s76
  let s78 : List Op := if (decide (resolved > r.oldView)) then s77 else s75
  let s79 : List Op := s9 ++ s78
  let s80 : List Op := s8 ++ s79
  let s81 : List Op := s7 ++ s80
  let s82 : List Op := s6 ++ s81
  let s83 : List Op := s5 ++ s82
  let s84 : List Op := s4 ++ s83
  let s85 : List Op := s3 ++ s84
  let s86 : List Op := s2 ++ s85
  let s87 : List Op := if r.highTc.isSome then s86 else s84
  let s88 : List Op := if r.signer then s87 else []
  let s89 : List Op := s1 ++ s88
  let s90 : List Op := [.call "halt_inconsistent"]
  let s91 : List Op := if r.«matches» then s89 else s90
  let s92 : List Op := s0 ++ s91
  let s93 : List Op := [.call "cache_parent"]
  let s94 : List Op := s93 ++ s87
  let s95 : List Op := if r.signer then s94 else []
  let s96 : List Op := s1 ++ s95
  let s97 : List Op := if r.«matches» then s96 else s90
  let s98 : List Op := s0 ++ s97
  let s99 : List Op := [.call "cache_lock"]
  let s100 : List Op := s99 ++ s87
  let s101 : List Op := if r.signer then s100 else []
  let s102 : List Op := s1 ++ s101
  let s103 : List Op := if r.«matches» then s102 else s90
  let s104 : List Op := s0 ++ s103
  let s105 : List Op := s99 ++ s94
  let s106 : List Op := if r.signer then s105 else []
  let s107 : List Op := s1 ++ s106
  let s108 : List Op := if r.«matches» then s107 else s90
  let s109 : List Op := s0 ++ s108
  let s110 : List Op := if r.parentQC then s109 else s104
  let s111 : List Op := if r.parentQC then s98 else s92
  let s112 : List Op := if r.lock.isSome then s110 else s111
  s112

/-- Normal-return prefix ending at the stage-hint write or an earlier return. -/
def restoreCheckpointOps (r : RestoreSignals) := restoreCheckpointWith r []

/-- Compiled continuation, with distinct same-height responses at the three call sites. -/
def restoreRemainder (r : RestoreSignals) : List Op :=
  let resolved := resumeView r.proposal r.prepare r.timeout r.lock r.highTc
  let s11 : List Op := [.call "round"]
  let s15 : List Op := [.write "t_pqc" "some(core.now)"]
  let s16 : List Op := s15 ++ s11
  let s17 : List Op := [.call "bitmap_ones"]
  let s19 : List Op := [.call "any_signer_in_set_b"]
  let s20 : List Op := [.write "stage" "max(stage,1)"]
  let s21 : List Op := [.call "build_timeout"]
  let s22 : List Op := if r.timeout.isSome then s21 else []
  let s23 : List Op := [.write "safety" "some(record)"]
  let s24 : List Op := [.write "mine.timeout" "builtTimeout"]
  let s25 : List Op := s23 ++ s24
  let s26 : List Op := [.call "record_vote"]
  let s27 : List Op := [.call "read_height_restore_round::{closure#5}_bb3__11"]
  let s28 : List Op := [.call "want_prepare"]
  let s29 : List Op := s27 ++ s28
  let s30 : List Op := if r.signedPrepare then s26 else s29
  let s31 : List Op := if (r.prepare.isSome && (decide ((r.prepare.getD 0) = resolved))) then s30 else []
  let s32 : List Op := [.call "signer_keys"]
  let s33 : List Op := [.call "read_height_restore_round_bb50__102"]
  let s34 : List Op := [.call "want_lock"]
  let s35 : List Op := s33 ++ s34
  let s36 : List Op := [.call "capture_height"]
  let s37 : List Op := [.write "resend_recorded" "some(proposal.block_hash)"]
  let s38 : List Op := [.call "read_height_restore_round_bb54__111"]
  let s39 : List Op := s37 ++ s38
  let s40 : List Op := [.call "want_proposal"]
  let s41 : List Op := [.call "same_height_vote"]
  let s42 : List Op := if ((r.prepare.isSome && (decide ((r.prepare.getD 0) = resolved))) && (r.signedPrepare && r.recordedVote)) then s41 else []
  let s43 : List Op := [.call "pool_insert"]
  let s44 : List Op := [.call "same_height_timeout"]
  let s45 : List Op := if (r.timeout.isSome && r.builtTimeout) then s44 else []
  let s46 : List Op := [.call "timeout_insert"]
  let s47 : List Op := [.call "same_height_commit"]
  let s48 : List Op := [.call "try_commit"]
  let s49 : List Op := if r.commitLive then s48 else []
  let s50 : List Op := s47 ++ s49
  let s51 : List Op := s46 ++ s50
  let s52 : List Op := if ((r.timeout.isSome && r.builtTimeout) && r.timeoutLive) then s51 else s50
  let s53 : List Op := s45 ++ s52
  let s54 : List Op := s43 ++ s53
  let s55 : List Op := if (((r.prepare.isSome && (decide ((r.prepare.getD 0) = resolved))) && (r.signedPrepare && r.recordedVote)) && r.voteLive) then s54 else s53
  let s56 : List Op := s42 ++ s55
  let s57 : List Op := s40 ++ s56
  let s58 : List Op := s39 ++ s57
  let s59 : List Op := [.call "propose"]
  let s60 : List Op := s59 ++ s56
  let s61 : List Op := if (r.proposal.isSome && (decide ((r.proposal.getD 0) = resolved))) then s58 else s60
  let s62 : List Op := s36 ++ s61
  let s63 : List Op := s35 ++ s62
  let s64 : List Op := s32 ++ s63
  let s65 : List Op := if r.highAfterPrepare then s64 else s62
  let s66 : List Op := s31 ++ s65
  let s67 : List Op := s25 ++ s66
  let s68 : List Op := s22 ++ s67
  let s69 : List Op := s20 ++ s68
  let s70 : List Op := if r.setB then s69 else s68
  let s71 : List Op := s19 ++ s70
  let s72 : List Op := s17 ++ s71
  let s73 : List Op := s16 ++ s72
  let s74 : List Op := if (r.lock.isSome && (decide ((r.lock.getD 0) = resolved))) then s73 else s68
  s74

/-- All ordered normal-return operations. -/
def restoreOps (r : RestoreSignals) := restoreCheckpointWith r (restoreRemainder r)


end Sumeragi.CompiledEnter
