import Conformance.TransferControls

/-! The IVM host queues one DAY window for the daily-limit builtin. The definition owner can set
it directly. Every delegate needs a grant scoped to the definition, alias domain and data space
of the target, and three matching active SNS rows. Account 0 owns the domain, 1 the definitions,
2 the labelled target, and 4 is an unrelated delegate. The ordinary block time is 10 ms. -/

namespace Iroha.Conformance.DailyLimits

open Iroha Iroha.Conformance

def aliasRow : DailyAlias := ⟨2, some 0, 0, some 2, some 2, some 2, 100⟩

def token (definition domain space : Nat) : Perm :=
  ⟨"CanSetAssetTransferDailyLimit", [definition, domain, space]⟩

def dailyGrant : Perm := token 10 0 0

def base : Setup :=
  { TransferControls.base with
    accounts := [0, 1, 2, 4]
    dailyAliases := [aliasRow]
    nfts := [⟨5, 2⟩]
    metadata := [⟨1, 10, "frame", "7"⟩] }

def withGrant (p : Perm) : Setup := { base with grants := [⟨4, p⟩] }

def granted : Setup := withGrant dailyGrant

def withAlias (row : DailyAlias) : Setup := { granted with dailyAliases := [row] }

def cap (a d : Nat) : Call := .limits a d [(.day, some (12 * whole))]

def cases : List Case := [
  ⟨"daily/owner-unlabelled-target", 1, base, cap 1 10⟩,
  ⟨"daily/exact-direct-grant", 4, granted, cap 2 10⟩,
  ⟨"daily/exact-role-grant", 4, { base with roles := [⟨8, [dailyGrant], [4]⟩] }, cap 2 10⟩,
  ⟨"daily/delegate-clear", 4, granted, .limits 2 10 [(.day, none)]⟩,
  ⟨"daily/exact-grant-zero-cap", 4, granted, .limits 2 10 [(.day, some 0)]⟩,
  ⟨"daily/wrong-definition-grant", 4, withGrant (token 11 0 0), cap 2 10⟩,
  ⟨"daily/wrong-domain-grant", 4, withGrant (token 10 1 0), cap 2 10⟩,
  ⟨"daily/wrong-data-space-grant", 4, withGrant (token 10 0 1), cap 2 10⟩,
  ⟨"daily/non-day-with-exact-grant", 4, granted, .limits 2 10 [(.week, some whole)]⟩,
  ⟨"daily/no-window-with-exact-grant", 4, granted, .limits 2 10 []⟩,
  ⟨"daily/two-windows-with-exact-grant", 4, granted, .limits 2 10 [(.day, some whole), (.month, none)]⟩,
  ⟨"daily/domain-owner", 0, base, cap 2 10⟩,
  ⟨"daily/unrelated", 4, base, cap 2 10⟩,
  ⟨"daily/unregistered-authority", 3, base, cap 2 10⟩,
  ⟨"daily/unregistered-target", 4, granted, cap 3 10⟩,
  ⟨"daily/owner-unregistered-target", 1, base, cap 3 10⟩,
  ⟨"daily/unknown-definition", 4, granted, cap 2 99⟩,
  ⟨"daily/missing-label", 4, { granted with dailyAliases := [] }, cap 2 10⟩,
  ⟨"daily/root-alias", 4, withAlias { aliasRow with domain := none }, cap 2 10⟩,
  ⟨"daily/unresolved-data-space", 4,
    withAlias { aliasRow with space := 9, leaseOwner := none }, cap 2 10⟩,
  ⟨"daily/no-lease", 4, withAlias { aliasRow with leaseOwner := none }, cap 2 10⟩,
  ⟨"daily/expired-at-block-time", 4, withAlias { aliasRow with expires := ordinaryTimeMs }, cap 2 10⟩,
  ⟨"daily/one-ms-before-expiry", 4, withAlias { aliasRow with expires := ordinaryTimeMs + 1 }, cap 2 10⟩,
  ⟨"daily/lease-owner-mismatch", 4, withAlias { aliasRow with leaseOwner := some 1 }, cap 2 10⟩,
  ⟨"daily/no-forward-index", 4, withAlias { aliasRow with indexOwner := none }, cap 2 10⟩,
  ⟨"daily/forward-index-mismatch", 4, withAlias { aliasRow with indexOwner := some 1 }, cap 2 10⟩,
  ⟨"daily/no-rekey", 4, withAlias { aliasRow with rekeyOwner := none }, cap 2 10⟩,
  ⟨"daily/rekey-owner-mismatch", 4, withAlias { aliasRow with rekeyOwner := some 1 }, cap 2 10⟩]

end Iroha.Conformance.DailyLimits
