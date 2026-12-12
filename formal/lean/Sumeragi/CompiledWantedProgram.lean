import Sumeragi.DelayedApply

/-! Generated from Core::wanted_body_hash, its is_none_or closure, and the
production body, allocation-owner and active-config accessors. A pool id is
present exactly for charged shared custody. The projected header hash is the
result of hashing that header with the Core's crypto implementation. -/
namespace Sumeragi.CompiledWanted

def funded (pool : Nat) : Option Nat → Bool
  | none => false
  | some owner => owner == pool

def key (a : DelayedApply.Authority) (w : DelayedApply.Wants) (p : KuraAppend.Body) : Option Nat :=
  let bh := p.header.hash
  match w bh with
  | none => none
  | some height =>
    if p.header.height != height then none
    else if !(funded a.pool p.availabilityPool && funded a.pool p.payloadPool) then none
    else if p.source.instanceId != a.instanceId then none
    else
      match a.config height with
      | none => none
      | some current => if p.source.config != current then none else some bh

end Sumeragi.CompiledWanted
