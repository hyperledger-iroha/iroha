import Iroha.Isi.Witness.MusubiRelease

/-! Success witnesses of the package membership instructions, on the package that the first release
created: owner 1 invites account 2 as a maintainer, who accepts; the owner then promotes, demotes or
removes it, or revokes a pending invitation. Each governance change advances the revision by one. -/

namespace Iroha.Isi.Witness.Musubi
open Iroha Iroha.Isi.Musubi Iroha.Isi.Nexus

def guest : AccountId := ⟨2⟩
def maintainer : Role := .maintainer true false false false

def inviteMsg : InviteMsg := ⟨pkgId, 1, guest, maintainer, 1, 100⟩

theorem invite_succeeds : (Invite.exec me inviteMsg).succeeds w5 = true := by decide +kernel
witness "iroha.musubi.v1.package_member.invite" := invite_succeeds

def w6 : World State := after (Invite.exec me inviteMsg) w5

theorem accept_succeeds : (Accept.exec guest pkgId 1 2).succeeds w6 = true := by decide +kernel
witness "iroha.musubi.v1.package_member.accept" := accept_succeeds

theorem revoke_succeeds : (RevokeInvite.exec me pkgId 1 2).succeeds w6 = true := by decide +kernel
witness "iroha.musubi.v1.package_member.invitation.revoke" := revoke_succeeds

def w7 : World State := after (Accept.exec guest pkgId 1 2) w6

theorem setRole_succeeds : (SetRole.exec me pkgId guest .owner 3).succeeds w7 = true := by
  decide +kernel
witness "iroha.musubi.v1.package_member.set_role" := setRole_succeeds

theorem remove_succeeds : (Remove.exec me pkgId guest 3).succeeds w7 = true := by decide +kernel
witness "iroha.musubi.v1.package_member.remove" := remove_succeeds

end Iroha.Isi.Witness.Musubi
