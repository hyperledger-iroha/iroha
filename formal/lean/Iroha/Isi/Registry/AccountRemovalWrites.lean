import Iroha.Isi.Registry.AccountRemovalState

/-! Writes of Unregister<Account> after every refusal condition has passed, in order: inbound
permissions, the account's triggers, its direct and role rows, its balances, NFTs, identity,
sequence, alias and continuity rows, UAID and opaque identifiers. The handler enumerates NFTs
by the owner index and by the primary table; trigger ids come from the primary rows. -/
namespace Iroha.Isi.Registry.AccountRemoval
open Metadata (put)
open Iroha.Isi.Account
open Iroha.Isi.Account.Alias (Bindings Label)

/-- Remove every direct and role permission selected by a predicate. -/
def clean (w : World State) (erase : Perm → Bool) : World State :=
  {w with
    authz := LifecycleDomainObjects.filtered w.authz erase
    fam := {w.fam with triggers := {w.fam.triggers with
      permissions := LifecycleDomainObjects.pruned w.fam.triggers.permissions w.authz erase}}}

/-- One baseline trigger row, without the C10 precedence of the public lookup. -/
def dropBaseline (s : Trigger.State) (id : Nat) : Trigger.State :=
  match s.ids id with
  | none => s
  | some k => {s with
      generation := put s.generation id none, eligibility := put s.eligibility id none
      ids := put s.ids id none, rows := put s.rows k (put (s.rows k) id none)
      active := put s.active k (put (s.active k) id false)
      postings := if k = .data then fun i => Trigger.removePosting id (s.postings i) else s.postings
      contracts := Trigger.dropBlob s (s.rows k id)}

def dropC10 (s : Trigger.State) (id : Nat) : Trigger.State :=
  {s with generation := put s.generation id none, eligibility := put s.eligibility id none
          c10 := put s.c10 id none, candidates := put s.candidates id none}

def dropTrigger (object : Trigger.State → Nat → Trigger.State) (w : World State) (id : Nat) : World State :=
  let t := object w.fam.triggers id
  let t := {t with consents := if Trigger.consentEnabled t then put t.consents id none else t.consents}
  clean {w with fam := {w.fam with triggers := t}} (Trigger.associated id)

def baselineOwned (s : State) (a : AccountId) : List Nat :=
  s.baselineKeys.filter fun id => ((s.triggers.ids id).bind (fun k => s.triggers.rows k id)).any (·.owner == a)

def c10Owned (s : State) (a : AccountId) : List Nat :=
  s.c10Keys.filter fun id => (s.triggers.c10 id).any (·.owner == a)

/-- Direct grants and memberships of the account. Role definitions survive. -/
def dropMember (w : World State) (a : AccountId) : World State :=
  let t := w.fam.triggers.permissions
  {w with
    authz := {w.authz with direct := put w.authz.direct a [], roles := put w.authz.roles a []}
    fam := {w.fam with triggers := {w.fam.triggers with
      permissions := {t with directRow := put t.directRow a false}}}}

def rightsRemoved (w : World State) (a : AccountId) : World State :=
  let base := w.fam
  let w := clean w (AccountRemovalRights.associated base.rights a)
  let w := (baselineOwned base a).foldl (dropTrigger dropBaseline) w
  let w := (c10Owned base a).foldl (dropTrigger dropC10) w
  dropMember w a

def nftOwned (o : LifecycleDomainObjects.State) (a : AccountId) : List LifecycleDomainObjects.Nft :=
  o.nftKeys.filter fun n => (o.ownerNfts a n && (o.nfts n).isSome) || (o.nfts n).any (·.1 == a)

def dropNft (w : World State) (n : LifecycleDomainObjects.Nft) : World State :=
  let w := clean w (LifecycleDomainObjects.nftAssociated w.fam.objects.decode n)
  let o := w.fam.objects
  let owner := (o.nfts n).map Prod.fst
  {w with fam := {w.fam with objects := {o with
    nfts := put o.nfts n none, nftKeys := o.nftKeys.filter (· != n)
    ownerNfts := owner.elim o.ownerNfts (fun x => put o.ownerNfts x (put (o.ownerNfts x) n false))
    domainNfts := if owner.isSome then put o.domainNfts n.domain (put (o.domainNfts n.domain) n false)
                  else o.domainNfts}}}

def nftsRemoved (w : World State) (a : AccountId) : World State :=
  (nftOwned w.fam.objects a).foldl dropNft w

/-- `remove_account_alias_bindings_for_account`, then each label's continuity record. -/
def dropLabel (b : Bindings) (k : Label) : Bindings :=
  match b.history k with
  | none => b
  | some h =>
    let people := h.active :: h.previous
    {b with history := Alias.put b.history k none
            byHistory := fun x => if people.contains x then (b.byHistory x).erase k else b.byHistory x}

def aliasesRemoved (b : Bindings) (a : AccountId) : Bindings :=
  let labels := b.byOwner a
  let b := {b with byOwner := Alias.put b.byOwner a []
                   owner := fun k => if labels.contains k then none else b.owner k}
  labels.foldl dropLabel (Alias.refresh b a false)

/-- Rebuild of the UAID's data space memberships after its account was removed. -/
def rebuilt (s : Rekey.Directory.State) (u : Nat) : Rekey.Directory.State :=
  Rekey.Directory.axt {s with
    bindings := {s.bindings with uaidSpaces := Alias.put s.bindings.uaidSpaces u []}
    boundKeys := s.boundKeys.erase u}

/-- Identity, sequence, alias, UAID and opaque rows. The account value is read before removal. -/
def identityRemoved (s : State) (a : AccountId) : State :=
  let uaid := (s.details a).bind (·.uaid)
  let opaqueIds := ((s.details a).map (·.opaqueIds)).getD []
  let b := s.dir.bindings
  let b := {b with primaryLabel := Alias.put b.primaryLabel a none, uaid := Alias.put b.uaid a none}
  let d := {s.dir with bindings := aliasesRemoved b a, accounts := Alias.put s.dir.accounts a false}
  let d := match uaid with
    | none => d
    | some u => rebuilt {d with uaidAccounts := Alias.put d.uaidAccounts u none} u
  {s with
    details := put s.details a none, sequence := put s.sequence a none
    -- The Deleted notification drops the scope entry again and refreshes the AXT cache.
    dir := Rekey.Directory.axt d
    opaqueUaid := fun k => if opaqueIds.contains k then none else s.opaqueUaid k
    claims := fun k => if opaqueIds.contains k then none else s.claims k}

def withoutAccount (l : Ledger) (a : AccountId) : Ledger := {l with account := put l.account a false}

end Iroha.Isi.Registry.AccountRemoval
