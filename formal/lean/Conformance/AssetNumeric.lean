import Conformance.Vector

/-!
# Numeric mint, burn and transfer

The cases cover each guard of the three models that a neutral world can reach: authority (owner,
holder, each permission, domain owner), zero and over-large amounts, numeric scale, mintability,
missing definitions and balances, implicit receiving accounts, self-transfer and removal of an
emptied balance.

Accounts: 0 owns the domain, 1 owns definitions and holds 100, 2 may hold 7, 3 is not registered.
Definitions: 10 has no scale, 11 scale 0, 12 scale 2, 13 mintable once, 14 not mintable, 15 has a
limited budget with one mint left, 16 sits at the largest canonical total.
-/

namespace Iroha.Conformance.AssetNumeric
open Iroha Iroha.Conformance Iroha.Isi.Asset.Numeric

def u (n : Nat) : Nat := n * whole

/-- The largest canonical quantity at scale 0, in units. -/
def top : Nat := (2 ^ 511 - 1) * whole

def defs : List Definition := [
  { id := 10, owner := 1 },
  { id := 11, owner := 1, scale := some 0 },
  { id := 12, owner := 1, scale := some 2 },
  { id := 13, owner := 1, mintable := .once },
  { id := 14, owner := 1, mintable := .never },
  { id := 15, owner := 1, mintable := .limited 0 },
  { id := 16, owner := 1 }]

def base : Setup where
  accounts := [0, 1, 2]
  definitions := defs
  balances := [⟨1, 10, u 100⟩, ⟨1, 11, u 100⟩, ⟨1, 12, u 100⟩, ⟨1, 16, top⟩]

def withBob : Setup := { base with balances := base.balances ++ [⟨2, 10, u 7⟩] }

def grant (account : Nat) (name : String) (scope : List Nat) (s : Setup := base) : Setup :=
  { s with grants := s.grants ++ [⟨account, ⟨name, scope⟩⟩] }

def mints : List Case := [
  ⟨"mint/owner", 1, base, .mint 2 10 (u 5)⟩,
  ⟨"mint/owner-existing-balance", 1, base, .mint 1 10 (u 5)⟩,
  ⟨"mint/zero", 1, base, .mint 2 10 0⟩,
  ⟨"mint/holder-is-not-issuer", 2, base, .mint 2 10 (u 5)⟩,
  ⟨"mint/domain-owner", 0, base, .mint 2 10 (u 5)⟩,
  ⟨"mint/unregistered-authority", 3, base, .mint 2 10 (u 5)⟩,
  ⟨"mint/definition-grant", 2, grant 2 "CanMintAssetWithDefinition" [10], .mint 2 10 (u 5)⟩,
  ⟨"mint/account-grant", 2, grant 2 "CanMintAssetToAccount" [10, 2], .mint 2 10 (u 5)⟩,
  ⟨"mint/account-grant-elsewhere", 2, grant 2 "CanMintAssetToAccount" [10, 1], .mint 2 10 (u 5)⟩,
  ⟨"mint/unknown-definition", 1, base, .mint 2 99 (u 5)⟩,
  ⟨"mint/unregistered-account", 1, base, .mint 3 10 (u 5)⟩,
  ⟨"mint/fraction-at-scale-0", 1, base, .mint 2 11 (whole / 2)⟩,
  ⟨"mint/fraction-at-scale-2", 1, base, .mint 2 12 (whole / 4)⟩,
  ⟨"mint/finer-than-scale-2", 1, base, .mint 2 12 (whole / 1000)⟩,
  ⟨"mint/once", 1, base, .mint 2 13 (u 5)⟩,
  ⟨"mint/not-mintable", 1, base, .mint 2 14 (u 5)⟩,
  ⟨"mint/last-limited", 1, base, .mint 2 15 (u 5)⟩,
  ⟨"mint/total-overflow", 1, base, .mint 2 16 (u 1)⟩]

def burns : List Case := [
  ⟨"burn/own", 1, base, .burn 1 10 (u 5)⟩,
  ⟨"burn/all", 1, base, .burn 1 10 (u 100)⟩,
  ⟨"burn/more-than-held", 1, base, .burn 1 10 (u 101)⟩,
  ⟨"burn/zero", 1, base, .burn 1 10 0⟩,
  ⟨"burn/no-balance", 2, base, .burn 2 10 (u 5)⟩,
  ⟨"burn/other-holder", 2, withBob, .burn 1 10 (u 5)⟩,
  ⟨"burn/definition-owner", 1, withBob, .burn 2 10 (u 5)⟩,
  ⟨"burn/domain-owner", 0, withBob, .burn 2 10 (u 5)⟩,
  ⟨"burn/unregistered-authority", 3, base, .burn 1 10 (u 5)⟩,
  ⟨"burn/asset-grant", 2, grant 2 "CanBurnAsset" [1, 10], .burn 1 10 (u 5)⟩,
  ⟨"burn/definition-grant", 2, grant 2 "CanBurnAssetWithDefinition" [10], .burn 1 10 (u 5)⟩,
  ⟨"burn/unknown-definition", 1, base, .burn 1 99 (u 5)⟩,
  ⟨"burn/unknown-definition-not-holder", 2, base, .burn 1 99 (u 5)⟩,
  ⟨"burn/fraction-at-scale-0", 1, base, .burn 1 11 (whole / 2)⟩,
  ⟨"burn/fraction-at-scale-2", 1, base, .burn 1 12 (whole / 4)⟩]

def transfers : List Case := [
  ⟨"transfer/holder", 1, base, .transfer 1 10 2 (u 5)⟩,
  ⟨"transfer/to-existing-balance", 1, withBob, .transfer 1 10 2 (u 5)⟩,
  ⟨"transfer/all", 1, base, .transfer 1 10 2 (u 100)⟩,
  ⟨"transfer/self", 1, base, .transfer 1 10 1 (u 5)⟩,
  ⟨"transfer/more-than-held", 1, base, .transfer 1 10 2 (u 101)⟩,
  ⟨"transfer/zero", 1, base, .transfer 1 10 2 0⟩,
  ⟨"transfer/not-holder", 2, base, .transfer 1 10 2 (u 5)⟩,
  ⟨"transfer/definition-owner", 1, withBob, .transfer 2 10 1 (u 5)⟩,
  ⟨"transfer/domain-owner", 0, base, .transfer 1 10 2 (u 5)⟩,
  ⟨"transfer/unregistered-authority", 3, base, .transfer 1 10 2 (u 5)⟩,
  ⟨"transfer/asset-grant", 2, grant 2 "CanTransferAsset" [1, 10], .transfer 1 10 2 (u 5)⟩,
  ⟨"transfer/definition-grant", 2, grant 2 "CanTransferAssetWithDefinition" [10],
    .transfer 1 10 2 (u 5)⟩,
  ⟨"transfer/no-balance", 2, base, .transfer 2 10 1 (u 5)⟩,
  ⟨"transfer/unknown-definition", 1, base, .transfer 1 99 2 (u 5)⟩,
  ⟨"transfer/unregistered-account", 1, base, .transfer 1 10 3 (u 5)⟩,
  ⟨"transfer/fraction-at-scale-0", 1, base, .transfer 1 11 2 (whole / 2)⟩,
  ⟨"transfer/fraction-at-scale-2", 1, base, .transfer 1 12 2 (whole / 4)⟩]

def cases : List Case := mints ++ burns ++ transfers

end Iroha.Conformance.AssetNumeric
