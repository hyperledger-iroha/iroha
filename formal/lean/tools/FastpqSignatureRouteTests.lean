import FastpqBorrowedKey
import FastpqGroupRecode
import FastpqGroupFlow
import FastpqReturnPoint
import FastpqSignatureRoute
import FastpqGuardStrict
import FastpqGuardHandoff
import FastpqGuardKeys

/-! Decode the shared signed transaction. Run every challenge route and
the captured scalar branch at the lowest and highest supported slides. -/
open Fastpq.Security
open Fastpq.Security.SignatureRoute
open Fastpq.Security.DecoderRefinement (writeLE)
open Fastpq.Security.SignatureInput (order)
open Fastpq.Security.NoritoProof (Bytes)

private def caller : ScalarMachine.Caller :=
  ⟨0x10000,by decide,by decide,by decide,fun i => i.toUInt64⟩

private def diagnosticInputs : GuardBuffer.Effects :=
  ⟨fun _ i => i.toUInt8,fun _ i => (i+7).toUInt8,fun _ => (1,0),
   fun site i => (site+i).toUInt8,fun _ => List.replicate 16 0⟩

private def checkSlide (slide : Nat) (valid : ScalarLink.Valid slide) : IO Unit := do
  let machine := install (fun _ => none) (fun _ => 0xa5) caller slide valid
    (fun i => (3*i+2).toUInt8) (by decide) diagnosticInputs
  for s in [0,1,2^64-1,2^128,2^192+1,order-1,order,order+1,2^255,2^256-1] do
    let sig := List.replicate 32 0 ++ writeLE 32 s
    let result := ScalarMachine.execute machine.process slide caller sig
    unless result == some (ScalarMachine.exitAt (decide (s < order))) do
      throw (IO.userError s!"wrong branch at slide {slide} for scalar {s}")

  for t in [SignatureInput.Sha.iv,SignatureInput.Sha.rounds (List.replicate 96 0)] do
    let got := WideMachine.execute machine.process slide caller machine.stack t
    let want := DecoderRefinement.little (WideStack.lanes t) % order
    unless got == some want do
      throw (IO.userError s!"wrong reduction at slide {slide}")
  let words := List.replicate 8 (0 : UInt64)
  for pc in [14,28,35,44,47,48,60,68,72,74,75] do
    if (WideMachine.calculate (WideLink.text.set pc 0) words).isSome then
      throw (IO.userError s!"missing instruction at {pc} passed")
  if (WideMachine.scalar (words.drop 1)).isSome then
    throw (IO.userError "missing digest limb passed")

  let sig := List.replicate 32 1 ++ writeLE 32 (order-1)
  let t := SignatureInput.Sha.iv
  let k := DecoderRefinement.little (WideStack.lanes t) % order
  for x in [0,1,2^64,2^128,2^192,SignatureInput.prime-1] do
    let p := SignatureInput.affine x 3
    let some (z,q,s) := AffineMachine.execute machine.process slide caller machine.stack sig t p
      | throw (IO.userError "missing group arguments")
    let u := SignatureInput.opposite p
    unless k == z && q.x == u.x && q.y == u.y && q.z == u.z && q.t == u.t && s == order-1 do
      throw (IO.userError "incorrect point or scalar in frame")
  for i in [:38] do
    let head := if i < 2 then AffineLink.saved.set i 0 else AffineLink.saved
    let code := if i < 2 then AffineLink.text else AffineLink.text.set (i-2) 0
    if (AffineMachine.prepare head code caller machine.stack sig t k SignatureInput.basePoint).isSome then
      throw (IO.userError s!"missing group setup instruction {i} passed")

private def checkSignature (e : SignedWire.Envelope) : IO Unit := do
  let m := install (fun _ => none) (fun _ => 0) caller 16384
    (by unfold ScalarLink.Valid; decide) (fun _ => 0x5a) (by decide) diagnosticInputs
  let signed := HashWriter.new PaymentDigest.payment e.payload
  let entry := HashWriter.new PaymentDigest.payment (TransactionAuth.external e.payload)
  let id := writeLE 32 1 ++ e.signature.drop 32
  let limit := e.signature.take 32 ++ writeLE 32 order
  for b in [Backend.graviola,.rustCrypto true,.rustCrypto false] do
    let challenge := SignatureInput.challenge e.key signed (e.signature.take 32)
    unless reduce m b e.key signed (e.signature.take 32) == some challenge do
      throw (IO.userError "wrong signed challenge")
    let some p := SignatureInput.decodePoint e.key | throw (IO.userError "point decode")
    let some (k,q,s) := operands m b e.key signed e.signature p | throw (IO.userError "missing arguments")
    let want := SignatureInput.opposite p
    unless k == challenge && s == DecoderRefinement.little (e.signature.drop 32) &&
        q.x == want.x && q.y == want.y && q.z == want.z && q.t == want.t do
      throw (IO.userError "wrong signed operands")
    unless verify m b e.key signed e.signature do
      throw (IO.userError "signed transfer was refused")
    if verify m b e.key entry e.signature then
      throw (IO.userError "entry digest passed as the signed digest")
    for sig in [e.signature.drop 1,id,limit] do
      if verify m b e.key signed sig then
        throw (IO.userError "expected rejection of malformed signature")

/-- Cache the returned stack cells once. Querying a code byte through
the uncompressed map would also evaluate the validator's stack stores. -/
private def callerStack (t : IteratorMapping.Process) :=
  Array.ofFn (fun i : Fin 2848 => t (62688+i.val))

private def compactCaller (m : IteratorMapping.Process)
    (stack : Array (Option IteratorMapping.Cell)) : IteratorMapping.Process :=
  fun p => if 62688 ≤ p ∧ p < 65536 then stack[p-62688]?.join else m p

private theorem compactCaller_eq {m t sig key msg e} (loaded : CallerInput.Loaded m sig key msg)
    (done : CallerEntry.run m e = some t) : compactCaller m (callerStack t) = t := by
  cases point : SignatureInput.decodePoint key with
  | none => rw [CallerEntry.rejected loaded e point] at done; contradiction
  | some p =>
    by_cases same : sig.take 32 = writeLE 32 1
    · rw [CallerEntry.identity loaded e same] at done
      contradiction
    obtain ⟨_,u,receipt⟩ := CallerEntry.completed loaded e point same
    have eq : u = t := Option.some.inj (receipt.executed.symm.trans done)
    subst u
    funext i
    unfold compactCaller
    split
    · rename_i region
      have bound : i-62688 < (callerStack t).size := by
        simp only [callerStack,Array.size_ofFn]
        omega
      rw [Array.getElem?_eq_getElem bound]
      simp only [callerStack,Array.getElem_ofFn,Nat.add_sub_of_le region.1]
      rfl
    · exact (receipt.outside i (by omega)).symm

