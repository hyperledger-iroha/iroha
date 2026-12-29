import Fastpq.Security.ValidationFee

/-! Structural replay of the authority-paid, replay-key-only profile.
The companion Rust oracle checks the real signatures and hash calls. -/

open Fastpq.Security
open NoritoProof (Bytes)

def nibble (c : Char) : Option Nat :=
  if '0' ≤ c ∧ c ≤ '9' then some (c.toNat - 48)
  else if 'a' ≤ c ∧ c ≤ 'f' then some (c.toNat - 87)
  else none

def bytes : List Char → Option Bytes
  | [] => some []
  | [_] => none
  | a::b::cs => do
    let high ← nibble a
    let low ← nibble b
    return (16 * high + low).toUInt8 :: (← bytes cs)

def hex (bs : Bytes) : String :=
  let digits := "0123456789abcdef".toList.toArray
  String.ofList (bs.flatMap fun b => [digits[b.toNat / 16]!,digits[b.toNat % 16]!])

def shown {α} [ToString α] (v : Option α) : String := (v.map toString).getD "-"

def payment (raw : Bytes) : Option String := do
  let e ← SignedWire.decode raw
  let view ← PayloadWire.parse e.payload
  let p := PayloadWire.project view
  let body ← PayloadWire.writer (some view) p
  guard (body == e.payload && p.metadata.all fun v => ReplayFields.replayKey v.1)
  let tx : TransactionAuth.Signed := ⟨p,body,.ed25519 e.key,e.signature,none⟩
  let n ← Payment.frame tx
  let amount := view.call.amount.units
  let limits := p.charges.map fun c => s!"{c.kind.val}={c.amount}"
  let read := fun name => (p.metadata.lookup name).bind ReplayFields.unsigned
  return String.intercalate "\t" [hex body,toString n,toString (ValidationFee.metered tx),
    hex (TransactionAuth.external body),
    toString amount,shown view.call.scope,shown p.nonce,shown p.gas,
    shown (read "tx_sequence"),shown (read "expires_at_height"),
    if limits.isEmpty then "-" else String.intercalate "," limits]

def main : IO Unit := do
  let input ← IO.getStdin
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    let parts := (line.dropEndWhile (· == '\n')).toString.splitOn "\t"
    let result := match parts with
      | [_,s] => (bytes s.toList).bind payment
      | [_,"u64",s] => ((bytes s.toList).bind ReplayFields.unsigned).map toString
      | _ => none
    IO.println s!"{parts.headD "-"}\t{result.getD "reject"}"
