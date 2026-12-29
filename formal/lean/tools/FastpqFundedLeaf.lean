import FastpqDigest
import Fastpq.Security.EffectExecution

/-! Quantity frames and leaf commitments in execution_effect/funded_preparation.rs.
The key domain belongs to execution effects. The quantity domain and leaf
domain are shared with the quantity transfer statement. A complete value
retains all nineteen limbs even if all but the first are zero.
TODO: derive the nominal schema from the compiled derive and the writer's
success, including the reservation and inherited encode limits. -/
namespace Fastpq.Security.FundedLeaf
open QuantityWords (Digit Units)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
open StatementBinding (word field split_field header frame)
open PaymentDigest (payment)
open SourceAdmission (Hash)
set_option maxRecDepth 8192
set_option maxHeartbeats 1000000

def schema : Bytes := [180,62,121,1,241,130,143,61,211,221,45,20,32,61,195,143]
def words (xs : List Digit) := xs.flatMap fun d => word d.val
def body (u : Units) := word u.scale.val ++ field (words u.limbs)
def quantity (u : Units) := frame schema (body u)

private theorem word_len (n : Nat) : (word n).length = 5 := by rfl
private theorem words_len (ds : List Digit) : (words ds).length = 5 * ds.length := by
  induction ds with
  | nil => rfl
  | cons d ds ih =>
    change (word d.val ++ words ds).length = 5 * (ds.length + 1)
    rw [List.length_append,word_len,ih]
    omega

theorem width (u : Units) : (quantity u).length = 141 := by
  have len : (words u.limbs).length = 95 := by rw [words_len,u.width]
  have f : (field (words u.limbs)).length = 96 := by
    unfold field
    rw [List.length_append,len]
    rfl
  change (header schema (body u) ++ body u).length = _
  rw [List.length_append,show (header schema (body u)).length = 40 by rfl,
      body,List.length_append,word_len,f]

private theorem decode_word {x y : Nat} (hx : x < 256^4) (hy : y < 256^4)
    (h : writeLE 4 x = writeLE 4 y) : x = y := by
  let c := NoritoProof.Codec.number 4
  have eq := congrArg c.finish (show c.put x = c.put y from h)
  rw [c.complete _ (decide_eq_true hx),c.complete _ (decide_eq_true hy)] at eq
  exact Option.some.inj eq

private theorem recover {xs ys : List Digit} (h : words xs = words ys) : xs = ys := by
  induction xs generalizing ys with
  | nil =>
    have a := congrArg List.length h
    rw [words_len,words_len,List.length_nil] at a
    exact (List.eq_nil_of_length_eq_zero (by omega : ys.length = 0)).symm
  | cons x xs ih =>
    cases ys with
    | nil =>
      have a := congrArg List.length h
      rw [words_len,words_len,List.length_nil,List.length_cons] at a
      omega
    | cons y ys =>
      obtain ⟨k,t⟩ := split_field (x := writeLE 4 x.val) (y := writeLE 4 y.val)
        (r := words xs) (s := words ys) h
      rw [show x = y from Fin.ext (decode_word x.isLt y.isLt k),ih t]

theorem quantity_eq {u v : Units} : quantity u = quantity v ↔ u = v := by
  refine ⟨fun h => ?_,fun h => h ▸ rfl⟩
  have b : body u = body v := by
    have drop (x : Units) : (quantity x).drop 40 = body x := by
      change (header schema (body x) ++ body x).drop (header schema (body x)).length = _
      rw [List.drop_left]
    exact (drop u).symm.trans ((congrArg (List.drop 40) h).trans (drop v))
  obtain ⟨s,t⟩ := split_field (x := writeLE 4 u.scale.val) (y := writeLE 4 v.scale.val)
    (r := field (words u.limbs)) (s := field (words v.limbs)) b
  have eq : u.scale = v.scale := Fin.ext (decode_word (by omega) (by omega) s)
  have limbs := recover (xs := u.limbs) (ys := v.limbs)
    (split_field (r := []) (s := []) (by rw [t])).1
  exact (Units.mk.injEq ..).mpr ⟨limbs,eq⟩

def tag (s : String) := s.toUTF8.data.toList
def key (raw : Bytes) := HashWriter.newFromChunks payment [tag "fastpq:execution-effects:v1:key|",raw]
def value (u : Units) := HashWriter.newFromChunks payment [tag "fastpq:quantity:v1:smt:value|",quantity u]
def leaf (kh : Hash) (u : Units) :=
  HashWriter.newFromChunks payment [tag "fastpq:v1:smt:leaf|",kh.toList,(value u).toList]

def limbs (h : Hash) : SmtFixedRows.Digest :=
  fun i => (little ((h.toList.drop (4 * i.val)).take 4)).toUInt32
def base (raw : Bytes) := limbs (key raw) 0
def commit (raw : Bytes) (u : Units) := limbs (leaf (key raw) u)

theorem base_eq (raw : Bytes) :
    base raw = (little ((key raw).toList.take 4)).toUInt32 := rfl

theorem preimage (raw : Bytes) (u : Units) :
    commit raw u = limbs (HashWriter.new payment (tag "fastpq:v1:smt:leaf|" ++
      (HashWriter.new payment (tag "fastpq:execution-effects:v1:key|" ++ raw)).toList ++
      (HashWriter.new payment (tag "fastpq:quantity:v1:smt:value|" ++ quantity u)).toList)) := by
  simp only [commit,leaf,key,value,HashWriter.marked,List.flatten_cons,List.flatten_nil,
    List.append_nil,List.append_assoc]

theorem limb_width (h : Hash) (i : Fin 8) :
    ((h.toList.drop (4 * i.val)).take 4).length = 4 := by
  rw [List.length_take,List.length_drop,Vector.length_toList]
  omega
end Fastpq.Security.FundedLeaf