/-- Replay the hash updates on the envelope. The 96-byte preimage needs
a tag, 29 zero bytes and the big-endian bit length 0x0300. -/
private def checkImportTrace (e : SignedWire.Envelope) : IO Unit := do
  let regs : ImportSchedule.Registers :=
    ⟨fun i => {x20 := i+55},fun i p => {x1 := i+p,x2 := p+99},
      {x29 := 7654,x30 := 5432},fun i => {x0 := i+87,x1 := i+9,x2 := i*2}⟩
  let r := e.signature.take 32
  let msg := (HashWriter.new PaymentDigest.payment e.payload).toList
  let some (result,log) := ImportSchedule.run (ChallengeLink.ivBytes.map Nat.toUInt8)
      (List.replicate 128 42) 0 r e.key msg (writeLE 16 768).reverse regs
    | throw (IO.userError "missing SHA-512 import trace")
  let expected := r ++ e.key ++ msg ++ [128] ++ List.replicate 29 0 ++ [3,0]
  unless result.ret == 5432 && result.buf == expected do
    throw (IO.userError "wrong SHA-512 return or padded challenge")
  unless log.map (fun x => x.2.1) == [64,27,64,27,64,23,27] &&
      log == ImportSchedule.sites.map ImportSchedule.event do
    throw (IO.userError "wrong order of SHA-512 library calls")
  for (addr,pc,op) in log do
    unless (ImportSchedule.identify (addr,pc,op)).isSome &&
        (ImportSchedule.identify (addr,pc,op+1)).isNone do
      throw (IO.userError "SHA-512 call classification failed")
  IO.println "Checked 128 padded bytes, seven library calls and seven altered branch records."

  let caller := ChallengeInputs.caller
  let stack := ChallengeInputs.place (fun i => (i*11+3).toUInt8) e.signature e.key msg
  let some js := PlatformTrace.logged caller (fun i j => i+j)
      (ChallengeLink.ivBytes.map Nat.toUInt8) (List.replicate 128 42) 0 e.signature e.key msg regs
    | throw (IO.userError "missing library argument list")
  unless js.map (fun j => j.len) == [32,32,0,32,0,15,16] do
    throw (IO.userError "wrong library lengths")
  let base := WideStack.sp caller
  for cache in [0,0x4000] do
    let image := PlatformLink.install (fun _ => none) cache
    let mut data := stack
    for j in js do
      let pc := ImportLoader.entry cache (ImportCalls.symbol j.site)
      let arg := PlatformExec.prepare base data j.site
      let some after := PlatformExec.invoke image 16384 pc arg j
        | throw (IO.userError "failed to execute the mapped library call")
      data := after
      let missing : IteratorMapping.Process := fun p => if p = pc then none else image p
      unless (PlatformExec.invoke missing 16384 pc arg j).isNone do
        throw (IO.userError "executed a missing library instruction")
    unless ImportMemory.read data (base+368) 128 == expected do
      throw (IO.userError "mismatch after platform calls and context relocation")
    let rest := fun _ => (0x8f : UInt8)
    let process := PlatformGate.place caller stack (fun _ => none) rest 16384 cache
    let some (_,written) := PlatformGate.execute caller process rest 16384 cache stack
        (fun i j => i+j) (List.replicate 128 42) e.signature e.key msg regs
      | throw (IO.userError "failed to run the loaded platform sequence")
    unless ImportMemory.read written (base+368) 128 == expected do
      throw (IO.userError "mismatch in loaded sequence")
  IO.println "Matched all 128 relocated bytes at two cache slides and rejected 14 missing entry instructions."

  let a := PlatformSlices.normalized
  let rest := fun _ => (0x8f : UInt8)
  let loaded := GuardDalekLink.load rest (fun _ => none) 16384
  let some verdict := GuardInvoke.call loaded 16384 diagnosticInputs SignatureExit.outer stack
    | throw (IO.userError "missing validator return")
  unless GuardBranch.resume (verdict.cpu.reg 0) == 16 do
    throw (IO.userError "normalized key was refused")
  let start := verdict.cpu.mem
  let some keyOut := KeyMachine.execute loaded
      16384 SignatureExit.outer start
    | throw (IO.userError "missing normalized constructor")
  let data := BorrowedKey.transferred SignatureExit.outer start keyOut
  let base := WideStack.sp a
  for cache in [0,0x4000] do
    let process := PlatformMapped.initial a data (fun _ => none) rest 16384 cache
    let execute := fun m => PlatformMapped.execute a m rest 16384 cache
      (fun i j => 29*i+j) (List.replicate 128 42) e.signature e.key msg regs
    let some t := execute process | throw (IO.userError "shared process failed")
    unless PlatformMapped.readBlock a t == some expected do
      throw (IO.userError "wrong challenge in shared process")
    for (off,sym) in [(216,ImportResolve.Symbol.zero),(576,.copy)] do
      unless ContextLink.read64 t (16384+ContextStubs.dataBase+off) ==
          some (ImportLoader.entry cache sym) do
        throw (IO.userError "shared stack write changed an import slot")
    let key := PlatformBorrow.keyPtr a
    let some cell := process key | throw (IO.userError "missing transferred key")
    let some changed := execute (fun p => if p = key then some {cell with value := cell.value ^^^ 1}
        else process p) | throw (IO.userError "changed byte stopped execution")
    unless PlatformMapped.readBlock a changed == some (expected.set 32 (cell.value ^^^ 1)) do
      throw (IO.userError "copy did not read the process key")
    for (p,perm) in [(8192+31,2),(key+9,2),(12288+7,2),(base+167,1),(base+191,7),
        (base+96,2),(base+32,1),(base+511,1),(base+479,1)] do
      let some c := process p | throw (IO.userError "missing protected byte")
      unless (execute (fun i => if p = i then some {c with perm} else process i)).isNone do
        throw (IO.userError s!"denied shared data access succeeded at {p}")
    let hidden := base+495
    unless (PlatformMapped.readBlock a (fun p => if p = hidden then none else t p)).isNone do
      throw (IO.userError "read through a hole in the final block")
  IO.println "Verified both slots and 128 process bytes at two slides, two key edits and 20 denied accesses."

  -- Give every byte of the wrapper key slot the wrong value. Only the
  -- constructor and the three paired loads and stores can repair it.
  let stale := e.key.map (fun b => b ^^^ 0xff)
  let scratch := WideStack.put (fun p => (p*37+p/7+31).toUInt8) 65440 stale
  let start := CallerInput.initial scratch (fun _ => none) rest e.signature e.key msg
  let read := fun m => WideStack.get (PlatformProcess.bytes m)
  unless read start 4160 32 == e.key && read start 65440 32 == stale do
    throw (IO.userError "borrowed key did not start in its original buffer")
  for (p,perm) in [(4191,2),(8255,2),(12319,2),(62688,1),(65440,7),(65535,2)] do
    let some cell := start p | throw (IO.userError "missing caller input")
    let denied := fun i => if i = p then some {cell with perm} else start i
    unless (CallerEntry.run denied diagnosticInputs).isNone do
      throw (IO.userError s!"caller started with denied input or stack byte {p}")
  let some returned := CallerEntry.run start diagnosticInputs
    | throw (IO.userError "missing constructor return in caller map")
  let cached := callerStack returned
  let built := compactCaller start cached
  let some point := SignatureInput.decodePoint e.key | throw (IO.userError "bad fixture key")
  let fields := writeLE 32 point.x ++ writeLE 32 point.y ++ e.key
  unless read built 65280 96 == fields && read built 65440 32 == stale do
    throw (IO.userError "constructor wrote the wrong key or touched the wrapper destination")
  let copy := fun m => CallerCopy.run m 16384 SignatureExit.outer
  let some (target,args,called) := copy built | throw (IO.userError "missing wrapper call")
  unless target == 16384+BorrowedLink.wrapper && args == (65376,8192,64,12288,32) &&
      read called 65376 96 == fields && read called 4160 32 == e.key &&
      ChallengeInputs.load a (PlatformProcess.bytes called) == (e.signature,e.key,msg) do
    throw (IO.userError "wrong wrapper target, arguments, coordinates or encoding")
  let some tag := built 65272 | throw (IO.userError "missing constructor tag")
  unless (copy (fun p => if p = 65272 then some {tag with value := 1} else built p)).isNone do
    throw (IO.userError "nonzero constructor tag reached the wrapper")
  for (p,perm) in [(65272,2),(65311,2),(65343,2),(65375,2),(65407,1),(65439,7),(65471,1)] do
    let some cell := built p | throw (IO.userError "missing constructor byte")
    unless (copy (fun i => if i = p then some {cell with perm} else built i)).isNone do
      throw (IO.userError s!"wrapper accessed denied byte {p}")
  let pcs : List Nat := [37,38] ++ List.range' 48 13
  for i in pcs do
    let pc := 16384 + BorrowedLink.entry + 4*i
    unless (copy (fun p => if p = pc then none else built p)).isNone do
      throw (IO.userError s!"wrapper skipped missing instruction {i}")
  let some (_,final) := CallerMapped.dispatch rest
      (fun i j => 29*i+j) (List.replicate 128 42) regs (target,args,called)
    | throw (IO.userError "library calls failed in the caller map")
  let some (block,state) := CallerDecision.compute final 16384 a
    | throw (IO.userError "missing mapped compression result")
  unless PlatformMapped.readBlock a final == some expected && block == expected &&
      WideStack.lanes state == SignatureInput.Sha.digest (r ++ e.key ++ msg) do
    throw (IO.userError "wrong mapped SHA-512 block or digest")
  let marker := base+368+96
  let some cell := final marker | throw (IO.userError "missing padding marker")
  let changed := fun p => if p = marker then some {cell with value := 0} else final p
  let some (altered,other) := CallerDecision.compute changed 16384 a
    | throw (IO.userError "missing compression after changing padding")
  unless altered == expected.set 96 0 && WideStack.lanes other != WideStack.lanes state do
    throw (IO.userError "compressor ignored the mapped padding marker")
  unless CallerDecision.check final (PlatformProcess.bytes called) do
    throw (IO.userError "mapped verifier refused the signed transaction")
  IO.println "Traced 96 key bytes to the wrapper and the mapped block to the verifier. Detected a changed tag, 13 denied accesses, 15 missing instructions and a changed padding byte."

