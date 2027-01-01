import FastpqPayloadBridge
import FastpqPayloadLaunch
import FastpqPayloadCompression

/-! One execution quantified over all replies satisfying the three
explicit contracts. At each open call the response relation has a
witness. Existence of a witness does not show that the linked callee
returns it. In particular the writes are arbitrary here. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open PaymentDigest (payment)
open DeployFlow.Normal
set_option maxHeartbeats 1380000
set_option maxRecDepth 24000

structure Checked (disk : Stack) : Prop where
  key : Key.check disk = true
  init : Init.check disk = true
  move : PayloadNative.Copy.check disk = true
  frame : Frame.check disk = true
  middle : Middle.check disk = true
  store : Store.check disk = true

variable {disk : Stack} {s cache f : Nat} {a b c : CPU} {kp sigp tx : UInt64}
  {k sig : Bytes} {ws : List Bytes}

theorem Checked.base (ok : Checked disk) : HashReturn.check disk = true := Key.base ok.key

/-- The continuation can inspect both the actual return state and
the precise bytes that reached the signing hash. -/
def Last (s f : Nat) (kp sigp tx : UInt64) (ws : List Bytes) (b : CPU)
    (post : List Bytes → CPU → Prop) : Prop :=
  Arguments s b ws ∧
  (ws.flatten.length < 2^64 →
    (DeployFlow.Digest.load b.mem ((b.reg 0).toNat+64)).toNat = ws.flatten.length) ∧
  (∃ c, Compressed s kp sigp tx b c (HashWriter.feed payment ws).chain) ∧
  ∀ c, Compressed s kp sigp tx b c (HashWriter.feed payment ws).chain →
    ∃ d, Store.run s c = some d ∧ Store.Returned c d ∧ d.sp = f ∧
      get d.mem (f+208) 32 = (HashWriter.oneShot payment ws.flatten).toList ∧ post ws d

def Copied (s f : Nat) (kp sigp tx : UInt64) (ws : List Bytes) (c : CPU)
    (post : List Bytes → CPU → Prop) : Prop :=
  ∃ call, Middle.start s c = some call ∧ Middle.Issued s c call ∧
    (∃ ret, Middle.Reply call ret ∧ Lower kp sigp tx c.sp call ret) ∧
    ∀ ret, Middle.Reply call ret → Lower kp sigp tx c.sp call ret →
      ∃ d, Middle.resume s ret = some d ∧ Middle.Called s c d ∧ Last s f kp sigp tx ws d post

def Run (disk : Stack) (s cache f : Nat) (a : CPU) (kp sigp tx : UInt64) (k sig : Bytes)
    (post : List Bytes → CPU → Prop) : Prop :=
  ∃ b c, Key.run s a = some b ∧ Key.Called s a b ∧ Init.run s b = some c ∧
    Init.Called s f b c ∧ Encoder disk s cache f c kp sigp tx k sig ∧
    (∀ r, Back s f kp sigp tx c r → r.mem (c.reg 8).toNat ≠ 255 →
      ∃ d, PayloadNative.Copy.run s r = some d ∧ d.pc = s+0x105169ba0 ∧ d.mem = r.mem) ∧
    ∀ ws, (∃ r, Encoded s f kp sigp tx c r ws) ∧
      ∀ r, Encoded s f kp sigp tx c r ws →
        ∃ u v, PayloadNative.Copy.run s r = some u ∧ PayloadNative.Copy.Called s r u ∧
          Frame.run s u = some v ∧ Frame.Entered s (f-512) u v ∧
          Writer.Represents v.mem v.sp (HashWriter.feed payment ws) ∧ Copied s f kp sigp tx ws v post

theorem project (ok : Checked disk) (x : Start disk s cache f a kp sigp tx k sig)
    {post : List Bytes → CPU → Prop}
    (complete : ∀ (ws : List Bytes) d, HashReturn.Input disk s cache d kp sigp tx k sig
      (HashWriter.oneShot payment ws.flatten) → post ws d) :
    Run disk s cache f a kp sigp tx k sig post := by
  obtain ⟨b,c,r,p,q,z,e⟩ := launch ok.key ok.init x
  refine ⟨b,c,r,p,q,z,e,fun _ => e.refusal ok.move x,fun ws =>
    ⟨encoded_exists x e ws,?_⟩⟩
  intro u reply
  obtain ⟨d,run,called,v⟩ := e.next ok.move x reply
  obtain ⟨t,go,ent,w,pc,rep⟩ := v.enter ok.frame x
  obtain ⟨call,first,out,existsRet,next⟩ := w.invoke ok.middle x pc rep
  refine ⟨d,t,run,called,go,ent,rep,call,first,out,existsRet,?_⟩
  intro ret copy safe
  obtain ⟨j,resume,inv,wj,args⟩ := next ret copy safe
  refine ⟨j,resume,inv,args,args.length,compression_exists x wj args,?_⟩
  intro m response
  obtain ⟨n,done,returned,sp,input⟩ := wj.store ok.store x args response
  exact ⟨n,done,returned,sp,by rw [← sp];exact input.raw,complete ws n input⟩

#print axioms Checked.base
#print axioms project
end Fastpq.Security.PayloadNative
