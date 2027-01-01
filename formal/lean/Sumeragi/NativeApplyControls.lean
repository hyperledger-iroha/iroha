import Sumeragi.ArchiveRetry

/-! A concrete joint witness for the worker premises. Bytes and native handles
are small model values. The separate Rust replays exercise real encodings. -/
namespace Sumeragi.NativeApply.Controls

open KuraAppend CertifiedStore

private def cfg : Config := ⟨9,8,1,10,[10,11,12,13]⟩
private def qc : VotePool.QC := ⟨⟨.commit,3,8,2,0,⟨41,52⟩⟩,[0,2,3],71⟩
private def body : Body :=
  ⟨⟨⟨3,2,41,cfg⟩,⟨101,41,3,8,2⟩,[4],[1,8,9,10]⟩,22,some 1,some 1⟩
private def job := body.head qc
private def cert : Certificate := ⟨some 1,[2],[3],[4],[5]⟩
private def live : ExecutorPrepare.Live :=
  ⟨body.header,body.availability,body.source,34,some 9,some 10,41,52,[5],none,.executed⟩
private def prep : ExecutorPrepare.Inputs :=
  { pool := 1, origin := false, authority := .ok (3,cfg), admittedKeys := true, verifiedQC := true
    applied := (1,17), parentHash := 17, execute := ⟨.ok (some 52),some live,false⟩
    verifiedWitness := true, encoding := ⟨.ok [2],.ok [3],.ok [4]⟩
    journalError := none, reserveError := none, certificateError := none
    attach := fun id c =>
      ⟨id,2,57,[1,6,7],some 1,true,some c,⟨true,true,true,true⟩,true,true,true,40,some (9,18),25,50,some [[8],[],[9,10]],false⟩ }
private def env : Env :=
  { pool := 1, instanceId := 3, rootScope := 0, tip := 1, config := fun _ => .ok (some cfg)
    bitmapOk := fun _ q => q.signers == qc.signers, verifyAggregate := fun _ q => q == qc
    read := fun _ => .ok none, staging := none, store := fun _ => false
    canonicalHeader := fun h => if h == body.header then some [2] else none
    canonicalQC := fun q => if q == qc then some [3] else none
    canonicalAvailability := some, resultOf := fun bytes => if bytes == [5] then some 52 else none
    decodeResult := fun _ _ => .ok ⟨2,40,2,⟨9,18,25,50⟩⟩ }

/-- The first directory sync fails after rename. Both the second sync and
the next observation of the same marker are required. -/
private def disk (resynced : Bool) : Disk :=
  let marker : KuraDurability.Marker := ⟨1,2,some 57⟩
  let io : KuraDurability.MarkerIO :=
    ⟨true,⟨true,true,false,false,false⟩,true,resynced,some marker,some marker⟩
  ⟨List.length,100,fun _ => ⟨some ⟨[17]⟩,some ⟨[17]⟩,true,none,
    ⟨true,false,fun _ => true,io,true,true,true⟩⟩⟩

private def x : Session :=
  ⟨fun _ => body,prep,⟨false,none,none⟩,live,cert,env,disk true,
    ⟨1,none,true,.published,⟨some (2,57),false,none,none,none⟩⟩,7⟩

private theorem ready : Ready x job := by
  have fresh : ExecutorPrepare.Fresh prep x.initial body qc live cert :=
    ⟨⟨⟨rfl,rfl⟩,rfl,rfl,rfl,rfl,rfl,rfl,Or.inr ⟨rfl,rfl,rfl,rfl,rfl⟩,
       rfl,rfl,rfl,rfl,rfl,rfl⟩,rfl,by decide,by decide,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  have inputs : FrameInputs x job :=
    ⟨rfl,rfl,rfl,rfl,fun _ eq => congrArg some (Except.ok.inj eq),
      fun _ eq => congrArg some (Except.ok.inj eq),
      fun _ eq => congrArg some (Except.ok.inj eq),rfl,
      ⟨⟨2,40,2,⟨9,18,25,50⟩⟩,9,18,rfl,rfl,rfl,rfl,rfl,rfl⟩,⟨[[8],[],[9,10]],rfl,rfl⟩⟩
  exact ⟨rfl,fresh,rfl,rfl,rfl,inputs,rfl,rfl,rfl,⟨rfl,rfl,fun _ => rfl,rfl⟩⟩

private def journal : JournalReady x.disk x.frame :=
  ⟨⟨[17]⟩,⟨[17]⟩,rfl,rfl,by decide,rfl,rfl,by decide,rfl,fun _ => rfl,
    fun _ => rfl,rfl,fun _ => ⟨rfl,rfl⟩,rfl,rfl⟩

example : Replies x job := ready.replies ⟨rfl,rfl,rfl⟩ journal

example : ArchiveRetry.Effects x job {x.publication.archive with tip := none} none :=
  ArchiveRetry.effects ready rfl

/-- The missing tip first selects timed backoff. On retry the isolated archive
defers on its own resource, which only the corresponding release can wake. -/
example :
    let reason : CommitApply.Refusal := ⟨16,some 24⟩
    let c := ArchiveRetry.pauseAgain ⟨2,8⟩ [] 1 5 (some reason)
    ArchiveRetry.PendingHistory x job ⟨2,8⟩ [] c 1 ∧
    c.failures = 2 ∧ CommitApply.ready c 100 (· == 16) = false ∧
    CommitApply.ready c 5 (· == 24) = true := by
  refine ⟨?_,rfl,rfl,rfl⟩
  have initial := ArchiveRetry.PendingHistory.first (x := x) (h := job) (b := ⟨2,8⟩) (tail := [])
    3 {x.publication.archive with tip := none} none rfl
  exact initial.again 5 (fun _ => false) rfl
    {x.publication.archive with isolated := true, contextError := some ⟨16,some 24⟩}
    (some ⟨16,some 24⟩) rfl

example : x.disk.receipt x.frame = some (.appended .exactReadback) := rfl
example : ({x with disk := disk false} : Session).calls.append job ≠ .stored := by decide +kernel
example : ({x with store := {env with canonicalQC := fun _ => some [99]}} : Session).calls.append job ≠
    .stored := by decide +kernel
example : ({x with store := {env with resultOf := fun _ => some 53}} : Session).calls.append job ≠
    .stored := by decide +kernel

end Sumeragi.NativeApply.Controls
