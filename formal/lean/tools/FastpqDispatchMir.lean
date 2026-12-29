import Init

/-! The two direct instruction adapters use the same two-block MIR fragment.
Block zero initializes locals and calls into the next frame, with a
normal edge to the return block and an unwind edge to the caller. The frame
does not dereference the borrowed arguments. Reference values are arbitrary
tokens, including the forwarded mutable reference. A policy result may
carry an updated heap, a refusal or an unwind.

TODO: derive token validity from the Rust borrow and memory semantics and
prove the lowering of these blocks to linked native code. -/

-- Rust: crates/iroha_core/src/executor.rs::pub fn execute_instruction(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_instruction_with_profile_and_contract_runtime_context(
namespace Fastpq.Security.DispatchMir

inductive Kind where
  | context | attachment | debit

inductive Arg where
  | copy (slot : Nat)
  | move (slot : Nat)

inductive InitValue where
  | runtime
  | absent (kind : Kind)

inductive Target where
  | profile | policy

structure Adapter where
  arity : Nat
  locals : List (Nat × InitValue)
  target : Target
  args : List Arg

def direct : Adapter :=
  ⟨4, [(5, .runtime), (6, .absent .context)], .profile,
    [.copy 1, .copy 2, .copy 3, .copy 4, .move 5, .move 6]⟩

def profile : Adapter :=
  ⟨6, [(7, .absent .attachment), (8, .absent .debit)], .policy,
    [.copy 1, .copy 2, .copy 3, .copy 4, .copy 5, .copy 6, .move 7, .move 8]⟩

/-- Print the two executable basic blocks, including the destination,
return edge and unwind action. The Rust replay compares all eight lines. -/
def render (code : Adapter) : List String :=
  let val : InitValue → String
    | .runtime => "InstructionExecutionProfile::Runtime"
    | .absent k =>
      let ty := match k with
        | .context => "&executor::ContractRuntimeExecutionContext"
        | .attachment => "AttachmentExecution<'_, '_, '_>"
        | .debit => "SignedSwapDebit"
      "std::option::Option::<" ++ ty ++ ">::None"
  let arg : Arg → String
    | .copy i => "copy _" ++ toString i
    | .move i => "move _" ++ toString i
  let callee := match code.target with
    | .profile => "execute_instruction_with_profile_and_contract_runtime_context"
    | .policy => "execute_instruction_with_policy_context"
  code.locals.map (fun (i, v) => "_" ++ toString i ++ " = " ++ val v ++ ";") ++
    ["_0 = executor::Executor::" ++ callee ++ "(" ++ String.intercalate ", " (code.args.map arg)
      ++ ") -> [return: bb1, unwind continue];", "return;"]

inductive Value (α : Type) where
  | ref (x : α)
  | mode (runtime : Bool)
  | opt (kind : Kind) (value : Option α)

variable {α β : Type}
abbrev Frame (α : Type) := List (Option (Value α))

/-- Local zero is the return place. Each temporary is initialized once. -/
def init (f : Frame α) : List (Nat × InitValue) → Option (Frame α)
  | [] => some f
  | (n, k) :: rest =>
    let v := match k with
      | .runtime => Value.mode true
      | .absent t => Value.opt t none
    if n = f.length then init (f ++ [some v]) rest else none

def takeArg (f : Frame α) : Arg → Option (Value α × Frame α)
  | .copy i => do
    let x ← (f[i]?).join
    match x with
    | .opt .attachment _ | .opt .debit _ => none
    | _ => some (x, f)
  | .move i => do
    let x ← (f[i]?).join
    some (x, f.set i none)

/-- Moves consume their local before the next operand can read it. -/
def readArgs (f : Frame α) : List Arg → Option (List (Value α))
  | [] => some []
  | a :: rest => do
    let (v, f') ← takeArg f a
    return v :: (← readArgs f' rest)

theorem moved {f : Frame α} {i v f'} (ok : takeArg f (.move i) = some (v, f')) :
    takeArg f' (.copy i) = none ∧ takeArg f' (.move i) = none := by
  unfold takeArg at ok
  obtain ⟨_, _, eq⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_, rfl⟩ := Prod.mk.inj (Option.some.inj eq)
  by_cases h : i < f.length <;> simp [takeArg, h]

/-- Neither exit has a drop or a catch. Both transfer the callee's outcome
unchanged. A missing result here means ill-formed local access or a bad call. -/
def step (code : Adapter) (xs : List (Value α))
    (call : Target → List (Value α) → Option β) : Option β := do
  guard (xs.length = code.arity)
  let f ← init (none :: xs.map some) code.locals
  call code.target (← readArgs f code.args)

def forward (xs : List (Value α)) (policy : List (Value α) → Option β) :=
  step profile xs fun
    | .policy, args => policy args
    | .profile, _ => none

def invoke (e w a i : α) (policy : List (Value α) → Option β) :=
  step direct [.ref e, .ref w, .ref a, .ref i] fun
    | .profile, args => forward args policy
    | .policy, _ => none

theorem forwarded (e w a i : α) (runtime : Bool) (ctx : Option α)
    (k : List (Value α) → Option β) :
    forward [.ref e, .ref w, .ref a, .ref i, .mode runtime, .opt .context ctx] k =
      k [.ref e, .ref w, .ref a, .ref i, .mode runtime, .opt .context ctx,
        .opt .attachment none, .opt .debit none] := by rfl

theorem ordinary (e w a i : α) (k : List (Value α) → Option β) :
    invoke e w a i k = k [.ref e, .ref w, .ref a, .ref i, .mode true,
      .opt .context none, .opt .attachment none, .opt .debit none] :=
  forwarded e w a i true none k

#print axioms moved
#print axioms forwarded
#print axioms ordinary

end Fastpq.Security.DispatchMir
