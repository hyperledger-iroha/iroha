import FastpqTapeInput
import FastpqArchiveJournal
import FastpqUserPurpose

/-! Reconstruct every canonical body, nominal frame and intermediate hash
from the source fields. No digests or encoded records are read by Lean. -/
namespace Fastpq.Security.JournalReplay
open PaymentDigest (hex)
open TapeInput (bytes)
open EffectJournal

private def run : IO Unit := do
  let c ← TapeInput.readContext
  let t ← TapeInput.load
  let d : EffectTape.Data := ⟨c,t⟩
  let ctx := EffectContext.frame c
  unless EffectContext.readFrame ctx == some c do throw (IO.userError "context mismatch")
  let core := (← IO.getEnv "FASTPQ_TAPE_CASE") == some "core"
  let mut j := new ctx
  IO.println (String.intercalate "\t" ["context",hex (EffectContext.body c),hex ctx,
    hex (hash contextTag ctx).toList,hex j.chain.toList])
  for e in t do
    if core then
      if let .transfer _ l _ r v := e.op then
        unless e.purpose == UserPurpose.digest l.account l r v.amount do
          throw (IO.userError "unexpected transfer authorization digest")
    let frame := EffectWire.frame e
    unless (EffectWire.readFrame frame).map EffectWire.frame == some frame &&
        (EffectWire.readFrame (frame.set 6 0)).isNone do
      throw (IO.userError "effect mismatch")
    let some next := append EffectWire.frame j e | throw (IO.userError "ordinal mismatch")
    j := next
    IO.println (String.intercalate "\t" ["effect",toString e.ordinal,hex (EffectWire.body e),
      hex frame,hex (hash effectTag frame).toList,hex j.chain.toList])
  let raw := EffectTape.body d
  let lim : FundedTape.Limits := ⟨2*t.length,8*t.length⟩
  let some o := FundedTape.prepare t lim | throw (IO.userError "preparation failed")
  -- Only transfers have endpoint fields in the alignment check. The
  -- other variants use the two ports of the normalized entry.
  let records := List.zipWith (fun (e : FundedTape.Effect) row =>
      let (l,r) : TransferPolicy.Asset × TransferPolicy.Asset := match e.op with
        | .transfer _ x _ y _ => (x.project,y.project)
        | _ => (⟨0,0,none⟩,⟨0,0,none⟩)
      EffectSelection.Record.mk e.ordinal e.authority e.purpose l r row) t o.rows
  let a : ArchiveJournal.Tape := ⟨c.1,c.2,records⟩
  let store := [(c.2.hash,raw)]
  let other := {c.1 with height := c.1.height+1}
  let bad := records.map fun r => {r with ordinal := r.ordinal+1}
  unless ArchiveJournal.digest store lim a == some (digest j) &&
      (ArchiveJournal.digest [] lim a).isNone &&
      (ArchiveJournal.digest store lim {a with source := other}).isNone &&
      (ArchiveJournal.digest store lim {a with effects := bad}).isNone &&
      (ArchiveJournal.digest store ⟨0,0⟩ a).isNone &&
      (ArchiveJournal.digest [(c.2.hash,raw ++ [0])] lim a).isNone do
    throw (IO.userError "archive comparison failed")
  let frame := EffectTape.frame d
  unless (EffectTape.readFrame frame).map EffectTape.body == some raw &&
      (EffectTape.read (raw ++ [0])).isNone && (EffectTape.readFrame (frame.set 6 0)).isNone &&
      EffectTape.digest d == some (digest j) do throw (IO.userError "tape mismatch")
  IO.println (String.intercalate "\t" ["tape",hex raw,hex frame,hex (digest j).toList])

#eval run
end Fastpq.Security.JournalReplay