private def checkImports (slide : Nat) (valid : ScalarLink.Valid slide)
    (e : SignedWire.Envelope) : IO Unit := do
  let rest := fun (_ : Nat) => (0xe3 : UInt8)
  let process := ImportLink.load rest (fun _ => none) slide
  let msg := (HashWriter.new PaymentDigest.payment e.payload).toList
  let sig := e.signature
  let key := e.key
  let a := ChallengeInputs.caller
  let s := ChallengeInputs.place (fun i => (7*i).toUInt8) sig key msg
  let expected := SignatureInput.Sha.digest (sig.take 32 ++ key ++ msg)
  let some original := ContextLink.words process (slide+ScalarLink.entry) 245
    | throw (IO.userError "missing verifier code")
  unless original == ScalarLink.linked ++ AffineLink.saved ++ ChallengeLink.text ++
      WideLink.text ++ AffineLink.text do
    throw (IO.userError "wrong linked verifier")
  for z in [none,some (0x223344 : UInt64)] do
    for c in [none,some (0x112244 : UInt64)] do
      let t : ImportLink.Targets := ⟨z,c⟩
      let image := ImportLink.overlay rest process slide t
      unless ImportLink.branch image (slide+ContextStubs.zeroPC) ==
          some ((z.map UInt64.toNat).getD (slide+ImportLink.zeroEntry)) &&
          ImportLink.branch image (slide+ContextStubs.copyPC) ==
          some ((c.map UInt64.toNat).getD (slide+ImportLink.copyEntry)) do
        throw (IO.userError "wrong import destination")
      unless ContextLink.words image (slide+ScalarLink.entry) 245 == some original do
        throw (IO.userError "data binding disturbed the verifier text")
      let some (block,st) := ChallengeInputs.entered image slide a s
        | throw (IO.userError "missing hash on valid borrowed arguments")
      let stack := ChallengeStack.serialized a s sig block st
      unless block == SignatureInput.Sha.pad (sig.take 32 ++ key ++ msg) &&
          WideStack.get stack (WideStack.sp a) 32 == sig.drop 32 &&
          WideStack.get stack (WideStack.src a) 64 == expected &&
          WideStack.get stack (WideStack.dst a) 32 == List.replicate 32 0 do
        throw (IO.userError "wrong stack result after hashing")
  for i in [:80] do
    unless CompressTable.lookup process slide i SignatureInput.Sha.iv 0 ==
        SignatureInput.Sha.constants[i]? do
      throw (IO.userError s!"wrong compression constant at round {i}")
  for p in [ChallengeLink.entry+76,ChallengeLink.iv+63,ChallengeLink.update,
      ChallengeLink.pad+42*4,ChallengeLink.compressor+70*4,CompressCode.table+639] do
    let missing := fun i => if i = slide+p then none else process i
    if (ChallengeInputs.entered missing slide a s).isSome then
      throw (IO.userError s!"incomplete mapped image at {p} yielded a digest")
  for i in [:66] do
    if (ChallengeProgram.decode slide (ChallengeLink.text.set i 0)).isSome then
      throw (IO.userError s!"unexpected caller encoding at {i}")
  let m := install (fun _ => none) rest a slide valid s (by change 2560 ≤ 65536; decide) diagnosticInputs
  unless (scalar m .graviola sig) do
    throw (IO.userError "signed scalar refused by installed caller")

private def checkEncodings : IO Unit := do
  let mut done := 0
  let mut rejected := 0
  let mut rebuilt := 0
  let mut selections := 0
  let s : GroupLookup.Stack := fun i => (i + 11)*3
  for x in [0,1,2^64-1,2^255,2^256-1] do
    for y in [0,1,2^64-1,2^255-1,2^255,2^256-1] do
      let sig := writeLE 32 (y%2^255 + x%2*2^255) ++ writeLE 32 0
      unless ReturnPoint.executeXY ReturnPoint.text sig x y == some 0xffffffff do
        throw (IO.userError "bad exit")
      done := done+1
      for i in [0:32] do
        let bad := sig.set i (sig[i]! ^^^ 1)
        unless ReturnPoint.executeXY ReturnPoint.text bad x y == some 5 do
          throw (IO.userError "bad mismatch")
        rejected := rejected+1
  for k in [0,1,2^64-1,2^64,2^252-1,order-1] do
    for t in [0,1,2^64-1,2^64,2^252-1,order-1] do
      let st := GroupRecode.packed s k t
      unless GroupRecode.rebuild (GroupRecode.digit st false) 63 == Int.ofNat k &&
          GroupRecode.rebuild (GroupRecode.digit st true) 63 == Int.ofNat t do
        throw (IO.userError "bad scalar")
      rebuilt := rebuilt+2
      for i in [0:64] do
        let d := GroupRecode.digit st true i
        let loop := GroupRecode.loop i
        let got := GroupScan.triple (GroupLookup.raw loop GroupText.constants d)
        let want := GroupLookup.fields (GroupLookup.negative loop d) (GroupLookup.index loop d)
        unless got.minus == want.minus && got.plus == want.plus && got.product == want.product do
          throw (IO.userError "bad fields")
        selections := selections + 1
  IO.println s!"Matched {done} affine encodings, {rejected} altered signature prefixes, {rebuilt} recoded scalars and {selections} selections."

