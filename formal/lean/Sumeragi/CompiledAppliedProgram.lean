import Sumeragi.AppliedNotice

/-! Generated from the production on_block_applied MIR. -/
namespace Sumeragi.CompiledApplied

open AppliedNotice

def tipMatches (s : State) (e : Event) : Bool :=
  if (e.height == s.tip.height) then
    (e.blockHash == s.tip.hash)
  else
    if (some e.height == previousHeight s.tip.height) then
      (s.tip.previous == some e.blockHash)
    else
      false

def watermark {α : Type} (s : State) (hd : Headers) (e : Event)
    (config : Option α) : Option (UInt64 × α) :=
  if (some e.height == ahead s.applied 1) then
    if (hd.height e.header == e.height) then
      if (hd.hash e.header == e.blockHash) then
        if tipMatches s e then
          (match config with | none => none | some xs => some (e.height, xs))
        else
          none
      else
        none
    else
      none
  else
    none

end Sumeragi.CompiledApplied
