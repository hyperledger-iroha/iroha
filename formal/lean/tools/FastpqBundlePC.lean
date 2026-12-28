import FastpqBundleMachine

/-! Register-directed control flow for the arm64 transfer and effect
wrappers. Instruction fetch uses the absolute program counter. Internal
BL writes its UInt64 return address to X30 and RET branches through the
restored register. Only the proof consults procedure indices or a
return stack. The other ABI words and call contracts are those of
Native.Abi and Codegen. -/

namespace Fastpq.Security.BundlePC
open Native Link
open Native.Abi (State Word)
open Codegen (Owner)
set_option maxRecDepth 16384
set_option maxHeartbeats 6000000

def addressWord (p : UInt64) : Word := .produced .resume p.toNat

/-- X30 is either the saved incoming link (argument 30) or an absolute
address. Branches within the image use byte displacements. -/
def run (r : Abi.Relation) (slide exit : UInt64) (err : Bool) :
    Nat → UInt64 → State → Option (UInt64 × State)
  | 0,_,_ => none
  | n+1,pc,s => do
    let word ← BundleLoad.fetchAt BundleLoad.fileByte slide pc
    if word.toNat == 0xd65f03c0 then
      match s.r 30 with
      | .arg 30 => return (exit,s)
      | .produced .resume lr => run r slide exit err n (UInt64.ofNat lr) s
      | _ => none
    else if let some (target,lr) := LoadedImage.bl pc word then
      let (tag,internal) ← Live.atAddress r (target - slide).toNat
      if internal.isSome then
        run r slide exit err n target (Abi.put s 30 (addressWord lr))
      else run r slide exit err n lr (← Codegen.externalCall err s tag)
    else
      let (k,t) ← Codegen.localStep ⟨[],[]⟩ 0 word.toNat s
      run r slide exit err n (pc + UInt64.ofNat (4*k)) t

/-- Change only the symbolic resume labels in the preexisting ABI proof
to absolute link addresses, including copies in stack and output memory. -/
def label (r : Abi.Relation) (slide : UInt64) (n : Nat) : Nat :=
  let o := Live.owners[n / 256]?.getD .frame
  (LoadedImage.pc slide (Link.slot r o) (n % 256)).toNat

section Transport
variable (f : Nat → Nat)

def word : Word → Word
  | .produced .resume x => .produced .resume (f x)
  | x => x

def event (e : Abi.Event) : Abi.Event := (e.1,e.2.map (word f))

def state (s : State) : State :=
  ⟨word f ∘ s.r,word f ∘ s.stack,word f ∘ s.output,s.log.map (event f)⟩

private theorem put (s : State) (i : Nat) (x : Word) :
    Abi.put (state f s) i (word f x) = state f (Abi.put s i x) := by
  simp only [state,Abi.put,Abi.set,Function.comp_def,apply_ite]; rfl

private theorem load (s : State) (b : Word) (d : Nat) :
    Abi.load (state f s) (word f b) d = word f (Abi.load s b d) := by
  cases b with
  | arg i => by_cases h : i = 8 <;> simp [Abi.load,word,h,state]
  | produced t i => cases t <;> rfl
  | _ => rfl

private theorem store (s : State) (b : Word) (d : Nat) (x : Word) :
    Abi.store (state f s) (word f b) d (word f x) =
      (Abi.store s b d x).map (state f) := by
  cases b with
  | arg i =>
    by_cases h : i = 8
    · subst i; simp only [Abi.store,state,Abi.set,Function.comp_def,apply_ite,Option.map_some];rfl
    · simp [Abi.store,word,h]
  | produced t i => cases t <;> rfl
  | sp a => simp only [Abi.store,state,Abi.set,Function.comp_def,apply_ite,Option.map_some];rfl
  | _ => rfl

private theorem words (s : State) (b : Word) (n : Nat) :
    Abi.words (state f s) (word f b) n = (Abi.words s b n).map (word f) := by
  simp only [Abi.words,load,List.map_map,Function.comp_def]