open ReturnFrame in
private def checkSpills : IO Unit := do
  let mem := fun (i : Nat) => (7*i+13).toUInt8
  let work := fun (i : Nat) => (11*i+73).toUInt8
  let regs := fun (i : Nat) => if i = 1 then (8192 : UInt64) else (2^64-1-71*i).toUInt64
  let low : ScalarMachine.Caller := ⟨2560,by decide,by decide,by decide,regs⟩
  let high : ScalarMachine.Caller := ⟨2^64-16,by decide,by decide,by decide,regs⟩
  let tiny : ScalarMachine.Caller := ⟨2544,by decide,by decide,by decide,regs⟩
  for a in [low,high] do
    for w in [5,0xffffffff] do
      let some r := execute prologue push pop restore a mem work 0x1357 w
        | throw (IO.userError "missing restored frame")
      unless r.bodySP + 2368 == a.sp && r.x25.toNat + 352 == a.sp &&
          r.restoredSP + 864 == a.sp && r.nextOffset == 23164 &&
          r.recovered.x19_20 == (regs 1,regs 0) && r.recovered.x25_lr == (regs 25,0x1357) &&
          r.result.sp == a.sp && r.result.pc == regs 30 && r.result.w0 == w &&
          r.result.regs.x20_19 == (regs 20,regs 19) && r.result.regs.fp_lr == (regs 29,regs 30) &&
          readBack a mem work 0x1357 == WideStack.get mem 8192 64 do
        throw (IO.userError "incorrect stack, signature or return register")
  unless (checked prologue push pop restore tiny mem 5).isNone &&
      refuse prologue reject restore tiny mem == some 5 do
    throw (IO.userError "wrong group stack bound")
  for i in [:26] do
    let code := (prologue ++ push ++ pop ++ restore).set i 0
    if (checked (code.take 7) ((code.drop 7).take 6) ((code.drop 13).take 6)
        (code.drop 19) low mem 5).isSome then
      throw (IO.userError s!"wrong frame instruction {i} passed")
  if (refuse prologue [0] restore low mem).isSome then
    throw (IO.userError "wrong scalar rejection move passed")
  IO.println "Checked four return frames, the group stack bound and 27 altered frame instructions."

private def checkAdapter : IO Unit := do
  let code := BorrowedLink.borrowed
  let id := writeLE 32 1 ++ List.replicate 32 0x55
  unless BorrowedKey.identity code id == some true do throw (IO.userError "identity was missed")
  for i in [:64] do
    unless BorrowedKey.identity code (id.set i 0x7f) == some (decide (i ≥ 32)) do
      throw (IO.userError s!"wrong identity result after changing signature byte {i}")
  for i in [18:33] do
    unless (BorrowedKey.identity (code.set i 0) id).isNone do
      throw (IO.userError s!"unknown identity instruction at {i} passed")
  let a : ScalarMachine.Caller := ⟨2848,by decide,by decide,by decide,fun i => (4096+256*i).toUInt64⟩
  let b := BorrowedKey.base a
  let mem := fun i => (3*i+7 : Nat).toUInt8
  let tmp := fun i => if i == b+8 then 0 else (13*i+17 : Nat).toUInt8
  let some (args,m) := BorrowedKey.invoke code a mem tmp
    | throw (IO.userError "wrapper arguments unavailable")
  unless args == ((b+112).toUInt64,a.reg 2,64,a.reg 4,a.reg 5) &&
      WideStack.get m (b+112) 96 == WideStack.get tmp (b+16) 96 &&
      BorrowedKey.reload a m == ((a.reg 29,a.reg 30),(a.reg 20,a.reg 19),
        (a.reg 22,a.reg 21),(a.reg 24,a.reg 23)) do
    throw (IO.userError "wrong adapter copy or register restore")
  for i in [48:61] do
    unless (BorrowedKey.invoke (code.set i 0) a mem tmp).isNone do
      throw (IO.userError s!"unknown wrapper instruction at {i} passed")
  unless (BorrowedKey.invoke code a mem (fun _ => 1)).isNone do
    throw (IO.userError "rejected constructor reached wrapper")
  IO.println "Checked all 64 signature bytes, the 96-byte key copy, constructor refusal and 28 altered adapter words."

private def checkTransfer (e : SignedWire.Envelope) : IO Unit := do
  let slide := 16384
  let image := BorrowedLink.load (fun _ => 0xa5) (fun _ => none) slide
  let signed := HashWriter.new PaymentDigest.payment e.payload
  let entry := HashWriter.new PaymentDigest.payment (TransactionAuth.external e.payload)
  let place := fun sig msg => ChallengeInputs.place (fun i => (17*i+3).toUInt8) sig e.key msg
  let s := place e.signature signed.toList
  let some t := KeyMachine.execute image slide SignatureExit.outer s
    | throw (IO.userError "key constructor unavailable")
  let run := fun image mem => SignatureExit.entry image slide SignatureExit.outer
    (by decide) mem (fun i => (7*i+31).toUInt8) (fun i => (41*i+2).toUInt64) 0x1357
  unless run image s == some 0xfffffffffffffffe do
    throw (IO.userError "borrowed adapter refused the signed transfer")
  let refused : Option UInt64 := some 0xffffffffffffffff
  unless run image (place e.signature entry.toList) == refused do
    throw (IO.userError "borrowed adapter accepted the entry digest")
  for i in [0,32] do
    let changed := e.signature.set i (e.signature[i]! ^^^ 1)
    unless run image (place changed signed.toList) == refused do
      throw (IO.userError s!"wrong adapter status after changing signature byte {i}")
  let id := writeLE 32 1 ++ e.signature.drop 32
  let limit := e.signature.take 32 ++ writeLE 32 order
  for sig in [id,limit] do
    unless run image (place sig signed.toList) == refused do
      throw (IO.userError "wrong adapter status for identity R or noncanonical S")
  let tag := BorrowedKey.base SignatureExit.outer + 8
  unless tag == 65272 && t tag == 0 &&
      SignatureExit.adapter image slide SignatureExit.outer (by decide) s
        (fun i => if i = tag then 1 else t i) s (fun _ => 0) 0 == refused do
    throw (IO.userError "wrong adapter status on failed key construction")
  for pc in [BorrowedLink.entry,BorrowedLink.wrapper,GroupText.entry,GroupLink.finish] do
    let missing := fun i => if i = slide+pc then none else image i
    unless (run missing s).isNone do
      throw (IO.userError s!"adapter returned a status without code at {pc}")
  IO.println "Checked the signed transfer through the borrowed adapter, six refusals and four missing code bytes."

  for pc in [0,19,92,261,320,321,422,507,550] do
    let addr := slide + KeyText.entry + 4*pc + pc%4
    let some cell := image addr | throw (IO.userError s!"missing constructor word {pc}")
    let replace := fun byte => fun i => if i == addr then byte else image i
    for broken in [replace none,replace (some {cell with perm := 1}),
        replace (some {cell with value := cell.value ^^^ 1})] do
      unless (run broken s).isNone do
        throw (IO.userError s!"used an unavailable or changed constructor at word {pc}")
      unless run broken (place id signed.toList) == refused &&
          SignatureExit.native broken slide s e.key signed (e.signature.take 63) == refused do
        throw (IO.userError "early rejection depended on constructor code")
  for n in [0,1,63,65,0xffffffffffffffff] do
    unless SignatureExit.entry image slide (SignatureExit.forLength n) (by exact (by decide : 2848 ≤ 65536))
        s s (fun _ => 0) 0 == refused do
      throw (IO.userError s!"did not reject X3 = {n}")
  let bad := ChallengeInputs.place s e.signature (writeLE 32 SignatureInput.prime) signed.toList
  unless run image bad == refused do
    throw (IO.userError "constructor error did not reach the caller")
  IO.println "Checked 27 constructor code refusals, 54 early returns, five X3 lengths and an invalid public key."

private def checkGroup (slide : Nat) : IO Unit := do
  let image := GroupLink.load (fun _ => 0xa5) (fun _ => none) slide
  let some body := ContextLink.words image (slide+ScalarLink.entry) 5822
    | throw (IO.userError "missing verifier body")
  unless body == GroupLink.body && GroupLink.limbs image (slide+GroupText.table) ==
      some GroupText.constants do
    throw (IO.userError s!"wrong verifier or generator table at slide {slide}")
  let some cost := GroupFlow.trace image slide | throw (IO.userError "missing group trace")
  unless cost == GroupFlow.exactCost && cost.steps == 333023 && cost.windows == 63 &&
      cost.calls == 386 && cost.inverseRounds == 10 && cost.deepest == 2560 &&
      cost.stores == [288,304,2016,2032,2048,2064] do
    throw (IO.userError "incorrect group control flow or stores")
  let code := (body.drop 245).take 5546
  for i in [0,193,613,1097,1146,2023,2229,2337,3098,3765,4774,5545] do
    if (GroupFlow.analyze (GroupDecode.scan 0 (code.set i 0))).isSome then
      throw (IO.userError s!"altered group instruction {i} passed")
  let tail := (body.drop 5791).take 23
  for i in [:23] do
    if (ReturnPoint.executeXY (tail.set i 0) (List.replicate 64 0) 0 0).isSome then
      throw (IO.userError s!"altered comparison instruction {i} passed")
  let deny := fun (p perm : Nat) (i : Nat) =>
    if i = slide+p then (image i).map (fun c => {c with perm := perm}) else image i
  if (GroupFlow.trace (deny (GroupText.entry+3) 1) slide).isSome ||
      (ContextLink.words (deny (GroupLink.finish+123) 1) (slide+GroupLink.finish) 31).isSome ||
      (GroupLink.limbs (deny (GroupText.table+767) 4) (slide+GroupText.table)).isSome then
    throw (IO.userError "denied group, return or table read succeeded")

