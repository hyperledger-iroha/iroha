import FastpqCompressTable
import FastpqChallengeInputs
import FastpqImportFrames
import FastpqImportSchedule
import FastpqCallerVerify
import FastpqPlatformMapped
import FastpqPlatformFaults
import FastpqSignatureExit
import FastpqGuardEntry
import FastpqAffineMachine
import FastpqShaEngine
import FastpqShaContext
import FastpqShaGraviola
import FastpqStrictSource

/-! The uncached single-key admission call on little-endian arm64.
A release build with the native feature and CPU support uses Graviola.
Otherwise RustCrypto dispatches the SHA-512 block to its arm64 or unrolled
software implementation. All three paths use the identical signed digest.
The native route fetches the validator and constructor from the same image as the
scalar comparison, SHA-512, reduction and affine arguments.
X19–X23 and the returned stack supply the constructor and signature gate.
The normalized process route starts with only the three input buffers
and arbitrary stack bytes. It reads the final block and stores the digest
in the same map before reduction.
The constructor normalizes the two input fields, constructs
the extended point and executes the two final field products before encoding.
The window calculation follows the same signed digits and stack slots as
the arm64 helpers. InvMachine reads Z and writes the shared reciprocal.
TODO: verify dispatch, native memory effects and portable reduction. -/
namespace Fastpq.Security.SignatureRoute
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DecoderRefinement (little writeLE)
open SignatureInput
open AuthenticatedExecution (Evidence)
open IteratorMapping (Process Completion)
open ScalarMachine (Caller)
set_option maxRecDepth 16384
set_option maxHeartbeats 1800000

inductive Backend
  | graviola
  | rustCrypto (sha3 : Bool)

def select (native debug supported sha3 : Bool) : Backend :=
  if native && !debug && supported then .graviola else .rustCrypto sha3

def digest : Backend → List Bytes → Option Bytes
  | .rustCrypto hw, chunks => ShaEngine.hash hw chunks
  | .graviola, chunks =>
    (ShaContext.run chunks).map fun block => ShaGraviola.finish (ShaGraviola.read block)

theorem digest_eq (b : Backend) (chunks : List Bytes) (size : chunks.flatten.length = 96) :
    digest b chunks = some (Sha.digest chunks.flatten) := by
  cases b with
  | rustCrypto hw => exact ShaEngine.streamed hw chunks size
  | graviola =>
    rw [digest,ShaContext.exact_block chunks size,Option.map_some,
      (ShaGraviola.digest_eq _ size).2]

structure Machine where
  slide : Nat
  process : Process
  caller : Caller
  valid : ScalarLink.Valid slide
  validator : GuardDalekLink.Mapped process slide
  effects : GuardBuffer.Effects
  stack : WideStack.Stack
  depth : 2560 ≤ caller.sp

private theorem Machine.loaded (m : Machine) : BorrowedLink.Mapped m.process m.slide :=
  m.validator.1.1

private theorem Machine.full (m : Machine) : ImportLink.Mapped m.process m.slide :=
  m.loaded.1.1

private theorem Machine.nativeImage (m : Machine) : ContextLink.Mapped m.process m.slide :=
  ImportLink.context m.full

private theorem Machine.image (m : Machine) : AffineLink.Mapped m.process m.slide :=
  ChallengeLink.affine (ContextLink.challenge m.nativeImage)

def install (prior : Process) (rest : Completion) (a : Caller)
    (slide : Nat) (v : ScalarLink.Valid slide) (stack : WideStack.Stack)
    (depth : 2560 ≤ a.sp) (effects : GuardBuffer.Effects) : Machine :=
  ⟨slide,GuardDalekLink.load rest prior slide,a,v,GuardDalekLink.mapped rest prior v,effects,stack,depth⟩

def scalar (m : Machine) : Backend → Bytes → Bool
  | .rustCrypto _, sig => scalarBytes (sig.drop 32)
  | .graviola, sig =>
    (ScalarMachine.execute m.process m.slide m.caller sig).any fun state => state.1 == 52

