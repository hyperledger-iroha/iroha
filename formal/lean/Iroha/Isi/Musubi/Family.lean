import Iroha.Isi.Musubi.Publish

/-! Registry invariants over every instruction: a package always has an owner and its member rows
agree with its owner and member lists; releases, archives, aliases, namespace bindings and provider
attestations are permanent. -/

namespace Iroha.Isi.Musubi
open Iroha.Isi.Nexus

structure Preserved (s t : State) : Prop where
  releases : ∀ i r, s.idx.releases.get i = some r → ∃ q, t.idx.releases.get i = some q ∧ SameRelease r q
  archives : ArchivesKept s t
  aliases : ∀ i r, s.aliases.get i = some r → t.aliases.get i = some r
  namespaces : ∀ i r, s.namespaces.get i = some r → t.namespaces.get i = some r
  attestations : ∀ i r, s.arc.attestations.get i = some r → t.arc.attestations.get i = some r

theorem SameRelease.refl (r : Release) : SameRelease r r := ⟨rfl, rfl, rfl, rfl⟩

theorem ArchivesKept.same {s t : State} (h : t.arc.archives = s.arc.archives) : ArchivesKept s t :=
  fun _ r hr => ⟨r, h ▸ hr, .refl r⟩

theorem Preserved.of_kept {s t : State} (h : Kept s t) (ha : ArchivesKept s t) : Preserved s t where
  releases _ r hr := ⟨r, h.releases ▸ hr, .refl r⟩
  archives := ha
  aliases _ _ hr := h.aliases ▸ hr
  namespaces _ _ hr := h.namespaces ▸ hr
  attestations _ _ hr := h.attestations ▸ hr

theorem Preserved.refl (s : State) : Preserved s s := .of_kept (.refl s) (.same rfl)

/-- Only governance tables changed. -/
theorem Preserved.gov {s : State} {g : Gov} : Preserved s { s with gov := g } :=
  ⟨fun _ r hr => ⟨r, hr, .refl r⟩, .same rfl, fun _ _ h => h, fun _ _ h => h, fun _ _ h => h⟩

theorem Preserved.trans {s t u : State} (h : Preserved s t) (g : Preserved t u) : Preserved s u where
  releases i r hr := by
    obtain ⟨q, hq, a⟩ := h.releases i r hr
    obtain ⟨x, hx, b⟩ := g.releases i q hq
    exact ⟨x, hx, b.manifest.trans a.manifest, b.digest.trans a.digest,
      b.publishedBy.trans a.publishedBy, b.publishedAt.trans a.publishedAt⟩
  archives := h.archives.trans g.archives
  aliases i r hr := g.aliases i r (h.aliases i r hr)
  namespaces i r hr := g.namespaces i r (h.namespaces i r hr)
  attestations i r hr := g.attestations i r (h.attestations i r hr)