private theorem many (s : State) (b : Word) (xs : List Word) :
    Abi.storeMany (state f s) (word f b) (xs.map (word f)) =
      (Abi.storeMany s b xs).map (state f) := by
  have get (i : Nat) : ((xs[i]?).map (word f)).getD .unknown = word f ((xs[i]?).getD .unknown) := by
    cases xs[i]? <;> rfl
  cases b with
  | arg i =>
    by_cases h : i = 8
    · subst i
      simp only [Abi.storeMany,state,Function.comp_def,apply_ite,Option.map_some,
        Option.pure_def,List.length_map,List.getElem?_map,get]
      rfl
    · simp [Abi.storeMany,word,h]
  | produced t i => cases t <;> rfl
  | sp a =>
    simp only [Abi.storeMany,state,Function.comp_def,apply_ite,Option.map_some,
      Option.pure_def,List.length_map,List.getElem?_map,get]
    rfl
  | _ => rfl

private theorem called (s : State) (tag : Call) (args : List Word) :
    Abi.called (state f s) tag (args.map (word f)) = state f (Abi.called s tag args) := by
  simp only [Abi.called,state,Function.comp_def,apply_ite,List.map_cons]
  rfl

private theorem regs (s : State) (i : Nat) : (state f s).r i = word f (s.r i) := rfl
private theorem num (n : Nat) : word f (.num n) = .num n := rfl
private theorem sp (n : Nat) : word f (.sp n) = .sp n := rfl

private theorem copy (s t : State) (h : Abi.invoke s .copy = some t) :
    Abi.invoke (state f s) .copy = some (state f t) := by
  simp only [Abi.invoke] at h
  split at h
  · next size n =>
    simp only [Abi.invoke,regs,n,num,words]
    change (do guard (size % 8 == 0 && size ≤ 112)
               Abi.storeMany (Abi.called (state f s) .copy
                 ([s.r 0,s.r 1,.num size].map (word f))) (word f (s.r 0))
                 ((Abi.words s (s.r 1) (size / 8)).map (word f))) = _
    rw [called,many]
    by_cases ok : (size % 8 == 0 && size ≤ 112) = true
    · simp only [ok,guard,↓reduceIte,pure,bind,Option.bind_some] at h ⊢
      rw [h];rfl
    · simp [guard,ok] at h; contradiction
  · contradiction

private theorem external (s t : State) (err : Bool) (tag : Call)
    (h : Codegen.externalCall err s tag = some t) :
    Codegen.externalCall err (state f s) tag = some (state f t) := by
  cases tag with
  | copy => exact copy f s t h
  | body =>
    have body : (Codegen.bodyWords err).map (word f) = Codegen.bodyWords err := rfl
    simp only [Codegen.externalCall,regs,words,load,← List.map_append,called]
    rw [← body,many]
    exact congrArg (Option.map (state f)) h
  | observe =>
    simp only [Codegen.externalCall] at h
    split at h
    · next n val =>
      simp only [Codegen.externalCall,regs,load,val,num,words,← List.map_cons,called]
      by_cases ok : n < 2
      · simp only [ok,guard,↓reduceIte,pure,bind,Option.bind_some] at h ⊢
        cases h; rfl
      · simp [guard,ok] at h; contradiction
    · contradiction
  | payload =>
    simp only [Codegen.externalCall] at h
    split at h
    · next n a =>
      split at h
      · next m b =>
        cases val : Native.invoke n m <;> simp [val] at h
        simp only [Codegen.externalCall,regs,a,b,num,val,bind,Option.bind_some,pure]
        subst t
        rw [← put,← called]
        rfl
      · contradiction
    · contradiction
  | _ => contradiction

private theorem putNum (s : State) (i n : Nat) :
    Abi.put (state f s) i (.num n) = state f (Abi.put s i (.num n)) :=
  put f s i (.num n)