namespace KeyValidationTests
open SignatureInput (prime canonicalBytes canonical)
open DecoderRefinement (writeLE little)
private def checkEncoding (key : Bytes) : IO Unit := do
  let got := GuardCanonical.run key
  unless key.length == 32 && got == canonicalBytes key && got == canonical key do
    throw (IO.userError s!"canonical mismatch for {key}")
  unless GuardScalar.minus key == (little key % 2^255 == prime-1) do
    throw (IO.userError s!"minus mismatch for {key}")
  unless GuardRows.one key == (little key % 2^255 == 1) do
    throw (IO.userError s!"one mismatch for {key}")

private def canonicality : IO Unit := do
  let mut count := 0
  for s in [0:2] do
    for y in [0,1,2,prime-2,prime-1,prime,prime+1,2^255-1] do
      let key := writeLE 32 (y+s*2^255)
      checkEncoding key
      count := count+1
      for i in [0:32] do
        for j in [0:8] do
          checkEncoding (key.set i (key[i]! ^^^ UInt8.ofNat (2^j)))
          count := count+1
  IO.println s!"Checked {count} canonical encoding boundaries and bit changes."

open StrictField (Fp B)

private def maxTight : Fp := ⟨⟨B,B,B,B,B⟩,by unfold StrictField.Tight StrictField.Bound;decide⟩

private def squareCase (x : Fp) (n : Nat) : IO Unit := do
  let s : GuardOps.CPU := ⟨fun i => if i == 2 then n else 17+19*i,(n+1)%2⟩
  let dst := (FiatPoint.sqN x n).raw
  unless decide ((GuardSquare.run x n).raw = dst) do
    throw (IO.userError s!"field mismatch {n}")
  unless (GuardSquare.machine s x (n-1)).isNone do
    throw (IO.userError s!"short fuel {n}")
  let some out := GuardSquare.machine s x n | throw (IO.userError s!"exceeded {n} rounds")
  unless decide (out.temp = dst) && decide (out.result = dst) &&
      out.regs.r 0 == s.r 0 && out.regs.r 1 == s.r 1 && out.regs.r 2 == 0 &&
      out.regs.r 19 == s.r 19 && out.regs.r 20 == s.r 20 && out.regs.c == 1 do
    throw (IO.userError s!"machine mismatch {n}")

private def squares : IO Unit := do
  let mut count := 0
  for x in [StrictField.zeroF, StrictField.oneF, maxTight, FiatPoint.constant SignatureInput.d] do
    for n in [1,2,5,10,20,50,100] do
      squareCase x n
      count := count+1
  IO.println s!"Checked {count} squaring calls, including insufficient fuel and both output buffers."

private def products : IO Unit := do
  let mut count := 0
  for i in [:32] do
    let k := (List.replicate 32 (0:UInt8)).set i 1
    unless !(GuardZero.run k) do throw (IO.userError "wrong zero")
  unless GuardZero.run (List.replicate 32 0) do throw (IO.userError "missed zero")
  for n in [0,1,18,19,B-1,B,B+1,prime-1,prime,prime+1,2^255-1,2^255,2^255+1,2^256-1] do
    let k := writeLE 32 n
    let a := GuardRead.run k (CompactFields.width ..)
    unless GuardPack.run a == writeLE 32 ((n%2^255)%prime) do throw (IO.userError "read-pack")
    for m in [0,1,2,3,19,B,prime-1,2^255-1] do
      let b := GuardRead.run (writeLE 32 m) (CompactFields.width ..)
      let c := GuardProduct.run a b
      unless GuardPack.run c == writeLE 32 (((n%2^255)*m)%prime) do throw (IO.userError "product")
      count := count+1
  let maximal : Fp := ⟨⟨B,B,B,B,B⟩,by unfold StrictField.Tight StrictField.Bound; decide⟩
  unless GuardPack.run maximal == FiatPoint.bytes maximal do throw (IO.userError "max")
  unless GuardPack.run (GuardProduct.run maximal maximal) == FiatPoint.bytes (FiatPoint.mul maximal maximal)
    do throw (IO.userError "maximal product")
  IO.println s!"Checked 33 zero tests, 14 field inputs, {count} products and all-maximal limbs."

end KeyValidationTests

private def checkValidator (e : SignedWire.Envelope) : IO Unit := do
  let signed := HashWriter.new PaymentDigest.payment e.payload
  let digest := HashWriter.new PaymentDigest.payment (TransactionAuth.external e.payload)
  let stack : WideStack.Stack := fun i => (7*i+1).toUInt8
  let short := e.key.take 31
  let invalid := [[],short,e.key ++ [0],writeLE 32 0,writeLE 32 1,
    writeLE 32 (SignatureInput.prime-1),writeLE 32 SignatureInput.prime,writeLE 32 (2^255+1)]
  let m := install (fun _ => none) (fun _ => 0x7b) caller 16384
    (by unfold ScalarLink.Valid; decide) stack (by decide) diagnosticInputs
  let frame := fun key msg =>
    guardedEntry m SignatureExit.outer (by decide)
      (ChallengeInputs.place stack e.signature key msg) stack (fun _ => 0) 0
  unless frame e.key signed.toList && !frame e.key digest.toList do
    throw (IO.userError "wrong decision on a borrowed key frame")
  for key in invalid do
    if verify m .graviola key signed e.signature then
      throw (IO.userError "invalid native key accepted")
    if key.length == 32 && frame key signed.toList then
      throw (IO.userError "invalid borrowed key accepted")
  let mut count := 0
  for key in e.key :: invalid do
    for tag in [0,1,0xffffffffffffffff] do
      for small in [0,1,0xffffffff] do
        let status := GuardDecision.result key tag small
        unless status == GuardDecision.reason key tag small &&
            GuardDecision.proceeds status == (key == e.key) do
          throw (IO.userError "validation error changed the decision")
        count := count+1
  let mut faults := 0
  for slide in [0,2^64-ScalarLink.base-ScalarLink.span] do
    let image := GuardLink.load (fun _ => 0xe7) (fun _ => none) slide
    unless GuardDecision.run image slide e.key == some true do
      throw (IO.userError "mapped key validation failed")
    let entries := GuardControl.table.map (·.1)
    let data := [GuardText.oneEntry,GuardText.weightsEntry,GuardText.negativeEntry,
      GuardText.slopeEntry,GuardText.unitEntry,GuardText.curveEntry,GuardText.zeroEntry,
      GuardText.differenceEntry,GuardText.coefficientEntry,GuardText.correctionEntry]
    for p in entries ++ data do
      let addr := slide + p + 3
      let some c := image addr | throw (IO.userError "missing key validation byte")
      let replace := fun byte i => if i == addr then byte else image i
      let perm := if entries.contains p then 1 else 4
      for broken in [replace none,replace (some {c with perm}),
          replace (some {c with value := c.value ^^^ 1})] do
        unless (GuardDecision.run broken slide e.key).isNone &&
            GuardDecision.run broken slide short == some false do
          throw (IO.userError s!"invalid key-check image at {addr}")
        faults := faults+1
  unless count == 81 && faults == 120 do throw (IO.userError "validator coverage")
  IO.println s!"Checked {count} key diagnostics, two borrowed digests, eight invalid keys and {faults} validation image faults at the slide limits."

