import Conformance.Vector

/-! Domain and asset-definition ownership with bound and unbound source aliases. Domain 0 belongs to
account 0. Definitions 10 and 11 belong to accounts 1 and 2; both have outstanding balances.
The replay compares both primary owners, the raw inverse indexes, and Musubi generation rows. -/
namespace Iroha.Conformance.OwnershipTransfers
open Iroha Iroha.Conformance

def base : Setup where
  accounts := [0,1,2]
  definitions := [{ id := 10, owner := 1 }, { id := 11, owner := 2 }]
  balances := [⟨1,10,3 * whole⟩, ⟨2,11,4 * whole⟩]
  grants := [⟨0, ⟨"CanSetParameters", []⟩⟩]

def generation (n : Nat) : Setup := {base with generations := [(0,n)]}

/-- domain4.universal has a canonical name but no registered domain row. -/
def label : DailyAlias :=
  ⟨1, some 4, 0, some 1, some 1, some 1, 100⟩

def aliasSetup (a : DailyAlias) : Setup := { base with dailyAliases := [a] }

def cases : List Case := [
  ⟨"ownership/domain-first-transfer", 0, base, .transferDomain 0 0 2⟩,
  ⟨"ownership/domain-next-generation", 0, generation 8, .transferDomain 0 0 2⟩,
  ⟨"ownership/domain-self-keeps-absent-generation", 0, base, .transferDomain 0 0 0⟩,
  ⟨"ownership/domain-self-keeps-maximum-generation", 0, generation (2^64-1), .transferDomain 0 0 0⟩,
  ⟨"ownership/domain-generation-overflow", 0, generation (2^64-1), .transferDomain 0 0 2⟩,
  ⟨"ownership/domain-noncanonical-generation", 0, generation 1, .transferDomain 0 0 2⟩,
  ⟨"ownership/domain-source-not-owner", 2, base, .transferDomain 0 2 1⟩,
  ⟨"ownership/domain-owner-names-wrong-source", 0, base, .transferDomain 0 2 1⟩,
  ⟨"ownership/domain-unrelated-signer", 2, base, .transferDomain 0 0 1⟩,
  ⟨"ownership/domain-preflight-live-alias-missing-parent", 2, aliasSetup label, .transferDomain 0 1 0⟩,
  ⟨"ownership/domain-preflight-expired-alias", 2, aliasSetup {label with expires := ordinaryTimeMs},
    .transferDomain 0 1 0⟩,
  ⟨"ownership/domain-preflight-split-alias", 2, aliasSetup {label with rekeyOwner := some 0},
    .transferDomain 0 1 0⟩,
  ⟨"ownership/domain-unregistered-signer", 3, base, .transferDomain 0 0 1⟩,
  ⟨"ownership/domain-missing-source", 3, base, .transferDomain 0 3 1⟩,
  ⟨"ownership/domain-missing-destination", 0, base, .transferDomain 0 0 3⟩,
  ⟨"ownership/domain-missing-domain", 0, base, .transferDomain 9 0 2⟩,
  ⟨"ownership/domain-preflight-before-destination", 2, base, .transferDomain 0 0 3⟩,
  ⟨"ownership/domain-preflight-unknown-object", 2, base, .transferDomain 9 0 3⟩,
  ⟨"ownership/definition-new-owner", 1, generation 4, .transferDefinition 10 1 2⟩,
  ⟨"ownership/definition-self", 1, base, .transferDefinition 10 1 1⟩,
  ⟨"ownership/definition-domain-owner-without-authority", 0, base, .transferDefinition 10 1 2⟩,
  ⟨"ownership/definition-owner-names-wrong-source", 1, base, .transferDefinition 10 2 0⟩,
  ⟨"ownership/definition-source-not-owner", 2, base, .transferDefinition 10 2 0⟩,
  ⟨"ownership/definition-unregistered-signer", 3, base, .transferDefinition 10 1 2⟩,
  ⟨"ownership/definition-missing-source", 3, base, .transferDefinition 10 3 2⟩,
  ⟨"ownership/definition-missing-destination", 1, base, .transferDefinition 10 1 3⟩,
  ⟨"ownership/definition-missing-definition", 1, base, .transferDefinition 99 1 2⟩,
  ⟨"ownership/definition-preflight-before-destination", 0, base, .transferDefinition 10 1 3⟩,
  ⟨"ownership/definition-preflight-unknown-object", 0, base, .transferDefinition 99 1 3⟩]

end Iroha.Conformance.OwnershipTransfers