theorem scalar_eq (m : Machine) (b : Backend) (sig : Bytes) (n : sig.length = 64) :
    scalar m b sig = scalarBytes (sig.drop 32) := by
  cases b with
  | rustCrypto _ => rfl
  | graviola =>
    rw [scalar,ScalarMachine.decision (WideLink.scalar (AffineLink.wide m.image)) m.valid m.caller sig n,
      scalarBytes_eq _ (by simp [n])]
    cases decide (little (sig.drop 32) < order) <;> rfl

def nativeHash (m : Machine) (r key : Bytes) (msg : Hash) : Option Sha.State :=
  ChallengeMachine.execute m.process m.slide m.stack r key msg.toList

def reduce (m : Machine) (b : Backend) (key : Bytes) (msg : Hash) (r : Bytes) :=
  match b with
  | .graviola =>
    (nativeHash m r key msg).bind (WideMachine.execute m.process m.slide m.caller m.stack)
  | .rustCrypto hw =>
    (digest (.rustCrypto hw) [r,key,msg.toList]).map fun bytes => little bytes % order

theorem native_digest (m : Machine) (r key : Bytes) (msg : Hash)
    (nr : r.length = 32) (width : key.length = 32) :
    ∃ t, nativeHash m r key msg = some t ∧ WideStack.lanes t = Sha.digest (transcript key msg r) := by
  have result : (nativeHash m r key msg).map WideStack.lanes =
      some (Sha.digest (transcript key msg r)) :=
    ChallengeMachine.digest m.nativeImage m.valid m.stack r key msg.toList nr width (by simp)
  cases e : nativeHash m r key msg with
  | none => rw [e] at result; contradiction
  | some t =>
    rw [e,Option.map_some] at result
    exact ⟨t,rfl,Option.some.inj result⟩

theorem challenge_eq (m : Machine) (b : Backend) (key : Bytes) (msg : Hash) (r : Bytes)
    (width : key.length = 32) (nr : r.length = 32) :
    reduce m b key msg r = some (challenge key msg r) := by
  have input : [r,key,msg.toList].flatten = transcript key msg r := by simp [transcript]
  have size : [r,key,msg.toList].flatten.length = 96 := by simp [width,nr]
  cases b with
  | rustCrypto hw =>
    rw [reduce]
    change (digest (.rustCrypto hw) [r,key,msg.toList]).map (fun bytes => little bytes % order) = _
    rw [digest_eq _ _ size,input,Option.map_some]
    rfl
  | graviola =>
    obtain ⟨t,e,result⟩ := native_digest m r key msg nr width
    rw [reduce,e,Option.bind_some,WideMachine.decision (AffineLink.wide m.image) m.valid,result]
    rfl

def operands (m : Machine) (b : Backend) (key : Bytes) (msg : Hash) (sig : Bytes)
    (p : Point) : Option AffineMachine.Args :=
  match b with
  | .graviola =>
    (ChallengeInputs.hash m.process m.slide m.caller m.stack sig key msg.toList).bind fun pair =>
      let block := pair.1
      let t := pair.2
      let mem := ChallengeStack.compressed m.caller m.stack sig block t
      let again := ChallengeStack.recover m.caller m.stack sig block t
      AffineMachine.execute m.process m.slide m.caller mem sig again p
  | .rustCrypto hw =>
    (reduce m (.rustCrypto hw) key msg (sig.take 32)).map fun k =>
      (k,opposite p,little (sig.drop 32))

theorem operands_eq (m : Machine) (b : Backend) {key : Bytes} (msg : Hash)
    (sig : Bytes) (n : sig.length = 64) {p : Point} (ok : decodePoint key = some p) :
    operands m b key msg sig p =
      some (challenge key msg (sig.take 32),opposite p,little (sig.drop 32)) := by
  have width := (strict ok).1
  cases b with
  | rustCrypto hw =>
    simp only [operands,challenge_eq m (.rustCrypto hw) key msg (sig.take 32) width (by simp [n]),Option.map_some]
  | graviola =>
    obtain ⟨block,t,e,result⟩ := ChallengeInputs.receipt m.nativeImage m.valid m.caller m.stack
      sig key msg.toList n width (by simp)
    rw [operands,e,Option.bind_some]
    dsimp only
    rw [ChallengeStack.recovered,
      AffineMachine.arguments m.image m.valid _ _ _ n _ ok,result.digest]
    rfl

