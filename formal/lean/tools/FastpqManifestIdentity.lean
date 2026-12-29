import FastpqManifestEvidence

/-! Equality of bytes before hashing. The complete frame distinguishes
the two counts and commitments. Equality of the raw entry inventory
recovers every call, including calls with no quantity effects. -/
namespace Fastpq.Security.ManifestIdentity
open SourceAdmission (Hash Source Entry Kind Route Leaf)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
open StatementBinding (field split_field frame header word wide)
open ManifestCodec (source kind route fields entry leaf complete chunks)
set_option maxHeartbeats 1000000
set_option maxRecDepth 8192

private theorem written (n x : Nat) : (writeLE n x).length = n := by
  induction n generalizing x <;> simp [writeLE, *]

private theorem read (n x : Nat) (fit : x < 256^n) : little (writeLE n x) = x := by
  induction n generalizing x with
  | zero => simp [little,writeLE]; simp at fit; omega
  | succ n ih =>
    rw [Nat.pow_succ] at fit
    rw [writeLE,little,ih _ (by omega),Nat.toUInt8,UInt8.toNat_ofNat']
    omega

private theorem u32 {x y : UInt32} (e : writeLE 4 x.toNat = writeLE 4 y.toNat) : x = y := by
  have h := congrArg little e
  rw [read 4 _ x.toNat_lt,read 4 _ y.toNat_lt] at h
  exact UInt32.toNat_inj.mp h

private theorem u64 {x y : UInt64} (e : writeLE 8 x.toNat = writeLE 8 y.toNat) : x = y := by
  have h := congrArg little e
  rw [read 8 _ x.toNat_lt,read 8 _ y.toNat_lt] at h
  exact UInt64.toNat_inj.mp h

private theorem vec {x y : Hash} (h : x.toList = y.toList) : x = y := by
  exact Vector.toList_inj.mp h

private theorem last {x y : Bytes} (h : field x = field y) : x = y :=
  (split_field (r := []) (s := []) (by rw [h])).1

private theorem inner {name x y} (eq : frame name x = frame name y) : x = y := by
  have size : (header name x).length = (header name y).length := by
    simp only [header,List.length_append,written]
  have h := congrArg (List.drop (header name x).length) eq
  rw [frame,frame,List.drop_left,size,List.drop_left] at h
  exact h

private theorem context {x y : Source}
    (eq : field x.network.toList ++ wide x.height.toNat =
      field y.network.toList ++ wide y.height.toNat) : x = y := by
  obtain ⟨a,b⟩ := split_field eq
  have net := vec a
  have height := u64 (last b)
  cases x; cases y; simp_all

private theorem path {x y : Route} (eq : route x = route y) : x = y := by
  cases x with
  | none => cases y with
    | none => rfl
    | some p => cases p; cases eq
  | some x =>
    obtain ⟨i,h⟩ := x
    cases y with
    | none => cases eq
    | some y =>
      obtain ⟨j,k⟩ := y
      rw [route,route,List.append_cancel_left_eq] at eq
      obtain ⟨a,b⟩ := split_field (last eq)
      rw [u32 (last a),vec (last b)]

private theorem kind_eq {x y : Kind} (eq : writeLE 4 (kind x) = writeLE 4 (kind y)) :
    x = y := by cases x <;> cases y <;> first | rfl | cases eq

private theorem call {x y : Entry} {a b : Bytes} (eq : fields x ++ a = fields y ++ b) :
    x = y ∧ a = b := by
  simp only [fields,List.append_assoc] at eq
  obtain ⟨ha,rest⟩ := split_field eq
  obtain ⟨k,rest⟩ := split_field rest
  obtain ⟨p,rest⟩ := split_field rest
  obtain ⟨d,t⟩ := split_field rest
  refine ⟨?_,t⟩
  have hash := vec ha
  have kinds := kind_eq k
  have paths := path p
  have ds := u64 (last d)
  cases x;cases y
  simp_all

theorem entry_injective {x y : Entry} (eq : entry x = entry y) : x = y :=
  (call (x := x) (y := y) (a := []) (b := []) (by rw [inner eq])).1

theorem leaf_injective {x y : Leaf} (eq : leaf x = leaf y) : x = y := by
  unfold leaf at eq
  have e := inner eq
  simp only [List.append_assoc] at e
  obtain ⟨src,rest⟩ := split_field e
  obtain ⟨i,rest⟩ := split_field rest
  obtain ⟨j,rest⟩ := split_field rest
  obtain ⟨n,rest⟩ := split_field rest
  obtain ⟨same,rest⟩ := call rest
  obtain ⟨d,rest⟩ := split_field rest
  obtain ⟨slot,rest⟩ := split_field rest
  obtain ⟨p,t⟩ := split_field rest
  have ctxt := context (x := x.source) (y := y.source) src
  have hi := u32 i
  have hj := u32 j
  have hn := u32 n
  have hd := vec d
  have hs := u64 slot
  have hp := vec p
  have ht := vec (last t)
  cases x;cases y
  simp only at ctxt hi hj hn same hd hs hp ht
  simp only [ctxt,hi,hj,hn,same,hd,hs,hp,ht]

theorem complete_injective {s t n m h k i j a b}
    (eq : complete s n h i a = complete t m k j b) :
    s = t ∧ n = m ∧ h = k ∧ i = j ∧ a = b := by
  unfold complete at eq
  have e := inner eq
  simp only [List.append_assoc] at e
  obtain ⟨src,rest⟩ := split_field e
  obtain ⟨total,rest⟩ := split_field rest
  obtain ⟨inv,rest⟩ := split_field rest
  obtain ⟨_,rest⟩ := split_field rest
  obtain ⟨count,tree⟩ := split_field rest
  exact ⟨context src,u32 total,vec inv,u32 count,vec (last tree)⟩

def entries (es : List Entry) :=
  es.flatMap (fun e => writeLE 4 (entry e).length ++ entry e)

theorem entries_injective {xs ys} (eq : entries xs = entries ys) : xs = ys := by
  induction xs generalizing ys with
  | nil => cases ys with
    | nil => rfl
    | cons => cases eq
  | cons x xs ih =>
    cases ys with
    | nil => cases eq
    | cons y ys =>
      change (writeLE 4 (entry x).length ++ entry x) ++ entries xs =
        (writeLE 4 (entry y).length ++ entry y) ++ entries ys at eq
      rw [List.append_assoc,List.append_assoc] at eq
      have tail := congrArg (List.drop 4) eq
      have first := congrArg (List.take 4) eq
      have erase (a : Bytes) (n : Nat) : (writeLE 4 n ++ a).drop 4 = a :=
        written 4 n ▸ List.drop_left (l₁ := writeLE 4 n) (l₂ := a)
      have keep (a : Bytes) (n : Nat) : (writeLE 4 n ++ a).take 4 = writeLE 4 n :=
        written 4 n ▸ List.take_left (l₁ := writeLE 4 n) (l₂ := a)
      rw [erase,erase] at tail
      rw [keep,keep] at first
      have len := congrArg little first
      have fit (z : Entry) : (entry z).length < 256^4 := by
        rw [ManifestCodec.entry_length]; split <;> decide
      rw [read _ _ (fit x),read _ _ (fit y)] at len
      have frameEq := congrArg (List.take (entry x).length) tail
      rw [List.take_left,len,List.take_left] at frameEq
      rw [frameEq,List.append_cancel_left_eq] at tail
      rw [entry_injective frameEq,ih tail]

theorem preimage (es : List Entry) :
    (chunks es).flatten = ManifestTree.tag "iroha:fastpq:source-execution-entries:v1" ++
      (writeLE 4 es.length ++ entries es) := by
  rw [chunks,List.flatten_cons,List.flatten_cons]
  congr 2
  unfold entries
  induction es with
  | nil => rfl
  | cons e es ih =>
    simp only [List.flatMap_cons,List.flatten_append,ih,List.flatten_cons,
      List.flatten_nil,List.append_nil]

theorem raw_inventory {xs ys} (eq : (chunks xs).flatten = (chunks ys).flatten) : xs = ys := by
  rw [preimage,preimage,List.append_cancel_left_eq] at eq
  have h := congrArg (List.drop 4) eq
  have skip (a : Bytes) (n : Nat) : (writeLE 4 n ++ a).drop 4 = a :=
    written 4 n ▸ List.drop_left (l₁ := writeLE 4 n) (l₂ := a)
  rw [skip,skip] at h
  exact entries_injective h

theorem stored_frame {c raw d} (ok : ManifestEvidence.Bound c raw d)
    {s n h k r} (frameEq : c.capture.manifestBytes = complete s n h k r) :
    s = c.block.source ∧ n.toNat = c.archive.inventory.length ∧
    h = ManifestCodec.inventory c.archive.inventory ∧ k.toNat = c.archive.leaves.length ∧
    ManifestCodec.tree c.archive.leaves = some r := by
  obtain ⟨⟨_,fits,le,_⟩,_,_,t,_,_,tree,bytes,_⟩ := ok.1
  obtain ⟨rfl,rfl,rfl,rfl,rfl⟩ := complete_injective (frameEq.symm.trans bytes)
  exact ⟨rfl,by rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt fits],rfl,
    by rw [Nat.toUInt32,UInt32.toNat_ofNat',Nat.mod_eq_of_lt (by omega)],tree⟩

end Fastpq.Security.ManifestIdentity