private theorem putSP (s : State) (i n : Nat) :
    Abi.put (state f s) i (.sp n) = state f (Abi.put s i (.sp n)) :=
  put f s i (.sp n)

private theorem step (i j w : Nat) (s t : State)
    (h : Codegen.localStep ⟨[],[]⟩ i w s = some (j,t)) :
    ∃ k, j = i+k ∧ Codegen.localStep ⟨[],[]⟩ 0 w (state f s) = some (k,state f t) := by
  unfold Codegen.localStep Abi.step at h ⊢
  dsimp only at h ⊢
  by_cases arm : (w/2^18 == 0x37000000/2^18) = true
  · rw [if_pos arm] at h ⊢
    split at h
    · next n x =>
      simp only [*,regs,num,pure,Nat.zero_add] at h ⊢
      cases h
      split <;> exact ⟨_,rfl,rfl⟩
    · contradiction
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^22 == 0xf9000000/2^22 && w%32 == 31) = true
  · rw [if_pos arm] at h ⊢
    cases val : Abi.store s (s.r (w/32%32)) (8*(w/1024%4096)) (.num 0) with
    | none => simp only [val,bind,Option.bind_none] at h; contradiction
    | some v =>
      simp only [val,bind,Option.bind_some,pure] at h
      cases h
      refine ⟨1,rfl,?_⟩
      have e := store f s (s.r (w/32%32)) (8*(w/1024%4096)) (.num 0)
      rw [val] at e
      simp only [*,regs]
      simp only [num] at e
      rw [e]
      rfl
  rw [if_neg arm] at h ⊢
  by_cases arm : (w == 0x94000000) = true
  · rw [if_pos arm] at h ⊢
    contradiction
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^25 == 0xa) = true
  · rw [if_pos arm] at h ⊢
    cases h
    simp only [*,Nat.zero_add]
    exact ⟨_,rfl,rfl⟩
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^24 == 0xb5) = true
  · rw [if_pos arm] at h ⊢
    split at h
    · next n x =>
      by_cases ok : (w/2^23%2 == 0) = true
      · simp only [*,regs,num,guard,pure,bind,Option.bind_some,Nat.zero_add] at h ⊢
        cases h
        split <;> exact ⟨_,rfl,rfl⟩
      · simp only [guard,ok] at h; contradiction
    · contradiction
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^22 == 0x91000000/2^22 || w/2^22 == 0xd1000000/2^22) = true
  · rw [if_pos arm] at h ⊢
    split at h
    · next pos x =>
      by_cases ok : (w/2^24 == 0x91 || w/1024%4096 ≤ pos) = true
      · simp only [*,regs,sp,putSP,guard,pure,bind,Option.bind_some] at h ⊢
        cases h
        exact ⟨1,rfl,rfl⟩
      · simp only [guard,ok] at h; contradiction
    · contradiction
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^22 == 0xf9400000/2^22) = true
  · rw [if_pos arm] at h ⊢
    cases h
    simp only [*,regs,load,put]
    exact ⟨1,rfl,rfl⟩
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^22 == 0xf9000000/2^22) = true
  · rw [if_pos arm] at h ⊢
    cases val : Abi.store s (s.r (w/32%32)) (8*(w/1024%4096)) (s.r (w%32)) with
    | none => simp only [val,bind,Option.bind_none] at h; contradiction
    | some v =>
      simp only [val,bind,Option.bind_some,pure] at h
      cases h
      simp only [*,regs,store]
      exact ⟨1,rfl,rfl⟩
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^21 == 0xa9000000/2^21) = true
  · rw [if_pos arm] at h ⊢
    cases a : Abi.store s (s.r (w/32%32)) (8*(w/2^15%64)) (s.r (w%32)) with
    | none => simp only [a,bind,Option.bind_none] at h; contradiction
    | some v =>
      cases b : Abi.store v (s.r (w/32%32)) (8*(w/2^15%64)+8) (s.r (w/1024%32)) with
      | none => simp only [a,b,bind,Option.bind_some,Option.bind_none] at h; contradiction
      | some u =>
        simp only [a,b,bind,Option.bind_some,pure] at h
        cases h
        simp only [*,regs,store,Option.map_some,bind,Option.bind_some]
        exact ⟨1,rfl,rfl⟩
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^21 == 0xa9400000/2^21) = true
  · rw [if_pos arm] at h ⊢
    cases h
    simp only [*,regs,load,put]
    exact ⟨1,rfl,rfl⟩
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^21 == 0xaa000000/2^21 && w%65536/32 == 31) = true
  · rw [if_pos arm] at h ⊢
    cases h
    simp only [*,regs,put]
    exact ⟨1,rfl,rfl⟩
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^22 == 0x52800000/2^22) = true
  · rw [if_pos arm] at h ⊢
    cases h
    simp only [*,putNum]
    exact ⟨1,rfl,rfl⟩
  rw [if_neg arm] at h ⊢
  by_cases arm : (w/2^21 == 0x72a00000/2^21) = true
  · rw [if_pos arm] at h ⊢
    split at h
    · cases h
      simp only [*,regs,num,putNum]
      exact ⟨1,rfl,rfl⟩
    · contradiction
  rw [if_neg arm] at h ⊢
  by_cases arm : (w == 0x9bca7d28 || w == 0x9baa7d29) = true
  · rw [if_pos arm] at h ⊢
    split at h
    · split at h
      · cases h
        simp only [*,regs,num,putNum]
        exact ⟨1,rfl,rfl⟩
      · contradiction
    · contradiction
  rw [if_neg arm] at h ⊢
  contradiction