/-- The portable backend uses the bitwise scalar specification. -/
def group (u : AffineMachine.Args) := add (scale u.1 u.2.1) (scale u.2.2 basePoint)

def verify (m : Machine) (b : Backend) (key : Bytes) (msg : Hash) (sig : Bytes) : Bool :=
  match b with
  | .graviola =>
    GuardEntry.native m.process m.slide m.effects m.stack key msg sig
  | .rustCrypto hw =>
    (StrictSource.decodePoint key).any fun p =>
      let r := sig.take 32
      decide (sig.length = 64) && decide (r ≠ writeLE 32 1) && scalar m (.rustCrypto hw) sig &&
        (operands m (.rustCrypto hw) key msg sig p).any fun u => decide (compress (group u) = r)

theorem exact_call (m : Machine) (b : Backend) : verify m b = verifyEd := by
  funext key msg sig
  cases b with
  | graviola =>
    exact GuardEntry.native_eq m.validator m.valid m.effects m.stack key msg sig
  | rustCrypto hw =>
    rw [verify,StrictSource.decodePoint_eq,FiatPoint.decodePoint_eq,verifyEd]
    cases ok : decodePoint key with
    | none => rfl
    | some p =>
      simp only [Option.any_some]
      by_cases n : sig.length = 64
      · rw [scalar_eq m _ sig n,operands_eq m _ msg sig n ok,Option.any_some]
        rfl
      · simp [n]

/-- Read X1 and the bytes at X0 from the same entry frame used by
the constructor and the rest of the verifier. -/
def guardedEntry (m : Machine) (a : Caller) (depth : 2848 ≤ a.sp) (s scratch : WideStack.Stack)
    (other : Nat → UInt64) (lr : UInt64) :=
  GuardEntry.entry m.process m.slide m.effects a depth s scratch other lr

theorem fromFrame (m : Machine) {a s sig key} {msg : Hash}
    (args : KeyMachine.Before a s sig key msg.toList) (scratch : WideStack.Stack)
    (other : Nat → UInt64) (lr : UInt64) :
    guardedEntry m a args.depth s scratch other lr = verifyEd key msg sig := by
  exact GuardEntry.fromInput m.validator m.valid m.effects args scratch other lr

def envelope (m : Machine) (b : Backend) (d : Evidence) :=
  {d with env := {d.env with decodeEd := StrictSource.decodeEd,verifyEd := verify m b}}

theorem installed (m : Machine) (b : Backend) : envelope m b = StrictSource.install := by
  funext d
  rw [envelope,StrictSource.install,exact_call,StrictSource.verifyEd_eq,FiatPoint.verifyEd_eq]

def recover (m : Machine) (b : Backend) (c : PaymentInput.Context) (raw : Bytes) :
    Option Evidence := do
  let tx ← PaymentInput.extract raw
  let a ← PaymentInput.action tx
  return PaymentDigest.install (envelope m b
    ⟨c.env,tx,a,c.block,c.capture,c.archive,c.codec,c.selection,c.index,c.ordinal⟩)

noncomputable def admit (m : Machine) (b : Backend) (c : PaymentInput.Context) (raw : Bytes)
    (s : StatementBinding.Source) :=
  (recover m b c raw).bind fun d => if PaymentInput.checks c raw d s then some d else none

theorem admit_eq (m : Machine) (b : Backend) (c : PaymentInput.Context) (raw : Bytes)
    (s : StatementBinding.Source) : admit m b c raw s = PaymentInput.admit c raw s := by
  rw [← StrictSource.admit_eq,admit,recover,installed]
  rfl