/-- Check the child save area at absolute addresses after RET. Its two
packing buffers also distinguish the two outcomes of the final CSET. -/
private def checkChildFrame (m : WideStack.Stack) (sp slide : Nat) (accepted : Bool) : IO Unit := do
  let read := fun p n => WideStack.get m (sp-896+p) n
  unless read 272 8 == writeLE 8 (GuardCarry.base+1) && read 280 8 == writeLE 8 19 &&
      read 288 8 == writeLE 8 (sp-16) &&
      read 296 8 == writeLE 8 (slide+GuardText.strictEntry+4*360) do
    throw (IO.userError s!"preimage saved X20, X19, FP or LR at SP {sp}, slide {slide}")
  unless read 160 32 == writeLE 32 1 && (read 208 32 == read 160 32) == accepted do
    throw (IO.userError "preimage comparison disagrees with the returned decision")

private def checkFrames (e : SignedWire.Envelope) : IO Unit := do
  let signature := e.signature
  let msg := (HashWriter.new PaymentDigest.payment e.payload).toList
  let a := SignatureExit.outer
  let raw := fun (p : Nat) => (17*p+7).toUInt8
  let off := GuardBorrow.frame a
  let keyOne := writeLE 32 1
  let mut count := 0
  for slide in [0,2^64-ScalarLink.base-ScalarLink.span] do
    let loaded := GuardDalekLink.load raw (fun _ => none) slide
    for (k,f,u,status,calls) in ([
        (e.key,0,0,0xffffffffffffffff,[5]),
        (writeLE 32 0,255,1,1,[5]),
        (keyOne,0,1,2,[5,31]),
        (writeLE 32 SignatureInput.prime,128,0,3,[5,31,51]),
        (keyOne,1,0xf1,4,[5,31,51,54]),
        (keyOne,255,0x100,5,[5,31,51,54])] : List (Bytes × UInt8 × UInt32 × UInt64 × List Nat)) do
      let s := ChallengeInputs.place raw signature k msg
      let coords := fun (i : Nat) => (i*13+91).toUInt8
      let bytes := WideStack.get coords 0 160
      let fx : GuardBuffer.Effects :=
        ⟨fun key p => if key == k && p == off-176-304+176 then f else 0,
         fun key => if key == k then coords else raw,
         fun p => if p == bytes then (u,0x101) else (1-u,0x101),
         fun site i => (i+site+253).toUInt8, fun q => List.replicate 16 q.toUInt8⟩
      let some out := GuardInvoke.call loaded slide fx a s
        | throw (IO.userError "missing validator result")
      let m := out.cpu.mem
      let reg := out.cpu.reg
      unless out.calls == calls && reg 0 == status &&
          out.cpu.pc == GuardBorrow.continuation slide && out.cpu.sp == BorrowedKey.base a &&
          (reg 29).toNat == BorrowedKey.base a+256 && (reg 30).toNat == out.cpu.pc &&
          reg 19 == a.reg 5 && reg 20 == a.reg 4 && reg 21 == a.reg 2 &&
          reg 22 == a.reg 0 && reg 23 == a.reg 3 &&
          WideStack.get m (reg 22).toNat 32 == k &&
          WideStack.get m (reg 21).toNat 64 == signature &&
          WideStack.get m (reg 20).toNat 32 == msg &&
          m (a.sp-2849) == s (a.sp-2849) && m a.sp == s a.sp do
        throw (IO.userError s!"incorrect validator return {status}")
      if calls == [5] && k == e.key then
        checkChildFrame m off slide true
      if calls.contains 31 then
        unless WideStack.get m (off+336) 32 == k && GuardBuffer.tag off m == GuardDalekStore.tag f do
          throw (IO.userError "incorrect decompressor input or tag")
      if calls.contains 51 then
        unless WideStack.get m off 160 == bytes && WideStack.get m (off+176) 160 == bytes do
          throw (IO.userError "the two point buffers disagree")
      count := count+1
  unless count == 12 do throw (IO.userError "missing return path")
  IO.println "Checked all six validator statuses, live stack bytes, call sequences, input slices and restored registers at both slides."

namespace FrameTests
open GuardBranch GuardDalekText GuardDalekStore
open WideStack (get)
def checkBranch : IO Unit := do
  let mut n := 0
  for pass in [false,true] do
    for zero in [false,true] do
      for tag in ([0,1,2^32,2^63,0xffffffffffffffff] : List UInt64) do
        for canonical in [false,true] do
          for small in ([0,1,2^31,0xffffffff] : List UInt32) do
            let r := GuardBranch.run pass zero tag canonical small
            unless r.status == GuardDecision.status pass zero tag canonical small &&
                r.calls == path pass zero tag canonical && r.proceeds == pass do
              throw (IO.userError "branch mismatch")
            n := n+1
  for i in [0:68] do
    if GuardBranch.decode (GuardText.validate.set i 0) 68 0 = tree then
      throw (IO.userError s!"skipped {i}")
  IO.println s!"{n} call traces and statuses agreed. Altering any one of the 68 retained words to zero changed the decoded tree."
end FrameTests

namespace FrameTests
open GuardBranch GuardDalekText GuardDalekStore
open WideStack (get)
def diagnostics : IO Unit := do
  let s := fun (p : Nat) => (p+71).toUInt8
  let sp := 2048
  let d := GuardCopy.result sp
  for i in [:256] do
    let flag := i.toUInt8
    let point := fun (p : Nat) => (p*3+19+i).toUInt8
    let out := write s d flag point
    unless GuardCopy.tag out sp == (if i == 0 then 0 else 1) do throw (IO.userError "tag")
    unless get out (d+8) 160 == (if i == 0 then get s (d+8) 160 else get point 0 160) do throw (IO.userError "payload")
    unless out (d-1) == s (d-1) && out (d+168) == s (d+168) do throw (IO.userError "outside")
    unless GuardDalek.barrier s sp (i+256).toUInt32 == i.toUInt32 do throw (IO.userError "narrow")
    let key := (List.range 32).map fun j => (i+j*5).toUInt8
    unless GuardDalek.coordinate key == SignatureInput.yPart key do throw (IO.userError "coordinate")
    for j in [:256] do
      let result := GuardDalek.small s sp (256+i).toUInt32 (512+j).toUInt32
      unless result == (if i &&& j == 0 then 0 else 1) do throw (IO.userError "comparison")
  let pcs := [decompressEntry,smallOrderEntry,blackBoxEntry,step1Entry,biasEntry,unitEntry,identityEntry,curveEntry]
  for slide in [0,2^64-ScalarLink.base-ScalarLink.span] do
    let mem := GuardDalekLink.load s (fun _ => none) slide
    unless GuardDalek.check mem slide do throw (IO.userError "missing linked code")
    for p in pcs do
      let q := slide+p
      let some old := mem q | throw (IO.userError "address")
      for b in [none,some {old with value := old.value+1},some {old with perm := 0}] do
        unless !(GuardDalek.check (fun k => if k = q then b else mem k) slide) do throw (IO.userError "mutated image")
  IO.println "Checked the tag, payload, byte round trip and coordinate for all 256 flag bytes. Matched 65536 comparison pairs with nonzero high bits. Rejected 48 image faults at both slide limits."

end FrameTests

namespace StrictTests
open StrictField (Fp B)
open GuardInlineOps (load put)

