import Sumeragi.AvailabilitySafety

/-! A valid compact RS16 geometry with one systematic and one parity row. The degree-zero
polynomial gives the same row at both points, so the decoder below directly implements
recovery from either point. The only received bytes in the successful history are parity.
Hash and signature tokens are fixtures for this header and table. -/
namespace Sumeragi.AvailabilityExample
open Availability

def g : Shape := ⟨1, 2, 1, 2, 2⟩
def body : Bytes := [42]
def rowBytes : Bytes := [42, 0]
def originalRows : WordRows := fun _ _ => rowBytes

def header : Header := ⟨11, 12, 3, 2, 0, 1, 41, 47, 0, 0⟩
def src : Source := ⟨11, 3, 71, 12, (· == 3), [17, 18, 19, 20], 5, 1, 0⟩
def frame : Frame := ⟨2, 356, [13, 13], 23, [24, 25]⟩
def parity : Chunk := ⟨11, 3, 71, 0, 1, rowBytes⟩

private def ctx : Context := ⟨11, 12, 3, 2, 71, 47⟩

def p : Primitives where
  suite _ := .blsNormal
  headerHash h := if h = header then 71 else 72
  contentHash hs := if hs = [13, 13] then 47 else 48
  rowHash bs := if bs = rowBytes then 13 else 14
  payloadHash bs := if bs = body then 41 else 40
  verify key stmt sig := key = 17 ∧ (stmt, sig) ∈
    [(.manifest ctx, 23), (.row ctx 0 2 13, 24), (.row ctx 1 2 13, 25)]
  shape layout len := if layout = 5 ∧ len = 1 then some g else none
  decode shape slots :=
    if shape = g then
      ((slots 0 0).orElse (fun _ => slots 0 1)).map (fun bs _ _ => bs)
    else none

theorem verified : Verified p src frame header g := by
  constructor
  all_goals first | decide | skip
  refine ⟨17, rfl, ?_, ?_⟩
  · exact ⟨rfl, .head _⟩
  · intro s hs i hi
    change s < 1 at hs
    change i < 2 at hi
    have : s = 0 := by omega
    subst s
    rcases (show i = 0 ∨ i = 1 by omega) with rfl | rfl
    · exact ⟨13, 24, rfl, rfl, rfl, .tail _ (.head _)⟩
    · exact ⟨13, 25, rfl, rfl, rfl, .tail _ (.tail _ (.head _))⟩

theorem validParity : Admits p src frame g parity := by
  constructor <;> first | decide | exact ⟨rfl, rfl⟩

def slots := putRow emptySlots parity.stripe parity.index parity.bytes

theorem ready : Ready g.stripes g.width g.k slots := by
  intro s hs
  change s < 1 at hs
  have : s = 0 := by omega
  subst s
  refine ⟨[1], by decide, by decide, ?_⟩
  intro i hi
  obtain rfl := List.mem_singleton.mp hi
  decide

theorem matchesRow (s : Nat) (hs : s < g.stripes) (i : Nat) (hi : i < g.width) :
    RowMatches p frame g s i (originalRows s i) := by
  change s < 1 at hs
  change i < 2 at hi
  have : s = 0 := by omega
  subst s
  rcases (show i = 0 ∨ i = 1 by omega) with rfl | rfl <;> exact ⟨rfl, rfl⟩

theorem rowBinding (s i : Nat) (bs : Bytes)
    (same : p.rowHash bs = p.rowHash (originalRows s i)) : bs = originalRows s i := by
  change (if bs = rowBytes then 13 else 14) = 13 at same
  split at same
  · assumption
  · contradiction

/-- Degree-zero interpolation always recovers the original row once either consistent
coordinate is occupied. This instance discharges the progress model's codec hypothesis. -/
theorem recovers (held : Slots) (enough : Ready g.stripes g.width g.k held)
    (consistent : ∀ s < g.stripes, ∀ i < g.width, ∀ bs, held s i = some bs → bs = originalRows s i) :
    ∃ decoded, p.decode g held = some decoded ∧
      ∀ s < g.stripes, ∀ i < g.width, decoded s i = originalRows s i := by
  have decode : (held 0 0).orElse (fun _ => held 0 1) = some rowBytes := by
    cases hd : held 0 0 with
    | some bs => exact congrArg some (consistent 0 (by decide) 0 (by decide) _ hd)
    | none =>
      obtain ⟨indices, _, count, occupied⟩ := enough 0 (by decide)
      cases indices with
      | nil => contradiction
      | cons i rest =>
        obtain ⟨bound, present⟩ := occupied i (.head _)
        change i < 2 at bound
        rcases (show i = 0 ∨ i = 1 by omega) with rfl | rfl
        · simp [hd] at present
        · cases hp : held 0 1 with
          | none => simp [hp] at present
          | some bs =>
            exact congrArg some (consistent 0 (by decide) 1 (by decide) _ hp)
  refine ⟨originalRows, ?_, by intros; rfl⟩
  simp only [p, decode, Option.map_some]
  rfl

theorem systematic : body = (dataBytes g originalRows).take header.payloadLen := rfl
theorem padding : ∀ b ∈ (dataBytes g originalRows).drop header.payloadLen, b = 0 := by
  change ∀ b ∈ ([0] : Bytes), b = 0
  simp

theorem delivered : Delivered p src frame header g slots body := by
  refine ⟨⟨[parity], Acquired.push (.start verified) validParity rfl⟩, ready,
    ⟨originalRows, rfl, ?_, systematic, padding, rfl, rfl⟩⟩
  intro s hs i hi
  refine ⟨matchesRow s hs i hi, ?_⟩
  intro bs occupied
  change (if 0 = s ∧ 1 = i then some rowBytes else none) = some bs at occupied
  split at occupied
  · exact (Option.some.inj occupied).symm
  · contradiction

end Sumeragi.AvailabilityExample
