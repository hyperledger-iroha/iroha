import FastpqChargedPayment

/-! Run FASTPQ_REVEAL_FIXTURES/tx.bin through the charged record walker.
The fixture callbacks admit depth, accept exactly the absent attachment
descriptor, and consume other children without charging their internal work.
The 1065 bytes below cover the record bodies and signature sequence only. -/

namespace Fastpq.Security.ChargedExample
open FieldDebit TransactionFields ChargedPayment
open NoritoProof (Bytes)

private def meter (limit : UInt64) : Runtime.Meter :=
  ⟨0,limit,by rw [UInt64.le_iff_toNat_le]; exact Nat.zero_le _⟩

private def base := 4096

/-- Two owners, one repeated in the nested scope. Start the debit at
owner 1 so its successful update is visible when owner 0 refuses. -/
private def state (raw : Bytes) (bytes elements : UInt64) (sequence field : Nat) : Tls :=
  let primary : Runtime.Cell := ⟨sequence,field,16,meter elements,meter bytes⟩
  let parent : Runtime.Cell := ⟨256,1024,16,meter 256,meter 4096⟩
  let store : Runtime.Store := fun i => if i = 0 then primary else parent
  ⟨⟨⟨[[1,0],[0]],0⟩,store⟩,1,some ⟨base,raw.length,0,some 2⟩,none⟩

private def inputs : Inputs where
  grant n := n == 64
  depth _ := true
  other _ _ bs s := (some bs.length,s)
  bindAttachments bs s :=
    let absent := match CompactFields.read 9 bs with
      | some [_,_,_,_,_,_,_,_,[0]] => true
      | _ => false
    (absent,s)

private def check (ok : Bool) (msg : String) : IO Unit :=
  unless ok do throw (IO.userError msg)

private def spent (s : Tls) (owner : Nat) : Nat × Nat :=
  let cell := s.thread.store owner
  (cell.elements.used.toNat,cell.bytes.used.toNat)

private def controls (raw : Bytes) : IO Unit := do
  let exact := state raw 1065 64 64 411
  let denied := {inputs with grant := fun _ => false}
  let tests : List (String × Inputs × Tls × Option Failure × (Nat × Nat) × (Nat × Nat)) := [
    ("exact",inputs,exact,none,(64,1065),(64,1065)),
    ("final byte",inputs,state raw 1064 64 64 411,some .allocation,(64,1015),(64,1065)),
    ("payload ceiling",inputs,state raw 1065 64 64 410,some .ceiling,(64,202),(64,202)),
    ("sequence ceiling",inputs,state raw 1065 64 63 411,some .child,(0,138),(0,138)),
    ("element budget",inputs,state raw 1065 63 64 411,some .child,(0,138),(64,138)),
    ("sequence bytes",inputs,state raw 201 64 64 411,some .child,(64,138),(64,202)),
    ("allocation denied",denied,exact,some .child,(64,202),(64,202)),
    ("depth denied",{inputs with depth := fun _ => false},exact,some .child,(0,138),(0,138))]
  for (name,i,s,failed,owner0,owner1) in tests do
    check (s.active.ids == [1,0]) "unexpected layer order"
    let c := signed current (services i) (base+1) (raw.drop 1) s
    check (c.failed == failed) s!"{name} failed at the wrong stage"
    check (spent c.tls 0 == owner0 && spent c.tls 1 == owner1) s!"{name} changed counter order"
    check (c.tls.selected == none) s!"{name} leaked the record layout"
    check ((parse i base s raw).isNone == failed.isSome) s!"{name} changed the parse result"
  IO.println "Matched 64 elements and 1065 charged bytes on both owners, including seven refusal traces."

private def mutations (raw : Bytes) (e : SignedWire.Envelope) : IO Unit := do
  let generous := {inputs with grant := fun _ => true}
  let parseWide := fun bs => parse generous base (state bs 4096 256 256 1024) bs
  check (parseWide raw == some e) "wide-budget baseline failed"
  let zero := SignedWire.encode {e with signature := List.replicate 64 0}
  check (SignedWire.decode zero).isSome "zero control lost its envelope"
  let attached := raw.set 553 1
  let some modified := SignedWire.decode attached | throw (IO.userError "attachment changed framing")
  check (PayloadWire.decode modified.payload).isNone "typed reader accepted an invalid descriptor"
  let permissive := {generous with bindAttachments := fun _ s => (true,s)}
  check ((parse permissive base (state attached 4096 256 256 1024) attached).isSome)
    "attachment control failed before binding"
  -- Grow both enclosing fields, so only the element prefix is noncanonical.
  let longer := (raw.set 1 139).set 3 137
  let nonminimal := longer.take 13 ++ [129,0] ++ longer.drop 14
  let tests : List (String × Bytes) := [
    ("version",raw.set 0 2), ("all zero",zero),
    ("signature field length",raw.set 1 137), ("tuple length",raw.set 3 135),
    ("short count",raw.set 5 63), ("long count",raw.set 5 65),
    ("first element length",raw.set 13 2), ("nonminimal prefix",nonminimal),
    ("payload length",raw.set 141 154), ("instruction length",raw.set 249 128),
    ("attachment descriptor",attached), ("multisig",raw.set 555 1),
    ("witness length",raw.set 556 49), ("truncated key",raw.take 606),
    ("duplicate witness",raw ++ raw.drop 556)]
  for (name,bs) in tests do
    check (bs != raw) s!"{name} did not change the fixture"
    check (parseWide bs).isNone s!"accepted {name}"
  let short := {inputs with other := fun role _ bs s =>
    (some (if role = .fee then bs.length-1 else bs.length),s)}
  check (parse short base (state raw 1065 64 64 411) raw).isNone "accepted short fee consumption"
  IO.println s!"Rejected {tests.length} wire changes and short child consumption."

def run (path : System.FilePath) : IO Unit := do
  let raw := (← IO.FS.readBinFile path).data.toList
  check (raw.length == 607) "expected the 607-byte payment fixture"
  let some got := parse inputs base (state raw 1065 64 64 411) raw
    | throw (IO.userError "charged parser rejected the fixture")
  let some expected := SignedWire.decode raw | throw (IO.userError "signed wire rejected the fixture")
  check (got.signature == expected.signature && got.signature.length == 64) "signature mismatch"
  check (got.payload == expected.payload && got.payload.length == 411) "payload mismatch"
  check (got.key == expected.key && got.key.length == 32) "witness key mismatch"
  check (SignedWire.encode got == raw) "envelope did not round-trip"
  let some typed := PayloadWire.decode got.payload | throw (IO.userError "invalid typed payload")
  check (PayloadWire.writer (PayloadWire.parse got.payload) typed == some got.payload)
    "typed writer did not reproduce the payload"
  let some tx := PaymentInput.extract raw | throw (IO.userError "payment extraction failed")
  check (tx.payload == typed && (PaymentInput.action tx).isSome) "expected one transfer"
  IO.println "Matched the 607-byte envelope, 64-byte signature, 411-byte typed payload and 32-byte key."
  controls raw
  mutations raw got

end Fastpq.Security.ChargedExample

private def chargedFixture : IO Unit := do
  let some dir ← IO.getEnv "FASTPQ_REVEAL_FIXTURES"
    | throw (IO.userError "Set FASTPQ_REVEAL_FIXTURES to the directory containing tx.bin.")
  Fastpq.Security.ChargedExample.run (System.FilePath.mk dir / "tx.bin")

#eval chargedFixture
