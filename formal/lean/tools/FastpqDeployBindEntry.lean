import FastpqDeployBindDispatch
import FastpqDeployBindFrame
import FastpqDeployHashReturn

/-! Install the borrowed inputs and follow the adapter to its callee.
Read both stubs from the callee memory, including their pointer values.
The schedule describes the challenge computation. The verifier may
still reject an out-of-range scalar before invoking that computation. -/
namespace Fastpq.Security.DeployBind
open DeployMach (endVM fileSize)
open DeployFile (Text)
open DeployConsumer (Image Args stageAdapter adapterRegs toVerifier)
open WideStack (Stack get)
open GuardSave (Bank)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DeployVerify (Work)
open DecoderRefinement (writeLE little)
set_option maxRecDepth 32000
set_option maxHeartbeats 1600000

variable {disk m t : Stack} {sp s z c : Nat} {v : UInt64} {r : Bank} {k sig : Bytes} {msg : Hash}

def Ready (disk m : Stack) (s : Nat) (v : UInt64) (z c : Nat) :=
  State disk m s v z c ∧ get m (s+0x117e88b88) 8 = writeLE 8 v.toNat

private theorem readAt {p : Nat}
    (eq : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → t i = m i)
    (lo : 0x100000000 ≤ p) (hi : p+8 ≤ 0x118d08000) :
    get t (s+p) 8 = get m (s+p) 8 := by
  apply List.map_congr_left
  intro i mem
  have := List.mem_range.mp mem
  exact eq _ (by omega) (by omega)

private theorem sameTail {pc a : Nat} (left : via m s pc = some a)
    (right : via t s pc = some a) (eq : get t a 8 = get m a 8) :
    tail t s pc = tail m s pc := by
  rw [tail,tail,left,right]
  exact congrArg some (congrArg little eq)

theorem moved (ok : check fileSize disk = true) (page : s%16384 = 0)
    (fits : s+endVM ≤ 2^64) (h : Ready disk m s v z c)
    (eq : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → t i = m i) :
    Ready disk t s v z c := by
  obtain ⟨a,b⟩ := h
  have text := a.text.afterReturn eq
  have code := fetched ok text page fits
  obtain ⟨left,right⟩ := routes code page
  have store := (readAt (p:=0x117e88b88) eq (by decide) (by decide)).trans b
  obtain ⟨first,second⟩ := cold code page store
  exact ⟨⟨text,left,right,
    (sameTail a.zSlot left (readAt eq (by decide) (by decide))).trans a.zTarget,
    (sameTail a.cSlot right (readAt eq (by decide) (by decide))).trans a.cTarget,
    first,second⟩,store⟩

theorem staged (ok : check fileSize disk = true) (page : s%16384 = 0)
    (fits : s+endVM ≤ 2^64) (h : Ready disk t s v z c)
    (key : k.length = 32) (signature : sig.length = 64) (msg : Hash) :
    ∃ p, let u := stageAdapter t p k sig msg.toList
      Image disk u (p+4096) s ∧ Args k sig msg.toList u (p+4096) s (adapterRegs p) ∧
      Ready disk u s v z c := by
  obtain ⟨p,align,room,gap⟩ := DeployConsumer.roomAt s
  have away : s+0x118d08000 ≤ p ∨ p+5792 ≤ s := gap
  have layout : DeployConsumer.Layout (p+4096) s := by
    refine ⟨⟨page,fits,by omega,by omega,by omega,by omega⟩,by omega,?_⟩
    change s+0x118d08000 ≤ _ ∨ _ ≤ s+0x100000000
    omega
  have size : msg.toList.length = 32 := by simp
  have next : Ready disk (stageAdapter t p k sig msg.toList) s v z c := by
    apply moved ok page fits h
    intro i lo hi
    simp (disch := omega) only [stageAdapter,WideStack.outside]
  exact ⟨p,⟨(accepted ok).2.1,layout,next.1.text⟩,
    DeployConsumer.inputsAt _ align room gap key signature size,next⟩

def Arrival (disk m : Stack) (sp s : Nat) (r : Bank) (k sig : Bytes) (msg : Hash)
    (u : Work) (v : UInt64) (z c : Nat) : Prop :=
  ∃ b, toVerifier m sp s r u.first u.second u.slots u.scratch u.regs = some b ∧
    Ready disk b.mem s v z c ∧
    ∃ (al : b.sp % 16 = 0) (deep : 2560 ≤ b.sp) (fit : b.sp < 2^64),
      let a := DeployVerify.caller b al deep fit
      ChallengeInputs.load a b.mem = (sig,k,msg.toList) ∧
      Schedule (ChallengeStack.view a b.mem sig) (sig.take 32) k msg.toList s ∧
      ∀ q ∈ imports, AtSite b.mem s z c q

theorem arrival (ok : check fileSize disk = true) (h : Image disk m sp s)
    (args : Args k sig msg.toList m sp s r) (ready : Ready disk m s v z c)
    {u : Work} (run : DeployHash.FromCall disk m sp s r k sig msg u) :
    Arrival disk m sp s r k sig msg u v z c := by
  obtain ⟨b,_,_,e,_⟩ := run
  obtain ⟨q,valid,all⟩ := DeployConsumer.delivered h args (DeployConsumer.passed h args e)
  obtain ⟨b',e',pre,inputs,img⟩ := all u.first u.second u.slots u.scratch u.regs
  have eq := Option.some.inj (e'.symm.trans e)
  subst b'
  have preserve := moved ok h.layout.page h.layout.fits ready (frame h args e)
  obtain ⟨al,deep,fit,borrow,_⟩ := DeployVerify.borrowed img inputs pre valid
    (DeployVerify.pointers h args e)
  have obs := schedule (ChallengeStack.view (DeployVerify.caller b al deep fit) b.mem sig)
    (sig.take 32) k msg.toList (by simp [args.sigWidth]) args.keyWidth (by simp) s
  exact ⟨b,e,preserve,al,deep,fit,ChallengeInputs.loaded borrow,obs,
    dispatch ok h.layout.page h.layout.fits preserve.1 obs⟩

#print axioms moved
#print axioms staged
#print axioms arrival
end Fastpq.Security.DeployBind
