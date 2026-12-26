import Iroha.Isi.KaigiSession.Readable
import Iroha.Isi.Witness.KaigiSession

/-! Two runs with a very large and a very fine deposit in one asset. A large top-up of a deposit from
which a fine amount was paid is refused, and a deposit without an exact sum with another one is accepted
and restored. The Rust test `deposits_of_very_different_size_can_all_be_read_back` makes the same runs. -/

namespace Iroha.Isi.KaigiSession.Held
open Iroha Iroha.Isi.KaigiSession Iroha.Isi.Witness.KaigiSession
open Iroha.Isi.Witness.Kaigi (host guest callId kauthz noArtifacts)

def second : AccountId := ⟨3⟩
def third : AccountId := ⟨4⟩

/-- An asset whose definition does not limit the decimal places. -/
def price : Tariff := ⟨coin, 60000, minWindow⟩

/-- A very large whole number of units. -/
def huge : Nat := 10 ^ 126 * unit

/-- Three members are in the call. -/
def full : Room where
  call := { call with epoch := 3, pages := [3], retained := 3 }
  pages := fun p => if p = 0 then
    [(guest, ⟨none, none, 1, 1⟩), (second, ⟨none, none, 2, 1⟩), (third, ⟨none, none, 3, 1⟩)] else []
  seats := [(guest, { page := some 0 }), (second, { page := some 0 }), (third, { page := some 0 })]
  deposits := []

/-- The supply is a whole number of units, and so is every total that minting passes through. -/
def purse (first : Nat) : Ledger :=
  ⟨fun d => if d = coin then some ⟨none⟩ else none,
   fun k => if k = ⟨guest, coin, .global⟩ then some first
     else if k = ⟨second, coin, .global⟩ then some (huge + unit)
     else if k = ⟨third, coin, .global⟩ then some (unit + 1)
     else if k = ⟨⟨5⟩, coin, .global⟩ then some (unit - 1) else none,
   fun _ => first + huge + 3 * unit, fun a => decide (a.id ≤ 100) || a == custody⟩

/-- The guest starts with `first`. -/
def start (first : Nat) : World (State Unit) := ⟨purse first, kauthz, tstate full⟩

/-- The programs run one after another. The result is empty when one of them is refused. -/
def runs : List (Prog (State Unit) Unit) → World (State Unit) → Option (World (State Unit))
  | [], w => some w
  | p :: ps, w => match p.run w with
    | .ok (_, v) => runs ps v
    | .error _ => none

/-- The host sets the tariff, the guest pays one unit, and the host claims one millisecond. -/
def begun : List (Prog (State Unit) Unit) :=
  [setTariff ctx host callId price,
   fund ctx guest ⟨callId, 5, price, 7, unit⟩,
   claim (ctxAt 101) host callId ⟨1, 5, guest, 0, 1, 0⟩,
   fund (ctxAt 102) third ⟨callId, 5, price, 7, unit + 1⟩]

def holds (w : World (State Unit)) : List (Option Nat) := (w.fam.deposits callId).map fun x => x.2.held

def topUp (q : Nat) : Prog (State Unit) Unit := fund (ctxAt 103) guest ⟨callId, 5, price, 7, q⟩

/-- Neither the new total nor any balance speaks against the large top-up. What the deposit would hold
does: it is no amount, so nobody could return it, and no node could restore the State. A small top-up is
accepted. -/
theorem large_topup_refused :
    ((runs begun (start (huge + unit))).any fun w =>
      !(topUp huge).succeeds w && (topUp unit).succeeds w &&
      ((Rows.get (w.fam.deposits callId) guest).any fun d =>
        (checkedAdd d.funded huge).isSome && !({ d with funded := d.funded + huge } : Deposit).held.isSome) &&
      (checkedAdd (coins w custody) huge).isSome && (checkedSub (coins w guest) huge).isSome) = true := by
  decide +kernel

/-- Somebody else's large deposit is accepted, although it has no exact sum with the guest's. Every
deposit can be read, and the restore check adds them up. The custody balance has to stay an amount too,
so the guest's deposit can go back only after the large one. -/
theorem large_deposit_restored :
    ((runs (begun ++ [fund (ctxAt 103) second ⟨callId, 5, price, 7, huge⟩]) (start unit)).any fun w =>
      (holds w).all Option.isSome &&
      ((holds w).foldlM (fun n (q : Option Nat) => q.bind (checkedAdd n)) 0).isNone &&
      coversAll (rests w.fam coin [callId]) (coins w custody) &&
      !(refund (ctxAt 104) host callId guest).succeeds w &&
      (refund (ctxAt 104) host callId second).succeeds w &&
      (refund (ctxAt 104) host callId guest).succeeds
        (after (refund (ctxAt 104) host callId second) w)) = true := by
  decide +kernel

end Iroha.Isi.KaigiSession.Held
