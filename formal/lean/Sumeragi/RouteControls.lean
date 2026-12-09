import Sumeragi.RouteFeedback

/-! Executable normal and refusal cases for a remote commit at height one.
The test verifier admits one concrete byte string, key set and signature. -/
namespace Sumeragi.RouteControls

open RouteCertificate RouteInstall

private def committee : Committee := ⟨[2,4,8,16],by decide,by decide,fun _ => false,by decide⟩
private def fields : VotePreimage.Fields :=
  ⟨.commit,.replicate 32 1,7,.replicate 32 2,1,3,.replicate 32 3,.replicate 32 4⟩
private def packet : Packet := ⟨fields,[0,2,3],19,27,true⟩
private def d : VotePoolAgreement.Domain := ⟨packet.qc.fields.instanceId,packet.qc.fields.epoch,1⟩
private def backend : Aggregate := fun ks bytes sig =>
  ks == [2,8,16] && bytes == VotePreimage.encode fields && sig == 19
private def plain : Validator committee d := ⟨backend,(· == 1),[]⟩
private def cached : Validator committee d := {plain with backend := fun _ _ _ => false,cache := [.qc packet.qc 27]}
private def tip : CommitInstall.Tip := ⟨0,⟨7,9⟩,none,true,none,none,none⟩
private def body : CommitInstall.Body := ⟨packet.qc.fields.value.blockHash,52,24,1,tip.value⟩
private def live : CommitInstall.State := ⟨tip,[],fun k => if k == body.hash then some body else none⟩
private def env : CommitInstall.Env := ⟨fun _ => none,fun _ => some committee.members,fun _ _ => true⟩
private def entry : SyncEntry := ⟨packet,tip.value,d.epoch⟩
private def record : Record := ⟨2,some packet,false,false,true⟩

private def log : VoteAuthentication.Log := fun key atTime =>
  if key ∈ [2,8,16] ∧ atTime = 1 then some (fields,17) else none
private def history : History committee := ⟨fun _ _ => VotePoolAgreement.event packet.qc.fields⟩

private theorem original : Original backend log := by
  intro ks bytes sig ok key member
  simp only [backend,Bool.and_eq_true,beq_iff_eq] at ok
  rcases ok with ⟨⟨rfl,rfl⟩,rfl⟩
  exact ⟨1,fields,17,by simp [log,member],rfl⟩

private theorem recorded : VoteAuthentication.Recorded history d log := by
  intro key atTime f share found domain
  unfold log at found
  split at found <;> cases found
  rfl

/-- The test verifier admits exactly one signing, so `Original` is proved for it
and every aggregate verification counts as reached. -/
private theorem cacheOrigin : RouteOrigin.CacheHistory history d [.qc packet.qc packet.digest] :=
  .checked .start packet backend log (fun _ _ _ => True)
    (RouteOrigin.honestOrigin_of_original _ original) recorded trivial (by decide)

private theorem routesAgree :
    let remote := peer env live plain .parent false true packet
    let recovered := restart env live plain true [some record]
    (remote.map (·.tip.value)) = (recovered.map (·.2.tip.value)) ∧
    (remote.map (·.result.emitted)) = some [⟨body,packet.qc⟩] := by decide

example : RouteOrigin.Authenticated history d packet.qc :=
  RouteOrigin.hitSound cacheOrigin.sound rfl (by intro e member _; simpa using member) (by decide)

example : keys committee packet = [2,8,16] ∧ verify committee d backend packet = true ∧
    verify committee d backend {packet with signers := [0,2]} = false ∧
    verify committee d (fun _ _ _ => true) {packet with signers := [0,1,2,3]} = false ∧
    verify committee d (fun _ _ _ => true) {packet with signers := [0,2,2]} = false ∧
    verify committee d backend {packet with wellFormed := false} = false := by decide

example : (peer env live cached .status false true packet).isSome ∧
    (peer env live cached .wire false false packet).isNone ∧
    (peer env live plain .wire true true packet).isNone ∧
    (peer env live plain .wire false true {packet with signature := 20}).isNone ∧
    (peer env live cached .parent false true {packet with digest := 28}).isNone := by decide

example : (sync env live plain false false entry).isSome ∧
    (sync env live plain false true entry).isNone ∧
    (sync env live plain false false {entry with parent.result := 10}).isNone ∧
    (sync env {live with blocks := fun _ => none} plain false false entry).isNone ∧
    (sync env live plain false false {entry with headerEpoch := d.epoch+1}).isNone := by decide

example : (restart env live plain true [none,some record]).isSome ∧
    (restart env live plain true [some {record with roundVerified := false},some record]).isNone ∧
    (restart env live plain true [some {record with hasRoundCerts := true}]).isNone ∧
    (restart env live cached true [some record]).isNone ∧
    (restart env live plain false [some record]).isNone ∧
    (candidate [some record] 18446744073709551614).isNone := by decide

end Sumeragi.RouteControls