/-- Everything the family invariant says about one step. -/
def Sound (w w' : W) : Prop := Owned w'.fam.gov ∧ Preserved w.fam w'.fam

/-- The other transitions of the registry tables: governed decisions, SoraFS lifecycle callbacks and
context changes. Account removal is another family; it does not rewrite these tables. -/
structure Env (w w' : W) : Prop where
  gov : w'.fam.gov = w.fam.gov
  preserved : Preserved w.fam w'.fam

inductive Step (K : Fee.Kernel) (C : PubCrypto) (w w' : W) : Prop
  | bind (a b e) (h : (Bind.exec a b e).run w = .ok ((), w'))
  | archive (a m) (h : (RegisterArchive.exec C.toCrypto a m).run w = .ok ((), w'))
  | attest (a m) (h : (RegisterAttestation.exec C.toCrypto a m).run w = .ok ((), w'))
  | add (a m) (h : (AddLocation.exec C.toCrypto a m).run w = .ok ((), w'))
  | retire (a m) (h : (RetireLocation.exec C.toCrypto a m).run w = .ok ((), w'))
  | publish (a m) (h : (Publish.exec C a m).run w = .ok ((), w'))
  | yank (a m) (h : (SetYank.exec C.toCrypto a m).run w = .ok ((), w'))
  | metadata (a i m e) (h : (SetMetadata.exec C.toCrypto a i m e).run w = .ok ((), w'))
  | invite (a m) (h : (Invite.exec a m).run w = .ok ((), w'))
  | accept (a i d e) (h : (Accept.exec a i d e).run w = .ok ((), w'))
  | revoke (a i d e) (h : (RevokeInvite.exec a i d e).run w = .ok ((), w'))
  | role (a i b r e) (h : (SetRole.exec a i b r e).run w = .ok ((), w'))
  | remove (a i b e) (h : (Remove.exec a i b e).run w = .ok ((), w'))
  | alias (a m) (h : (RegisterAlias.exec K C.toCrypto a m).run w = .ok ((), w'))
  | assert (a i d) (h : (Assert.exec a i d).run w = .ok ((), w'))
  | env (h : Env w w')

theorem Bind.sound {a b e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Bind.exec a b e).run w = .ok ((), w')) : Sound w w' := by
  have hi := Bind.immutable h
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold Bind.Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact ⟨hg, .refl _⟩
  · obtain ⟨_, rfl⟩ := hr
    exact ⟨hg, fun _ r hr => ⟨r, hr, .refl r⟩, .same rfl, fun _ _ h => h, hi, fun _ _ h => h⟩

theorem RegisterArchive.sound {C a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (RegisterArchive.exec C a m).run w = .ok ((), w')) : Sound w w' := by
  have hi := immutable h
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold RegisterArchive.Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact ⟨hg, .refl _⟩
  · obtain ⟨_, rfl⟩ := hr
    exact ⟨hg, fun _ r hr => ⟨r, hr, .refl r⟩, hi, fun _ _ h => h, fun _ _ h => h, fun _ _ h => h⟩

theorem RegisterAttestation.sound {C a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (RegisterAttestation.exec C a m).run w = .ok ((), w')) : Sound w w' := by
  have hi := immutable h
  obtain ⟨_, r, _, _, hr⟩ := (ok_iff ..).1 h
  unfold RegisterAttestation.Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact ⟨hg, .refl _⟩
  · obtain ⟨_, rfl⟩ := hr
    exact ⟨hg, fun _ r hr => ⟨r, hr, .refl r⟩, .same rfl, fun _ _ h => h, fun _ _ h => h, hi⟩

theorem AddLocation.sound {C a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (AddLocation.exec C a m).run w = .ok ((), w')) : Sound w w' := by
  obtain ⟨hk, ha⟩ := kept h
  exact ⟨hk.gov ▸ hg, .of_kept hk ha⟩

theorem RetireLocation.sound {C a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (RetireLocation.exec C a m).run w = .ok ((), w')) : Sound w w' := by
  obtain ⟨hk, ha⟩ := kept h
  exact ⟨hk.gov ▸ hg, .of_kept hk ha⟩

theorem Publish.sound {C a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Publish.exec C a m).run w = .ok ((), w')) : Sound w w' := by
  have hi := immutable h
  have ho := owned hg h
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact ⟨hg, .refl _⟩
  · obtain ⟨_, r, _, v, _, _, _, s, hs, rfl⟩ := hr
    obtain ⟨_, _, _, _, _, h2, h3, h4, h5⟩ := after_fields hs
    exact ⟨ho, fun i r hr => ⟨r, hi i r hr, .refl r⟩, .same h4, fun _ _ h => h2 ▸ h,
      fun _ _ h => h3 ▸ h, fun _ _ h => h5 ▸ h⟩

theorem SetYank.sound {C a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (SetYank.exec C a m).run w = .ok ((), w')) : Sound w w' := by
  have hi := immutable h
  obtain ⟨_, r, _, _, n, _, idx, _, q, _, _, _, p, _, x, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨hg, hi, .same rfl, fun _ _ h => h, fun _ _ h => h, fun _ _ h => h⟩

theorem SetMetadata.sound {C a i m e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (SetMetadata.exec C a i m e).run w = .ok ((), w')) : Sound w w' := by
  obtain ⟨_, p, hp, _, n, _, idx, _, x, hx, rfl⟩ := (ok_iff ..).1 h
  refine ⟨?_, fun i r hr => ⟨r, ?_, .refl r⟩, .same rfl, fun _ _ h => h, fun _ _ h => h, fun _ _ h => h⟩
  · exact hg.update (q := bump p n) hp rfl (hg.owner _ p hp) (fun a => hg.subset _ p a hp) rfl
      (fun _ _ _ => rfl) (fun a => hg.member _ p a hp) (fun a m' hm => hg.role _ p a m' hp hm)
  · show x.releases.get i = some r
    rw [(refresh_rows hx).2.1]
    exact hr

theorem Invite.sound {a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Invite.exec a m).run w = .ok ((), w')) : Sound w w' := by
  have ho := owned hg h
  obtain ⟨_, p, _, _, x, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨ho, .gov⟩

theorem Accept.sound {a i d e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Accept.exec a i d e).run w = .ok ((), w')) : Sound w w' := by
  have ho := owned hg h
  obtain ⟨v, _, _, _, _, _, p, _, _, x, _, t, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨ho, .gov⟩

theorem RevokeInvite.sound {a i d e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (RevokeInvite.exec a i d e).run w = .ok ((), w')) : Sound w w' := by
  have ho := owned hg h
  obtain ⟨p, _, _, _, _, _, x, _, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨ho, .gov⟩

theorem SetRole.sound {a i b r e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (SetRole.exec a i b r e).run w = .ok ((), w')) : Sound w w' := by
  have ho := owned hg h
  obtain ⟨_, p, _, _, m, _, _, x, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨ho, .gov⟩

theorem Remove.sound {a i b e} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Remove.exec a i b e).run w = .ok ((), w')) : Sound w w' := by
  have ho := owned hg h
  obtain ⟨p, _, _, m, _, _, x, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨ho, .gov⟩

theorem RegisterAlias.sound {K C a m} {w w' : W} (hg : Owned w.fam.gov)
    (h : (RegisterAlias.exec K C a m).run w = .ok ((), w')) : Sound w w' := by
  have hi := immutable h
  obtain ⟨_, hr⟩ := (ok_iff ..).1 h
  unfold RegisterAlias.Result at hr
  split at hr
  · obtain ⟨_, rfl⟩ := hr; exact ⟨hg, .refl _⟩
  · obtain ⟨_, idx, _, l, n, _, rfl⟩ := hr
    exact ⟨hg, fun _ r hr => ⟨r, hr, .refl r⟩, .same rfl, hi, fun _ _ h => h, fun _ _ h => h⟩

theorem Assert.sound {a i d} {w w' : W} (hg : Owned w.fam.gov)
    (h : (Assert.exec a i d).run w = .ok ((), w')) : Sound w w' := by
  obtain ⟨_, _, _, rfl⟩ := (ok_iff ..).1 h
  exact ⟨hg, .refl _⟩

theorem Step.sound {K C} {w w' : W} (hg : Owned w.fam.gov) (h : Step K C w w') : Sound w w' := by
  cases h with
  | bind a b e h => exact Bind.sound hg h
  | archive a m h => exact RegisterArchive.sound hg h
  | attest a m h => exact RegisterAttestation.sound hg h
  | add a m h => exact AddLocation.sound hg h
  | retire a m h => exact RetireLocation.sound hg h
  | publish a m h => exact Publish.sound hg h
  | yank a m h => exact SetYank.sound hg h
  | metadata a i m e h => exact SetMetadata.sound hg h
  | invite a m h => exact Invite.sound hg h
  | accept a i d e h => exact Accept.sound hg h
  | revoke a i d e h => exact RevokeInvite.sound hg h
  | role a i b r e h => exact SetRole.sound hg h
  | remove a i b e h => exact Remove.sound hg h
  | alias a m h => exact RegisterAlias.sound hg h
  | assert a i d h => exact Assert.sound hg h
  | env h => exact ⟨h.gov ▸ hg, h.preserved⟩

inductive Reachable (K : Fee.Kernel) (C : PubCrypto) (start : W) : W → Prop
  | start : Reachable K C start start
  | step {w w'} : Reachable K C start w → Step K C w w' → Reachable K C start w'

/-- In every reachable state each package has an owner, and everything published earlier is
unchanged. -/
theorem Reachable.sound {K C} {s w : W} (hg : Owned s.fam.gov) (h : Reachable K C s w) :
    Owned w.fam.gov ∧ Preserved s.fam w.fam := by
  induction h with
  | start => exact ⟨hg, .refl _⟩
  | step _ hs ih =>
    obtain ⟨ho, hp⟩ := ih
    obtain ⟨ho', hp'⟩ := hs.sound ho
    exact ⟨ho', hp.trans hp'⟩

theorem Reachable.has_owner {K C} {s w : W} (hg : Owned s.fam.gov) (h : Reachable K C s w) {i p}
    (hp : w.fam.gov.packages.get i = some p) : ∃ a, a ∈ p.owners ∧ w.fam.gov.owns i a = true := by
  have := (h.sound hg).1.owner i p hp
  cases ho : p.owners with
  | nil => exact absurd ho this
  | cons a t => exact ⟨a, List.mem_cons_self, by unfold Gov.owns; rw [hp]; simp [ho]⟩

end Iroha.Isi.Musubi