private def sample (k : Nat) : Fp :=
  let g := fun j => (if k ≤ 1 then k*B else
    if k = 2 then B-1 else if k = 3 then B*(j%2) else
    if k = 4 then B*((j+1)%2) else
    (k*0x6538e9258313 + j*0x82349231234123412 + k*j*0x7123465812371) % (B+1)) % (B+1)
  have small (j) : g j ≤ B := Nat.le_of_lt_succ (Nat.mod_lt _ (Nat.succ_pos _))
  ⟨⟨g 0,g 1,g 2,g 3,g 4⟩, ⟨small _,small _,small _,small _,small _⟩⟩

def limbs : IO Unit := do
  let mut delayed := 0
  for i in [:257] do
    let x := sample i
    let y := if i == 0 then sample 0 else sample ((i*5+1)%257)
    let r := sample (i+1)
    -- With y = 0, this input leaves the carry in X21 across the second doubling.
    let c : Fp := if i == 0 then
      ⟨⟨B-1,B-1,0,0,B⟩,by unfold StrictField.Tight StrictField.Bound; decide⟩
    else sample (i+2)
    let p := sample (i+3)
    let saved := GuardLive.offset x
    let d := GuardCarry.sub GuardConstants.unit x
    let t := GuardCarry.double
    let four := t (t d)
    let a := GuardCarry.add (t y) c
    let b := GuardCarry.sub a p
    unless decide ((GuardLive.delta x).raw = d.raw) && decide (saved.raw = d.raw) &&
        decide ((GuardLive.incr x).raw = (GuardCarry.add GuardConstants.unit x).raw) &&
        decide ((GuardLive.twiceU x).raw = (t x).raw) &&
        decide ((GuardLive.twiceRoot y).raw = (t y).raw) &&
        decide ((GuardLive.plusU (t y) c).raw = a.raw) &&
        decide ((GuardLive.minusU a p).raw = b.raw) &&
        decide ((GuardLive.quad x).raw = (t (t x)).raw) &&
        decide ((GuardLive.quad saved).raw = four.raw) do
      throw (IO.userError s!"strict inline arithmetic mismatch {i}")
    let initial : GuardInlineOps.State := ⟨fun j => 7*j+i, fun j => 2*j+i+8⟩
    let off := GuardLive.offsetState (GuardLive.place initial 56 x.raw)
    let S := put (GuardLive.rootSlots (GuardLive.place off 440 y.raw) r.raw) 25 r.raw.e
    let m := GuardLive.middle S c
    let f := GuardLive.finish S c p
    if m.r 21 ≥ B then delayed := delayed+1
    unless decide (GuardWiring.inputA S = d.raw) && decide (load S 440 = y.raw) &&
        decide (GuardLive.rootBefore S = r.raw) && decide (GuardInline.pending m = a.raw) &&
        decide (load (GuardLive.second m) 304 = four.raw) &&
        decide (load f 360 = b.raw) && decide (GuardLive.rootAt f = (t r).raw) do
      throw (IO.userError s!"strict register or stack mismatch {i}")
  unless delayed > 0 do throw (IO.userError "carry at word 304 not exercised")
  IO.println "Matched 257 limb cases across the inline slices, including the delayed carry at word 304."

private def checkWords {α : Type} [BEq α] (name : String) (ws : List Nat) (n : Nat)
    (decode : List Nat → Option α) (expected : α) : IO Unit := do
  unless ws.length == n && decode ws == some expected do
    throw (IO.userError s!"unexpected {name} length or decoded program")
  for i in [:n] do
    if decode (ws.set i 0) == some expected then
      throw (IO.userError s!"{name} ignored a zero at word {i}")

def decoders : IO Unit := do
  checkWords "strict" GuardText.strict 370 GuardSchedule.decode GuardSchedule.body
  checkWords "root" GuardText.root 108 GuardRoot.decode GuardRoot.expected
  checkWords "preimage" GuardText.preimage 169 GuardPre.decode GuardPre.body
  IO.println "Checked 370 strict, 108 root and 169 preimage words. Zeroing each word in turn changed or invalidated all 647 decodes."

private def checkDecision (key : Bytes) (expected : Bool) : IO Unit := do
  let actual := GuardStrict.test key
  let source := StrictSource.strict key
  unless actual == source && actual == expected do
    throw (IO.userError s!"strict check on {key} gave {actual}, source {source}, expected {expected}")

def decisions (key : Bytes) : IO Unit := do
  unless key.length == 32 do throw (IO.userError "expected a 32-byte signer key")
  let flipped := key.set 31 (key[31]! ^^^ 0x80)
  let base := SignatureInput.compress SignatureInput.basePoint
  let p := SignatureInput.prime
  for good in [key,flipped,base] do
    checkDecision good true
  for y in [0,1,2,p-3,p-1,p,p+1,2^255-1,2^255+1] do
    checkDecision (writeLE 32 y) false
  for bad in [[],key.take 31,key ++ [0]] do
    checkDecision bad false
  IO.println "Matched strict decisions against the source on three valid keys, nine invalid encodings and three incorrect widths."

/-- Start with the offset stores and the two root results. The child sees
the same inputs under two different patterns of initial scratch bytes. -/
def handoff : IO Unit := do
  let mut yes := 0
  for i in [:8] do
    let x := sample (i+2)
    let u := sample (i+3)
    let r := sample (i+4)
    let z := sample (i+5)
    let start := GuardLive.offsetState (GuardLive.place GuardLive.blank 56 x.raw)
    let known := GuardLive.place (GuardLive.place start 440 u.raw) 256 z.raw
    let s := put (GuardLive.rootSlots known r.raw) 25 r.raw.e
    let e := GuardLive.offset x
    let expected := GuardField.continueAt u e (some r) (fun _ => some z)
    if expected then yes := yes + 1
    for seed in [0, 211] do
      let bytes : WideStack.Stack := fun j => (j * 13 + seed).toUInt8
      let v := GuardHandoff.view s bytes
      unless WideStack.get v GuardPre.eSlot 40 == GuardPre.bytes e &&
          WideStack.get v GuardHandoff.zSlot 40 == GuardPre.bytes z &&
          v 303 == bytes 303 && v 800 == bytes 800 &&
          GuardHandoff.replay s bytes == some expected do
        throw (IO.userError s!"preimage stack mismatch on case {i}, pattern {seed}")
  unless 0 < yes && yes < 8 do throw (IO.userError "expected both preimage outcomes")
  IO.println s!"Matched 16 preimage calls on two scratch patterns. Each gave {yes} accepts and {8-yes} refusals."

open GuardKeyFrame WideStack in
private def frames : IO Unit := do
  let mut n := 0
  for sp in [896,912,8192,2^64-416] do
    for slide in [0,2^64-ScalarLink.base-ScalarLink.span] do
      let s := fun (i : Nat) => (13*i+77).toUInt8
      let r := GuardSave.active (fun j => (j*389117+29+2^63).toUInt64) sp slide
      let some first := GuardKeyFrame.enter s sp slide r | throw (IO.userError "entry")
      let bytes := save (localize sp s) r
      unless get (localize sp first.mem) 0 1296 == get bytes 0 1296 &&
          first.sp == sp-592 && first.pc == slide+GuardText.strictEntry+32 &&
          (first.reg 29).toNat == sp-16 do throw (IO.userError "frame")
      let m := fun i => if i < sp-96 then 0x55 else first.mem i
      let some final := GuardKeyFrame.leave m sp slide (fun _ => 7) | throw (IO.userError "exit")
      unless final.sp == sp && final.pc == GuardSave.resume slide && final.reg 0 == 7 &&
          (List.range 12).all (fun i => final.reg (i+19) == r (i+19)) do
        throw (IO.userError "wrong return")
      let indices : List Nat := List.range 8 ++ (List.range 8).map (fun j => 362+j)
      for i in indices do
        let w := GuardText.strict.set i 0
        if (w.take 8).mapM GuardKeyFrame.decode == some opening && (w.drop 362).mapM GuardKeyFrame.decode == some closing then
          throw (IO.userError s!"missed mutation {i}")
      n := n+1
  IO.println s!"{n} strict frames returned, preserving all twelve registers, both stack limits and both image slides. All 16 instruction mutations changed decoding."