def message (d : Evidence) := HashWriter.new PaymentDigest.payment d.tx.payloadBytes

/-- Read the branch log from the three 32-byte updates and final padding,
then dispatch the decoded sites in the same order. The last two instructions
call bzero and memcpy. This projection ends at each library entry. -/
noncomputable def dispatch (prior : Process) (rest : Completion) (a : Caller)
    (slide cache : Nat) (s : WideStack.Stack) (regs : Nat → ImportBinder.Bank)
    (buf : Bytes) (r : ImportSchedule.Registers) (sig key : Bytes) (msg : Hash) :=
  ((ImportSchedule.run (ChallengeLink.ivBytes.map Nat.toUInt8) buf 0 (sig.take 32)
      key msg.toList (writeLE 16 768).reverse r).bind fun x => x.2.mapM ImportSchedule.identify).bind
    fun sites => ImportHistory.start rest (ImportFrames.place a s prior rest slide)
      slide cache (ImportFrames.calls a regs sites)

def entries (cache : Nat) :=
  let copy := ImportLoader.platform cache+0x3d60
  [copy,copy,copy,copy,copy,ImportLoader.platform cache+0x3a30,copy]

theorem targets (a : Caller) (cache : Nat) (regs : Nat → ImportBinder.Bank) :
    ImportHistory.targets cache (ImportFrames.calls a regs ImportSchedule.sites) =
    entries cache := by rfl

/-- Import addresses for the signed challenge and the admission result
share a single post-binding process. Stack placement uses the wrapper's
actual inner caller, including its 16-byte frame record. -/
def LoadedGate (sig key : Bytes) (msg : Hash) : Prop :=
  ∀ (outer : Caller) (s : WideStack.Stack) (args : KeyMachine.Before outer s sig key msg.toList)
    (other : Nat → UInt64) (lr : UInt64) (slide cache : Nat),
    let a := BorrowedKey.inner outer args.depth other
    ImportLoader.Valid slide cache → ImportDispatch.Separate slide cache →
    ImportFrames.Space a slide → ImportFrames.Apart a cache →
    ∀ prior rest regs buf r (effects : GuardBuffer.Effects) (scratch : WideStack.Stack),
    ∃ m : Machine, m.caller = a ∧ m.slide = slide ∧ m.stack = s ∧ m.effects = effects ∧
      dispatch prior rest a slide cache s regs buf r sig key msg = some (m.process,entries cache) ∧
      (∀ p, a.sp-2560 ≤ p ∧ p < a.sp →
        p < ImportLoader.dyld cache ∨ ImportLoader.platform cache+0x9554 ≤ p) ∧
      guardedEntry m outer args.depth s scratch other lr = true ∧
      (∀ c raw src, admit m .graviola c raw src = PaymentInput.admit c raw src)

theorem loaded_gate {sig key : Bytes} {msg : Hash} (n : sig.length = 64)
    (k : key.length = 32) (ok : verifyEd key msg sig = true) : LoadedGate sig key msg := by
  intro outer s args other lr slide cache a v sep space apart prior rest regs buf r effects scratch
  obtain ⟨t,q⟩ := ImportFrames.reached s prior rest v sep space regs ImportSchedule.sites
  let m : Machine := ⟨slide,t,a,v.exec,q.code,effects,s,space.1⟩
  refine ⟨m,rfl,rfl,rfl,rfl,?_,fun _ h => ImportFrames.isolated apart h,
    (fromFrame m args scratch other lr).trans ok,admit_eq m .graviola⟩
  have log := ImportSchedule.reached (ChallengeLink.ivBytes.map Nat.toUInt8) buf 0
    (sig.take 32) key msg.toList (writeLE 16 768).reverse r (by simp [n]) k (by simp) (by rfl)
  rw [dispatch,log,Option.bind_some,← targets a cache regs]
  exact q.completed

