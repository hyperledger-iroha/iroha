import Iroha.Isi.Asset.Routing
import Iroha.Isi.Custody.Movement

/-! Ambient scope resolution for custody operations constructed with unqualified asset IDs.
This follows asset.rs::resolve_numeric_asset_transfer_scope through the Asset family's
authoritative-route, source hint, destination hint, and partition checks. Both endpoints
use the ledger snapshot immediately preceding this movement. -/
namespace Iroha.Isi.Custody.MovementRoute

open Iroha.Isi.Asset (Routing.State)

def key (who : AccountId) (d : AssetDefId) (scope : Scope := .global) : AssetKey :=
  ⟨who,d,scope⟩

def ambient (s : Asset.Routing.State) (l : Ledger) (d : AssetDefId) (from_ to_ : AccountId) :
    Option (Scope × Scope) :=
  (Asset.Routing.transferKeys s l (key from_ d) (key to_ d)).toOption.map
    (fun p => (p.1.scope,p.2.scope))

theorem transferKeys_identity {s l x y u v}
    (h : Asset.Routing.transferKeys s l x y = .ok (u,v)) :
    u.account = x.account ∧ u.definition = x.definition ∧
    v.account = y.account ∧ v.definition = y.definition := by
  unfold Asset.Routing.transferKeys at h
  simp only [bind, Except.bind, pure, Except.pure] at h
  repeat' first | split at h | contradiction
  cases h
  constructor
  · exact (Asset.Routing.resolve_preserves_identity (by assumption)).1
  constructor
  · exact (Asset.Routing.resolve_preserves_identity (by assumption)).2
  · exact Asset.Routing.resolve_preserves_identity (by assumption)

theorem ambient_ok {s l d x y ss ds} :
    ambient s l d x y = some (ss,ds) ↔
      Asset.Routing.transferKeys s l (key x d) (key y d) = .ok (key x d ss,key y d ds) := by
  cases h : Asset.Routing.transferKeys s l (key x d) (key y d) with
  | error e => simp [ambient,h,Except.toOption]
  | ok p =>
    obtain ⟨⟨xa,xd,xs⟩,⟨ya,yd,ys⟩⟩ := p
    unfold ambient
    rw [h]
    obtain ⟨ha,hb,hc,hd⟩ := transferKeys_identity h
    change xa = x at ha
    change xd = d at hb
    change ya = y at hc
    change yd = d at hd
    subst xa xd ya yd
    simp [key,Except.toOption]

def kernel (s : Asset.Routing.State) (l : Ledger)
    (admission : String → AssetKey → AssetKey → Nat → Bool) : Kernel :=
  ⟨ambient s l,admission⟩

/-- `view` is evaluated after any account creation, fee settlement, or earlier movement. -/
def moveAt (route : σ → Asset.Routing.State)
    (admits : σ → String → AssetKey → AssetKey → Nat → Bool)
    (cls : String) (d : AssetDefId) (x y : AccountId) (q : Nat) : Prog σ Unit := do
  let w ← view
  kernelMove (kernel (route w.fam) w.ledger (admits w.fam)) cls d x y q

theorem moveAt_ok {route admits cls d x y q} {w v : World σ} :
    (moveAt route admits cls d x y q).run w = .ok ((),v) ↔
      q ≠ 0 ∧ ∃ ss ds, Asset.Routing.transferKeys (route w.fam) w.ledger (key x d) (key y d) =
        .ok (key x d ss,key y d ds) ∧ admits w.fam cls (key x d ss) (key y d ds) q = true ∧
        ∃ l, w.ledger.move (key x d ss) (key y d ds) q = .ok l ∧ v = {w with ledger := l} := by
  simp [moveAt,kernelMove_ok_iff,kernel,ambient_ok,key]

theorem moveAt_within {c : Effects} (hc : c.moves = true) (route admits cls d x y q) :
    (moveAt (σ := σ) route admits cls d x y q).Within c := by
  unfold moveAt
  effects [kernelMove_within hc]

end Iroha.Isi.Custody.MovementRoute