/-- Both root failures clear the option tag. Only the second leaves the
first root in the payload, with its four low limbs spilled at SP+24. -/
private def checkProbeExit (s m : WideStack.Stack) (sp slide : Nat) (second : Bool) : IO Unit := do
  let origin := sp-896
  let arg := if second then 664 else 744
  let pc := if second then 183 else 159
  let read := fun p n => WideStack.get m (origin+p) n
  let x19 := DecoderRefinement.little (read 520 8)
  unless ReturnSave.load m (origin+64) == ((origin+arg).toUInt64,(origin+608).toUInt64) &&
      ReturnSave.load m (origin+272) == ((GuardCarry.base+1).toUInt64,x19.toUInt64) &&
      ReturnSave.load m (origin+288) ==
        ((origin+880).toUInt64,(slide+GuardText.strictEntry+4*pc).toUInt64) do
    throw (IO.userError s!"wrong saved pointers or link at root return {pc}, SP {sp}, slide {slide}")
  unless read 608 8 == writeLE 8 0 do throw (IO.userError "root failure retained a nonzero tag")
  let y := FiatPoint.constant (if second then 2 else 3)
  let square := FiatPoint.sq y
  if second then
    let u := FiatPoint.mul GuardConstants.difference (FiatPoint.sub FiatPoint.one square)
    let some first := FiatPoint.sqrt u | throw (IO.userError "missing reference root for y = 2")
    unless read 616 40 == GuardPre.bytes first &&
        read 328 32 == read 624 8 ++ read 616 8 ++ read 632 16 &&
        read 704 40 == GuardPre.bytes GuardConstants.negative do
      throw (IO.userError "second root failure lost the first root, spill or multiplier")
  else
    -- The opening packed zero over the low 32 bytes of the curve product.
    let product := FiatPoint.mul GuardConstants.curve square
    unless read 328 32 == WideStack.get s (origin+328) 32 && read 616 24 == writeLE 24 0 &&
        read 640 8 == writeLE 8 product.raw.e && read 648 8 == WideStack.get s (origin+648) 8 do
      throw (IO.userError "first root failure modified the spill or the old payload")

/-- Canonical zero and one stop at different field comparisons, each
with both packed zero buffers intact. A noncanonical y stops before any
of the strict routine's 496 bytes of locals have been written. -/
private def checkDenial (s m : WideStack.Stack) (sp y : Nat) : IO Unit := do
  let read := fun p n => WideStack.get m (sp-896+p) n
  if y == SignatureInput.prime then
    unless read 304 496 == WideStack.get s (sp-592) 496 do
      throw (IO.userError "noncanonical key touched the strict locals")
  else
    unless read 360 40 == writeLE 40 y && read 400 40 == writeLE 40 (y*y) &&
        read 608 32 == writeLE 32 0 && read 704 32 == writeLE 32 0 &&
        read 520 40 == WideStack.get s (sp-896+520) 40 do
      throw (IO.userError s!"incorrect comparison exit for y = {y}")

/-- The small coordinates cover failures at both probes and after the
final comparison. The signed key takes the same child call and succeeds. -/
def returns (key : Bytes) : IO Unit := do
  frames
  let sp := 8192
  let r := fun (j : Nat) => (2^63+977*j).toUInt64
  let s := fun (i : Nat) => (37*i+99).toUInt8
  let last : GuardSave.Bank := fun _ => 0xffff
  let high := 2^64-ScalarLink.base-ScalarLink.span
  let rejected := [SignatureInput.prime,0,1,3,2,4]
  for (k,ok) in (rejected.map (fun y => (writeLE 32 y,false))) ++ [(key,true)] do
    let y := DecoderRefinement.little k
    let locations : List (Nat × Nat) := if y == 3 || y == 2 then
        [(sp,0),(sp,high),(2^64-416,0),(2^64-416,high)]
      else [(sp,0)]
    for (sp,slide) in locations do
      if h : k.length = 32 then
        let some cpu := GuardKeys.exit s sp slide r last k h | throw (IO.userError "missing strict RET")
        let bank := GuardSave.active r sp slide
        unless cpu.reg 0 == ok.toUInt64 && cpu.pc == GuardSave.resume slide && cpu.sp == sp &&
            (List.range 12).all (fun i => cpu.reg (i+19) == bank (i+19)) &&
            cpu.mem (sp-897) == s (sp-897) && cpu.mem sp == s sp &&
            WideStack.get cpu.mem (sp-912) 16 == WideStack.get s (sp-912) 16 &&
            WideStack.get cpu.mem sp 16 == WideStack.get s sp 16 do
          throw (IO.userError s!"strict stack or return value for {k}")
        for (a,b,p) in [(28,27,800),(26,25,816),(24,23,832),(22,21,848),(20,19,864),(29,30,880)] do
          unless ReturnSave.load cpu.mem (sp-896+p) == (bank a,bank b) do
            throw (IO.userError s!"wrong strict save at offset {p}")
        if ok || y == 4 then checkChildFrame cpu.mem sp slide ok
        else if y == 3 || y == 2 then checkProbeExit s cpu.mem sp slide (y == 2)
        else checkDenial s cpu.mem sp y
      else throw (IO.userError "strict key width")
  unless !(GuardKeys.test s sp r (key.take 31)) do throw (IO.userError "accepted a short key")
  for i in [:156] do
    if GuardOpening.decode (GuardText.strict.set i 0) == some GuardOpening.body then
      throw (IO.userError s!"opening ignored word {i}")
  checkWords "root frame" GuardText.root 108 GuardRootPlan.decode GuardRootPlan.expected
  IO.println "Checked seven strict returns, including both root failures and both preimage outcomes. Detected 156 opening and 108 root-frame word substitutions."

end StrictTests

private def testRoutes : IO Unit := do
  let some file ← IO.getEnv "FASTPQ_SIGNED_TRANSFER" | throw (IO.userError "expected compact transfer file")
  let raw := (← IO.FS.readBinFile file).data.toList
  let some e := SignedWire.decode raw | throw (IO.userError "bad envelope")
  FrameTests.checkBranch
  FrameTests.diagnostics
  checkFrames e
  checkEncodings
  checkSpills
  checkAdapter
  checkTransfer e
  checkImportTrace e
  checkGroup 0
  checkGroup (2^64-ScalarLink.base-ScalarLink.span)
  IO.println "Checked 5822 verifier words and 96 generator limbs at both slide limits. Refused 70 altered instructions and six denied reads."
  checkSlide 0 (by unfold ScalarLink.Valid; decide)
  checkSlide (2^64-ScalarLink.base-ScalarLink.span) (by unfold ScalarLink.Valid; decide)
  KeyValidationTests.canonicality
  KeyValidationTests.squares
  KeyValidationTests.products
  StrictTests.limbs
  StrictTests.decoders
  StrictTests.returns e.key
  StrictTests.decisions e.key
  StrictTests.handoff
  checkValidator e
  checkSignature e
  checkImports 0 (by unfold ScalarLink.Valid;decide) e
  checkImports (2^64-ContextStubs.dataBase-0x80000) (by unfold ScalarLink.Valid;decide) e
  IO.println "Checked 8 lazy or resolved import layouts, 160 table loads, 12 missing bytes and 132 changed caller words."
  IO.println s!"Checked {raw.length} signed bytes on three routes, four refusals each and 20 scalar branches. Checked four mapped reductions and two sets of 12 refusals."
  IO.println "Checked 12 argument frames and refused 76 altered instruction sequences."

#eval testRoutes
