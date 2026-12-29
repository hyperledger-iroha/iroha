import FastpqTransactionFields

/-! Differential replay for scripts/formal/fastpq_transaction_fields.py.
Only owner zero is active. Unreachable store addresses record observations
of prefix attempts, child calls and attachment binding. Compare the result of
the instrumented walker with the unmodified one on each input. -/

namespace Fastpq.Security.TransactionFieldsReplay
open FieldDebit TransactionFields
open NoritoProof (Bytes)
set_option maxRecDepth 4096

def code : Role → Nat
  | .signature => 1 | .payload => 2 | .multisig => 3 | .witness => 4
  | .domain => 5 | .authority => 6 | .created => 7 | .instructions => 8
  | .ttl => 9 | .nonce => 10 | .fee => 11 | .metadata => 12 | .attachments => 13

def meter (n : Nat) : Runtime.Meter :=
  ⟨0,n.toUInt64,by rw [UInt64.le_iff_toNat_le]; exact Nat.zero_le _⟩

def selected (s : Tls) := (s.selected.getD 255).toNat
def high (s : Tls) := (s.payload.map Payload.high).getD 0
def paid (s : Tls) := (s.thread.store 0).bytes.used.toNat

/-- One event spans two inactive cells. The first cell of the log counts events. -/
def note (tag ptr len value : Nat) (s : Tls) : Tls :=
  let st := s.thread.store
  let n := (st 1).depth
  let x := { st 1 with sequence := tag, field := ptr, depth := len, elements := meter value }
  let y := { st 1 with sequence := selected s, field := high s, depth := paid s }
  let out := Runtime.write (Runtime.write (Runtime.write st (2*n+2) x) (2*n+3) y)
    1 { st 1 with depth := n+1 }
  { s with thread := { s.thread with store := out } }

def watched : Walker Nat := fun ops r roles c =>
  roles.foldl (fun a role =>
    if a.failed.isSome then a else
      let t := note 0 (r.base+a.offset) (r.bytes.length-a.offset) r.flags.toNat a.tls
      current ops r [role] { a with tls := t }) c

def services (target mode : Nat) : Services Nat where
  decode role ptr bs s :=
    let n := code role
    let v := (bs.headD 0).toNat
    let t := note n ptr bs.length v s
    -- Change the layout inside both guarded and unguarded calls.
    let t := if role = .signature ∨ role = .instructions ∨ (mode = 6 ∧ n = target) then
      { t with selected := some (if s.effective = 0 then 2 else 0) } else t
    let debit := if mode = 5 ∧ n = target then
        Runtime.reserve .bytes 1 t.thread.store t.active.ids
      else (true,t.thread.store)
    let t := { t with thread := { t.thread with store := debit.2 } }
    let used := if n ≠ target then bs.length else
      if mode = 2 then bs.length-1 else if mode = 3 then bs.length+1 else bs.length
    (if (n = target ∧ mode = 1) ∨ !debit.1 then none else some (v,used),t)
  empty _ s := (none,s)
  archivedZero _ := false
  -- All nine fixture values fit in six bits. Retain their order at binding.
  construct fields := fields.foldl (fun acc p => acc * 64 + p.2) 0
  bindAttachments v s := (mode != 4,note 14 0 0 v s)

def initial (flags : UInt8) (bs : Bytes) (cap ceiling : Nat) : Tls :=
  let st : Runtime.Store := fun _ => ⟨0,ceiling,0,meter 0,meter cap⟩
  ⟨⟨⟨[[0]],0⟩,st⟩,0,some ⟨0,bs.length,0,some flags⟩,none⟩

def result (c : Cursor Nat) : List Nat :=
  let outcome := match c.failed with
    | none => 0 | some .length => 1 | some .ceiling => 2
    | some .allocation => 3 | some .child => 4 | some .attachment => 5
  [outcome,c.offset,selected c.tls,high c.tls,paid c.tls]

def events (s : Tls) : List Nat :=
  let st := s.thread.store
  (List.range (st 1).depth).flatMap fun i =>
    let x := st (2*i+2)
    let y := st (2*i+3)
    [x.sequence,x.field,x.depth,y.sequence,y.field,y.depth,x.elements.limit.toNat]

def replay (row : List Nat) : IO Unit := do
  let signedCase::flags::target::mode::cap::ceiling::wire := row
    | throw (IO.userError "short fixture header")
  let bs := wire.map Nat.toUInt8
  let ops := services target mode
  let s := initial flags.toUInt8 bs cap ceiling
  let run := if signedCase = 1 then @signed Nat else @payload Nat
  let c := run current ops 0 bs s
  let w := run watched ops 0 bs s
  unless result c == result w && c.attempted == w.attempted && c.values == w.values do
    throw (IO.userError "observer changed the record walk")
  IO.println (String.intercalate " " ((result c ++ events w.tls).map toString))

end Fastpq.Security.TransactionFieldsReplay

def main : IO Unit := do
  let input ← IO.getStdin
  repeat
    let line ← input.getLine
    if line.isEmpty then break
    let some row := (line.trimAscii.toString.splitOn " ").mapM String.toNat?
      | throw (IO.userError "invalid decimal fixture")
    Fastpq.Security.TransactionFieldsReplay.replay row