end Transport

private theorem link (r : Abi.Relation) (slide : UInt64) (o : Owner) {i : Nat} (hi : i < 256) :
    word (label r slide) (Codegen.link o i) = addressWord (LoadedImage.pc slide (Link.slot r o) i) := by
  have div : (256*o.ctorIdx+i)/256 = o.ctorIdx := by omega
  have mod : (256*o.ctorIdx+i)%256 = i := by omega
  have found : Live.owners[o.ctorIdx]? = some o := by cases o <;> rfl
  simp only [word,Codegen.link,label,div,mod,found]
  rfl

private theorem advance (slide : UInt64) (z : Slot) (i k : Nat) :
    LoadedImage.pc slide z i + UInt64.ofNat (4*k) = LoadedImage.pc slide z (i+k) := by
  rw [LoadedImage.pc,LoadedImage.pc,Live.pcAt,Live.pcAt,Nat.mul_add,← Nat.add_assoc,
    UInt64.ofNat_add (address z+4*i) (4*k),UInt64.add_assoc,UInt64.add_comm slide,
    UInt64.add_assoc]

def Short (rs : List Codegen.Return) := ∀ ret ∈ rs, ret.pc < 256

private theorem isReturn (w : Nat) :
    (w == 0xd65f03c0) = (Link.clean w == 0xd65f03c0) := by
  unfold Link.clean
  split
  · have ne : w ≠ 0xd65f03c0 := by intro h; subst w;contradiction
    rw [beq_eq_false_iff_ne.mpr ne];rfl
  rfl

private theorem keep {w : Nat} (no : (Link.clean w == 0x94000000) = false) :
    Link.clean w = w := by
  unfold Link.clean at *
  split
  · next h => rw [if_pos h] at no;contradiction
  rfl