/-- Instantiate the full register and memory trace at the normalized
stack addresses used by GuardEntry.native. The slide and cache layout,
constructor, the seven calls and admission use the same process. -/
def WithLibrary (sig key : Bytes) (msg : Hash) : Prop :=
  ∀ (s : WideStack.Stack) prior rest (regs : Nat → ImportBinder.Bank) (e : GuardBuffer.Effects),
    let outer := SignatureExit.outer
    let a := PlatformGate.inner outer (by change 2848 ≤ 65536; decide) (fun _ => 0)
    let placed := ChallengeInputs.place s sig key msg.toList
    let start := GuardInvoke.memory e 16384 outer placed key
    ∃ (m : Machine) (k : WideStack.Stack), m.caller = a ∧ m.slide = 16384 ∧ m.stack = s ∧ m.effects = e ∧
      KeyMachine.execute m.process m.slide outer start = some k ∧
      PlatformGate.Receipt a (PlatformGate.place a placed prior rest 16384 0) rest 16384 0
        (BorrowedKey.transferred outer start k) regs sig key msg.toList m.process ∧
      GuardEntry.native m.process m.slide e s key msg sig = true ∧
      ∀ c raw src, admit m .graviola c raw src = PaymentInput.admit c raw src

theorem executed_gate {sig key : Bytes} {msg : Hash} (n : sig.length = 64)
    (k : key.length = 32) (signed : PlatformGate.Signed sig key msg) :
    WithLibrary sig key msg := by
  intro s prior rest regs e outer a placed start
  have args := SignatureExit.layout s sig key msg.toList n k (by simp)
  have v : ImportLoader.Valid 16384 0 :=
    ⟨by unfold ScalarLink.Valid; decide,by decide,by decide,by decide⟩
  have sep : ImportDispatch.Separate 16384 0 := Or.inl (by change _ ≤ 0+0x18045f000; decide)
  have space : ImportFrames.Space a 16384 :=
    ⟨by change 2560 ≤ 65248; decide,Or.inl (by change 65248 ≤ 16384+0x100000000; decide)⟩
  have apart : ImportFrames.Apart a 0 := Or.inl (by change 65248 ≤ 0x18045f000; decide)
  obtain ⟨t,res,built,receipt,accepted⟩ :=
    signed outer placed args (fun _ => 0) 16384 0 v sep space apart prior rest regs e
  let m : Machine := ⟨16384,t,a,v.exec,receipt.code,e,s,space.1⟩
  refine ⟨m,res,rfl,rfl,rfl,rfl,built,receipt,?_,admit_eq m .graviola⟩
  simp only [GuardEntry.native,k,n,show 64 < 2^64 by decide,and_self,↓reduceIte]
  exact accepted s 0

/-- The seven platform invocations use the constructor's transferred
bytes. The final process still contains the code used for admission.
Its live bytes include the exact block the compressor consumes. -/
def WithProcess (sig key : Bytes) (msg : Hash) : Prop :=
  ∀ (s : WideStack.Stack) prior rest (regs : Nat → ImportBinder.Bank) (e : GuardBuffer.Effects),
    let outer := SignatureExit.outer
    let a := PlatformSlices.normalized
    let placed := ChallengeInputs.place s sig key msg.toList
    let start := GuardInvoke.memory e 16384 outer placed key
    ∃ (m : Machine) (k : WideStack.Stack),
      let data := BorrowedKey.transferred outer start k
      m.caller = a ∧ m.slide = 16384 ∧ m.stack = s ∧ m.effects = e ∧
      KeyMachine.execute m.process m.slide outer start = some k ∧
      PlatformMapped.Receipt a (PlatformMapped.initial a data prior rest 16384 0)
        rest 16384 0 data regs sig key msg.toList m.process ∧
      GuardEntry.native m.process m.slide e s key msg sig = true ∧
      ∀ c raw src, admit m .graviola c raw src = PaymentInput.admit c raw src

