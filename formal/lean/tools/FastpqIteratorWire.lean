import FastpqIteratorFrames

/-! Canonical outer carrier for the execution-effect and AXT routes.
Each segment is a raw byte vector nested inside an element sequence.
A complete carrier can need more length digits than an individual proof.
The reader accepts only exact canonical frames. Preflight below is the
wire-level gate, before preparation or allocation accounting. -/
namespace Fastpq.Security.IteratorWire
open NoritoProof (Bytes Codec digits lengthReader length_roundtrip)
open Native.Abi (Relation)
open SourceAdmission (Hash)
open StatementBinding (frame header)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

def schema : Relation → Bytes
  | .transfer => [34,72,161,166,68,83,98,245,178,51,110,23,176,70,39,82]
  | .effect => [3,7,171,180,234,37,118,43,42,232,63,151,78,142,82,209]

def field {α : Type} (c : Codec α) : Codec α where
  put a := digits 10 (c.put a).length ++ c.put a
  read bs := (lengthReader 10 bs).bind fun p =>
    if p.1 ≤ p.2.length then
      (c.finish (p.2.take p.1)).map fun a => (a,p.2.drop p.1)
    else none
  valid a := decide ((c.put a).length < 2^64) && c.valid a
  inverse a h rest := by
    obtain ⟨fit,valid⟩ := Bool.and_eq_true_iff.mp h
    have width : (c.put a).length < 128^10 :=
      Nat.lt_trans (of_decide_eq_true fit) (by decide)
    rw [List.append_assoc,length_roundtrip _ _ (by decide) width]
    simp only [Option.bind_some,List.length_append,Nat.le_add_right,↓reduceIte,
      List.take_left,List.drop_left,c.complete a valid,Option.map_some]

def octet : Codec UInt8 where
  put x := [x]
  read
    | [] => none
    | x::xs => some (x,xs)
  valid _ := true
  inverse _ _ _ := rfl

def root : Codec Hash where
  put r := r.toList.flatMap octet.field.put
  read bs := (Codec.many octet.field 32 bs).bind fun (xs,rest) =>
    if fit : xs.toArray.size = 32 then some (⟨xs.toArray,fit⟩,rest) else none
  valid r := r.toList.all octet.field.valid
  inverse r ok rest := by
    have inv := Codec.many_inverse octet.field r.toList ok rest
    rw [show r.toList.length = 32 by simp] at inv
    rw [inv,Option.bind_some]
    simp
    change r.toArray.toList.toArray = r.toArray
    simp

def segment : Codec Bytes where
  put bs := (Codec.number 8).put bs.length ++ bs
  read xs := ((Codec.number 8).read xs).bind fun (n,ys) =>
    if n ≤ ys.length then some (ys.take n,ys.drop n) else none
  valid bs := (Codec.number 8).valid bs.length
  inverse bs ok rest := by
    rw [List.append_assoc,(Codec.number 8).inverse _ ok]
    simp

structure Bundle where
  roots : List Hash
  frames : List Bytes
  deriving DecidableEq, Repr

def body : Codec (Nat × List Hash × List Bytes) :=
  (field (Codec.number 2)).pair ((field root.vector).pair
    (field (Codec.sequence (Codec.number 8) (field segment))))

def raw (w : Bundle) := (1,w.roots,w.frames)

def encode (r : Relation) (w : Bundle) :=
  frame (schema r) (body.put (raw w))

def decode (r : Relation) (bs : Bytes) : Option Bundle := do
  let (1,roots,frames) ← body.finish (bs.drop 40) | none
  let w := Bundle.mk roots frames
  guard (body.valid (raw w) && bs == encode r w)
  return w

theorem payload (r : Relation) (w : Bundle) :
    (encode r w).drop 40 = body.put (raw w) := by
  have width (n k : Nat) : (DecoderRefinement.writeLE n k).length = n := by
    induction n generalizing k <;> simp [DecoderRefinement.writeLE, *]
  have n : (header (schema r) (body.put (raw w))).length = 40 := by
    simp only [header,List.length_append,width]
    cases r <;> rfl
  have t := List.drop_left (l₁ := header (schema r) (body.put (raw w))) (l₂ := body.put (raw w))
  rw [n] at t
  exact t

theorem exact (r : Relation) (bs : Bytes) (w : Bundle) :
    decode r bs = some w ↔ body.valid (raw w) = true ∧ bs = encode r w := by
  constructor
  · intro ok
    rw [decode] at ok
    obtain ⟨⟨v,rs,fs⟩,_,test⟩ := Option.bind_eq_some_iff.mp ok
    split at test
    · simp only [guard,bind] at test
      split at test
      · rename_i success
        cases test
        exact ⟨(Bool.and_eq_true ..).mp success |>.1,eq_of_beq ((Bool.and_eq_true ..).mp success).2⟩
      · cases test
    · cases test
  · rintro ⟨fit,rfl⟩
    rw [decode,payload,body.complete _ fit]
    cases w
    simp [raw,guard] at fit ⊢
    rw [fit]
    rfl

theorem unique {r : Relation} {a b : Bundle} (left : body.valid (raw a) = true)
    (right : body.valid (raw b) = true) (same : encode r a = encode r b) : a = b :=
  Option.some.inj (((exact r (encode r a) a).mpr ⟨left,rfl⟩).symm.trans
    ((exact r (encode r a) b).mpr ⟨right,same⟩))

