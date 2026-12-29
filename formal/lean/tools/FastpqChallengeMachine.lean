import FastpqChallengeProgram
import FastpqContextLink

/-! Native SHA call path for the three 32-byte inputs. Each instruction
stream is fetched from the branch destination in the same mapping that
supplies the scalar check. The stubs have the normal libc contracts. -/
namespace Fastpq.Security.ChallengeMachine
open SignatureInput
open NoritoProof (Bytes)
open WideStack (Stack)
open IteratorMapping (Process)
open ChallengeProgram (beginFrame finishFrame)
set_option maxRecDepth 16384
set_option maxHeartbeats 2000000

def pending (raw : Bytes) : Bytes × Nat :=
  (raw ++ List.replicate (128-raw.length) 0,raw.length)

def push (ws : List Nat) (m : Bytes × Nat) (chunk : Bytes) :=
  ContextUpdate.execute ws m.1 m.2 chunk

theorem advance (raw chunk : Bytes)
    (pos : raw.length = 0 ∨ raw.length = 32 ∨ raw.length = 64) (n : chunk.length = 32) :
    push ContextUpdate.text (pending raw) chunk = some (pending (raw ++ chunk)) := by
  let z := List.replicate (128-raw.length) (0 : UInt8)
  have width : (raw ++ z).length = 128 := by
    simp only [z,List.length_append,List.length_replicate]; omega
  have first : (raw ++ z).take raw.length = raw := by simp
  have last : (raw ++ z).drop (raw.length+32) =
      List.replicate (128-(raw ++ chunk).length) 0 := by
    rw [← List.drop_drop,List.drop_left]
    simp [z,n]
    omega
  unfold push pending
  rw [ContextUpdate.execute_eq _ _ _ width pos n,first,last,List.length_append,n]

def feed (a b c : List Nat) (s : Stack) (seed : List Nat) (r key msg : Bytes) :
    Option (Bytes × Nat) := do
  let x ← push a (beginFrame s seed) r
  let y ← push b x key
  push c y msg

theorem fed (s : Stack) (r key msg : Bytes) (hr : r.length = 32)
    (hk : key.length = 32) (hm : msg.length = 32) :
    feed ContextUpdate.text ContextUpdate.text ContextUpdate.text s ChallengeLink.ivBytes r key msg =
      some (pending (r ++ key ++ msg)) := by
  have start : beginFrame s ChallengeLink.ivBytes = pending [] := ChallengeProgram.begin_eq s
  have one := advance [] r (.inl rfl) hr
  rw [List.nil_append] at one
  have two := advance r key (.inr (.inl hr)) hk
  have three := advance (r++key) msg (.inr (.inr (by simp [hr,hk]))) hm
  simp only [feed,start,one,bind,Option.bind_some,two,three]

def finalize (code : List Nat) (s : Stack) (seed : List Nat) (m : Bytes × Nat) :
    Option (Sha.State × Bytes) := do
  let ctx := finishFrame s seed m.1 m.2
  let out ← ContextPad.execute code ctx.buf ctx.used ctx.trailer
  let block ← ChallengeProgram.select out
  let iv ← ChallengeProgram.state ctx.chaining
  return (iv,block)

theorem padded (s : Stack) (raw : Bytes) (len : raw.length = 96) :
    finalize ContextPad.text s ChallengeLink.ivBytes (pending raw) = some (Sha.iv,Sha.pad raw) := by
  have size : (pending raw).1.length = 128 := by simp [pending,len]
  have read : (pending raw).1.take 96 = raw := by
    change (raw ++ _).take 96 = raw
    rw [← len]; simp
  have used : (pending raw).2 = 96 := len
  simp only [finalize,used,ChallengeProgram.finish_eq s _ size,ContextPad.exact_pad _ (DecoderRefinement.writeLE 16 768).reverse size (by rfl),
    read,bind,Option.bind_some,ChallengeProgram.selected raw len,ChallengeProgram.initial_state]
  rfl