theorem process_gate {sig key : Bytes} {msg : Hash} {p} (n : sig.length = 64)
    (k : key.length = 32) (point : decodePoint key = some p) (valid : verifyEd key msg sig = true) :
    WithProcess sig key msg := by
  intro s prior rest regs e outer a placed start
  have args := SignatureExit.layout s sig key msg.toList n k (by simp)
  have v : ImportLoader.Valid 16384 0 :=
    ⟨by unfold ScalarLink.Valid; decide,by decide,by decide,by decide⟩
  have sep : ImportDispatch.Separate 16384 0 := Or.inl (by change _ ≤ 0+0x18045f000; decide)
  have space : ImportFrames.Space a 16384 :=
    ⟨by change 2560 ≤ 65248; decide,Or.inl (by change 65248 ≤ 16384+0x100000000; decide)⟩
  have apart : ImportFrames.Apart a 0 := Or.inl (by change 65248 ≤ 0x18045f000; decide)
  have image := GuardDalekLink.mapped rest prior v.exec
  obtain ⟨res,built,input⟩ := KeyMachine.supplies image.1.1 v.exec point
    (GuardInvoke.retained e 16384 args)
  have borrow : ChallengeInputs.Borrow a (BorrowedKey.transferred outer start res)
      sig key msg.toList := (BorrowedKey.handed input (fun _ => 0)).borrow
  obtain ⟨t,receipt⟩ := PlatformMapped.reached prior rest v sep space apart
    PlatformSlices.ready PlatformSlices.away borrow regs
  let m : Machine := ⟨16384,t,a,v.exec,receipt.code,e,s,space.1⟩
  refine ⟨m,res,rfl,rfl,rfl,rfl,?_,receipt,?_,admit_eq m .graviola⟩
  · rw [KeyMachine.execute,BorrowedLink.constructorCode image.1.1 v.exec] at built
    change KeyMachine.execute t 16384 outer start = some res
    rw [KeyMachine.execute,BorrowedLink.constructorCode receipt.code.1.1 v.exec]
    exact built
  · simp only [GuardEntry.native,k,n,show 64 < 2^64 by decide,and_self,↓reduceIte]
    exact (GuardEntry.fromInput receipt.code v.exec e args s (fun _ => 0) 0).trans valid

