import FastpqDeployBindEntry
import FastpqDeployBindWitness

/-! Associate both store orders with the same disk and signed entry.
The two runs need not agree on a resolved address. A resolver may read
earlier pointer writes. Keep the dynamic linker and library contracts
outside the conclusions about instruction fetch and slot reads. -/
namespace Fastpq.Security.DeployBind
open DeployMach (fileSize image endVM)
open DeployMachFix (Plan plan Resolver trace streams)
open DeployConsumer (Image Args stageAdapter adapterRegs accepts)
open DeployVerify (Work Verdict)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 32000
set_option maxHeartbeats 1600000

variable {disk t : Stack} {s z c : Nat} {v : UInt64} {k sig : Bytes} {msg : Hash} {p : Plan}

def Entered (disk t : Stack) (s : Nat) (v : UInt64) (z c : Nat) (k sig : Bytes) (msg : Hash) :
    Prop :=
  Ready disk t s v z c ∧ ∃ a, let m := stageAdapter t a k sig msg.toList
    let r := adapterRegs a
    let sp := a+4096
    Image disk m sp s ∧ Args k sig msg.toList m sp s r ∧
    (∀ u : Work, DeployHash.FromCall disk m sp s r k sig msg u ∧
      Arrival disk m sp s r k sig msg u v z c) ∧
    ∀ out, Verdict disk sp s r k sig msg out → accepts out.mem r

theorem entered (ok : check fileSize disk = true) (page : s%16384 = 0)
    (fits : s+endVM ≤ 2^64) (ready : Ready disk t s v z c)
    (yes : SignatureInput.verifyEd k msg sig = true) : Entered disk t s v z c k sig msg := by
  obtain ⟨q,point,len,ident,_⟩ := SignatureInput.terms.mp yes
  obtain ⟨a,h,args,state⟩ := staged ok page fits ready (SignatureInput.strict point).1 len msg
  refine ⟨ready,a,h,args,?_,fun _ post => post.accepts_iff.mpr yes⟩
  intro u
  have run := DeployHash.fromCall h (accepted ok).1 args ⟨⟨q,point⟩,ident⟩ u
  exact ⟨run,arrival ok h args state run⟩

def Process (p : Plan) (disk : Stack) (s : Nat) (other : Stack) (f : Resolver)
    (k sig : Bytes) (msg : Hash) : Prop :=
  let raw := DeployFile.place disk s image other
  let v := binderAt p s raw f
  let m := before p s raw f
  DeployVerify.load fileSize disk s other f = some (prefixAt p s raw f p.later.length) ∧
  (∀ n, Entered disk (prefixAt p s raw f n) s v
    (valueAt p s raw f n 81 0x11209e860) (valueAt p s raw f n 158 0x11209ebfc) k sig msg) ∧
  FirstUse p disk s other f ∧
  ∀ n, Entered disk (trace s m f (Ordered n)) s v
    (zeroPC s m f n) (copyPC s m f n) k sig msg

theorem process (scan : plan = some p) (ok : check fileSize disk = true)
    (page : s%16384 = 0) (fits : s+endVM ≤ 2^64) (other : Stack) (f : Resolver)
    (yes : SignatureInput.verifyEd k msg sig = true) : Process p disk s other f k sig msg := by
  obtain ⟨q,point,len,_⟩ := SignatureInput.terms.mp yes
  let raw := DeployFile.place disk s image other
  have sched := schedule raw (sig.take 32) k msg.toList (by simp [len])
    (SignatureInput.strict point).1 (by simp) s
  have first := firstUse scan ok page fits sched other f
  have store := binderValue scan s raw f
  refine ⟨loaded scan ok s other f,?_,first,?_⟩
  · intro n
    have l : ∀ x ∈ p.later.take n, x ∈ p.later := fun _ h => List.mem_of_mem_take h
    exact entered ok page fits
      ⟨stages scan ok page fits other f n,(binderKept scan _ _ f l).trans store⟩ yes
  · intro n
    have l : ∀ x ∈ Ordered n, x ∈ p.later := by
      rw [order,Option.some.inj (scan.symm.trans DeployMachFix.scanned)]
      have a := List.mem_of_getElem? records.slots.1
      have b := List.mem_of_getElem? records.slots.2.1
      unfold onDemand
      split
      · simp
      · split <;> simp [a,b]
    exact entered ok page fits ⟨(first n).1,(binderKept scan _ _ f l).trans store⟩ yes

structure Verified (raw : Bytes) (d : Evidence) : Prop where
  prior : DeployHash.Verified raw d
  existsFile : ∀ other, check fileSize (DeployFile.overlay other observations) = true
  names : Records
  bytes : ∀ disk, check fileSize disk = true → DeployFile.prefixBytes disk = DeployMach.header ∧
    ∀ r ∈ streams, get disk r.1 r.2.length = r.2
  submitted : ∃ e, SignedWire.decode raw = some e ∧ d.tx.payloadBytes = e.payload ∧
    d.tx.signature = e.signature ∧ d.tx.witness = .ed25519 e.key ∧
    PaymentDigest.identity e.key = d.tx.payload.authority.toList ∧
    DecoderRefinement.little (e.signature.drop 32) < SignatureInput.order ∧
    ∀ disk, check fileSize disk = true → ∀ s, s%16384 = 0 → s+endVM ≤ 2^64 →
      ∀ other f, Process DeployMachFix.pinned disk s other f e.key e.signature (SignatureRoute.message d)

theorem verified {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) :
    Verified raw d := by
  obtain ⟨e,wire,pl,sig,k,auth,pass,_⟩ := h.signed
  let effects : GuardBuffer.Effects :=
    ⟨fun _ _ => 0,fun _ _ => 0,fun _ => (0,0),fun _ _ => 0,fun _ => []⟩
  obtain ⟨mach,_⟩ := h.process e.key k (fun _ => 0) (fun _ => none) (fun _ => 0)
    (fun _ _ => 0) effects
  have yes := pass mach .graviola
  rw [SignatureRoute.exact_call,sig] at yes
  obtain ⟨_,_,_,_,bound,_⟩ := SignatureInput.terms.mp yes
  refine ⟨DeployHash.verified h,concrete,records,?_,e,wire,pl,sig,k,auth,bound,?_⟩
  · intro disk ok
    have file := DeployFile.observed (accepted ok).2.2
    exact ⟨DeployFile.prefix_eq file.2.1,file.2.2⟩
  · intro disk ok s page fits other f
    exact process DeployMachFix.scanned ok page fits other f yes

#print axioms entered
#print axioms process
#print axioms verified
end Fastpq.Security.DeployBind
