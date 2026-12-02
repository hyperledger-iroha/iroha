import Conformance.Vector

/-!
# Transfer controls

Availability, blacklist, outbound limits and holding limit of one account and definition.
Accounts: 0 owns the domain, 1 owns definitions 10 and 11 (scale 0) and holds 100 of 10, 2 holds 7
of 10, 3 is not registered. No account has stored controls. The cases cover the authority rule
(definition owner, each scoped grant, the owner-only blacklist and non-daily limits, the domain
owner), the expected revision, an unchanged availability, a malformed reason, a missing account or
definition, the numeric scale of a holding limit, duplicate windows, canonical window order, and
records that become empty and are not stored.
-/

namespace Iroha.Conformance.TransferControls
open Iroha Iroha.Conformance Iroha.Isi.Asset

def base : Setup where
  accounts := [0, 1, 2]
  definitions := [{ id := 10, owner := 1 }, { id := 11, owner := 1, scale := some 0 }]
  balances := [⟨1, 10, 100 * whole⟩, ⟨2, 10, 7 * whole⟩]

def grant (name : String) (scope : List Nat) : Setup :=
  { base with grants := [⟨2, ⟨name, scope⟩⟩] }

def cases : List Case := [
  ⟨"controls/availability-owner", 1, base, .availability 2 10 0 false true (some "audit")⟩,
  ⟨"controls/availability-wrong-revision", 1, base, .availability 2 10 1 false true none⟩,
  ⟨"controls/availability-unchanged", 1, base, .availability 2 10 0 true true none⟩,
  ⟨"controls/availability-malformed-reason", 1, base, .availability 2 10 0 false true (some " audit")⟩,
  ⟨"controls/availability-grant", 2, grant "CanSetAssetTransferAvailability" [2, 10],
    .availability 2 10 0 true false none⟩,
  ⟨"controls/availability-not-permitted", 2, base, .availability 2 10 0 true false none⟩,
  ⟨"controls/availability-domain-owner", 0, base, .availability 2 10 0 true false none⟩,
  ⟨"controls/availability-unregistered-account", 1, base, .availability 3 10 0 false true none⟩,
  ⟨"controls/availability-unknown-definition", 1, base, .availability 2 99 0 false true none⟩,
  ⟨"controls/blacklist-owner", 1, base, .blacklist 2 10 true⟩,
  ⟨"controls/blacklist-not-owner", 2, base, .blacklist 2 10 true⟩,
  ⟨"controls/blacklist-clear", 1, base, .blacklist 2 10 false⟩,
  ⟨"controls/holding-owner", 1, base, .holding 2 10 (some (50 * whole))⟩,
  ⟨"controls/holding-fraction-at-scale-0", 1, base, .holding 2 11 (some (whole / 2))⟩,
  ⟨"controls/holding-grant", 2, grant "CanSetAssetHoldingLimit" [2, 10],
    .holding 2 10 (some (5 * whole))⟩,
  ⟨"controls/holding-clear", 1, base, .holding 2 10 none⟩,
  ⟨"controls/limits-owner", 1, base,
    .limits 2 10 [(.month, some (30 * whole)), (.day, some whole)]⟩,
  ⟨"controls/limits-not-owner", 2, base, .limits 2 10 [(.week, some (10 * whole))]⟩,
  ⟨"controls/limits-duplicate-window", 1, base, .limits 2 10 [(.day, some whole), (.day, some (2 * whole))]⟩,
  ⟨"controls/limits-uncapped", 1, base, .limits 2 10 [(.week, none)]⟩]

end Iroha.Conformance.TransferControls
