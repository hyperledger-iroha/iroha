import FastpqDispatchCapture
import FastpqDispatchPacket
import FastpqDispatchResult
import FastpqDispatchResume
import FastpqDispatchHandoff

/-! Join each lifecycle argument window to the actual closure and return
registers. The byte semantics covers the closure, its state pointer and
the custody slot. Separate stack slots model the saved registers and
scratch addresses. Reads between windows retain the private spills.
TODO: derive those frame conditions, the origin tag and exception
delivery from the linked lifecycle and unwind implementation. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchLifecycle
open DispatchNative (Data put)
open DispatchCopy (word)
open DispatchPacket (Fields Fits Has)
open DispatchCapture
open DispatchHandoff (Words Ready)
set_option maxHeartbeats 650000

/-- l is the lifecycle frame base. t is the base of its catch thunk.
The incoming catch payload starts at u. SP of the meter is l+608. -/
structure Layout (r : Words) (l t u : Nat) : Prop where
  separate : DispatchHandoff.Separate r
  aligned : l % 16 = 0 ∧ t % 16 = 0 ∧ u % 8 = 0
  room : l+608+10848 ≤ 2^64
  low : 320 ≤ t
  frames : l = DispatchUnwind.l t
  incoming : u = DispatchUnwind.u t
  widths : r 0 < 2^64 ∧ r 1 < 2^64 ∧ r 2 < 2^64 ∧ r 4+16 < 2^64
  positive : r 0 ≠ 0 ∧ r 1 ≠ 0 ∧ r 2 ≠ 0 ∧ r 4 ≠ 0

def fields (x : Data) : Fields :=
  ⟨x.slot 6584,x.slot 6592,x.slot 6600,x.slot 6608,x.slot 6616,x.slot 824⟩

variable {r : Words} {l t u : Nat} {x : Data}

theorem fits (layout : Layout r l t u) (p : Packed (l+608) r x) : Fits (fields x) := by
  have room := layout.room
  obtain ⟨a,_,s,i⟩ := layout.widths
  unfold Fits fields
  simp only [p.custody,p.executor,p.authority,p.instruction,p.ordinal]
  omega

theorem ready (p : Packed (l+608) r x) {h g : Words}
    (read : Has h (g 0) (fields x))
    (stored : h (fields x).custody = (fields x).niche % 2^64)
    (absent : r 7 = 0) (state : g 1 = r 1) : Ready r h g := by
  obtain ⟨c,e,a,i,_⟩ := read
  have zero : (fields x).niche = 0 := p.niche.trans absent
  exact ⟨by rw [c,stored,zero],state,e.trans p.executor,a.trans p.authority,i.trans p.instruction⟩

def Memory (m : DispatchCopy.Bytes) (l t u : Nat) (x : Data) (wrapped : Bool) :=
  if wrapped then DispatchPacket.wrapped m (l+608) l t u (x.reg 0) (fields x)
  else DispatchPacket.direct m (l+608) l (fields x)

/-- On the direct branch x0 and x1 address the little-endian copy
proved in direct_ok. The import may clobber the scratch registers. -/
def Plain (l : Nat) (y : Data) (scratch : Words) (g : Data) : Prop :=
  ∃ args, exec l scratch (lifeDirect.take 6) y = some args ∧
    args.reg 0 = l+104 ∧ args.reg 1 = l+608+6584 ∧ args.reg 2 = 40 ∧
    exec l scratch ((lifeDirect.drop 7).take 3) ⟨scratch,args.slot⟩ = some g ∧
    g.reg 0 = l+104 ∧ g.reg 8 = l+608+6464

theorem plainReady (layout : Layout r l t u) (absent : r 7 = 0)
    (p : Packed (l+608) r x)
    (y : Data) (fp : y.reg 29 = l+592) (result : y.slot 64 = x.reg 8)
    (state : y.slot 72 = x.reg 0) (closure : y.slot 88 = x.reg 2)
    (m : DispatchCopy.Bytes) (scratch : Words) :
    ∃ g, Plain l y scratch g ∧ Ready r (word (Memory m l t u x false)) g.reg := by
  obtain ⟨args,init,dst,src,len,pointer,buf,st⟩ := plain l scratch y fp
  obtain ⟨g,call,addr,tx,res⟩ := plainCall l scratch ⟨scratch,args.slot⟩
  have at0 : g.reg 0 = l+104 := addr.trans pointer
  have arg := DispatchPacket.direct_ok m (l+608) l (fields x) (fits layout p) rfl p.custody
  refine ⟨g,⟨args,init,dst,src.trans (closure.trans p.address),len,call,at0,
    res.trans (buf.trans (result.trans p.result))⟩,?_⟩
  apply ready p _ arg.2 absent (tx.trans (st.trans (state.trans p.state)))
  rw [at0]
  exact arg.1

/-- Save the lifecycle frame pointer and the return address immediately
after the BL to catch_unwind. -/
def catchInput (l : Nat) (x : Data) (noise : Nat → Words) :=
  DispatchTransit.seed x (noise catchPC) (l+592) (lifeCatchPC+72)