/-- Forward simulation at every successful control state and every fuel.
The stack of return obligations belongs only to the source semantics.
X30 alone determines where the register machine returns. -/
theorem simulate (r : Abi.Relation) (slide exit : UInt64) (ok : NativeLoading.placement slide)
    (err : Bool) (n : Nat) (o : Owner) (i : Nat) (rs : List Codegen.Return) (s t : State)
    (short : Short rs) (done : BundleMachine.run r slide err n o i rs s = some t) :
    run r slide exit err n (LoadedImage.pc slide (Link.slot r o) i) (state (label r slide) s) =
      some (exit,state (label r slide) t) := by
  induction n generalizing o i rs s with
  | zero => contradiction
  | succ n ih =>
    simp only [BundleMachine.run,BundleMachine.fetch slide ok,LoadedImage.instruction_eq] at done
    cases hw : (Link.words (Link.slot r o))[i]? with
    | none => simp only [hw,Option.map_none,bind,Option.bind_none] at done; contradiction
    | some w =>
      obtain ⟨width,_,bl⟩ := LoadedImage.decoded slide _ hw
      have len := (List.getElem?_eq_some_iff.mp hw).choose
      have small : (Link.words (Link.slot r o)).length < 256 := by cases r <;> cases o <;> decide
      simp only [hw,Option.map_some,bind,Option.bind_some,width] at done
      simp only [run,BundleLoad.retained slide ok _ hw]
      simp only [bind,Option.bind_some,width,isReturn,bl]
      cases ret : Link.clean w == 0xd65f03c0 with
      | true =>
        simp only [ret,↓reduceIte] at done ⊢
        cases rs with
        | nil =>
          simp only [List.all_cons,List.all_nil,guard] at done
          split at done
          · next saved =>
            simp only [Bool.and_eq_true,beq_iff_eq] at saved
            have lr : s.r 30 = .arg 30 := saved.2.2.2.2.1
            cases done
            simp only [regs,lr,word]
            rfl
          · contradiction
        | cons frame rs =>
          simp only [guard] at done
          split at done
          · next saved =>
            have lr := beq_iff_eq.mp (Bool.and_eq_true.mp saved).1
            have size := short frame (List.mem_cons_self ..)
            have rest : Short rs := fun v m => short v (.tail _ m)
            simp only [regs,lr,link _ _ _ size,addressWord,UInt64.ofNat_toNat]
            exact ih frame.owner frame.pc rs s rest done
          · contradiction
      | false =>
        simp only [ret,Bool.false_eq_true,↓reduceIte] at done ⊢
        cases call : Link.clean w == 0x94000000 with
        | true =>
          simp only [call,↓reduceIte,LoadedImage.dispatch,bl,bind,Option.bind_some] at done ⊢
          cases dest : Live.atAddress r
              ((Link.branch (Live.pcAt (Link.slot r o) i) w).toUInt64 + slide - slide).toNat with
          | none => simp only [dest,Option.bind_none] at done;contradiction
          | some pair =>
            obtain ⟨tag,child⟩ := pair
            simp only [dest,Option.bind_some] at done ⊢
            cases child with
            | none =>
              cases action : Codegen.externalCall err s tag with
              | none => simp only [action,Option.bind_none] at done; contradiction
              | some v =>
                simp only [action,Option.bind_some] at done
                simp only [external _ _ _ _ _ action,Option.isSome_none,Bool.false_eq_true,↓reduceIte,
                  Option.bind_some]
                exact ih o (i+1) rs v short done
            | some child =>
              have arrived := LoadedImage.entered r slide _ dest
              have bounded : i+1 < 256 := by omega
              simp only [Option.isSome_some,↓reduceIte,arrived,← link r slide o bounded,put]
              apply ih child 0 _ _ _ done
              intro y mem
              rcases List.mem_cons.mp mem with rfl|later
              · exact bounded
              exact short _ later
        | false =>
          simp only [call,Bool.false_eq_true,↓reduceIte,keep call] at done ⊢
          cases act : Codegen.localStep ⟨[],[]⟩ i w s with
          | none => simp only [act,Option.bind_none] at done; contradiction
          | some pair =>
            obtain ⟨j,v⟩ := pair
            simp only [act,Option.bind_some] at done
            obtain ⟨k,rfl,moved⟩ := step (label r slide) _ _ _ _ _ act
            simp only [moved,Option.bind_some,advance]
            exact ih o (i+k) rs v short done
