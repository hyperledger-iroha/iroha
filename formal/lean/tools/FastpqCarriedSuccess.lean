import FastpqCarriedRun
import FastpqCarriedReplies
import FastpqCarriedParser

/-! The three open responses can be chosen consistently for one
execution, keeping the original borrowed witness through the parser.
Also realize all rejection tags and unequal comparison values. -/
namespace Fastpq.Security.CarriedNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open AuthorityNative (Initial Storage Mapping)
open AuthorityNative
set_option maxHeartbeats 1060000
set_option maxRecDepth 21000

def Through (s f : Nat) (sigp tx wp : UInt64) (k : Bytes) (a d y u v : CPU) :=
  (∃ b c, AuthorityNative.Entry.run s a = some b ∧ AuthorityNative.Entry.Called s (f+560) a b ∧
    Prefix.Fee s f sigp tx b c ∧ Stable tx wp b.mem c.mem ∧
    AuthorityNative.Entry.resume s c = some d ∧ AuthorityNative.Entry.Bound s c d) ∧
  Prefix.Called s f sigp tx a d ∧ Layout f d.mem tx wp k ∧
  Invoke s f sigp tx wp d y ∧ Arguments s f tx wp k y ∧
  Answer s f sigp tx wp y u ∧ Decision.Path s u v

def Success (disk : Stack) (s cache f : Nat) (a : CPU) (sigp tx wp : UInt64) (k sig : Bytes)
    (post : CPU → UInt64 → Prop) : Prop :=
  ∃ d y u v e g q t m w z, Through s f sigp tx wp k a d y u v ∧
    Correct f k u ∧ v.pc = s+0x109e24194 ∧ Finish.run s v = some e ∧
    Bound s f sigp tx wp k d e ∧ Bridge.Path s f e g ∧ Bridge.Called s f e g wp tx ∧
    AuthorityNative.Parser s f sigp tx g q ∧ AuthorityNative.Parsed s f sigp tx a q k ∧
    Gate.Valid q ∧ Storage f q ∧ Gate.run s q = some t ∧ Gate.Called s q t ∧ Mapping cache q m ∧
    AuthorityNative.Compare.run s cache m t = some w ∧ AuthorityNative.Compare.Returned s cache m q t w ∧
    (w.reg 0).toUInt32 = 0 ∧ Decode.resume s w = some z ∧ Decode.Returned w z ∧
    PayloadNative.Start disk s cache f z (Gate.pointer q) sigp tx k sig ∧ post z (Gate.pointer q)

def Refusal (s f : Nat) (a : CPU) (sigp tx wp : UInt64) (k : Bytes) :=
  ∀ (tag : UInt8) (id : Bytes), id.length = 50 → (tag.toNat%2 ≠ 0 ∨ id ≠ PaymentDigest.identity k) →
    ∃ d y u v, Through s f sigp tx wp k a d y u v ∧ u.mem (f+360) = tag ∧
      get u.mem (f+361) 50 = id ∧ v.pc = s+0x109e2402c

theorem possible {disk : Stack} {s cache f : Nat} {a : CPU} {sigp tx wp : UInt64} {sig k : Bytes}
    {post : CPU → UInt64 → Prop} (x : Initial disk s cache f a sigp tx sig)
    (l : Layout f a.mem tx wp k) (size : k.length = 32)
    (exec : Run disk s cache f a sigp tx wp k sig post) :
    Refusal s f a sigp tx wp k ∧ (AuthorityNative.Compare.Away cache wp.toNat →
      Success disk s cache f a sigp tx wp k sig post) := by
  obtain ⟨b,start,first,next⟩ := exec
  obtain ⟨c,fee,stable⟩ := Replies.fee x l first
  obtain ⟨d,back,bound,arg,layout,y,path,args,reply⟩ := next c fee stable
  have through {u v : CPU} (ans : Answer s f sigp tx wp y u) (branch : Decision.Path s u v) :
      Through s f sigp tx wp k a d y u v :=
    ⟨⟨b,c,start,first,fee,stable,back,bound⟩,arg,layout,path,args,ans,branch⟩
  constructor
  · intro tag id width bad
    obtain ⟨u,ans,value,data⟩ := Replies.possible x args tag id width
    obtain ⟨v,branch,_,fail,_⟩ := reply u ans
    refine ⟨d,y,u,v,through ans branch,value,data,fail.mpr ?_⟩
    rw [Correct,value,data]
    exact fun hit => bad.elim (fun n => n hit.1) (fun n => n hit.2)
  intro away
  have width : (PaymentDigest.identity k).length = 50 := by simp [PaymentDigest.identity]
  obtain ⟨u,ans,tag,data⟩ := Replies.possible x args 0 _ width
  obtain ⟨v,branch,hit,_,finish⟩ := reply u ans
  have correct : Correct f k u := ⟨by rw [tag];decide,data⟩
  obtain ⟨e,out,w,g,bridge,call,after⟩ := finish correct
  obtain ⟨q,answer,valid,fit,outside,left,right,bytes⟩ := Parser.possible x l size away call
  obtain ⟨parsed,t,gate,bad|good⟩ := after q answer
  · exact (bad.1 valid).elim
  obtain ⟨_,compare,existsMap,all⟩ := good
  have storage : Storage f q := ⟨fit,outside⟩
  obtain ⟨m,map⟩ := existsMap storage left right
  obtain ⟨r,z,check,result,ret,yes|no⟩ := all m storage map
  · exact ⟨d,y,u,v,e,g,q,t,m,r,z,through ans branch,correct,hit.mpr correct,out,w,bridge,call,
      answer,parsed,valid,storage,gate,compare,map,check,result,yes.2.1,ret,yes.2.2⟩
  · exact (no.1 bytes).elim

#print axioms possible
end Fastpq.Security.CarriedNative
