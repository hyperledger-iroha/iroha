import FastpqPendingCall

/-! Between the two remaining writer contracts, execute the bounded
platform copy for the actual pending length. The fetched finalizer
resumes on that very result. -/
namespace Fastpq.Security.PendingCopy
open WideStack (Stack)
open GuardSave (CPU)
open IteratorMapping (Process)
open DeployService (Locations)
open PaymentDigest (payment)
open PayloadNative (Start Checked Workspace)
set_option maxHeartbeats 1200000
set_option maxRecDepth 21000
noncomputable section

abbrev Buffer := NoritoProof.Bytes

def Returned (s cache f : Nat) (kp sigp tx : UInt64) (ws : List Buffer)
    (c call : CPU) (post : List Buffer → CPU → Prop) (m : Process) (allow : Wide.Access) :=
  ∃ ret, Route.via call.mem s call.pc = some (ImportLoader.entry cache .copy) ∧
    Call.run m cache call allow = some ret ∧
    PayloadNative.Middle.Reply call ret ∧ PayloadNative.Lower kp sigp tx c.sp call ret ∧
    ∃ d, PayloadNative.Middle.resume s ret = some d ∧ PayloadNative.Middle.Called s c d ∧
      PayloadNative.Last s f kp sigp tx ws d post

def Copied (s cache f : Nat) (kp sigp tx : UInt64) (ws : List Buffer)
    (c : CPU) (post : List Buffer → CPU → Prop) :=
  ∃ call, PayloadNative.Middle.start s c = some call ∧ PayloadNative.Middle.Issued s c call ∧
    (call.reg 2).toNat ≤ 128 ∧
    (∀ m allow, Link.Mapped m cache → Call.Permitted allow call →
      Returned s cache f kp sigp tx ws c call post m allow) ∧
    ∀ prior, Returned s cache f kp sigp tx ws c call post
      (Link.install prior cache) (Call.ranges call)

open PayloadNative in
def Run (disk : Stack) (s cache f : Nat) (a : CPU) (kp sigp tx : UInt64) (k sig : Buffer)
    (post : List Buffer → CPU → Prop) : Prop :=
  ∃ b c, Key.run s a = some b ∧ Key.Called s a b ∧ Init.run s b = some c ∧
    Init.Called s f b c ∧ Encoder disk s cache f c kp sigp tx k sig ∧
    (∀ r, Back s f kp sigp tx c r → r.mem (c.reg 8).toNat ≠ 255 →
      ∃ d, PayloadNative.Copy.run s r = some d ∧ d.pc = s+0x105169ba0 ∧ d.mem = r.mem) ∧
    ∀ ws, (∃ r, Encoded s f kp sigp tx c r ws) ∧
      ∀ r, Encoded s f kp sigp tx c r ws →
        ∃ u v, PayloadNative.Copy.run s r = some u ∧ PayloadNative.Copy.Called s r u ∧
          Frame.run s u = some v ∧ Frame.Entered s (f-512) u v ∧
          Writer.Represents v.mem v.sp (HashWriter.feed payment ws) ∧
          PendingCopy.Copied s cache f kp sigp tx ws v post

variable {disk : Stack} {s cache f : Nat} {a b c : CPU} {kp sigp tx : UInt64}
  {k sig : Buffer} {ws : List Buffer} {post : List Buffer → CPU → Prop}

theorem copied (ok : Checked disk) (loc : Locations s cache)
    (x : Start disk s cache f a kp sigp tx k sig)
    (work : Workspace disk s cache f c kp sigp tx k sig)
    (rep : PayloadNative.Writer.Represents c.mem c.sp (HashWriter.feed payment ws))
    (prior : PayloadNative.Copied s f kp sigp tx ws c post) :
    Copied s cache f kp sigp tx ws c post := by
  obtain ⟨call,start,issue,_,next⟩ := prior
  have cap : PayloadNative.Middle.used c ≤ 128 := by
    rw [PayloadNative.Middle.used,rep.used]
    exact PayloadNative.bound ws
  have use (m : Process) (allow : Wide.Access) (map : Link.Mapped m cache)
      (grant : Call.Permitted allow call) : Returned s cache f kp sigp tx ws c call post m allow := by
    obtain ⟨ret,via,go,reply,low⟩ := Call.execute ok x work issue loc cap map grant
    exact ⟨ret,via,go,reply,low,next ret reply low⟩
  exact ⟨call,start,issue,by rw [issue.x2];exact cap,use,
    fun m => use _ _ (Link.mapped m loc) (Call.permitted call)⟩

theorem run (ok : Checked disk) (loc : Locations s cache)
    (x : Start disk s cache f a kp sigp tx k sig)
    (old : PayloadNative.Run disk s cache f a kp sigp tx k sig post) :
    Run disk s cache f a kp sigp tx k sig post := by
  obtain ⟨b,c,key,call,init,args,encoder,refusal,all⟩ := old
  refine ⟨b,c,key,call,init,args,encoder,refusal,fun chunks => ⟨(all chunks).1,?_⟩⟩
  intro r reply
  obtain ⟨u,v,move,issued,frame,entry,rep,next⟩ := (all chunks).2 r reply
  obtain ⟨u',move',_,finalizer⟩ := encoder.next ok.move x reply
  cases Option.some.inj (move.symm.trans move')
  obtain ⟨v',frame',_,work,_,_⟩ := finalizer.enter ok.frame x
  cases Option.some.inj (frame.symm.trans frame')
  exact ⟨u,v,move,issued,frame,entry,rep,copied ok loc x work rep next⟩

#print axioms copied
#print axioms run
end
end Fastpq.Security.PendingCopy
