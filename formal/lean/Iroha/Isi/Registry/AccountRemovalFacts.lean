import Iroha.Isi.Registry.AccountRemoval

/-! Rights and tables after an account removal. -/
namespace Iroha.Isi.Registry.AccountRemoval
open Metadata (put)
open Iroha.Isi.Account

theorem fold_authz {α : Type} {f : World State → α → World State} {sel : α → Perm → Bool}
    (good : ∀ w x, (f w x).authz = LifecycleDomainObjects.filtered w.authz (sel x)) (xs : List α)
    (w : World State) (b : AccountId) (p : Perm) :
    (xs.foldl f w).authz.holds b p = true ↔ w.authz.holds b p = true ∧ ∀ x ∈ xs, sel x p = false := by
  induction xs generalizing w with
  | nil => simp
  | cons x xs ih =>
    rw [List.foldl_cons,ih,good,LifecycleDomainObjects.filtered_holds]
    simp [and_assoc]

theorem trigger_fold (object) (ids : List Nat) (w : World State) (b : AccountId) (p : Perm) :
    (ids.foldl (dropTrigger object) w).authz.holds b p = true ↔
      w.authz.holds b p = true ∧ ∀ id ∈ ids, Trigger.associated id p = false :=
  fold_authz (f := dropTrigger object) (sel := Trigger.associated) (fun _ _ => rfl) ids w b p

theorem nft_fold (ns : List LifecycleDomainObjects.Nft) (w : World State) (b : AccountId) (p : Perm) :
    (ns.foldl dropNft w).authz.holds b p = true ↔ w.authz.holds b p = true ∧
      ∀ n ∈ ns, LifecycleDomainObjects.nftAssociated w.fam.objects.decode n p = false := by
  induction ns generalizing w with
  | nil => simp
  | cons n ns ih =>
    rw [List.foldl_cons,ih]
    have h : (dropNft w n).authz = LifecycleDomainObjects.filtered w.authz
      (LifecycleDomainObjects.nftAssociated w.fam.objects.decode n) := rfl
    have d : (dropNft w n).fam.objects.decode = w.fam.objects.decode := rfl
    rw [h,d,LifecycleDomainObjects.filtered_holds]
    simp [and_assoc]

theorem trigger_frame (object) (ids : List Nat) (w : World State) :
    (ids.foldl (dropTrigger object) w).fam.objects = w.fam.objects ∧
    (ids.foldl (dropTrigger object) w).fam.details = w.fam.details ∧
    (ids.foldl (dropTrigger object) w).fam.quantity = w.fam.quantity ∧
    (ids.foldl (dropTrigger object) w).fam.sellers = w.fam.sellers ∧
    (ids.foldl (dropTrigger object) w).fam.buyers = w.fam.buyers ∧
    (ids.foldl (dropTrigger object) w).fam.multisig = w.fam.multisig ∧
    (ids.foldl (dropTrigger object) w).fam.proposals = w.fam.proposals := by
  induction ids generalizing w with
  | nil => exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl⟩
  | cons id ids ih => exact ih _

theorem nft_frame (ns : List LifecycleDomainObjects.Nft) (w : World State) :
    (ns.foldl dropNft w).ledger = w.ledger ∧
    (ns.foldl dropNft w).fam.sellers = w.fam.sellers ∧
    (ns.foldl dropNft w).fam.buyers = w.fam.buyers ∧
    (ns.foldl dropNft w).fam.multisig = w.fam.multisig ∧
    (ns.foldl dropNft w).fam.proposals = w.fam.proposals := by
  induction ns generalizing w with
  | nil => exact ⟨rfl,rfl,rfl,rfl,rfl⟩
  | cons n ns ih => exact ih _

/-- The account loses everything it held, and everyone loses the rights that named it, its
triggers or its NFTs. Nobody gains a right. -/
theorem rights_after {a} {w v : World State} (h : Torn a w v) (b : AccountId) (p : Perm) :
    v.authz.holds b p = true ↔ (b ≠ a ∧ w.authz.holds b p = true ∧
      AccountRemovalRights.associated w.fam.rights a p = false ∧
      (∀ id ∈ baselineOwned w.fam a, Trigger.associated id p = false) ∧
      (∀ id ∈ c10Owned w.fam a, Trigger.associated id p = false)) ∧
    ∀ n ∈ nftOwned w.fam.objects a,
      LifecycleDomainObjects.nftAssociated w.fam.objects.decode n p = false := by
  obtain ⟨_,_,rfl⟩ := h
  have objs : (erased (rights w a) a).fam.objects = w.fam.objects := by
    show (rightsRemoved w a).fam.objects = _
    unfold rightsRemoved
    exact (trigger_frame ..).1.trans (trigger_frame ..).1
  have az : (erased (rights w a) a).authz = (rightsRemoved w a).authz :=
    LifecycleRetirement.erase_authz ..
  show (nftsRemoved (erased (rights w a) a) a).authz.holds b p = true ↔ _
  unfold nftsRemoved
  rw [nft_fold,objs,az]
  refine and_congr_left' ?_
  unfold rightsRemoved dropMember
  by_cases hb : b = a
  · subst hb
    simp [Authz.holds,put]
  · have same : ({((c10Owned w.fam a).foldl (dropTrigger dropC10)
          ((baselineOwned w.fam a).foldl (dropTrigger dropBaseline)
            (clean w (AccountRemovalRights.associated w.fam.rights a)))).authz with
        direct := put ((c10Owned w.fam a).foldl (dropTrigger dropC10)
          ((baselineOwned w.fam a).foldl (dropTrigger dropBaseline)
            (clean w (AccountRemovalRights.associated w.fam.rights a)))).authz.direct a [],
        roles := put ((c10Owned w.fam a).foldl (dropTrigger dropC10)
          ((baselineOwned w.fam a).foldl (dropTrigger dropBaseline)
            (clean w (AccountRemovalRights.associated w.fam.rights a)))).authz.roles a []} : Authz).holds b p =
        ((c10Owned w.fam a).foldl (dropTrigger dropC10)
          ((baselineOwned w.fam a).foldl (dropTrigger dropBaseline)
            (clean w (AccountRemovalRights.associated w.fam.rights a)))).authz.holds b p := by
      simp [Authz.holds,put,hb]
    refine (Bool.eq_iff_iff.1 same).trans ?_
    rw [trigger_fold,trigger_fold]
    have base : (clean w (AccountRemovalRights.associated w.fam.rights a)).authz =
      LifecycleDomainObjects.filtered w.authz (AccountRemovalRights.associated w.fam.rights a) := rfl
    rw [base,LifecycleDomainObjects.filtered_holds]
    simp [hb,and_assoc]

theorem no_new_right {a} {w v : World State} (h : Torn a w v) (b : AccountId) (p : Perm)
    (held : v.authz.holds b p = true) : b ≠ a ∧ w.authz.holds b p = true :=
  ⟨((rights_after h b p).1 held).1.1,((rights_after h b p).1 held).1.2.1⟩

end Iroha.Isi.Registry.AccountRemoval