/-- All the checks describe one decoded envelope. The immutable comparison
table, scalar branch, hash, reduction, group arguments and return share one loaded image. -/
structure Bound (raw : Bytes) (d : Evidence) : Prop where
  guardProof : ∀ m : Machine, GuardDecision.Checked m.process m.slide
  validation : ∀ m : Machine, GuardEntry.Checked m.process m.slide
  exitProof : SignatureExit.Checked
  constructorProof : ∀ m : Machine, KeyMachine.Checked m.process m.slide
  fieldProof : ∀ m : Machine, GroupPath.Checked m.process m.slide
  windows : ∀ key, d.tx.witness = .ed25519 key →
    ∃ p, decodePoint key = some p ∧ ∀ (m : Machine) stack regs,
      ∃ u table, GroupPath.Receipt m.process m.slide stack regs p
        (challenge key (message d) (d.tx.signature.take 32)) (little (d.tx.signature.drop 32)) u table
  linked : ScalarLink.records.foldlM ScalarLink.relocate ScalarLink.object = some ScalarLink.linked
  caller : ChallengeLink.records.foldlM ChallengeLink.relocate ChallengeLink.object = some ChallengeLink.text
  callees : ContextLink.Relocated
  imports : ∀ slide, ScalarLink.Valid slide → slide+ContextStubs.dataBase+0x80000 ≤ 2^64 →
    ContextStubs.Imports slide
  pointers : ∀ (m : Machine) rest targets, m.slide+ContextStubs.dataBase+0x80000 ≤ 2^64 →
    ImportLink.Slots (ImportLink.overlay rest m.process m.slide targets) m.slide targets
  calls : ∀ m : Machine, m.slide+ContextStubs.dataBase+0x80000 ≤ 2^64 →
    ImportCalls.Checked m.process m.slide
  placements : ImportFrames.Checked
  schedule : ImportSchedule.Checked
  admission : ∀ key, d.tx.witness = .ed25519 key → LoadedGate d.tx.signature key (message d)
  arguments : PlatformArguments.Checked
  library : ∀ key, d.tx.witness = .ed25519 key →
    PlatformGate.Signed d.tx.signature key (message d) ∧ WithLibrary d.tx.signature key (message d)
  process : ∀ key, d.tx.witness = .ed25519 key → WithProcess d.tx.signature key (message d)
  submitted : ∀ key, d.tx.witness = .ed25519 key → ∀ q,
    CallerVerify.Completed q key (message d) d.tx.signature
  decision : ∀ q, CallerVerify.verify q = verifyEd
  refusal : ∀ q m, CallerMemory.available m = false → CallerVerify.check q m = false
  payment : ∀ q c input src, CallerVerify.admit q c input src = PaymentInput.admit c input src
  access : ∀ {m : Process} {s t : PlatformCPU.State} {w : Nat} (v : ImportMemory.Memory),
    (∀ p c, m p = some c → IteratorMapping.readable c.perm = true → v p = c.value) →
    s.mem = PlatformProcess.bytes m → PlatformBus.allowed (PlatformProcess.allow m) s w = true →
    PlatformCPU.step s w = some t →
    PlatformCPU.step {s with mem := v} w = some {t with mem := PlatformProcess.overlay s w t.mem v}
  fault : ∀ {m cache}, PlatformLink.Mapped m cache → ∀ slide j, PlatformExec.Safe j →
    PlatformAccess.invoke m slide (ImportLoader.entry cache (ImportCalls.symbol j.site)) j =
      if (PlatformFaults.first m (PlatformLink.fetch m cache (ImportCalls.symbol j.site))
          (PlatformExec.state (PlatformProcess.bytes m) slide j) 67).isSome then none
      else some (PlatformProcess.replace m (PlatformExec.effect (PlatformProcess.bytes m) j))
  denied : ∀ {m code s n f}, PlatformFaults.first m code s n = some f →
    PlatformProcess.allow m f.write f.address f.width = false
  loaded : ∀ m : Machine, ContextLink.Loaded m.process m.slide
  constants : ∀ (m : Machine) t, t < 80 → ∀ state word,
    CompressTable.lookup m.process m.slide t state word = Sha.constants[t]?
  frames : ∀ key, d.tx.witness = .ed25519 key →
    (∀ stack, ChallengeInputs.Borrow ChallengeInputs.caller
      (ChallengeInputs.place stack d.tx.signature key (message d).toList)
      d.tx.signature key (message d).toList) ∧
    ∀ m : Machine, ChallengeInputs.Borrow m.caller m.stack d.tx.signature key (message d).toList →
      ∃ block t, ChallengeInputs.entered m.process m.slide m.caller m.stack = some (block,t) ∧
        ChallengeInputs.Receipt m.caller m.stack d.tx.signature key (message d).toList block t
  nativeFrames : ∀ key, d.tx.witness = .ed25519 key →
    ∃ p, decodePoint key = some p ∧
    (∀ stack, KeyMachine.Before SignatureExit.outer
      (ChallengeInputs.place stack d.tx.signature key (message d).toList)
      d.tx.signature key (message d).toList) ∧
    ∀ (m : Machine) a s (args : KeyMachine.Before a s d.tx.signature key (message d).toList)
      scratch other lr, guardedEntry m a args.depth s scratch other lr = true
  signed : ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    (∀ m b, verify m b e.key (message d) d.tx.signature = true) ∧
    (∀ m b, reduce m b e.key (message d) (d.tx.signature.take 32) =
      some (challenge e.key (message d) (d.tx.signature.take 32))) ∧
    ∃ p, decodePoint e.key = some p ∧ ∀ m b, operands m b e.key (message d) d.tx.signature p =
      some (challenge e.key (message d) (d.tx.signature.take 32),
        opposite p,little (d.tx.signature.drop 32))
  gate : ∀ m native debug supported sha3 c src,
    admit m (select native debug supported sha3) c raw src = PaymentInput.admit c raw src
  native : ∀ prior rest a slide v stack deep effects, let m := install prior rest a slide v stack deep effects
    ScalarMachine.execute m.process m.slide a d.tx.signature = some (ScalarMachine.exitAt true)