theorem thunkFrame (t : Nat) (m d : Data)
    (rd : enter (t+80) (thunk.take 10) m = some (t,d)) :
    d.slot 64 = m.reg 29 ∧ d.slot 72 = m.reg 30 := by
  let y := put (DispatchNative.save m 64) 29 (t+64)
  let x := (exec t m.slot ((thunk.take 10).drop 3) y).getD y
  have ok : 80 ≤ t+80 := by omega
  have h : enter (t+80) (thunk.take 10) m = some (t,x) := by
    change enter (t+80) (0xd10143ff :: 0xa9047bfd :: 0x910103fd ::
      ((thunk.take 10).drop 3)) m = _
    unfold enter
    simp only [guard,ok,↓reduceIte,pure_bind,Nat.add_sub_cancel]
    rfl
  have eq := (Prod.mk.inj (Option.some.inj (rd.symm.trans h))).2
  subst d
  exact ⟨rfl,rfl⟩

/-- The wrapped path adds the reborrowed state as the sixth word. The
catch path makes five copies of that object. The thunk copies the
first five words and independently loads the state from u+40. -/
def Wrapped (l t u : Nat) (y : Data) (inputState : Nat) (scratch h : Words)
    (noise : Nat → Words) (g : Data) (tail : DispatchResume.Tail) : Prop :=
  DispatchOutcome.Verified t y ∧
  ∃ a b c d,
    exec l scratch (lifeCatch.take 6) y = some a ∧
    a.reg 0 = l+336 ∧ a.reg 1 = l+608+6584 ∧ a.reg 2 = 40 ∧
    exec l scratch ((lifeCatch.drop 7).take 7) ⟨(put ⟨scratch,a.slot⟩ 29 (l+592)).reg,a.slot⟩ = some b ∧
    b.reg 0 = l+288 ∧ b.reg 1 = l+336 ∧ b.reg 2 = 48 ∧ b.slot 376 = inputState ∧
    exec l scratch ((lifeCatch.drop 15).take 2) ⟨scratch,b.slot⟩ = some c ∧
    c.reg 0 = l+288 ∧ c.reg 8 = l+168 ∧
    ∃ path : DispatchTransit.Path t (catchInput l c noise) noise,
    (∀ v, DispatchUnwind.applyMoves (path.z.moves ++ path.w.moves)
        (DispatchUnwind.applyMoves path.x.moves v) = DispatchUnwind.forward t v) ∧
    enter (t+80) (thunk.take 10) path.entry = some (t,d) ∧
    d.slot 64 = path.entry.reg 29 ∧ d.slot 72 = path.entry.reg 30 ∧
    tail = DispatchResume.caught path d.slot y ∧
    DispatchResult.Verified path ∧ DispatchPanic.Verified path ∧
    d.reg 0 = t+24 ∧ d.reg 1 = u ∧ d.reg 2 = 40 ∧
    exec t h ((thunk.drop 11).take 4) ⟨scratch,d.slot⟩ = some g ∧
    g.reg 0 = t+24 ∧ g.reg 8 = DispatchUnwind.out t

theorem wrappedReady (layout : Layout r l t u) (absent : r 7 = 0)
    (p : Packed (l+608) r x)
    (y : Data) (fp : y.reg 29 = l+592) (resultSlot : y.slot 64 = x.reg 8)
    (parentFrame : y.slot 592 = l+608+10832) (lr : y.slot 600 = setupPC+92)
    (state : y.slot 72 = x.reg 0)
    (closure : y.slot 88 = x.reg 2) (m : DispatchCopy.Bytes) (scratch : Words)
    (noise : Nat → Words) :
    let h := word (Memory m l t u x true)
    ∃ g tail, Wrapped l t u y (x.reg 0) scratch h noise g tail ∧
      DispatchResume.Returns l (g.reg 8) tail ∧ Ready r h g.reg := by
  let h := word (Memory m l t u x true)
  have width : x.reg 0 < 2^64 := p.state.symm ▸ layout.widths.2.1
  obtain ⟨read,stored,loaded⟩ := DispatchPacket.wrapped_ok m (l+608) l t u (x.reg 0)
    (fields x) (fits layout p) rfl p.custody layout.frames layout.incoming width
  obtain ⟨a,ra,da,sa,na,pa,st⟩ := wrapped l scratch y fp
  obtain ⟨b,rb,db,sb,nb,tx,pb⟩ :=
    packageState l scratch (put ⟨scratch,a.slot⟩ 29 (l+592)) rfl
  obtain ⟨c,rc,dc,out⟩ := wrapCall l scratch ⟨scratch,b.slot⟩
  have src : (catchInput l c noise).reg 0 = DispatchUnwind.l t+288 :=
    (dc.trans pb).trans (congrArg (· + 288) layout.frames)
  have dst : (catchInput l c noise).reg 8 = DispatchUnwind.l t+168 :=
    out.trans (congrArg (· + 168) layout.frames)
  obtain ⟨path⟩ := DispatchTransit.path t (catchInput l c noise) noise src
  obtain ⟨arg,output,_,_⟩ := DispatchTransit.entry path
  have actual := arg.trans layout.incoming.symm
  obtain ⟨d,rd,dd,sd,nd,ptr,buf,res⟩ := unwindEntry t path.entry
  obtain ⟨parent,link⟩ := thunkFrame t path.entry d rd
  obtain ⟨g,call,addr,input,result⟩ := unwindCall t h ⟨scratch,d.slot⟩
  have at0 := addr.trans ptr
  have back : g.reg 1 = r 1 := by
    have loc : d.slot 8 = u := buf.trans actual
    change g.reg 1 = h (d.slot 8 + 40) at input
    rw [input,loc]
    exact loaded.trans p.state
  have outcome := DispatchOutcome.verified t y (by rw [← layout.frames]; exact fp)
    (by rw [← layout.frames]; exact resultSlot.trans p.result)
  have normal := DispatchResult.verified path dst
  have buffer := result.trans (res.trans output)
  have done := DispatchResume.wrapped path d.slot parent link y
    (by rw [← layout.frames]; exact parentFrame) lr normal outcome
  refine ⟨g,DispatchResume.caught path d.slot y,⟨outcome,a,b,c,d,ra,da,sa.trans (closure.trans p.address),na,rb,db,sb.trans pa,nb,
    tx.trans (st.trans state),rc,dc.trans pb,out,path,DispatchTransit.copied path,
    rd,parent,link,rfl,normal,DispatchPanic.verified path dst,
    dd,sd.trans actual,nd,call,at0,buffer⟩,?_,?_⟩
  · rw [buffer]; rw [← layout.frames] at done; exact done
  apply ready p _ stored absent back
  rw [at0]
  exact read

