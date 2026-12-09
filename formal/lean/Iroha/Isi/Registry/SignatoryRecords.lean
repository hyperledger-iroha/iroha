import Iroha.Isi.Registry.SignatoryFacts

/-! The record a signatory edit stores: reachable positive quorum, derived identity, unchanged
home domain and time to live, and the native row of the final state. -/
namespace Iroha.Isi.Registry.Signatory
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec nativeWorld membersLens absorbSigners)
open Iroha.Isi.Account.Alias (Check check need put readResult readResult_ok)

theorem register_native {o a s : AccountId} {w v : World Members.State}
    (h : (Members.registerSigner o a s).run w = .ok ((),v)) : v.fam.native = w.fam.native := by
  unfold Members.registerSigner at h
  obtain ⟨_,_,hv,g⟩ := bind_ok_iff.1 h
  obtain ⟨rfl,rfl⟩ := view_ok_iff.1 hv
  clear h
  split at g
  · rw [(pure_ok_iff.1 g).2]
  · obtain ⟨_,m,h1,h2⟩ := bind_ok_iff.1 g
    obtain ⟨x,_,rfl⟩ := Whole.lift_ok.1 h1
    obtain ⟨y,_,rfl⟩ := Whole.lift_ok.1 h2
    rfl

theorem registers_native {o a : AccountId} {ms : List (AccountId × UInt8)} {w v : World Members.State}
    (h : (seq (ms.map (fun m => Members.registerSigner o a m.1))).run w = .ok ((),v)) :
    v.fam.native = w.fam.native := by
  induction ms generalizing w with
  | nil => cases h; rfl
  | cons x xs ih =>
    obtain ⟨⟨⟩,m,h1,h2⟩ := bind_ok_iff.1 (show (Members.registerSigner o a x.1 >>= fun _ =>
      seq (xs.map (fun m => Members.registerSigner o a m.1))).run w = .ok ((),v) from h)
    exact (ih h2).trans (register_native h1)

theorem membership_native {c e who sgn r} {w v : World Members.State}
    (h : (membership c e who sgn r).run w = .ok ((),v)) : v.fam.native = w.fam.native := by
  cases e with
  | add k =>
    simp only [membership,bind_ok_iff,view_ok_iff,readResult_ok] at h
    obtain ⟨_,_,⟨rfl,rfl⟩,o,_,⟨_,rfl⟩,⟨⟩,m,hm,_,_,⟨rfl,rfl⟩,_,_,⟨_,rfl⟩,_,_,⟨_,rfl⟩,hp⟩ := h
    rw [(pure_ok_iff.1 hp).2]
    exact registers_native hm
  | remove k =>
    obtain ⟨_,_,hv,g⟩ := bind_ok_iff.1 (show (view >>= fun x =>
      require (x.ledger.account sgn) .notFound : Prog Members.State Unit).run w = .ok ((),v) from h)
    obtain ⟨rfl,rfl⟩ := view_ok_iff.1 hv
    rw [(require_ok_iff.1 g).2]
  | quorum q nz => rw [(pure_ok_iff.1 h).2]

theorem done_native {c e who r} {m n : World Whole.State} (h : MembersDone c e who r m n) :
    n.fam.native.native = put m.fam.native.native r.next.account (some (some r.next)) := by
  obtain ⟨s,x,hs,hx,rfl⟩ := h
  have := (stored hs).1
  rw [← membership_native hx] at this
  exact this

/-- Reads and refusals before the first write. -/
structure Prepared (c : Codec) (e : Edit) (w : World Whole.State) (target : AccountId) (r : Ready) : Prop where
  exists_ : w.ledger.account target = true
  prior : Native.read c.members.toNativeCodec (nativeWorld w) target = .ok (some r.prior)
  spec : edited c e r.prior.spec = .ok r.next.spec
  derived : ∃ ctl, controller c.members.toNativeCodec r.next.spec = .ok ctl ∧ r.next.account = c.members.account ctl
  home : r.next.home = r.prior.home
  changed : r.next.account ≠ target → w.ledger.account r.next.account = false ∧
    Multisig.candidates c.multisig target w.fam.proposals = []

