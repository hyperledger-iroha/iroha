import FastpqAuthorityRun
import FastpqAuthorityExamples

/-! Nonemptiness of the projected successful path. This construction
does not identify a live allocation or prove a callee returns. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
set_option maxRecDepth 22000
set_option maxHeartbeats 1080000

theorem success {disk : Stack} {s cache f : Nat} {a : CPU} {sigp tx : UInt64} {sig k : Bytes}
    {post : CPU → UInt64 → Prop} (x : Initial disk s cache f a sigp tx sig)
    (size : k.length = 32) (exec : Run disk s cache f a sigp tx k sig post) :
    Success disk s cache f a sigp tx k sig post := by
  obtain ⟨feeReply,other⟩ := replies x size
  obtain ⟨b,start,first,next⟩ := exec
  obtain ⟨c,fee⟩ := feeReply b first
  obtain ⟨d,go,bound,arg,bind⟩ := next c fee
  obtain ⟨e,wp,w,respond⟩ := other d arg
  obtain ⟨g,path,parse,after⟩ := bind e wp w
  obtain ⟨u,reply,valid,fit,out,left,right,bytes⟩ := respond g parse
  obtain ⟨p,v,gate,bad|good⟩ := after u reply
  · exact (bad.1 valid).elim
  obtain ⟨_,call,existsMap,all⟩ := good
  have storage : Storage f u := ⟨fit,out⟩
  obtain ⟨m,map⟩ := existsMap storage left right
  obtain ⟨r,z,check,result,back,hit|miss⟩ := all m storage map
  · exact ⟨d,e,wp,g,u,v,m,r,z,⟨b,c,start,first,fee,go,bound⟩,arg,w,path,parse,reply,p,valid,
      storage,gate,call,map,check,result,hit.2.1,back,hit.2.2⟩
  · exact (miss.1 bytes).elim

#print axioms success
end Fastpq.Security.AuthorityNative