theorem bound {c raw d} (auth : PaymentInput.Authenticated c raw d) : Bound raw d := by
  obtain ⟨e,wire,body,sig,w,id,valid,_⟩ := auth
  obtain ⟨len,_,width⟩ := (SignedWire.decode_iff.mp wire).1
  have checked := verify_iff.mpr valid
  have lt := (terms.mp checked)
  obtain ⟨p,ok,_,_,less,_⟩ := lt
  refine ⟨fun m => GuardDecision.checked m.validator.1 m.valid,fun m => GuardEntry.checked m.validator m.valid,
    SignatureExit.checked,fun m => KeyMachine.checked m.loaded m.valid,
    fun m => GroupPath.checked m.loaded.1 m.valid,?_,
    ScalarLink.relocated,ChallengeLink.relocated,ContextLink.relocated,
    fun _ v room => ContextStubs.imports v room,
    fun m rest targets room => ImportLink.slots rest m.full m.valid room targets,
    fun m room => ImportCalls.checked m.full m.valid room,
    ImportFrames.checked,ImportSchedule.checked,?_,
    PlatformArguments.checked,?_,?_,?_,CallerVerify.exact_call,
    fun q _ => CallerVerify.denied q,CallerVerify.admit_eq,
    PlatformProcess.covered,PlatformFaults.invoke,PlatformFaults.reason,
    fun m => ContextLink.loaded m.nativeImage m.valid,
    fun m => CompressTable.constant m.nativeImage m.valid,
    ?_,?_,⟨e,wire,body,sig,w,id,?_,?_,p,ok,?_⟩,
    fun m _ _ _ _ ctx src => admit_eq m _ ctx raw src,?_⟩
  · intro key who
    rw [w] at who
    cases who
    refine ⟨p,ok,?_⟩
    intro m stack regs
    exact GroupPath.submitted m.loaded.1 m.valid ok _ _
      (Nat.mod_lt _ (by decide : 0 < order)) (by rw [sig]; exact less) stack regs
  · intro key who
    rw [w] at who
    cases who
    exact loaded_gate (by rw [sig,len]) width (by rw [message,body,sig]; exact checked)
  · intro key who
    rw [w] at who
    cases who
    have good : verifyEd e.key (message d) d.tx.signature = true := by
      rw [message,body,sig]
      exact checked
    have signed := PlatformGate.signed ok good
    exact ⟨signed,executed_gate (by rw [sig,len]) width signed⟩
  · intro key who
    rw [w] at who
    cases who
    exact process_gate (by rw [sig,len]) width ok (by rw [message,body,sig]; exact checked)
  · intro key who q
    rw [w] at who
    cases who
    exact CallerVerify.completed q (by rw [message,body,sig]; exact checked)
  · intro key who
    rw [w] at who
    cases who
    exact ⟨fun stack => ChallengeInputs.available stack _ _ _ (by rw [sig,len]) width (by simp),
      fun m args => ChallengeInputs.borrowed m.nativeImage m.valid args⟩
  · intro key who
    rw [w] at who
    cases who
    refine ⟨p,ok,fun stack => SignatureExit.layout stack _ _ _ (by rw [sig,len]) width (by simp),?_⟩
    intro m a s args scratch other lr
    rw [fromFrame m args,message,body,sig]
    exact checked
  · intro m b
    rw [exact_call,message,body,sig]
    exact checked
  · intro m b
    exact challenge_eq _ _ _ _ _ width (by simp [sig,len])
  · intro m b
    exact operands_eq m b _ _ (by rw [sig,len]) ok
  · intro prior rest a slide v stack deep effects m
    rw [sig,ScalarMachine.decision (WideLink.scalar (AffineLink.wide m.image)) m.valid a _ len,decide_eq_true less]

end Fastpq.Security.SignatureRoute