/-- The BL at setup slot 22 overwrites LR. The parent frame record
is 16 bytes below the top of the 10,848-byte meter frame. -/
def entry (l : Nat) (x : Data) : Data :=
  put (put x 29 (l+608+10832)) 30 (setupPC+92)

/-- The caller receives the same fields on either edge for any tag byte.
The wrapped branch uses the compiled catch sequence above. -/
def Delivered (r : Words) (l t u : Nat) (x : Data) (m : DispatchCopy.Bytes)
    (scratch : Words) (noise : Nat → Words) (tag : Nat) (g : Data)
    (tail : DispatchResume.Tail) : Prop :=
  let wrap := decide (tag % 256 ≠ 255)
  let h := word (Memory m l t u x wrap)
  ∃ y, enter (l+608) lifeEntry (entry l x) = some (l,y) ∧
    y.slot 576 = x.reg 28 ∧ y.slot 584 = x.reg 27 ∧
    y.slot 592 = l+608+10832 ∧ y.slot 600 = setupPC+92 ∧
    decision tag = some (if wrap then lifeEntryPC+44*4 else lifeDirectPC) ∧
    (if wrap then Wrapped l t u y (x.reg 0) scratch h noise g tail
     else Plain l y scratch g ∧ tail = DispatchResume.plain l y) ∧
    DispatchResume.Returns l (g.reg 8) tail ∧ Ready r h g.reg

theorem delivered (layout : Layout r l t u) (absent : r 7 = 0)
    (p : Packed (l+608) r x)
    (m : DispatchCopy.Bytes) (scratch : Words) (noise : Nat → Words) (tag : Nat) :
    ∃ g tail, Delivered r l t u x m scratch noise tag g tail := by
  obtain ⟨y,entering,fp,res,state,_,closure,parent,lr⟩ := lifecycle l (entry l x)
  obtain ⟨r28,r27,_⟩ := DispatchOutcome.saved entering
  by_cases prev : tag % 256 = 255
  · obtain ⟨g,steps,args⟩ := plainReady layout absent p y fp res state closure m scratch
    refine ⟨g,DispatchResume.plain l y,?_⟩
    have dec : decide (tag % 256 ≠ 255) = false := by simp [prev]
    dsimp only [Delivered]
    rw [dec]
    obtain ⟨_,_,_,_,_,_,_,buf⟩ := id steps
    exact ⟨y,entering,r28,r27,parent,lr,by simp [route,prev],⟨steps,rfl⟩,
      by rw [buf]; exact DispatchResume.direct l y parent lr,args⟩
  · obtain ⟨g,tail,steps,done,args⟩ :=
      wrappedReady layout absent p y fp res parent lr state closure m scratch noise
    refine ⟨g,tail,?_⟩
    have dec : decide (tag % 256 ≠ 255) = true := by simp [prev]
    dsimp only [Delivered]
    rw [dec]
    exact ⟨y,entering,r28,r27,parent,lr,by simp [route,prev],steps,done,args⟩

#print axioms fits
#print axioms ready
#print axioms plainReady
#print axioms thunkFrame
#print axioms wrappedReady
#print axioms delivered

end Fastpq.Security.DispatchLifecycle
