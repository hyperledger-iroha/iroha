import FastpqLedgerReveal

/-! Replay the shared transfer vector and the compiled sealed commitment function. -/
open Fastpq.Security
open Fastpq.Security.LedgerReveal
open Fastpq.Security.PaymentDigest (hex)
open NoritoProof (Bytes)

private def insist (b : Bool) (msg : String) : IO Unit :=
  unless b do throw (IO.userError msg)

private def replay : IO Unit := do
  let some folder ← IO.getEnv "FASTPQ_REVEAL_FIXTURES" | throw (IO.userError "expected reveal fixtures")
  let dir : System.FilePath := folder
  let wire := (← IO.FS.readBinFile (dir / "tx.bin")).data.toList
  let expected := (← IO.FS.lines (dir / "expected"))
  insist (expected.size == 15) "wrong vector count"
  let some e := SignedWire.decode wire | throw (IO.userError "invalid envelope")
  let some p := PayloadWire.parse e.payload | throw (IO.userError "invalid payload")
  insist (hex (networkFrame p.network) == expected[0]!) "wrong network frame"
  insist (hex (signedFrame wire) == expected[1]!) "wrong signed frame"
  let key := LedgerHistory.signed e.payload
  insist (hex key.toList == expected[2]!) "wrong replay identity"
  let mut idx := 3
  for b in [0,127,255] do
    let salt := Vector.replicate 32 (b : UInt8)
    for n in [0,1,0x1020304050607080,0xffffffffffffffff] do
      let hash := compute p.network wire salt n
      insist (hex hash.toList == expected[idx]!) s!"wrong commitment {idx}"
      let r : Record := ⟨p.network,p.authority,n,n,hash⟩
      let x : Input := ⟨hash,wire,salt,hash⟩
      let read := Lookup.found r .ready
      let alias := (project x n read).bind LedgerHistory.aliasKey
      insist (alias == some key) "wrong authenticated replay alias"
      if n > 0 then
        insist (validate x (n-1) p read == some false) "accepted early"
        insist (validate x (n-1) p (.found r .deferred) == some false) "encoding ran early"
      if n < 0xffffffffffffffff then
        insist (validate x (n+1) p read == some false) "accepted late"
      insist (validate x n p .missing == some false) "accepted missing record"
      insist (validate x n p .deferred == none) "lost deferred read"
      insist (validate x n p (.found r .deferred) == none) "lost deferred encoder"
      insist (validate x n p (.found r .noncanonical) == some false) "bad encoding accepted"
      insist (validate {x with salt := salt.set 0 (b ^^^ 1)} n p read == some false) "changed salt"
      insist (validate {x with commitment := key} n p read == some false) "changed commitment"
      insist (validate x n p (.found {r with commitment := key} .ready) == some false) "changed record"
      insist (validate x n {p with network := key} read == some false) "changed network"
      let bad := p.authority.set 0 (p.authority[0] ^^^ 1)
      insist (validate x n {p with authority := bad} read == some false) "changed authority"
      idx := idx+1
  IO.println "Matched both frames, the signed replay identity and 12 sealed commitments."

#eval replay
