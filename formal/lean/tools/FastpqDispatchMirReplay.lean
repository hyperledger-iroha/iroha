import FastpqDispatchMir

/-! Replay both instruction adapters and check that illegal moves, duplicated
initialization, copying a debit and a short argument list fail before policy. -/
open Fastpq.Security.DispatchMir

example : readArgs [some (Value.ref 7)] [.move 0, .copy 0] = none := by rfl
example : readArgs [some (Value.opt .debit (some 7))] [.copy 0] = none := by rfl
example : init (α := Nat) [none] [(1, .runtime), (1, .absent .context)] = none := by rfl
example : step direct [.ref 0, .ref 1, .ref 2] (fun _ _ => some ()) = none := by rfl
example : invoke 1 2 3 4 (fun _ => some (Except.error "refused" : Except String Unit)) =
    some (.error "refused") := by rfl

#eval IO.println (String.intercalate "\n" (render direct ++ render profile))