theorem distinct (x y : Bundle) : encode .transfer x ≠ encode .effect y := by
  intro same
  have byte := congrArg (fun bs => bs[6]?) same
  change (some (34 : UInt8)) = some 3 at byte
  exact (by decide : some (34 : UInt8) ≠ some 3) byte

structure Limits where
  segments : Nat
  wire : Nat
  total : Nat
  queries : Nat

def checkedSum (cap limit : Nat) : Nat → List Bytes → Option Nat
  | n,[] => some n
  | n,bs::rest =>
    if 0 < bs.length ∧ bs.length ≤ cap ∧ n+bs.length < 2^64 ∧ n+bs.length ≤ limit
    then checkedSum cap limit (n+bs.length) rest else none

theorem counted (cap limit n : Nat) (fs : List Bytes) (start : n < 2^64) (allowed : n ≤ limit) (t : Nat) :
    checkedSum cap limit n fs = some t ↔
      (∀ bs ∈ fs, 0 < bs.length ∧ bs.length ≤ cap) ∧
      n + (fs.map List.length).sum = t ∧ t < 2^64 ∧ t ≤ limit := by
  induction fs generalizing n with
  | nil => simp [checkedSum];omega
  | cons b fs ih =>
    rw [checkedSum]
    simp only [List.forall_mem_cons,List.map_cons,List.sum_cons]
    split
    · rename_i h
      rw [ih _ h.2.2.1 h.2.2.2]
      simp only [Nat.add_assoc,h.1,h.2.1,true_and]
    · rename_i bad
      constructor
      · intro eq;cases eq
      · rintro ⟨⟨⟨pos,fit⟩,_⟩,eq,room,le⟩
        exact (bad ⟨pos,fit,by omega,by omega⟩).elim

def Ready (r : Relation) (limits : Limits) (l : Codegen.Segment) (count : Nat) (w : Bundle) : Prop :=
  (encode r w).length ≤ limits.wire ∧ 0 < count ∧ count ≤ limits.segments ∧
  count ≤ 128 ∧ 77 ≤ l.queries ∧ count*77 ≤ limits.queries ∧
  w.frames.length = count ∧ w.roots.length + 1 = count ∧
  (∀ h ∈ w.roots, h[31].toNat % 2 = 1) ∧
  (∀ bs ∈ w.frames, 0 < bs.length ∧ bs.length ≤ l.proof) ∧
  (w.frames.map List.length).sum < 2^64 ∧ (w.frames.map List.length).sum ≤ limits.total

def preflight (r : Relation) (limits : Limits) (l : Codegen.Segment) (count : Nat)
    (bs : Bytes) : Option Bundle := do
  guard (bs.length ≤ limits.wire ∧ 0 < count ∧ count ≤ limits.segments ∧ count ≤ 128 ∧
    count*77 < 2^64 ∧ 77 ≤ l.queries ∧ count*77 ≤ limits.queries)
  let w ← decode r bs
  guard (w.frames.length = count ∧ w.roots.length = count-1)
  guard (w.roots.all fun h => h[31].toNat % 2 == 1)
  let _ ← checkedSum l.proof limits.total 0 w.frames
  return w

private theorem gate {α : Type} {p : Prop} [Decidable p] {k : Unit → Option α} {x : α} :
    ((guard p : Option Unit).bind k = some x) ↔ p ∧ k () = some x := by
  by_cases hp : p <;> simp [guard,hp]
  intro bad; cases bad

theorem admitted (r : Relation) (limits : Limits) (l : Codegen.Segment)
    (count : Nat) (bs : Bytes) (w : Bundle) :
    preflight r limits l count bs = some w ↔
      body.valid (raw w) = true ∧ bs = encode r w ∧ Ready r limits l count w := by
  simp only [preflight,bind,gate]
  constructor
  · rintro ⟨⟨len,pos,maxSeg,cap,_,minimum,total⟩,step⟩
    obtain ⟨u,read,pending⟩ := Option.bind_eq_some_iff.mp step
    obtain ⟨⟨frames,roots⟩,more⟩ := gate.mp pending
    obtain ⟨markers,success⟩ := gate.mp more
    obtain ⟨n,sum,eq⟩ := Option.bind_eq_some_iff.mp success
    cases eq
    obtain ⟨valid,rfl⟩ := (exact ..).mp read
    obtain ⟨each,sz,fit,le⟩ := (counted _ _ _ _ (by decide) (by omega) _).mp sum
    rw [Nat.zero_add] at sz
    subst n
    exact ⟨valid,rfl,len,pos,maxSeg,cap,minimum,total,frames,by omega,
      fun h mem => eq_of_beq (List.all_eq_true.mp markers _ mem),each,fit,le⟩
  · rintro ⟨valid,rfl,len,pos,maxSeg,cap,minimum,total,frames,roots,markers,each,fit,le⟩
    refine ⟨⟨len,pos,maxSeg,cap,by omega,minimum,total⟩,?_⟩
    rw [(exact ..).mpr ⟨valid,rfl⟩,Option.bind_some]
    refine gate.mpr ⟨⟨frames,by omega⟩,gate.mpr ⟨List.all_eq_true.mpr ?_,?_⟩⟩
    · exact fun h mem => beq_iff_eq.mpr (markers h mem)
    · rw [(counted _ _ _ _ (by decide) (by omega) _).mpr ⟨each,Nat.zero_add _,fit,le⟩]
      rfl

end Fastpq.Security.IteratorWire