def invoke (m : Process) (slide : Nat) (s : Stack) (r key msg : Bytes) :
    Option (Bytes × Sha.State) := do
  let code ← ContextLink.words m (slide+ChallengeLink.entry) 66
  let dst ← ChallengeProgram.decode slide code
  let seed ← ChallengeLink.readIV m dst.seed
  let a ← ContextLink.words m dst.first 93
  let b ← ContextLink.words m dst.second 93
  let c ← ContextLink.words m dst.third 93
  let q ← feed a b c s seed r key msg
  let pad ← ContextLink.words m dst.pad 139
  let (iv,block) ← finalize pad s seed q
  let core ← ContextLink.words m dst.compress 117
  let constants ← ContextLink.readTable m (CompressMachine.address slide core)
  (CompressMachine.execute core iv block (constants.map Nat.toUInt64)).map (Prod.mk block)

def execute (m : Process) (slide : Nat) (s : Stack) (r key msg : Bytes) : Option Sha.State :=
  (invoke m slide s r key msg).map Prod.snd

variable {m : Process} {slide : Nat}

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

theorem called (h : ContextLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (s : Stack) (r key msg : Bytes) (hr : r.length = 32)
    (hk : key.length = 32) (hm : msg.length = 32) :
    invoke m slide s r key msg =
      (CompressMachine.execute CompressCode.text Sha.iv (Sha.pad (r ++ key ++ msg)) Sha.constants).map
        (Prod.mk (Sha.pad (r ++ key ++ msg))) := by
  have same := ContextLink.challenge h
  have caller : ContextLink.words m (slide+ChallengeLink.entry) 66 = some ChallengeLink.text :=
    ChallengeLink.code same v
  have calls := ContextLink.loaded h v
  have len : (r ++ key ++ msg).length = 96 := by simp [hr,hk,hm]
  unfold invoke
  refine chain caller ?_
  refine chain (ChallengeProgram.decoded v) ?_
  refine chain (ChallengeLink.data same) ?_
  refine chain calls.update ?_
  refine chain calls.update ?_
  refine chain calls.update ?_
  refine chain (fed s r key msg hr hk hm) ?_
  refine chain calls.pad ?_
  refine chain (padded s _ len) ?_
  refine chain calls.compressor ?_
  have constants := calls.table
  rw [← CompressMachine.pointer v] at constants
  refine chain constants ?_
  exact congrArg (fun ks => (CompressMachine.execute CompressCode.text Sha.iv
    (Sha.pad (r ++ key ++ msg)) ks).map (Prod.mk (Sha.pad (r ++ key ++ msg)))) CompressCode.values

private theorem extract {α : Type} {x : Option α} {f : α → Bytes} {y : Bytes}
    (result : x.map f = some y) : ∃ t, x = some t ∧ f t = y := by
  cases x with
  | none => contradiction
  | some t => exact ⟨t,rfl,Option.some.inj result⟩

theorem receipt (h : ContextLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (s : Stack) (r key msg : Bytes) (hr : r.length = 32)
    (hk : key.length = 32) (hm : msg.length = 32) :
    ∃ t, invoke m slide s r key msg = some (Sha.pad (r ++ key ++ msg),t) ∧
      WideStack.lanes t = Sha.digest (r ++ key ++ msg) := by
  have len : (r ++ key ++ msg).length = 96 := by simp [hr,hk,hm]
  obtain ⟨t,ok,eq⟩ := extract (CompressMachine.digest _ (Sha.padded _ len).1)
  exact ⟨t,(called h v s r key msg hr hk hm).trans
    (congrArg (Option.map (Prod.mk (Sha.pad (r ++ key ++ msg)))) ok),
    eq.trans (ShaGraviola.digest_eq _ len).2⟩

theorem digest (h : ContextLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (s : Stack) (r key msg : Bytes) (hr : r.length = 32)
    (hk : key.length = 32) (hm : msg.length = 32) :
    (execute m slide s r key msg).map WideStack.lanes = some (Sha.digest (r ++ key ++ msg)) := by
  obtain ⟨t,ok,eq⟩ := receipt h v s r key msg hr hk hm
  rw [execute,ok,Option.map_some,Option.map_some,eq]

end Fastpq.Security.ChallengeMachine