theorem prepared_ok {c e w target r} (h : prepared c e w target = .ok r) : Prepared c e w target r := by
  simp only [prepared] at h
  obtain ⟨_,h1,g1⟩ := Whole.bind_ok h
  obtain ⟨o,h2,g2⟩ := Whole.bind_ok g1
  obtain ⟨p,h3,g3⟩ := Whole.bind_ok g2
  obtain ⟨sp,h4,g4⟩ := Whole.bind_ok g3
  obtain ⟨_,_,g5⟩ := Whole.bind_ok g4
  obtain ⟨ctl,h5,g6⟩ := Whole.bind_ok g5
  obtain ⟨_,_,g7⟩ := Whole.bind_ok g6
  obtain ⟨_,_,g8⟩ := Whole.bind_ok g7
  have hp : o = some p := by
    cases o with
    | none => cases h3
    | some q => cases h3; rfl
  clear h g1 g2 g3 g4 g5 g6 g7
  subst hp
  split at g8
  · rename_i eq
    cases g8
    exact ⟨Whole.check_ok h1,h2,h4,⟨ctl,h5,(beq_iff_eq.1 eq).symm⟩,rfl,fun ne => absurd rfl ne⟩
  · obtain ⟨_,_,g9⟩ := Whole.bind_ok g8
    obtain ⟨_,ha,g10⟩ := Whole.bind_ok g9
    obtain ⟨_,hb,g11⟩ := Whole.bind_ok g10
    cases g11
    exact ⟨Whole.check_ok h1,h2,h4,⟨ctl,h5,rfl⟩,rfl,fun _ => ⟨by simpa using Whole.check_ok ha,
      by simpa [List.isEmpty_iff] using Whole.check_ok hb⟩⟩

/-- The multisig policy constructor refuses a zero or unreachable threshold. -/
theorem controller_quorum {c : Native.Codec} {s : Native.Spec} {ctl}
    (h : controller c s = .ok ctl) : s.quorum ≠ 0 ∧ s.quorum.toNat ≤ Native.weight s := by
  simp only [controller] at h
  obtain ⟨_,_,h⟩ := Whole.bind_ok h
  obtain ⟨_,a,h⟩ := Whole.bind_ok h
  obtain ⟨_,_,h⟩ := Whole.bind_ok h
  obtain ⟨_,b,h⟩ := Whole.bind_ok h
  have a' := Whole.check_ok a
  simp only [Bool.and_eq_true,bne_iff_ne,ne_eq] at a'
  exact ⟨a'.2,of_decide_eq_true (Whole.check_ok b)⟩

theorem edited_add {c : Codec} {key s t} (h : edited c (.add key) s = .ok t) :
    (∀ m ∈ s.signatories, m.1 ≠ signer c key) ∧ t.quorum = s.quorum ∧ t.ttl = s.ttl ∧
      ∀ m, m ∈ t.signatories ↔ m = (signer c key,1) ∨ m ∈ s.signatories := by
  simp only [edited] at h
  obtain ⟨_,a,h⟩ := Whole.bind_ok h
  cases h
  refine ⟨?_,rfl,rfl,fun m => by simp [insert]⟩
  have := Whole.check_ok a
  simpa using this

theorem edited_remove {c : Codec} {key s t} (h : edited c (.remove key) s = .ok t) :
    (∃ m ∈ s.signatories, m.1 = signer c key) ∧ t.ttl = s.ttl ∧
      t.signatories = s.signatories.filter (·.1 != signer c key) ∧ t.quorum.toNat ≤ s.quorum.toNat := by
  simp only [edited] at h
  obtain ⟨_,a,h⟩ := Whole.bind_ok h
  have mem : ∃ m ∈ s.signatories, m.1 = signer c key := by simpa using Whole.check_ok a
  split at h
  · rename_i low
    obtain ⟨_,b,h⟩ := Whole.bind_ok h
    cases h
    have lt := of_decide_eq_true (Whole.check_ok b)
    simp only [Bool.and_eq_true,decide_eq_true_eq] at low
    refine ⟨mem,rfl,rfl,?_⟩
    show (UInt16.ofNat _).toNat ≤ _
    rw [UInt16.toNat_ofNat']
    rw [Nat.mod_eq_of_lt lt]
    omega
  · cases h
    exact ⟨mem,rfl,rfl,Nat.le_refl _⟩

end Iroha.Isi.Registry.Signatory
