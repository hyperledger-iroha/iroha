# Kotodama native verification

Kotodama contracts can state what they guarantee, and the compiler proves it before an artifact
exists. Developers write Kotodama only. The proof kernel is part of the toolchain, needs no external
program, and its certificates can be re-checked independently by Lean.

This document is normative for the specification syntax, its meaning, the obligations the compiler
generates and the trust boundary. [`kotodama_grammar.md`](kotodama_grammar.md) remains normative for
everything else in the language.

## 1. The rule

**A specification that is not proved never reaches an artifact.** A source unit that contains a
contract clause, an `invariant`, `transition` or `progress` declaration, a `prove` statement
or a `#[verified]` function is *specified*.
`koto build` discharges every obligation of a specified unit and fails when one is refuted, unknown
or unsupported. There is no flag that builds a specified unit without proving it.

Test builds check the full typed source before generating the harness, including
private helpers in a unit with no deployable entrypoint. This applies to the
ordinary, runtime lifecycle and paired AXT profiles. When a test build also
produces a runtime image, entry coverage and bytecode checks use that image.

Verification happens on the developer's machine and in CI. Nodes, the IVM, artifacts and consensus
are unchanged: a specified unit compiles to exactly the bytes it would compile to without its
specification, except that a public `requires` clause compiles to the runtime check it names.

## 2. Syntax

```ebnf
function        = attribute* "fn" identifier parameters return-type? clause* block ;
kotoage         = attribute* kotoage-keyword "fn" identifier parameters authorization
                  return-type? clause* block ;
view            = attribute* "view" "fn" identifier parameters authorization
                  return-type? clause* block ;
hajimari        = attribute* hajimari-keyword parameters clause* block ;
kaizen          = attribute* kaizen-keyword parameters clause* block ;
attribute       = "#[" "verified" "]" ;
clause          = "requires" "(" spec ("," expression)? ","? ")"
                | "ensures" "(" spec ","? ")" ;
for-statement   = "for" for-header ("invariant" "(" spec ","? ")")* block ;
invariant-item  = ("invariant" | "transition") identifier "(" spec ","? ")" ";" ;
progress-item   = "progress" identifier "(" spec "," identifier ","? ")" ";" ;
ghost-statement = "ghost" "let" identifier "=" spec ";" ;
prove-statement = "prove" "(" spec ","? ")" ";" ;
spec            = expression | quantified ;
quantified      = ("forall" | "exists") "(" type identifier ("," type identifier)* ":" spec ")" ;
```

`requires`, `ensures`, `invariant`, `transition`, `progress`, `forall`, `exists`, `old`, `result`, `sum` and
`implies` are contextual: they have their specification meaning only in the positions above and
inside a `spec`, and remain ordinary identifiers elsewhere. A clause follows the return type (or the
parameters and authorization when there is none) and precedes the block.

```kotodama
seiyaku Savings {
    permission Operator;
    error enum SavingsError { NotPositive = 1, Insufficient = 2 }

    state StateMap<AccountId, quantity> balances;
    state quantity total;

    invariant backed(sum(balances) == total);

    hajimari() {
        total = 0;
    }

    kotoage fn deposit(AccountId owner, quantity amount) authorize(Operator)
        requires(amount > 0, SavingsError::NotPositive)
        ensures(balances.get(owner).unwrap_or(0) == old(balances.get(owner).unwrap_or(0)) + amount)
        ensures(total == old(total) + amount)
    {
        balances[owner] = balances.get(owner).unwrap_or(0) + amount;
        total = total + amount;
    }

    kotoage fn move_between(AccountId source, AccountId destination, quantity amount) authorize(Operator)
        requires(amount > 0, SavingsError::NotPositive)
        requires(balances.get(source).unwrap_or(0) >= amount, SavingsError::Insufficient)
        ensures(unchanged(total))
        ensures(implies(source != destination,
            balances.get(source).unwrap_or(0) == old(balances.get(source).unwrap_or(0)) - amount))
        ensures(implies(source != destination,
            balances.get(destination).unwrap_or(0) == old(balances.get(destination).unwrap_or(0)) + amount))
        ensures(implies(source == destination,
            balances.get(source) == old(balances.get(source))))
        ensures(unchanged_except(balances, source, destination))
    {
        balances[source] = balances.get(source).unwrap_or(0) - amount;
        balances[destination] = balances.get(destination).unwrap_or(0) + amount;
    }
}
```

### 2.1 `requires`

On a public entry (`kotoage`, `view`, `hajimari`, `kaizen`) the second argument, a nominal error
value, is mandatory. The clause compiles to `require(condition, error)` at function entry, in clause
order, before the body. The proof may assume the condition only because the artifact enforces it; a
caller can never violate it silently. On a private function the error argument is forbidden, no code
is emitted, the body assumes the condition and every call site must prove it.

A public `requires` evaluates both its condition and its nominal error, in that order,
even when the condition holds. Each expression must be pure and executable.
Neither can return early, propagate an error with `?` or use specification-only
operations. Through linked helpers the purity check also rejects durable writes,
ledger instructions, events, list mutations, explicit rejections and calls to other
seiyaku. These restrictions keep entry checks from changing the state seen by
`old`. The generated `require` still rejects a false condition with the named error.

### 2.2 `ensures`

`ensures` must hold at every normal return. `result` denotes the returned value (not available for
Unit). `old(e)` evaluates `e` with durable state and ledger reads taken at function entry, after the
public `requires` checks and before the body; parameters, locals and bound variables inside it keep
their value. A public function that returns the outer type `Result<T, E>` rolls its effects back on
`Result::err`; at such a return the specification sees the entry state and an unchanged ledger.

A frame condition specifies what may change. `unchanged(total)` compares the scalar to
its entry value. `unchanged(balances)` compares the entire map pointwise.
`unchanged_except(balances, a)` exempts key `a`, and an optional second key can be
exempted too. Each comparison includes whether the key is present. An absent entry and
an entry containing zero differ. The compiler expands map frames to a universal equality
of `get` results in the current and entry states. State names are required, and every
exception has the map's key type. All three forms also work in loop invariants and `prove`.

### 2.3 `invariant`

A seiyaku `invariant` must hold on activation. Fresh deployment starts with empty durable state
and runs `hajimari` when present. Replacement retains typed state and runs `kaizen` when present.
Neither hook assumes the new invariant. Each must establish it on successful return. An outer
`Err` leaves the hook pending, restores entry state and still requires its `ensures`. A hook
proved to have only rollback paths cannot establish the invariant. Once active, `kotoage` and
`view` may assume the invariant and every `kotoage` must preserve it. It may mention durable
state and constants only. Because a contract address cannot be re-entered while it is executing,
the invariant need not hold at nested calls.

Without `kaizen`, a fresh deployment proof covers only fresh deployment. In upgrade mode the
verifier adds an `upgrade` unit that checks every invariant on arbitrary typed retained state.
For example, a fresh initializer setting a flag to true cannot justify assuming that a retained
flag is true. This check assumes no previous source predicate. It treats even newly added maps
as arbitrary, so a valid migration can need an explicit hook or a stronger proof.

A seiyaku `transition` relates durable state before and after each ordinary `kotoage`.
For example, `transition irreversible(implies(old(closed), closed));` prevents any
subsequent transaction from reopening a closed instance of this program. The compiler
checks every ordinary entry including unannotated entries, and checks the restored state
on outer errors. It never assumes the transition on entry. A transition requires at
least one `kotoage`. These safety properties compose over finite sequences of ordinary
transactions within one code selection. Initializers and migrations are separate.
The rule makes no promise of eventual inclusion, eventual settlement or progress.

For conditional liveness, `progress name(rank, driver);` proves a nonnegative,
nonincreasing integer measure. It checks that a designated parameterless
`#[verified] kotoage` returns successfully and decreases that measure in every
positive-rank state. The [progress rule](kotodama_liveness.md) specifies the
source checks, trace theorem and fairness assumptions needed for completion.

A counted loop binds an immutable index. Only the compiler advances the index,
once per completed iteration, including after `continue`.
A loop `invariant` must hold when the loop starts and after every iteration. Without one, the
verifier unrolls the loop completely when its bound is at most 64 iterations. A traversal of a
`List` is always unrolled to the list's static capacity and takes no invariant. A loop with an
invariant starts an arbitrary iteration with arbitrary contents for every list its body may change
through a binding of the enclosing code (every list the enclosing code reaches when a change goes
through a call or a binding of the body); rebinding a `List` binding of the enclosing code in such
a loop, or changing a list of lists there, is `unsupported`.

### 2.4 `prove`

`prove(e);` must hold whenever execution reaches it, so its proof uses path facts only (section 3).
It emits no code and is available as a path fact afterwards. The name `prove` is
reserved for proof statements. A declaration cannot change their meaning, even
when it appears later in the file or in an included fragment.

A `ghost let` binds an immutable proof value at the statement where it appears.
For example, `ghost let before = total;` followed by an update can support
`prove(total == before + amount);`. The initializer follows the purity and arithmetic
rules of proof expressions. The value is available to later proof statements and
loop invariants in scope, including other ghost bindings. Executable uses and writes
are rejected. A ghost binding cannot hold a map handle or secret. It has no runtime
storage, emits no instructions and does not persist across invocations.

### 2.5 `#[verified]`

Contract clauses speak about executions that succeed. `#[verified]` adds Level 1 safety for one
function: no reachable implicit fault. Implicit faults are out-of-domain or inexact arithmetic,
division by zero, `quantity` underflow, an out-of-range list operation and reading absent durable
state. Explicit rejections (`require`, `expect`, public `requires`, returned `Result::err`) are
intended behaviour and are not faults. Exhausting gas, memory or a host size limit is outside Level 1.
An operation that may fault for a reason the logic cannot express (an inexact decimal product or
quotient, a partial decoder) is an obligation that stays unproved.

### 2.6 Specification expressions

A `spec` uses the pure fragment of the language: literals, parameters, locals, constants, durable
state reads, `map.get`, `map.contains`, field access, arithmetic, comparison, Boolean operators,
conditionals, `match`, `Option`/`Result` construction and inspection, list `len`, `get` and
`contains`, immutable `context::` values and effect-free private functions (which are unfolded). It
adds:

| Form | Meaning |
| --- | --- |
| `old(e)` | `e` in the entry state; a list that existed at entry has its entry contents |
| `result` | the returned value |
| `implies(a, b)` | `b` whenever `a`; `b` is only meaningful under `a` |
| `forall(T x: p)`, `exists(T x: p)` | quantification over every value of `T` |
| `sum(m)` | the sum of the values of a `StateMap<K, int>`, `StateMap<K, decimal>` or `StateMap<K, quantity>` |
| `ledger::asset::balance(account:, asset_definition:, dataspace:)` | projected principal after queued effects (entry projection under `old`). The optional `dataspace:` selects the partition for a restricted definition |
| `ledger::asset::total_supply(asset_definition:)` | the definition total after the effects queued so far |
| `ledger::nft::owner(nft:)` | the NFT owner after the effects queued so far |

When a private call uses a specification summary, a storage write still
invalidates the caller's knowledge of the contract storage. The source
verifier preserves the caller's projected ledger, including earlier queued
payments, if the body and all reachable local callees can only update storage.
It examines expressions in assignments and map keys and values too. Imports,
instruction emission and host effects prevent this inference. The bytecode
comparison continues to check the actual ordered instruction queue.

The default Kotodama source search permits 32,000 axiom instances per search.
A conditional payment can need the same map or decimal fact on several
branches. The decision, nesting and per-universal limits are unchanged.
Explicit search limits and the separate bytecode caps still apply. Exhausting
a limit gives no proof. Acceptance still requires a checked certificate.

Specification arithmetic is mathematical: integers and exact decimals without a domain bound, and
division is not available. It never faults.

### 2.7 Proof lemmas

```kotodama
seiyaku Order {
    #[lemma] fn ordered(int x, int y) -> bool { x <= y || y < x }

    view fn echo(int x) authorize(anyone) -> int
        ensures(ordered(result, x))
    {
        prove(ordered(x, 0));
        x
    }
}
```

A private `#[lemma]` predicate has implicit `#[verified]` and `ensures(result)`
obligations. The verifier checks its body on arbitrary typed arguments without
assuming preconditions, caller facts or contract invariants. A false or
potentially faulting lemma prevents a build even if unused. Each application
unfolds the predicate with its actual arguments under the surrounding
specification's arithmetic. The verifier adds no axiom or assumed fact.

The [grammar](kotodama_grammar.md#proof-lemmas) limits the body to a scalar
predicate without calls or statements. The declaration and applications emit
no runtime code. Executable expressions and both arguments of public
`requires` cannot call a lemma.

## 3. Execution model

An entry point runs to completion and then its queued ledger instructions are applied; any failure
rejects the whole transaction. The verifier therefore keeps three things apart:

- **path facts**, established by the program itself (branch conditions, explicit rejections, checked
  arithmetic that did not fault). Every obligation may use them;
- **commit facts**, true only if the queued effects also apply: a transferred or minted amount was
  positive, a transferred NFT belonged to its source. Only `ensures` and invariants may use them,
  because they speak about executions whose effects apply. `prove`, preconditions of private
  functions and Level 1 obligations never use them;
- **the observed ledger**, what `ledger::…` reads return *during* execution: the snapshot the
  invocation started from. Queued effects, its own and those of its callers, are not visible to it.
  It is therefore unrelated to the effect ledger, which is what `ledger::…` denotes in a
  specification (a public `requires` is executable and reads the observed ledger).

The effect ledger is a projection: the ledger at the point where this invocation's effects start to
apply, changed by the principal movements this invocation queues and by nothing else. Transaction
fees, fee-sponsor charges, account-admission fees (which can debit, credit or burn), retail
maintenance and payment fees, and the effects of triggers are applied by the network and are not part
of it. Nothing says that a source held enough: the transfer itself establishes that, against a
balance the projection does not contain. A governed callback whose artifacts are discarded applies
neither state nor effects, and no statement is made about it.

By default, balances and definition totals start nonnegative at public invocation entry. Earlier queued
movements can leave either value negative in the principal projection. A private function must
prove its clauses for an arbitrary such prefix, so its entry projection has no implicit sign
bound. At a call, `old` in those clauses refers to the projection just before entering the helper.
A storage-only helper preserves that projection even when it contains a deficit. When a loop
invariant replaces the effects of earlier iterations, the verifier likewise gives any fresh
effect ledger no sign bound. Executable reads continue to use the observed invocation snapshot.

`koto verify --queued-ledger` also quantifies over arbitrary starting balances and totals
for public methods in the root and all supplied callees. This strengthens their source
obligations so a proof can be reused after any queued prefix. The option applies only
to source verification. Level 3 bytecode comparison retains its ordinary entry rule,
even when both options are supplied. The executable snapshot and the ledger's admission
rules stay the same. An actual transfer still needs authorization and funds. The report
records the source entry rule.

For linked proofs in this mode, if ordinary proof search is inconclusive, it can
retry by instantiating universal premises at the goal's witnesses before splitting
branches. This requires matching binder counts and sorts. The kernel still checks
a certificate for the original obligation, including the witness and instance steps.

In a specification, omitting `dataspace:` reads the global balance. A movement of a
restricted definition leaves that balance unchanged. With `dataspace:`, a global
definition still selects its global balance and a restricted definition selects
the partition keyed by account, definition and data space. These rules apply to
`old` as well. An executable `balance` takes only the account and definition.
It queries the invocation snapshot and may fail, for example when the account
or definition is missing. Even a newly queued registration cannot satisfy that
snapshot query.

A scoped transfer names the **source** partition for a restricted definition.
The instruction names the recipient by account. On a universal route, account
bindings may select a different destination partition. The verifier allows any
destination partition for the credit and any ambient partition for a restricted
mint or burn. For distinct accounts, a named transfer debits the selected source
by exactly the principal. The same partition at the destination might be unchanged.
These statements concern the projection only. They do not establish sufficient
funds, authorization, payment of fees or final settlement.

A call to another seiyaku leaves this contract's durable state unchanged (it cannot be re-entered)
and makes the effect ledger arbitrary from that point, because the callee may queue anything its own
authority admits. `old(…)` still denotes the entry ledger. Its result is an arbitrary value of the
declared type, unless the callee's source is given (`koto verify --callee`): the host enters an
imported seiyaku only when the destination's active code hash equals the imported artifact's, so
when the callee's source compiles to that artifact and its specification is proved, each call that
returns satisfies the callee's `ensures` that mention only parameters, `result`, the ledger, bound
variables, literals and pure operations on them. They are commit facts of the caller.

- A list parameter is the callee's copy, which it may change; it is used only under `old`, where it
  is the caller's argument. A returned list is the caller's decoded copy.
- A clause that reads the ledger reads, under `old`, the caller's ledger before the call.
  For an ordinary proof the fact is guarded by nonnegativity of every balance and total
  before the call. A callee proved with `--queued-ledger` needed no such premise. At an
  outer `Err` the callee's specification already sees the ledger its rollback restores
  (section 2). Executable balance reads use the separate invocation snapshot.

The caller does not assume the callee's public `requires` or clauses about its
private durable state. The verifier conservatively skips clauses containing
`old` when entry checks exceed the operations it recognizes as effect-free.

For a chain of contracts, pass repeated `--callee` sources in dependency order, leaves
first. Each can use only the earlier proved contracts it calls by artifact hash. A source
that is unproved or unreachable from the root through these calls yields `unsupported`.
A sibling cannot supply a fact about a different artifact. An explicit `--source-root`
applies to the supplied sources as well as the root. For example, when the factory calls
the executor and the executor calls the pool, use
`koto verify factory.ko --source-root . --queued-ledger --callee pool.ko --callee executor.ko`.
The report lists each code binding the proof depends on. `--lean` replays the
certificates in the root report. The command checks callees with the native verifier.
To replay the whole chain in Lean, run `--lean` with each dependency as the root,
using the same sources, entry rule and its own dependencies.

Library callers must retain the `CalleeSpecification` values returned by
`BuildDriver::verify_callee` or their clones. Each proof records its ordered, reachable
proof inputs. Reuse requires those exact inputs earlier in `VerificationOptions::callees`
and the same ledger entry rule throughout the chain. An independently verified replacement
requires re-verifying its dependents, even when the code hash matches. Different source
contracts can yield identical bytecode.

A quantifier over an opaque type ranges over the codes of that type's values. A numeric
quantifier ranges over exactly the values of the declared type. This applies to both
`forall` and `exists`, including every active leaf of a product, sum or bounded list.
For `decimal` and `quantity`, let `u` be the integer count of units of `10^-28`.
At least one `k` from 0 through 28 must satisfy both `u % 10^k == 0` and
`-2^511 * 10^k <= u <= (2^511 - 1) * 10^k`. The corresponding mantissa is
`u / 10^k` at scale `28 - k`. A quantity also requires `u >= 0`.
This restricts typed witnesses while leaving specification arithmetic unbounded.
For example, `10^153 + 0.1` has a mathematical value but no decimal witness.

If a function has an unknown obligation and assumes a top-level `forall` with local read facts,
the verifier retries with a projection for summary chains. The retry can supply proofs for
matching unknown obligations only. The ordinary encoding retains full presence and range facts.

When assuming a top-level `forall` clause (for example, after a private call), this retry
keeps the facts about admitted reads alongside the body, under the typed binder. This keeps the
intermediate map reads available when composing two universal summaries. When proving a goal or
evaluating a nested quantifier, read facts still guard the body. Within a quantifier a numeric
`StateMap.get(key).unwrap_or(0)` with literal zero can read the same leaf used by `sum`.
The representation stores zero at an absent key. Presence tests and other defaults still
distinguish absence from a stored zero.

A `List` is a handle to a list, as in the engine: a binding, a field, a payload, an element and an
argument or result of exact capacity copy the handle, so `set`, `push`, `pop` and their `try_`
forms through one copy are visible through every other, including the caller's copy of a list a
private function received. A literal, a comprehension, `take`, `enumerate` and a widening make a
new outer list whose elements keep their handles. Durable state, encoded arguments and results,
events and calls to another seiyaku hold the contents a list has when they are stored or encoded;
each read of durable state and each decoded value has lists of its own. A traversal or a
comprehension takes its list and length once and reads each element when it reaches it. Equality
and `contains` compare active contents. Checked `set` and `push` reject with
`kotodama::ListError` (`IndexOutOfBounds = 1`, `CapacityExceeded = 2`); under `#[verified]` each is
a `bounds` obligation. A private function used through its clauses may change every list its
arguments reach, which the caller then knows only through `ensures`; one that receives a list and
returns a value holding a list is `unsupported`, because its clauses do not say whether it returns
a list it received. A traversal or comprehension whose body may `pop` is `unsupported`: the
removed slot holds zero words, which need not be a value of the element type.

`map.page(after:, limit:)` and `map.take(limit)` return at most `limit` items, each a distinct key
that is present in the map when the scan runs, with its value then. The host examines the map's
positions in key order, from the first one or from the one after the cursor's, removed entries
included, and gives a page a continuation (`next`) exactly when it stopped at `limit` items or at
64 positions; the continuation records the last position examined. Key order is the order of
canonical key encodings, an uninterpreted rank per map, and a continuation's position is an
uninterpreted function of it. So a page's items are in increasing order and above the cursor it
started from; every present key above that cursor (or every one, from `after: Option::none`) and
up to the position its continuation records is an item, or every one above it when there is no
continuation, in which case the page is shorter than `limit`; and a continuation is above the
cursor the page started from. Consecutive pages therefore share no key and, when the last has no
continuation, hold every present key between them. Which keys come first is not modelled; `take`
returns no continuation, so nothing follows from its length. Executed exactly (section 9.1), a page's keys,
length and continuation are uninterpreted functions of the map's positions (those at entry, then
every key the invocation set or removed while present, in order; values are not part of them), the
continuation and the limit, so equal positions give the same keys; each item's value is the map's
value at its key when the scan runs. A scan faults unless its continuation is one that this map's scans accept;
the map's own continuations are accepted.

An `int` is an integer in `-2^511 ..= 2^511 - 1`. A `decimal` or `quantity` has a
[signed 512-bit mantissa and scale 0 through 28](kotodama_numeric_v1.md#decimal).
A `quantity` must also be nonnegative. Checked arithmetic
is exact; its result is in the domain on every path that continues. `AccountId`, `Name`, `string`,
`bytes`, `Json` and the other scalar types are opaque values with equality, where distinct canonical
literals are distinct. Cryptography, encodings and other host reads are uninterpreted functions of
their arguments: equal arguments give equal results and nothing else is assumed.

A block in expression position (`if`, `if let` and `match` values, and `match` statements) assigns
the variables of the enclosing function like a statement block does. A source function called in a
specification may not: there, a block that assigns an outer variable or returns is `unsupported`.
Also `unsupported` are a `json` object key containing U+001F, and an invariant that names an account
by an alias, which can be rebound between calls.

A construct the verifier does not model inside a specified unit is reported as `unsupported` with
its source range. It is never skipped.

## 4. Obligations

| Kind | Obligation |
| --- | --- |
| `ensures` | the clause holds at each normal return |
| `invariant` | the seiyaku invariant is established or preserved |
| `transition` | the declared relation holds across each ordinary invocation |
| `progress` | the rank never increases and a successful driver reduces it when positive |
| `driver-return` | from any positive rank, the unfolded driver returns successfully and satisfies modeled commit prerequisites |
| `precondition` | a private callee's `requires` holds at the call |
| `loop-entry`, `loop-step` | a loop invariant holds initially and is preserved |
| `prove` | the stated fact holds |
| `arithmetic` | Level 1: a checked operation stays in its domain |
| `division` | Level 1: a divisor is nonzero and an exact quotient exists |
| `bounds` | Level 1: a checked list `set` or `push` is in range |
| `presence` | Level 1: a durable scalar has been initialized; in a `kaizen`, one it has not written may predate the migration |
| `bytecode` | Level 3: the emitted bytecode implements the source (section 9) |

Private functions with clauses are verified once against their clauses and used through them: the
caller proves `requires`, forgets the state the callee may write and assumes `ensures`. Private
functions without clauses are unfolded at the call. Recursion does not exist in Kotodama, so
unfolding terminates.

## 5. Logic and certificates

Every obligation is a closed implication `assumptions ⟹ goal` over

- Boolean structure,
- linear constraints `c₀ + Σ cᵢ·tᵢ ⋈ 0` with `⋈` one of `≤`, `<`, `=`, rational coefficients and
  terms of sort `Int` or `Rat`,
- uninterpreted functions and predicates, finite maps with `select`, `store` and `sum`, and
  universally quantified assumptions.

Opaque values are numbers too: a sort with equality embeds in the integers, so equality of accounts
is an ordinary linear equality and distinct literals get distinct codes.

The **kernel** (`kotodama_verify::kernel`) accepts an obligation only with a *certificate*: a finite
tree whose nodes are

| Node | Meaning |
| --- | --- |
| `split a` | case distinction on an atom |
| `lemma l` | add one instance of a fixed, valid axiom schema |
| `conflict f` | a listed formula is false under the atoms decided so far |
| `farkas [(a, λ)…]` | a nonnegative combination of decided linear atoms is `0 < 0` |

The axiom schemas are: trichotomy of a linear term, the definition of a conditional, congruence of
functions, predicates and `select`, `select` over `store`, `sum` over `store` and the empty map,
`sum` bounds for nonnegative maps, products of two linear constraints, products of an equation with a
term, the definition of truncated division and remainder, instantiation of a universal formula at
ground values of its sort, and the witness of a universal formula that fails. Integer atoms are tightened when they are
read (`t < 0` over integers is `t + 1 ≤ 0` after clearing denominators and dividing by the common
factor), so cutting planes are splits.

The search for certificates is not trusted. A wrong certificate is rejected by the kernel; a missing
one leaves the obligation `unknown`. When the search instead finds a concrete assignment, it is
evaluated against the obligation; only an assignment under which every assumption is true and the
goal is false is reported as a counterexample. An assignment that gives a chosen value to an
uninterpreted function, to the result of a summarized loop or helper, or to an operation the logic
cannot judge need not correspond to an execution: the obligation is then `unknown`, with the reason.
A `loop-step` obligation starts from an arbitrary state of its own and may be refuted there.

`formal/lean/Kotodama` contains the same logic in Lean, the same certificate checker as a Lean
function, and the theorem that a checked certificate implies the obligation in every model
(`Kotodama.check_sound`). `koto verify --emit-lean` writes the theorems for each function to a
file, with separate files for bytecode comparisons. Export names use ASCII letters,
digits and underscores. Compare sanitized stems without regard to ASCII case. The first
ordinary stem is retained. Repeated stems, reserved `KotoUnit_` stems, stems without
an initial letter and stems over 250 bytes receive a `KotoUnit_` prefix, the zero-based
report unit index, an underscore and at most 200 bytes of the stem. This keeps module
names distinct for one invocation even on case-insensitive filesystems.
When both outputs are requested, the verifier resolves existing path prefixes
and rejects a `--report` path that matches any planned Lean file, ignoring
ASCII case. Before writing either output it also checks the directory identities
on the destination volume. This may create an empty export directory. For a
non-ASCII report filename in that directory it compares names in a temporary
child directory using the filesystem’s own normalization rules.
`koto verify --lean` replays the exports with
the pinned Lean version. Before writing or replaying any file, both commands require a
certificate with at least one node and a nonblank Lean export for each proved obligation.
Unproved obligations carry neither. A checked Lean result covers the exported certificates.
The command still fails when any obligation is unproved. With no certificates the Lean
check reports `not_run`. To bound the depth of Lean's command snapshots, the runner starts
a new batch at the next independent theorem after 8 MiB of certificate text. A single large
theorem stays together. Each batch gets the same imports and options, and every batch must
succeed. The original exported files stay intact. The native kernel and the Lean checker
are separate implementations of one specification.

The native scope checker reuses results for the empty binder environment within
one append-only arena. Interned identifiers never change their referents. A walk
under a quantifier checks its body with the extended scope and neither consumes
nor contributes cached results for those scoped nodes. Cloned arenas own
independent caches, including when they allocate the same ID for different nodes.
The checker still validates every certificate against the current premises.

The exporter may remove path premises unused by a certificate. It collects the formulas
named at conflict leaves and checks the same certificate against the reduced premises in
the native kernel before exporting the stronger implication. The goal is unchanged. Every
retained premise came from the original obligation. Bytecode comparisons can reuse an
identical checked implication across paths. No premise is removed for counterexample search.

The extra bytecode retry for repeated conditional updates in section 9
can share a propositional proof across different closed atoms. The native
kernel first checks the actual implication. The exporter consistently
renames each distinct atom to a fresh Boolean variable throughout the
assumptions, goal and certificate. It preserves negation, conjunction,
disjunction, equivalence and constants. The native kernel checks the
renamed certificate too. Lean proves the implication for every assignment
to those variables, including the truth values of the original atoms.
Only identical generalized statements and proofs share a theorem. Export
comments list each use and the original formula IDs in variable order.
The formula walk is bounded to depth 128. A decision tree can have many
more successive splits on shallow formulas. An iterative postorder walk
copies both children of every split and every conflict before validation.

For a wide disjunction the exporter can also try a smaller propositional
template after checking the original tree. Each disjunct may stand for a
whole predicate. Every alternative except the final goal must have an
opposing premise or belong to a contiguous group excluded by an actual
negated disjunction. For a proof of impossibility this includes the last
alternative too. A positive premise excluding a negative alternative
puts the negation on the same side in the template. The exporter records
the substituted predicate IDs and checks a new decision tree covering
all disjuncts. It tries this form for 32 through 512 disjuncts and at
least eight premises. Failure falls back to the ordinary renaming.
Arithmetic combinations, lemma applications and unsuccessful renamings
use the ordinary concrete export.

## 6. Commands

| Command | Behaviour |
| --- | --- |
| `koto verify <source>` | require at least one source obligation, print the table and exit nonzero unless all obligations are proved |
| `koto verify --report <file.json>` | also write the `iroha.proof_report.v1` report |
| `koto verify --emit-lean <dir>` | write every proved obligation in the root report with its certificate as Lean theorems |
| `koto verify --lean <project>` | check every certificate in the root report with the pinned Lean of the `formal/lean` project and record it as a checker |
| `koto verify --bytecode` | also compile the unit with the ordinary pipeline and compare every public function with its bytecode (section 9); exit nonzero unless all are proved |
| `koto verify --bytecode --include-artifacts` | include the entire compared image and captured binary dependencies in the JSON report |
| `koto verify --upgrade-from <previous.to> <source>` | admit the predecessor, prove the replacement for retained state and check its exact compared image for layout compatibility. Implies `--bytecode` |
| `koto build --upgrade-from <previous.to> <source>` | check a single replacement before publication, including its retained-state obligations and bytecode comparison for specified code |
| `koto verify --max-ivm-gas <N> <source>` | check a prepared-call execution gas bound for every public entry in the compared image (section 7.1). Implies `--bytecode` |
| `koto build --max-ivm-gas <N> <source>…` | require the same bound for every root before publishing any output. Implies `--bytecode` |
| `koto verify --max-ivm-return-gas <N> <source>` | bound prepared calls reaching normal return, including a returned error. Excludes traps and peak reservations (section 7.1) |
| `koto build --max-ivm-return-gas <N> <source>…` | require the normal-return bound for every root before publication. Implies `--bytecode` |
| `koto verify --queued-ledger` | prove public method contracts at source level after an arbitrary queued prefix, including all supplied callees |
| `koto verify --callee <source>` | verify the source of an imported seiyaku first and use its clauses at the calls to the artifact it compiles to (section 3); repeatable; with `--bytecode` the callee's bytecode is compared too |
| `koto build` | prove a specified unit before publication. Accepts the same `--callee`, `--queued-ledger`, `--host-profile`, `--zk`, `--zk-trace-cycles` and `--bytecode` inputs as verification |
| `koto verify --require-coverage` or `koto build --require-coverage` | require each public entry in the root and supplied dependencies to carry a postcondition, check implicit faults and have a successful return model. Also compare bytecode |
| `koto check` | type-checks specifications without proving them |

The search has deterministic limits (case splits, lemma instances, terms), never wall-clock limits,
so the same source gives the same verdict on every machine.

Diagnostics carry stable codes: `E_VERIFY_REFUTED` (with the counterexample),
`E_VERIFY_UNKNOWN`, `E_VERIFY_UNSUPPORTED`, `E_SPEC_POSITION`,
`E_SPEC_IMPURE`, `E_REQUIRES_ERROR_MISSING`, `E_REQUIRES_ERROR_PRIVATE`,
`E_RESULT_OUTSIDE_ENSURES`, `E_OLD_OUTSIDE_POST` and `E_SPEC_TYPE`.

## 7. Report format

The typed Rust API `kotodama_lang::verify::verify` checks source obligations.
A bytecode request through this API produces an unsupported obligation and
`proved: false`. A typed program alone supplies neither the compiler policy
nor an emitted image. For bytecode comparison or strict coverage, use
`CompilerSession::verify` or `CompilerSession::verify_source_bundle`.
These paths compare the image emitted by that session and retain it in
`VerificationReport::compared_artifact` outside the JSON report.

Mochi reads `iroha.proof_report.v1` for contract verification and the instruction catalog.
The following excerpt shows one obligation from the [Savings report](../mochi/fixtures/proofs/savings.proof.json).
Its totals cover the entire file. The example contract tracks internal balances only.
Its invariant makes no claim about an external reserve.

```json
{
  "schema": "iroha.proof_report.v1",
  "subject": { "kind": "seiyaku", "name": "Savings", "source": "savings.ko", "source_hash": "…" },
  "specified": true,
  "proved": true,
  "checkers": [ { "name": "kotodama-kernel", "version": "1", "status": "checked" },
                { "name": "ivm-bytecode", "version": "1", "status": "not_run" } ],
  "totals": { "proved": 14, "refuted": 0, "unknown": 0, "unsupported": 0 },
  "units": [
    { "name": "deposit", "kind": "kotoage",
      "obligations": [
        { "id": "Savings::deposit/ensures/1", "kind": "ensures", "status": "proved",
          "title": "total == old(total) + amount",
          "location": { "file": "savings.ko", "line": 20, "column": 17 },
          "certificate": { "digest": "…", "nodes": 1 },
          "counterexample": null } ] } ],
  "assumptions": [ "…" ]
}
```

`subject.kind` is `seiyaku` or `isi_catalog`. In the catalog a unit is one instruction (or variant),
`kind` is its family, an obligation is one theorem, `title` is its statement and `certificate` is
replaced by `axioms`. `status` is one of `proved`, `refuted`, `unknown`, `unsupported`.

For a seiyaku, `specified` records whether the source declares a specification. A
positive `proved` verdict requires at least one source obligation. Mochi requires both
flags, a checked source kernel and no open obligations or failed checkers to seal a
contract. A failed gas bound can invalidate the verdict even when every logical
obligation is proved. The kernel checker
reports `not_run` when no source certificate was checked. `entries` lists every public
entry and gives its guard, postcondition, invariant, transition and separate source
and bytecode obligation counts. `implicit_faults` records whether `#[verified]` applies.

The `success` field reports a bounded check of return feasibility before settlement.
`model` means the checker found values satisfying a successful source return path.
An abstract value need not be realizable in a deployed instance. `rollback_only`
means only an outer error can return. `unreachable` means the kernel checked a
contradiction for all return paths, including outer errors. This fails verification
and production compilation. `unknown` and `not_checked` denote inconclusive and
omitted analysis. Strict coverage requires proved sources for every called artifact,
`model` for every entry and excludes Boolean literals
and reflexive equalities from the qualifying postcondition count. A stronger
business rule still needs review and mutation tests.

The CLI retains `subject.source_hash` for the root text. `graph_hash` covers the
linked inputs, including reachable source and binary dependencies. The report also
records the executable fingerprint, compiler policy, host profile, ledger entry rule
and ordered callee identities, including their own graph and image hashes. With
bytecode comparison, `image_hash` covers the entire compared image. Publication
with explicit proof inputs replays verification even on a build cache hit and
compares the exact output buffer when requested. A failed proof does not export
images through `--include-artifacts`. These are local release records. Node admission
authenticates its selected code and policy independently.

For a seiyaku, `subject.invariant_scope` records which establishment check was requested.
`none` means no seiyaku invariant, `fresh_only` covers initial deployment, `retained_state`
adds the no-hook replacement check and `kaizen` checks the declared migration. Inspect
`proved` separately for the outcome. With `--upgrade-from`, `subject.upgrade_from_code_hash`
identifies the admitted predecessor and `subject.upgrade_added_scalars` lists the added scalar
fields after successful proof and layout checks. A `kaizen` scope alone does not identify a
predecessor.

`lean` is listed when `--lean` ran, with the version the project pins. `ivm-bytecode` is the Level 3 checker. Its status is `not_run` without `--bytecode`, `checked` when
the bytecode of every public function was proved to implement its source and `partial` otherwise;
`functions` counts the proved ones. Each compared function is a unit of kind `bytecode` with
obligations of kind `bytecode`, in addition to the unit of its specification. A function that is not
compared has one `unsupported` obligation whose title is the reason.

With `--include-artifacts`, `subject.artifact_hex` contains the complete image passed to the
bytecode checker, including its header, interface, literals and instructions. The CLI captures
`subject.imports` from the root source graph consumed by the linker. Each entry carries a
source-root-relative logical `path` and the complete `artifact_hex` of that binary input.
Both fields use lowercase hexadecimal for bytes. The list is sorted by path and empty when
there are no binary inputs. The verifier does not reopen those files to construct the report.
Consumers must check the comparison status separately and verify each imported contract's
own report to cover its implementation and further dependencies.

### 7.1 Prepared-call execution gas

Both `koto verify` and `koto build` accept one of two mutually exclusive gas limits.
Either implies `--bytecode`. The checker operates on the exact admitted root image and
checks every public entry under the non-ZK `C10_ABI_V1`, `C10_RUNTIME_LIFECYCLE`
or `C10_AXT_PAIR` profile.

| Option | Report checker and scope | Guarantee for a prepared root call |
| --- | --- | --- |
| `--max-ivm-gas N` | `ivm-gas`, `prepared_root_execution` | At most N gas for all outcomes, including traps. |
| `--max-ivm-return-gas N` | `ivm-return-gas`, `prepared_root_return` | At most N gas consumed after refunds if the root returns normally, including a returned `Err`. Traps and peak reservations are excluded. |

The checker records `scope`, `outcomes`, `limit`, the admitted policy's
`schedule_hash` from `ivm::gas::schedule_hash_for_policy`, the named
[prepared-call inputs](../crates/ivm/src/gas/prepared.rs) and `pricing_hash`.
The paired AXT policy has a distinct schedule. All three profiles use
the same base C10 schedule for the prepared pricing digest. The 51 named inputs include native transfer, registration,
trigger, unregistration and metadata charges, the canonical JSON byte limit,
memory dimensions, argument decoding, table and record limits, state scan and codec bounds,
numeric frame widths, utility costs and the epoch seed quote. Compute Iroha
Hash over the ASCII domain `kotodama-prepared-pricing-v1`, one zero byte and
the raw 32 bytes of `ivm::gas::schedule_hash()`, followed by one record per input in the exact
order returned by `ivm::gas::prepared::inputs()`. Each record contains the
ASCII field name, one zero byte and a little-endian u64 value. Append
the ASCII label `numeric_pow10_bit_lengths`, one zero byte and the 57
bit lengths of 10^0 through 10^56 as little-endian u16 values in exponent
order. JSON object iteration order is irrelevant. The release check independently reconstructs
the digest from reviewed values and requires the same digest from the ledger
test. This report identity leaves the selected schedule unchanged. Consumers
must still verify the profile, compiler, source, image and complete report.
For example, the bytecode and schemas determine the actual frame widths,
literal prices and event bounds. The static price digest alone cannot
authenticate these choices.

Each entry has either an `upper_bound`
with status `checked` or `over_budget`, or status `unsupported` with a reason. The checker
can overestimate costs and include infeasible paths. Failure sets `proved` to false,
withholds requested artifact bytes and exits nonzero. Builds reject an unestablished
bound with `E_GAS_BOUND` before publication.

The checker in `kotodama_toolchain/src/bin/koto/gas.rs` charges each word using
`ivm::gas::cost_of` and adds the largest successor cost. Both branch arms must have
bounds. The production host stops at `EXIT`, `ABORT` and `CONTRACT_ABORT`.
The checker includes the opcode and host quote at each such site without
requiring a following word. Other edges into the following code still need
bounds. A direct call to a declared callable adds its frame, table validation and
body cost on every invocation, followed by the continuation. This relies on strict
return integrity. Acyclic backward jumps are allowed. Cycles are rejected except for
the following checked loop shapes.

A counted loop starts at literal zero and compares the saved integer with a
nonnegative literal N. Each successful backedge must advance it by one.
The checker traces the sole index write through uninterrupted zero-immediate
register copies to a trapping integer add. It excludes the zero, link,
host argument and reserved registers from the saved index. The body may
use numeric calls, input publication and scoped transfers. Each iteration
pays every quote, including each publication and transfer. A transfer quote
establishes no claim about authorization, available funds or settlement.

The only allowed branch in that body goes directly to the guard's exit.
A break can precede or follow the increment. It costs at most the full
iteration. The unconditional backedge can precede other blocks that the
exit skips. Paths entering those blocks must pay their separate prices.
The checker counts N full iterations and the final test, then charges the
continuation once. Alternate entries, other index writes, stores, calls
to other functions and nested loops preclude this summary.

Normal-return checking also recognizes the compiler's raw page-unpacking
loop. It follows the successful scan count from r12 through register copies,
checks the zero index and unit step, and excludes writes to those registers
except the final add and copy. The only admitted host calls in the body are
key extraction, state encoding and decoding, path construction and state
read. They preserve the ranking registers. Stores cannot alter the rank.
The checker charges up to 64 iterations plus the final comparison. It uses a
smaller literal request only when the register assignment dominates the scan,
including both paths around optional cursor publication. This reduction
applies to unpacking. The scan itself can still examine 64 tombstones.

A separate normal-return bound covers straight-line reductions with a
`BGE` exit guard, an unconditional backedge and at least one trapping
`INT_ADD` per iteration. Only immediate addition, word addition and
multiplication, literal loads and 64-bit loads may accompany the additions.
Each call must directly follow the assignment of zero to the failure-mode
register. A successful addition publishes a fresh integer envelope. Neither
the input nor the heap cursor can rewind in this subset. For k additions,
at most ⌊(65,536 + 1,048,576) / (39 × k)⌋ complete iterations fit. The
checker includes the last guard. It never trusts a guest list length as a
trip count. Status-mode errors can continue without allocating and are
excluded.

Alternate entries and unrecognized control flow, recursion, other indirect transfers,
invalid edges, missing prices and overflow prevent a bound.

The root also pays for its frame, result-table reservation and validation of both
tables. Products sum their components, sums take the largest active arm, and lists
repeat the complete element cost at capacity. Pointer validation can debit the
envelope length before rejecting a malformed value. The checker therefore allows
a whole owned memory region even for an integer. Bounds can substantially exceed
ordinary execution costs.

V1 numeric operations use the staged frame, validation, arithmetic, normalization
and output charges in `ivm::numeric_gas`. The bounds use maximum intermediate limb
widths and enumerate dividend and divisor widths because division work need not
increase with divisor length. Exact decimal division allows two Euclidean steps
per bit, one factor removal per bit, and the final probes and divisions. Other
covered charges include constant allocations and heap growth, pointer transport
and comparison, Norito byte normalization, input publication, output commitment,
debug and abort operations, time and height, state path
construction, presence, length, deletion and writes, scoped transfer queuing and
transfer batch begin/end. Page key lookup uses the page, map name and key caps.
The epoch seed quote covers both presence and absence. The checker uses the
production host's bounded quotes.

For 52 instruction-producing C10 calls the bound includes the full conservative
reservation. It counts all six public argument registers at the largest owned
envelope size, including aliases, and both response regions at their schedule
multipliers. A scoped transfer and transfer batch begin/end keep their exact
quotes. The checker uses a closed list because the Core host overrides some
registry entries by reserving the whole remaining budget. Subscription and
account recovery calls are examples of those overrides.

For a normal return only, the checker can use the post-refund charges below.
Each bound excludes the separately charged `SCALL` instruction. A returned
`Err` can discard queued effects without refunding their measured work.

| C10 operations | Maximum host gas on return |
|---|---:|
| Transfer availability, daily transfer limit, holding limit, recovery proposal, approval or cancellation, and execution depth | 128 each |
| Recovery finalization, including the record read | 32,896 |
| NFT creation for at most 256 recipients, with registration and transfer per recipient | 97,280 |
| AXT touch, including the optional manifest | 2,097,168 |
| Data space proof verification | 1,048,640 |
| AXT anchored spend staging | 1,048,592 |
| Account alias resolution, parameter lookup and contract instance lookup, each a single result | 2,098,402 each |
| Subscription billing, including optional payment and renewal | 2,097,860 |
| Subscription usage, including one state write | 1,048,640 |

These 17 operations still have no input-independent peak bound.
AXT commit remains unsupported.

The [Core return proof](../formal/lean/Kotodama/CoreReturn.lean) assumes
the selected C10 or lifecycle handler, accurate measurements and retained
effects. It counts complete NFT registration and transfer pairs and
charges each AXT argument even when pointers alias. Each singular result
pays for one item and its serialized bytes. In a one-MiB envelope a
seven-byte header and 32-byte digest leave at most 1,048,537 payload bytes.
The conservative table maxima need not be encodable.

The [ordered return proof](../formal/lean/Kotodama/ReturnBudget.lean)
includes billing and usage. Assume the specified successful replies,
public registers, healthy preparation and logging and no intervening
debits. The empty trace needs zero gas. Given a measured debit `d`, a
preparation minimum `m` and a suffix requirement `r`, the step needs
`5 + max(m, d + r)` before SCALL. After the five-unit opcode, preparation
reserves the remainder once it reaches 1 for ordinary direct calls, 1,000
for the three singular lookups or 4,096 for subscriptions. Two skipped
bills need 4,256 gas and spend 310 including both opcodes. This threshold
assumes the supplied trace. It cannot predict the chosen branches or
establish a normal return or settlement.

Subscription billing and usage update bounded NFT metadata. A valid input
can grow beyond the document limit. For the unselected Oracle profile,
Core serializes each new state and invoice using the checked Norito writer.
A completed document violation traps with `NoritoInvalid`. A local resource
refusal defers execution without a completed verdict. Either error discards
the instructions staged by that syscall and preserves the previous queue.
The selected C10 and lifecycle definitions still use a constructor that can
panic on either failure. Changing those definitions requires a governed
replacement.

The [selected-profile return proof](../formal/lean/Kotodama/SubscriptionReturn.lean)
assumes successful construction of each final canonical document, faithful
branch selection, successful queue retention and accurate meter readback.
It bounds the charge after refund. Core requires at least 4,096 gas after
the opcode and reserves the entire available balance. A successful call
retains only the measured effect charges. In the two tracked trigger
images the frame and instructions add 41, giving bounds of 2,097,901 for
billing and 1,048,681 for usage. Neither bound guarantees sufficient peak
funding, successful serialization, recovery from a panic or ledger settlement.

The separate [subscription model](../formal/lean/Kotodama/SubscriptionBudget.lean)
checks the attempted instruction charges for that Oracle candidate.
A write costs 64 plus the final canonical JSON length in bytes. A bill
writes state and invoice and unregisters the trigger. It adds 180 for a
funded nonzero payment and 250 for renewal. Given both document limits,
the attempted charge is at most 2,097,860. With healthy output retention
and successful host checks, execution after the opcode needs the larger
of 4,096 and the attempted charge. A successful call refunds all excess.
An underfunded preflight consumes the reserve and discards the staged
instructions. Core checks a sticky output failure before the action
result and gas preflight. On failure the stage guard restores the exact
pre-call queue, discarding even writes retained before the failure.
The sticky fault prevents export. The proof assumes append-only effects,
faithful host decisions, prices and counter restoration. It excludes
panic unwind, authorization, calendar arithmetic and settlement.

The [subscription entry guard](../formal/lean/Kotodama/SubscriptionEntry.lean) covers
the case where output measurement or queue reservation has already failed.
It assumes admitted Oracle reserved dispatch, successful privacy and
register-log setup and restoration, no initial reserve and no other gas
movements. Below the 4,096 minimum, Core preparation traps before dispatch
and leaves the post-opcode balance unchanged. Once funded, the guard checks measurement
before item and byte limits. Invalid measurements and exceeded limits trap
without a refund. An incomplete measurement or local decode refusal defers
execution. The internal balance and reserve both reach zero on this path,
but there is no completed gas or fee verdict. Once funded, the guard
preserves the specific failure, including which resource exceeded its limit.
The prior queue cannot appear in certified execution artifacts. Core can
still drain it for diagnostics after deterministic budget violations. The
model assumes the supplied prior failure and excludes unwind recovery.

<a id="reserved-dispatch"></a>
**Reserved dispatch.** The [IVM model](../formal/lean/Kotodama/Dispatch.lean)
starts with the post-SCALL balance v and an empty reserve after admission.
The quote q is immutable. Preparation can fail before any debit. An
unmetered preparation error leaves v unchanged. A metered preparation
trap charges its stated cost only if the balance and debit recorder allow
the debit. Insufficient gas takes precedence over a recorder failure.

Once q has been debited, a successful or explicitly metered result with
cost a at most q leaves v − a. A final output privacy failure preserves
that refund. An unmetered host error or a failure isolating or restoring
the execution log leaves v − q. If restoration fails, a prior host
deferral retains its original cause. An overrun clears the internal balance
and defers execution. A local refusal has no completed gas or fee verdict.

The model takes privacy decisions, recorder and log outcomes and callback
replies as inputs. It assumes side-effect-free preparation, no independent
gas movement and successful cleanup. With panic unwinding enabled, a
callback unwind restores the saved output registers, clears the reserve
and resumes the panic. The model excludes process abort, rollback of
unrelated effects, publication and ledger settlement.

**Caller-dependent traces.** The [finite trace model](../formal/lean/Kotodama/TraceBudget.lean)
starts at the lesser of the signed gas budget and the block work allowance.
It includes the five-unit instruction charge before each reserved dispatch,
then passes only the post-refund balance to the next event. A trap ends the
trace. A local failure has no row, even after earlier successful calls.
A business row requires a successful trace, successful publication and no
abandonment. For a funded row with a positive charge, the receipt basis
equals the block increment. Adding the priced unused signed allowance to
the charge recovers the price at the signed ceiling, including controller gas.

These statements assume a faithful finite sequence of atomic debits,
the dispatch hypotheses above and the [direct fee assumptions](../formal/lean/Kotodama/DirectBudget.lean).
Each nested cost belongs to exactly one callback. Host measurements,
physical rollback, termination and finality require separate evidence.
If a reachable prefix leaves enough to reserve all remaining gas, an
unmetered body trap can consume the full effective budget. An explicit
zero charge for that same trap refunds the reserve. A caller-dependent
bound cannot justify an input-independent `--max-ivm-gas` certificate.

**Oracle queues that reserve the remaining gas.** In the
[Oracle trace model](../formal/lean/Kotodama/OracleTrace.lean),
`dynamic_step` accounts for the five-unit SCALL before Core checks
its minimum. Batch application and controlled lock opening need 16
remaining units. Asset controls and account recovery need one.
Below that minimum, preparation leaves the post-opcode balance intact.
Once admitted, Core rejects a decoded empty batch and consumes the reserve.
A valid request that exceeds its reserve also consumes it. On success
the callback pays only the measured debit, including the full custody
TLV for lock opening. For a two-leg batch a budget of 20 leaves 15,
21 leaves zero on rejection and 365 pays for both legs exactly.
The result assumes public decoded requests, healthy dispatch, correct
native charges and lengths, no open transfer batch and no independent
failure. It does not cover other profiles or establish ledger settlement.

**Oracle native price records.** The [record proof](../formal/lean/Kotodama/NativeQueue.lean)
connects the base, argument register and per-byte rate of each formula-18
row to the quote. The formal workflow compares all 51 rows against the
compiled candidate registry, in numeric ABI order. After a successful
lookup, a zero document pointer contributes no bytes. Flat-price document
calls refund the full byte reserve on success. A metadata write retains
only its canonical stored bytes in addition to the base. A Boolean write
costs 68 or 69. NFT minting costs 200 plus 180 only for a separate transfer.
The proof assumes the host reports the right payload lengths, the stored
metadata fits its envelope, the branch is correct and the meter returns
the sum of the queued instruction prices. Dynamic queues use separate rules.

**Ordered Oracle queues.** For a fixed sequence of successful formula-18
callbacks, let `q` be the current quote and `a` the sum of the prices of
the actual instructions in its queue. The [Oracle trace proof](../formal/lean/Kotodama/OracleTrace.lean)
gives the exact initial threshold `5 + max(q, a + threshold(rest))` and the
net debit `5 + a + debit(rest)`. Both functions return zero on an empty list.
A mint for the current owner followed by enabling a toggle needs 385 and
spends 278. Reversing those calls needs 458 and spends the same amount.
A shorter budget can pay the SCALL and then fail the quote without running
the body. After a funded prefix, a metered body trap keeps its charge,
including an explicit zero. An unmetered trap keeps the full reservation.
A host deferral or an above-quote reply produces no fee row.

This result assumes the supplied argument lengths, conditional transfers
and callback meters, public dispatch with healthy logging and capture, and
the direct fee assumptions above. The ceiling identity prices unused gas.
It does not establish a monetary transfer, selection of the Oracle profile,
measurement by the Rust host or the set of traces a contract can reach.
The [Core probe](../crates/iroha_core/src/smartcontracts/ivm/host/oracle_gas_tests.rs)
uses two one-gas moves between callbacks. After the root prologue its
thresholds are 385 and 460 respectively. The first order can pay for both
moves out of the unused mint reservation. The second must pay them before
reserving the mint. The protected return is measured separately.

**Interleaved native calls.** In the same model, `Mixed.success_iff`
covers any finite sequence of ordinary debits, formula-18 calls and
whole-balance native queues. For an action with entry requirement `q`
and successful charge `a`, its path needs `max(q, a + peak(rest))`.
An ordinary debit has equal requirement and charge. Each call includes
one five-gas opcode. A dynamic queue needs the larger of its preparation
minimum and its measured charge after that opcode. An empty batch can
never succeed. The threshold calculation uses natural numbers, so a peak
above the machine ceiling has no admissible opening balance.

`Mixed.first_failure` identifies a funded prefix and the first failed
action. `Mixed.rejection` excludes every later event from the projected
charge. An unaffordable plain debit or opcode leaves the balance unchanged.
An unaffordable quote or preparation floor keeps only the opcode charge.
After entry, a failed dynamic preflight or empty batch consumes the reserve.
`Mixed.receipt` adds the controller charge once on success. These statements
inherit the dispatch, decoding, branch, metering and direct fee assumptions
above. They describe one supplied path and its fee projection.

**Oracle subscriptions in a trace.** The same mixed-path results include
the staged billing and usage actions above. For a measured queue price
`a`, `subscription_step` gives a threshold of `5 + max(4096, a)` and a
successful debit of `5 + a`. After preparation, `subscription_stage` proves
the VM and staging models agree on the verdict and balance. Only a funded
queue selected for publication contributes new instructions. For a 3,840-byte
usage write followed by a single transfer batch, the path needs 4,101 gas
and spends 4,094. Reversing the order raises the threshold to 4,286.

After a successful prefix leaves at least 4,101 gas, `subscription_error`
covers a checked document error after any staged prefix, even a payment.
`subscription_sticky` covers the first failed output reservation regardless
of whether the full queue would have been affordable. Both restore the
pre-call instruction list. A sticky failure also prevents export. A completed
error exhausts the balance and passes the effective VM limit to the direct
rejection rule. A local refusal yields no row. Later events affect neither
result. This projection assumes faithful host decisions, lengths, measurement,
error classification and counter restoration. It excludes panic unwind,
selected-profile behavior and actual ledger settlement.

A mint for the current owner, two one-gas moves and a single transfer
batch need 392 gas and spend 392. Starting with the batch raises the peak
to 572. The mint refunds 180 after the last reservation. At 571 the mint
cannot reserve 380 after its opcode and leaves 379. These figures exclude
the root setup and protected return.
The [acceptance driver](../scripts/qualify_kotodama.py) requires the exact
Core mixed-queue case in addition to discovering the full Oracle gas module.
A missing case, a renamed case or a matching suffix in another module fails
qualification even if every other selected test passes.

**Return from mint and enable.** For both orders, `restaged_balance` gives the outcome and remaining gas
for every opening balance within the cap. A balance below five cannot
pay for the first opcode. Starting with enable, 5 through 73 pay only
for that opcode. At 74 the first move spends the last unit. From 75
through 79 both moves finish and the mint opcode cannot run. From 80
through 459 the mint opcode runs but its reservation fails. Starting
with mint, 5 through 384 pay only for the opcode. Either successful
body spends 280, including the two moves. These results assume the
specified replies whenever a callback runs.

For either underfunded order, `restaged_rejection` carries the cost of a
successful opening into the direct rejection rule. With enable first, the
body adds 74 gas at an opening balance of 74 and 75 gas at balances of 75
through 79. The trap prevents the protected return and any later work.
The direct fee model accounts for controller gas separately.

For a successful opening that leaves `v` gas, `restaged_return` includes
the protected return as a list of ordinary debits in execution order.
If they sum to `s`, the trace succeeds exactly when
`v ≥ max(peak, 280 + s)`, where the body peak is 385 or 460. The VM leaves
`v - 280 - s`. With fitting output and no local abandonment, the direct
row counts opening work, 280, `s` and controller gas once each. If the body
succeeds but the return runs short, the first unaffordable debit traps
without consuming the remaining gas. The rejection rule sees opening work,
280 and only the completed return debits. These results assume no other
return fault or reservation.

The Core fixture's eight return instructions cost 15. Checking the Unit node
and result word costs another 1 and 8. With this 24-gas return, either body
peak leaves enough to finish. The short-return result covers longer
postludes under the same assumptions.

The [qualification script](../scripts/qualify_kotodama.py) requires every
test in the [Core Oracle gas module](../crates/iroha_core/src/smartcontracts/ivm/host/oracle_gas_tests.rs),
the Oracle admission, reading and setup checks, and the formal workflow's
installed and Oracle pricing tests. These include all eight installed
schedule mutation tests, the prepared-call bounds and the Lean export
collision checks. The script also runs new cases that match the same module
filters. Every individually named filter has a required, fully qualified
test name. A longer name or a case in another module cannot replace it.
The [formal workflow](../.github/workflows/formal_lean.yml) replays the
Oracle gas, queue and subscription fixtures by exact name and checks for
one successful result per case.

The native queue probe compares all 68 input variants with the expected
ordered instructions, frame and authority, including recovery approval
and cancellation at the same price. The controlled lock probe checks the
opening and the custody account returned for the submitted key. Each
ledger query number runs through direct dispatch and SCALL. The tests
compare the response to a separate ledger query, check the net charge
and require an unmetered continuation failure to retain its reservation.
The host tests also include lightweight dispatch, preparation and codec
checks. These have narrower scope than a successful ledger execution.

JSON and schema operations with bounded responses use their codec input and
output caps. A JSON-valued lookup allows a complete pointer region for both
the input object and its returned value. All JSON getters include the extra
16 response bytes. The dynamic JSON builder still reserves remaining gas.
AXT begin and SoraCloud requests use one bounded payload. The three Merkle
path operations have at most 64 levels, and private numeric commitment has
a fixed host quote. A gas price does not grant permission to execute a call.

For the forwarded hash, signature and SM operations the bound charges each
priced input up to the largest owned envelope, including repeated pointers.
VRF verification uses the payload and batch caps from the V1 decoder.
Only the normal-return checker can use the heap ceiling for a dynamic
allocation or growth request. On a trap the reservation can reflect a
request larger than the heap, so the all-outcomes checker requires the
requested extent itself to be proved.

A state read or typed state codec can reserve all remaining gas and keep it on
error. Only the normal-return checker accepts these operations. It charges
`STATE_GET` at the V1 path and value caps. For `STATE_VALUE_ENCODE` and
`STATE_VALUE_DECODE` it requires an unskippable literal schema. It accounts for
the schema, table, record, embedded pointer envelopes and separate sum and list
allocations, including repeated aliases at list capacity.

For authority and contract subject reads, the fixed account commitment
gives Core an exact Norito length before reservation. An absent subject
traps before reservation. A contract address is absent or a fixed-length
V1 literal. One whole VM region therefore covers the preflight and the
return for each of these reads. The chain and entrypoint strings have this
bound only after successful publication.

The V1 state scan bound in `ivm::state_scan` includes both
cursors, the map path, schema, instance, bounded response and up to 64
canonical physical keys, including tombstones. Event capture uses the most
expensive admitted payload declaration. It charges the canonical schema,
one visit per node with the larger sum arm and full list capacity, and the
record cap for all retained pointer envelopes when a pointer is possible.
It assumes the production host authenticates the event schema against the
checked image. These operations can retain
the reserve on failure. Unbounded state counts, calls to other contracts and
other unpriced syscalls remain unsupported. The Oracle candidate's native
reservation checks are separate from this C10 proof.

The [state read model](../formal/lean/Kotodama/StateRead/Budget.lean)
assumes an admitted Core call, a stable snapshot and a faithful path frame.
Let p be the encoded path payload length and v the validated value length.
With the modeled eight-byte alignment, p is at most 16,439. A successful
`STATE_GET` costs 16 + p + v for a present value, or 16 + p for absence.
The 524,288-byte value limit gives a host bound of 540,743. SCALL costs
another 5. An unmetered error after reservation can spend the entire
remaining balance.

For `STATE_COUNT`, a bound of n merged physical visits and at most 16,384
bytes per physical key gives a host bound of 16,455 + 16,385 × n. The
result can be zero even after many visits. The scan page limit does not
bound this traversal. The model assumes correct merge order, visibility,
physical lengths and termination.

The [access log](../formal/lean/Kotodama/StateRead/AccessLog.lean) can
reject a read after a tentative register write. The
[error routes](../formal/lean/Kotodama/StateRead.lean) condition on the
supplied prepass, executor and child outcomes. A failed dynamic access
prepass falls back to global conflicts. A trap prevents a child return or
successful artifact publication. The model does not make a failure in
the prepass an execution-time rejection.

A raw `DECODE_ARGUMENT_RECORD` uses the decoder's full reservation on either
scope. On normal return, `BLOB_CONCAT` charges the utility base plus twice
the combined byte length, and `UTF8_VALIDATE` charges the base plus the input
length. Each length is capped at 1,048,537 bytes. The roots and vote tally
queries count both the request and response at the largest region size.
All four reserve the available balance and remain unsupported for traps.
For `VALUE_ENCODE` and `VALUE_TO_STRING`, normal return additionally requires
a dominating public value schema literal for the checker. The estimate adds
the utility base, schema input bytes, the full capture cost including its
canonical schema and repeated pointer charges, and up to 1,048,537 output
bytes. The state codec and public value codec use separate price tables.

Each priced entry also records `argument_record_upper_bound` separately.
A parameterless entry needs no argument record. For one schema-bound record
the ceiling of 3,465,034 gas includes the 32-unit base, up to 1 MiB of record,
64 KiB of schema, a second record-sized allowance for copies, at most seven
padding bytes per embedded 39-byte envelope, 8,192 aligned table words and
up to 1 MiB of raw heap. Preflight rejects plans exceeding their schema bound.
Use checked addition to include this separate ceiling once per invocation.
It does not cover translating JSON or acquiring the record from storage.

The [installation model](../formal/lean/Kotodama/ArgumentInstall.lean)
extends the [direct-call model](../formal/lean/Kotodama/DirectBudget.lean)
to the preflight before materialization. A valid result table has 1–8,192
words. Installation consumes the matching decode prepayment before attempting
the separate eight-gas-per-word debit. A shortfall leaves the remaining balance
intact and the prepayment consumed. An ensuing capacity trap retains both
debits in the VM. Each envelope goes to aligned INPUT if it fits. Otherwise
it consumes its aligned length in HEAP and leaves the INPUT cursor unchanged.
The capacity test includes the existing heap, aggregates, both tables and
all spills. The proof assumes a validated plan, the same envelope order,
successful local allocation and recording, and no independent debits.
Matching prepaid gas alone does not authenticate the plan. These VM balances
do not determine the eventual ledger fee.

Both command-line limits start after argument acquisition, decoding and preparation.
Admission, result serialization, transaction fees and settlement of queued effects
are outside the bound. Neither checker establishes successful completion, sufficient
memory or liveness. A normal-return bound alone cannot determine a sufficient gas
limit for execution. These checks are independent of kernel and Lean certificates
and assume the matching IVM and production host metering rules.

The separate [Lean call budget model](../formal/lean/Kotodama/CallBudget.lean)
starts after the SCALL debit and fixed descriptor checks. For a fixed successful
call chain ending in native queues, it proves the necessary and sufficient peak
and the exact net debit. It assumes authenticated dispatch, measured byte counts,
schema visits and child costs, no hidden intermediate peaks or independent
parent debits, faithful error classification and working journal restoration.
A failed return copy retains the funded quote. Views and returned errors retain
reads while rolling back child writes and queued instructions. The Oracle
candidate requires 16 gas before dispatch. Installed C10 and lifecycle profiles
can reserve 1–15 and encounter a local quote overrun on a 16-gas depth refusal.
These conditional results leave Rust refinement, ledger publication, fees
and general cross-contract bounds outside the proof.

The [observer model](../formal/lean/Kotodama/ObserverBudget.lean)
starts after the opcode and dispatch checks. A completed public read reserves
all positive remaining gas. Success refunds the difference from the saturated
registry charge. The trigger defaults cost 55 plus the payload length, assuming
the four-byte length, seven-byte header including that length, 32-byte digest
and successful encoding. An arbitrary registry price needs its own bound.
An execution summary with a 467-byte encoding costs 595 plus twice the sum of
six event counts, capped at the unsigned 64-bit maximum. Even one extra event
can exceed an unsaturated quote. Quote equality requires stable counts and
encoded lengths. The proof also characterizes the [reserve minimum discrepancy](runtime/ivm_host_profiles.md)
in the installed definitions.

The [query model](../formal/lean/Kotodama/QueryBudget.lean) separates
the item budget, offset, measured source and response bytes, and any
additional publication charge. It assumes complete measurements, the
specified encodings and the host outcome. Under the model’s global asset,
quantity and response constraints the balance charge is at most 2,722 gas,
or 2,588 for synthetic zero, excluding the opcode. These conditional results
do not establish arbitrary query bounds, permission checks, iterator
completeness or sufficient memory.

The [path model](../formal/lean/Kotodama/FlowBudget.lean) uses the
postorder equations in `koto/gas.rs`. A branch takes the larger price.
The call site covers entry and result validation. The model charges
the latter after the child returns. A child trap skips that check.
A result check that fails pays its measured charge and suppresses
the continuation. The same split applies to the root frame, with
host result allocation counted once in the prefix. The model proves
that the exact peak funds every reservation and that per-step refunds
leave the starting balance less actual spend. It relates a validated
argument plan, result allocation and finite path to the direct fee basis.
The model assumes faithful decoding, bounded summaries for counted loops
and scans, and local bounds on the actual reservation for each step.
For normal-return prices that bound only net charges, `returned_net`
requires a successful run on the original meter. For example,
`BLOB_CONCAT` and `UTF8_VALIDATE` may reserve all available gas before
refunding the excess. Their returned prices do not establish sufficient
starting gas or cover traps. The fee identity alone cannot establish
collection or final settlement.

The [two-guard replay](../formal/lean/Kotodama/GuardedFlow.lean) reconstructs
the control flow of one emitted contract with two private calls. The Rust
test `terminal_abort_tail_shared_by_two_guards_has_a_checked_gas_limit`
checks all 100 words and suffix prices against the [shared table](../formal/lean/Kotodama/GuardedWords.lean).
Lean checks each dependency and price, including both caller continuations
and a shared terminal abort. The prepared execution bound of 7,355,221
assumes matching frame sizes, the stated local price ceilings and a faithful
trace. The separate argument-record allowance is 3,465,034. This finite
example does not prove general compiler correctness.

The [loop model](../formal/lean/Kotodama/LoopBudget.lean) derives bounds
for finite prefixes, early failure and completed iterations from a fixed
limit, single entry at zero, preservation of the ranking registers, checked
progress on every successful backedge and locally bounded work. Its cost
includes the final test. The Rust recognizers must establish those hypotheses
from admitted instructions. [Counter progress](../formal/lean/Kotodama/LoopProgress.lean)
covers the reverse register trace, early breaks, skipped blocks and the
shared continuation given faithful register and branch semantics.
The [counted budget](../formal/lean/Kotodama/CountedBudget.lean) derives
the saved register range, zero initialization, one incoming backedge,
absence of direct side entries and the common exit from the projected
Rust scan. The projected increment guard supplies the five setup words
for trapping addition by one and the reverse copy trace to its result.
Given a successful call, the saved counter advances once. This assumes
faithful decoding, complete direct edges, no indirect entry and a body
split at its sole counter write. The other operations must preserve the
counter and its represented integer.
A break reaches the common exit before exhaustion. With successful tests
and either a successful break or a complete iteration at each smaller
index, an exiting visit exists. Given a checked quote and a closed price
graph within the gas ceiling, replay from full funding deducts the
visit's spend and the continuation's spend once each. The continuation
can still trap. Local price coverage and host effects remain assumptions.
[Reduction costs](../formal/lean/Kotodama/ReductionBudget.lean) assume
fresh publication, monotone cursors and locally bounded debits. A price
justified only for normal returns gives no reservation or trap guarantee.

## 8. Ledger operations

The principal effects the verifier gives to `ledger::…` operations are those of the corresponding
instruction models in `formal/lean/Iroha/Isi`: a transfer moves exactly its amount between two
balances of one definition and leaves every other balance and every total unchanged; a mint adds its
amount to one balance and to the total; a burn removes it from both; an NFT transfer changes one
owner. Asset definition registration leaves balances, totals and NFT ownership unchanged.
The IVM registration syscall requests a global definition. Only a committed
registration establishes the projected policy, and only for the named definition.
Registration does not establish a zero entry balance in the projection.
See `LifecycleDefinition.ordinary_conserves` and
`LifecycleDefinition.direct_conserves` for the Lean balance and supply results.
Metadata, role, permission, transfer-control and trigger-enablement operations move no value.
Every other operation makes the effect ledger arbitrary.

Before enqueueing a transfer, CoreHost looks up the definition in the most recent
queued registration or unregistration for that identifier, falling back to the
query snapshot. An absent definition traps, as does a restricted definition
without an explicit `dataspace:`. The source verifier tracks this synchronous
lookup separately from settlement. A preceding registration with a valid literal
display name can discharge the `#[verified]` scope obligation for that identifier.
An arbitrary definition remains unresolved even when a data space is supplied.
An unregistration removes the evidence, and effects with unknown definition
changes invalidate it. A returned outer error rolls back queued changes, but
the scope check must still succeed on the path to the error. This model assumes
an ordinary on-chain invocation with its query snapshot attached.

The conformance vectors of `formal/lean/vectors` (`formal/lean/README.md`) also replay these models
against their Rust handlers:
- numeric mint, burn and transfer, and NFT transfer;
- asset and NFT metadata;
- transfer availability, blacklist, outbound limits and holding limit;
- direct permission grants and revocations, and role grants and revocations.

On each listed world, the handler executed through the executor either refuses with the model's
class or leaves exactly the model's balances, totals, accounts, owners, metadata, controls,
permissions and memberships, and changes no other balance or total. Vectors test those inputs; they
do not prove that a handler refines its model.

### 8.1 Explicit fee and settlement scenarios

An `ensures` clause may calculate a global balance or supply for one explicit burn,
following the charge ordering in the [Nexus fee model](nexus_fee_model.md#reservations-and-settlement).

- `settlement::balance(account: a, payer: p, asset_definition: d, fee_asset: f, applied: ok, charge: q)`
  starts with the projected balance if `ok` holds and the entry balance otherwise.
  It subtracts `q` exactly when `a == p && d == f`.
- `settlement::total_supply(asset_definition: d, fee_asset: f, applied: ok, charge: q)`
  chooses the corresponding supply and subtracts `q` exactly when `d == f`.

The payer can be the authority or the actual sponsor vault. The charge is the
actual quantity burned. A charged rejection uses `applied: false` with the actual
charge. A refusal without a charge uses the same branch with zero. A returned outer
error already restores the entry ledger. The projection is relative to this invocation
and excludes intervening work. The prover omits success-only settlement premises
when checking these clauses, including any assumption that the payer had funds.

The inputs are explicit, so a contract can quantify over charges or state bounds on
them. The expressions cannot predict the outcome, authenticate the actual receipt or
derive the fee schedule. Partition-specific fee routing, additional admission transfers
and triggers require separate accounting. Arithmetic in these scenarios is mathematical
and may expose a deficit. No scenario authorizes an overdraft.

For an actual direct payment, the [Core settlement audit](kotodama_settlement.md)
checks the signed input, deployed image, sealed result, physical balances,
supply and fee funding against independently specified expectations. Its inputs
must come from authenticated execution or replay. A successful audit of a
charged rejection confirms rollback and the fee, not transfer of the principal.

For a single pending payment, the [finite retry theorem](kotodama_liveness.md#finite-retry-funding)
combines checked progress and measured dispatch with an opening fee budget.
A VM trap skips application. After a successful return, the host can still
reject a queued instruction and roll back the payment while retaining a fee
for completed work. The fee also includes controller writes reserved before
the failure. Those writes consume the unused part of the signed gas limit.
The authority's first-use record is priced separately. The model distinguishes
both paths from output overflow. It assumes faithful record costs and order,
an accurate application verdict, ordered ledger correspondence and
certified service. Its full signed-limit funding rule is conservative. Core
checks the computed fee bound against spendable funds at admission.
The source checker supplies neither a retry deadline nor an inclusion proof.

## 9. Trust boundary

An invariant proof applies after successful activation in its checked scope. For replacement,
match the predecessor code hash, the compared replacement image and the actual instance's
lifecycle. The upgrade check rejects identical code because it cannot stage a migration. The
layout check requires a hook for added scalar fields. Activation still enforces their presence.
The offline checks do not authenticate the instance's history. Node admission checks the deployed
artifacts and lifecycle rules independently and does not require this proof report. A fresh-only
proof cannot establish an invariant for an instance that retained prior state.

A proved report means: the kernel accepted a certificate for every obligation generated from this
source. It relies on the obligation generator (`kotodama_lang::verify`), on the kernel, on the
ledger-operation effects of section 8 describing the deployed executor, and on the compiler
producing bytecode that implements the source. It does not rely on the search, on Lean, or on
anything a contract author wrote. It says nothing about fees, availability, key custody, the
soundness of cryptography, or properties nobody specified.

The use of a callee's clauses also relies on the callee's own proof and trust boundary, which the
report lists as an assumption: its instances were deployed with the code its source compiles to or
upgraded by a proved `kaizen`, and, unless its bytecode was compared, its compiler output
implements its source.

### 9.1 Bytecode correspondence (Level 3)

`koto verify --bytecode` replaces the trust in the compiler by a check of its output: translation
validation of the admitted artifact against the typed source. It is listed as a separate checker and
never implied by the others; a specification proved without it is a statement about the source.

The artifact is decoded after the ordinary admission check; nothing of the compiler's own
bookkeeping is used. Starting at the root of each public function, its bytecode is executed
symbolically with the same symbolic arguments and durable state as the source, laid out as the
authenticated callable schemas say. Addresses are concrete offsets inside separate regions (frames,
argument and result tables, allocations, literals); a typed pointer denotes the same symbolic value
as in the source execution. Calls, frames, result tables and return addresses follow the protected
calling convention, including its checks. Every path is followed to a return, a nominal rejection or
a trap. Exact source execution unrolls loops and unfolds private functions, with the separately
checked private-call rule below for large callers. No source clauses or invariants justify an
execution step. The kernel proves the following properties for every path.

| Title | Meaning |
| --- | --- |
| the bytecode returns wherever the source returns | no trap, rejection or conditional fault of the bytecode is reachable where the source succeeds |
| the bytecode returns only where the source returns | where the bytecode returns, no `require`, `expect` or checked operation of the source fails |
| the bytecode rejects with the error of the source | nominal rejections have the same error type and code, and a fault stands for a fault |
| the result is the source result | the decoded result table is the returned value |
| `x` is left as the source leaves it | equality of every durable scalar, each map's membership and values at an arbitrary key, and its scan positions at return |
| the queued ledger effects are those of the source | the same sequence of instructions and events, with the same arguments |
| every number the bytecode uses as a machine word is enumerated | no input reaches the path a split on a number leaves out (only when there is one) |

Kind, authorization, triggers, argument and result schemas, permissions, error types, events and
durable state declared by the artifact must be those of the source. Refutations carry a counterexample; a difference that rests
on a value the logic knows nothing about (an uninterpreted function, or which arguments the host
accepts) is `unknown`. A construct outside the model makes its function `unsupported` with the
instruction and the reason; no path is skipped, so a `checked` function has been compared completely.

Covered: both engines (the frozen baseline encoding and C10); `int`, `decimal` and `quantity`
arithmetic, comparison, conversion and rounding; branches, counted loops that unroll to constant
bounds, private calls; products, `Option`, `Result`, enums and nominal errors as values, arguments,
results and stored values; durable scalars and `StateMap` read, write, removal and membership;
identifier, text and number literals; context values; asset and NFT transfer, mint and burn, account
and NFT metadata, role grants, domain and asset registration, permission grants and revocations,
trigger enablement (name and nonzero flag),
events, JSON construction, hashes and lengths,
lists a function allocates, read, changed, copied and traversed, including through shared handles;
lists, including nested ones, as public arguments and results, inside products and sums, and as
durable scalars; cursors as arguments, results and stored values; `StateMap` pages (`page` and
`take`). A list crossing the public boundary or durable state is the allocation
`[len][capacity][elements]` of `ivm_abi::list`: the argument record and a state decode allocate one
per list with its active elements written, and the result table and a state encode are read back
with the machine's checks (on the heap, the declared capacity, a length within it, active slots
only) and compared by contents, as the source compares them. Each symbolic list length, like each
sum tag, is decided before such a list is laid out: one path per length up to the capacity.

On an outcome-limit retry for a view that may mutate a local list, the verifier can
retain a private list's conditional length and the types of its live fields at a
branch join. Both branches must use the same heap allocation with an exact size
and matching capacity. Every live field of a previously concrete row must be a
valid scalar envelope of the corresponding kind. An empty arm imposes no kind
constraint. The maximum of the two bounds limits the selected length. The checker
recognizes nonnegative integral constants, conditional terms and a conditional
term incremented by one. These structural bounds are trusted simplifications.

After that join every alias refers to the same sealed allocation. The header
can be read. Appending requires a bound strictly below capacity, the exact
length-times-stride displacement, one typed store at each consecutive field
of the next row and then a length increment. A private result can pass that
handle through a compatible flat product only with its field types, capacity
and completed row checked. The caller receives the original words. An attempt
to read the hidden payload, use it as a call table or sum, return it publicly,
or decode it for durable storage is unsupported. These restrictions do not
apply to lists with fully modeled contents. The ordinary path and instruction
limits still apply.

A mutating entrypoint first tries ordinary list paths. If the available
source joins still exceed the outcome or check budget, a fresh exact
retry can retain private integer and
quantity fields in a row-major table. A branch selects the count and every
field under the same condition. An append replaces each candidate field
only under equality of its row index with the old count. Inactive fields
may have arbitrary values. An ordinary load must have a concrete aligned
address inside the allocation, no unfinished publication, and a proof of
`row < count` on this path for the current length. The structural upper
bound can prove that a loop is finished. It cannot justify reading a row.
Other envelope kinds remain sealed. The restrictions on call tables,
public results and durable storage still apply to the private list.

For producers with several early exits the executor can hold paths at one
common instruction. Each held path counts against the ordinary limits.
Only complementary fork and path facts permit a join. The executor checks
the frames, caller memory, persistent state and allocation compatibility,
retains suffix constraints under their guards and keeps all original fault
checks. Unmatched paths continue separately. Source replay may use only
the initial dispatch choices to avoid specializing earlier list writes.
All source outcomes for that prefix and the complete VM facts remain in
the comparison. When a concrete index is compared against a bounded count,
preserving separate continuations keeps each possible traversal length
aligned with the source. Both sides of the comparison still execute.

In exact source execution a private scalar helper with two exits may combine its results
when the final path decisions are complementary and the states after removing those
decisions are identical. This includes all other facts, local values, durable writes and
queued effects. Checks retain their own prefixes. Removing a key known to be absent
preserves the original map, including its scan positions.

If path enumeration exceeds the limit before comparison, execution restarts at the public
entry and may join the two outcomes of a StateMap read. All attempts share one budget of
two million instructions. The executor follows both arms for at most 96 instructions each, through
local operations, state decoding, map deletion, allocation and pointer publication. Joins require
a common instruction, unchanged facts and agreement on non-map state, caller frames, frame
metadata, result tables, initialized slots and existing heap memory. The arms use disjoint new
allocations. For a conditional removal the source selects between the deleted and original
maps. The executor selects between the actual maps left by the two instruction traces.
Both selections include membership, all payload leaves and the positions used by subsequent
scans. The deletion key need not be the lookup key. The verifier compares scan positions even
if the invocation never reads a page. Positions start from the input map's position state and
record the keys set and deleted in order. A deleted key can affect paging until the block ends.
The model is conservative. Different write histories can leave equal host positions without the
verifier being able to establish their equality.
Registers and initialized slots in the current frame can select between numeric envelopes
of the same type using the membership formula. A slot initialized on just one path prevents
the join. Registers and local stack spills may retain both representations
through word copies. Consuming a conditional word, including in an argument or syscall table,
forces the corresponding decision. A private getter may join just before both paths write
the same result slot. The store runs on the joined path with its original validation and
forces any unresolved choice. Heap writes also resolve the word immediately.
A trap, additional check or fork during speculation preserves the
original split for a read.

If enumeration still exceeds the path limit, the next attempt can also join
short branches containing copies or guarded arithmetic. A static walk of at
most 48 instructions per side proposes a common instruction. Both sides must
reach it by executing the actual code. Stores, calls, divergent memory, traps
and unsupported operations prevent a join. At a nested guard the second
path re-enters the work queue at the original instruction. Its end, including
any rejection code and identity, is checked in the usual way. Arithmetic
checks retain their path prefixes. Subsequent facts from either side are
conditional on its guard. The prover may first try a guarded disjunction
and the premises excluding its other alternatives. Every successful
implication still needs a kernel proof. No restart follows a failed proof or
a counterexample.

After another path overflow, the next attempt can join a conditional state
update. A test among the next seven instructions or the instruction after
a nearby state write (112-instruction window) proposes a meeting point.
Both arms must reach it under opposite assumptions. This search allows
five levels of splits and charges up to 400 local steps per proposal,
including abandoned arms. Nested read joins retain their own 96-step
limits. All of these steps count against the shared instruction budget.
Calls, ledger operations, result writes, traps, new fault checks and
incompatible frames or memory force ordinary exploration. The join keeps
the actual state of each arm under its guard, including map keys, values,
scan positions and path facts. Initialized local spills and registers
retain both alternatives. Only actual Boolean words and constants zero
or one can combine as a Boolean at the next test. When a true guard has
the form `(¬g ∨ b) ∧ g`, the path also decides `b`. Neither clause alone
is sufficient.

The final retry can also join a group of conditional writes at the
destination of the jump around them, with the same restrictions. For
private calls returning one word it can instead follow both arms through
the actual return instructions, including nested calls. This search has
eight levels and 4,096 direct steps per attempt. All steps, including
nested read and store searches, still count toward the entry's instruction
budget. Only numeric, state, encoding, allocation and input publication
syscalls are eligible. Each path independently checks the return address,
frame, result table, value and restored stack pointer. Both must reach the
same caller instruction. A differing result must be a numeric envelope of
the same type. The remaining caller frames, existing regions, scalar presence
and pending query must agree. The ledger and commit conditions must be
unchanged. Registers and durable state retain the guarded alternatives.
Every arithmetic check keeps the path decisions preceding its instruction.
An abandoned attempt discards its deferred checks and alternate paths.
Ordinary splitting re-executes the branch.

For this retry the exact source comparison may combine up to 32 private
exits pairwise. Their first different path facts must be complementary,
with equal handles, commit conditions and queued ledger state. The returned
value and state are conditional on that fact. Subsequent facts are guarded
and each check still uses its original prefix. This does not relax the
source outcome bound or bypass the initial source execution.

If the initial exact source execution exceeds 256 outcomes, the verifier
can restart that execution on a fresh machine with these same private
return joins. It rebuilds the entry, literals and checks from scratch.
This path requires complete source execution before starting bytecode.
It uses the private return pass directly and keeps the same joining policy
for source replay under each path's decisions. During source retries, a
branch selecting two literal pointers into the same register can stay
split so repeated decisions on the selected value are concrete. Both
traces still execute normally. The original path and instruction bounds
apply. The extra source run and each of its replays also stop as unsupported
if more than 4,096 checks accumulate. No comparison result, proof failure
or other unsupported construct triggers this restart.

If the restarted source still exceeds 256 outcomes, a fresh source
execution can combine complementary breaks from a fully unrolled loop.
It removes loop-local variables and considers at most 65 exits with the
same durable state, list contents and surviving local names. Each joined
value remains conditional on the original branch. Checks keep the prefix
under which they ran. The same outcome and check budgets apply.

After source enumeration exhaustion, one further comparison can separate
a read-only private function from a public view or kotoage. It requires
one unambiguous numeric tuple helper with numeric value arguments and
one matching non-public callable layout. Layout only selects a candidate.
Neither a failed proof nor an arbitrary unsupported feature enables the
retry. It starts in a fresh arena and can join complementary loop exits up
to the existing 256-outcome limit after full unrolling. Every check keeps
its own prefix.

The source and bytecode caller must use the same entry snapshot at each
such call. The verifier tracks a single target and frame shape in this
comparison. An arbitrary acceptance predicate and arbitrary typed result
functions depend on the ordered arguments. A refusal must coincide with
a refusal of that private call on equal arguments, including on paths
without returns. A trap, a nominal rejection in the caller or an imported
call cannot match it. Only the successful continuation receives result
facts. This rule requires deterministic read-only execution on the fixed
snapshot, canonically typed numeric envelopes and sufficient resources.

A separate machine executes the selected body and its callees without
summaries, with arbitrary typed inputs and state. It checks the actual
relative offsets and sizes of the disjoint argument and result tables.
Unknown registers cannot be observed. Each saved register must have its
own original value on return. Every successful exit must preserve the
snapshot and leave no pending query. Only modeled numeric, read, encoding,
allocation and abort operations on the private whitelist are allowed.
Explicit machine traps in this comparison are unsupported. Checked faults
and nominal rejections still require comparison. The caller receives the
result words and link, stack and saved registers, with unspecified scratch
values. The two executions have separate ordinary verification budgets.
Each caller carries its own helper obligations and replay certificates.
An incomplete helper proof prevents release of dependent caller proofs.

If a source retry exceeds 4,096 checks after encountering complementary
private exits with different ledgers, one final fresh execution may
combine those exits. It still requires equal handles. It joins the
deepest complementary path facts first. Each join keeps the identical
prefix of the commit predicates and guards both remaining lists. The
ledger selects its queued instruction sequence, balances, supply and NFT
ownership under the same guard as the return and durable state.
Dispatchability requires both arms to allow dispatch. The source still
has to fit the 256 outcomes and 4,096 checks, including on every replay.

This pass can follow either side of a guarded transfer to a common
instruction. It permits the scoped transfer, authority reads and TLV
equality in addition to the conditional deletion operations. A bounded
control flow search suggests a meeting point. Neither reachability nor
rejection follows from this search. The executor replays both arms,
checks the original frame and memory constraints, requires the incoming
path and commit lists to remain prefixes and retains every fault and
deferred alternative. A conditional load can fork before the branch.
A slot written on just one side stays unreadable until overwritten.
Two scalar account envelopes of the same pointer type can select a
recipient. This pass allows 6,144 direct steps per attempt, with the
same eight levels and two million total instructions. Failed attempts
consume this budget. Replays and comparison use the same policy.

On these replays a positive conjunction containing a clause `¬g ∨ b`
decides `b` if the remaining suffix is exactly `g` or is the complete
list of conjuncts of `g`. No single member of a longer guard suffices.
For failure comparison, a denial of the pair `x ∧ y` together with
`x` excludes `y` and any of its disjuncts. The comparison must keep
both original premises and prove the implication in the kernel.

For this execution the bytecode explorer can follow a conditional break
to a common exit, including a branch that skips an unconditional jump.
It executes both alternatives, including the final iteration. It can fold
up to 64 breaks in reverse order if frames, initialized stack slots,
preexisting allocations, durable state, queued effects and decision prefixes
are compatible. It retains all checks and replays deferred error paths.
It may also meet inside a multiword private helper before the next use of
its results. An unsuccessful attempt falls back to ordinary splitting.
Every attempt counts towards the global instruction budget. This pass can
use the shared source replays and checked propositional templates below.
For checks inside a successfully joined single-word private return, it
replays the source under the decisions preceding the join. This prevents
a repeated sign test after a loop from specializing the initial values of
the loop in the source alone. It keeps the complete bytecode premise of
each check and compares every source outcome under the broader premise.

If this private return pass also exceeds the bytecode path budget, one
further pass may meet inside the current frame. The global step budget
includes earlier attempts. A short out-of-line branch suggests a meeting
point. Both arms execute to the same instruction and frame height under
opposite assumptions. The executor checks frame compatibility, joins
initialized local slots and registers, and retains conditional state and
all checks. Boolean results and literal zero or one can meet before an
inversion. A state lookup near a possible error exit may defer the other
case from the lookup itself. The deferred path must execute, even if the
apparent error exit actually returns. An unsuccessful join publishes
neither speculative checks nor alternate paths and resumes ordinary
splitting.

If that pass again exceeds the path limit on a source retry without loop
break joins, a final bytecode pass can split short-circuit selectors before
their selected value reaches a loop. The selector and local meeting
heuristics recognize both a direct C10 branch around the fallthrough
arm and a branch over an unlinked jump. For a row scan the verifier
can propose the branch two instructions after the first arm starts
as a meeting point. Counting from the arm accounts for the optional
jump. Those patterns only guide scheduling. The executor checks the actual instructions and the
original branch condition. This also applies to a guard around two
index updates. Both paths must reach the proposed end and retain
compatible frames. During a repeated dispatch, a short path to a
shared exit can start on either edge of the branch. The executor
defers that path with its own guard and executes it independently
if the join succeeds. In the repeated dispatch pass, two literal
arms assigning the same register can meet immediately after the
selection. A later numeric comparison then operates on the selected
scalar, including on a first iteration with no surrounding merge.
The verifier may follow nested calls when
looking for a meeting point, and stop a read join at that instruction in
the same frame. A nested store join stops at an earlier enclosing
continuation in the same frame. Both arms still execute. Forks share
immutable allocations until the first write, which detaches the
allocation for that path. A root scratch slot written on
only one side becomes unreadable on both. Any local load or argument read
of such a slot is unsupported until a store replaces it. Result tables,
caller frames and existing allocations still have to agree. Checks inside
a single-word return can share the earlier source prefix. For other
joined checks the source prefix may stop before a new compound conjunction.
The full bytecode check and its prefix are retained. All retries share
the instruction budget and end before comparison starts.

If the conditional store pass exceeds the path limit after using at least
half the instruction budget, the private return pass can also join
conditional deletions. It can use local meetings, the scratch slot rule,
block height, checked integer conversions and map deletion inside the
join. The verifier looks up to 32 instructions ahead for a possible
error exit. When a read may delete a key before testing the option tag,
the verifier tries executing both membership cases up to the same tag
load. It joins the presence bit, all payload columns and scan positions
under the membership test, then immediately splits on that same test.
Both continuations must execute, even if the expected rejection returns.
If the arms fail to meet, the split starts at the original lookup. All
attempts count against the existing instruction budget.

These passes share source replays across paths by keeping at most as
many branch decisions as the longest returning bytecode path. Dropping
decisions broadens the source execution. All source outcomes and checks
under those weaker assumptions are still compared with the actual
bytecode path. For each failure pair the verifier can try an implication
using only a clause and facts contradicting its alternatives. Every
selected premise must occur in that pair's full assumptions. An exact
repeat can reuse its proof. For row scans with at least 64 premises,
the verifier also indexes the last 16 checked results from such attempts
with at most 512 retained premises. A hit requires the same goal and
every retained premise in the current attempt. Both keys belong to the
same report position and append-only arena. The kernel rechecks a
trimmed proof before indexing it. The comparison restores both full paths
before acting on a counterexample. A fallback supplies no premise to a
later candidate.

The bytecode clause index belongs to one comparison and its append-only
arena. The verifier indexes each distinct fact once, keeping candidates
in identifier order. It still tests the owning fact against the current
prefix and any required companion against one of the current prefixes.
An earlier path supplies no premises. The union index spans replay
batches and is discarded when the comparison ends.

On a dispatch through a numeric flag, the first different facts may test
the flag and its defining condition separately. If one of the next four
bytecode facts is a disjunction containing the success condition, the
checker can try up to four actual facts from each diverging prefix.
A rejection comparison can also use the failed condition. For a positive
check the checker removes that extra premise before proving the goal.
An unsuccessful attempt falls back to both complete prefixes.

A negated disjunction can exclude several alternatives. The original
negation must occur on the relevant prefix, and the kernel checks the
implication using that premise. Guarded transfer comparisons and segmented comparisons with
more than 128 distinct replay prefixes retain up to four recent source
executions and discharge goals every eight paths in the original order.
An evicted prefix is recomputed if needed. Each aspect keeps its proved
implications, open claims and certificate output across batches. The
shared term arena and proof output can still grow with the workload.
When collecting the base terms of decided atoms the prover visits each
map once across all lookups and sums. Both children of a conditional
map contribute their store keys. Shared prefixes need only one visit
because this step collects a set of terms.

If the short arithmetic pass overflows the path limit after at least half
of the instruction budget is spent, the verifier goes directly to the final
retry. In this case it may use the block height and checked word-to-integer
conversions in a state update. It keeps distinct value-returning paths with
different durable updates separate. An apparent error stub inside a private
return join schedules the alternate for execution from the original branch.
The alternate must be compared even if it returns successfully. A short
arithmetic block with a deferred guard instead splits normally.

On that retry a comparison against a bound can follow from an earlier
signed comparison of the same polynomial, including with its sides reversed.
The verifier records the decision in the path used for source replay. Every
such decision requires a separate implication from the single earlier fact,
including proposals made during an abandoned join. The first 32 instructions
of a value-returning private function keep the ordinary branching rule to
allow short selectors to retain the same conditional result across calls.
Where two guarded clauses differ by complementary alternatives, the prover
can try their original premises together. The kernel still checks the
implication before it counts toward comparison.

When exact execution reaches a call after a mutating child, the effects
retry can combine complementary breaks from one completed iteration.
It tries this when the iteration exceeds its share of the 256 outcomes
in a 64-step scan. Continuing states and earlier failures are retained.
A short arm that jumps back to a common target can be scheduled for
separate execution from the original fork. The VM keeps every decision
for conditional word reads and every path fact for comparison. The
source replay key for a deferred exit may stop before the enclosing
join. Every source outcome under that weaker prefix must be compared.

The checker can index successful paths as well as failures. When proving
a positive check, neither the candidate nor the full fallback receives
an extra failure premise. Unit propagation supplies original premises
for kernel checking. For a pair of returns, a proof of contradiction
from the two paths can replace their component comparisons. It becomes
a separate implication in the result obligations. Without a proof the
normal component comparisons still apply.

On each retry the 1,024 path budget counts unfinished paths, returns, traps
and unreachable endpoints. Completed nominal rejections are retained separately
with their full path, code and identity for comparison. At most 4,096 paths,
including rejections, are permitted.

Address arithmetic checks offsets against the allocation or active stack. A temporary
base beyond the stack top has no nonzero guarantee. A load or store using that base needs
a displacement back into the live stack. End pointers are permitted, but each memory access
still requires a valid word. Allocation rounding is checked for overflow.

A cursor is a pointer to a `StateCursorV1` frame, checked against the key schema of its type at
every typed boundary, as the machine does. A scan is the host call of the source's page
(`SYSCALL_STATE_SCAN`): it checks the limit, the reserved registers, the map and the continuation's
key schema, and returns the page's keys, its continuation or null and its length, decided before it
returns (one path per length and continuation); the number of positions it examined is not
modelled. `SYSCALL_STATE_MAP_KEY_AT` returns the key at a position as a state record of the map's
key schema, or null after the last key.
A number that is not constant and becomes a machine word, such as a list position or length, is
split into one path per value in `0..=64`; the path where it is none of them is kept out only when
the kernel proves its facts contradictory, and that proof is reported as `every number the bytecode
uses as a machine word is enumerated`.

For asset registration the comparison checks the definition ID, display name, numeric-spec and
mintability words and owning domain. The bytecode words must decode as valid registration
parameters. The host may reject the display name. Permission instructions compare the account,
operation and exact token including its encoding (`Name` or `Json`). Decoding a JSON token may fail.
The comparison of queued instructions leaves ledger authorization and execution to the host.

The singular `ledger::query::asset_definition` read uses a fixed authority and query snapshot.
Refusal, absence and all seven view fields, including the optional description and numeric scale,
are modeled as functions of the typed definition ID. The checker compares the option layout
without assuming that a definition exists or that it has a particular precision.
For a present definition, each optional leaf has its own two-word allocation. Its
tag is symbolic until observed and its payload is the corresponding typed pointer
when present or zero when absent. Reading or decoding a conditional payload forces
the decision even when the code did not inspect its tag.
For `quantity::try_from_int` and `quantity::try_from_decimal`, canonical nonnegative inputs
convert exactly. Negative inputs return a null pointer and the `NegativeQuantity` status (8).
Decimal truncation and rounding to a whole number compare the value and, for explicit rounding,
the constant mode. The result is a deterministic integer for those inputs. The comparison does
not independently calculate the rounded integer.

The reserved literal `trigger_event_json` is the only supported public input. It may be unavailable.
The `Json` getters for `Name` and `int` compare both the JSON value and the field key. Each getter
can fault, return an absent option or return a typed payload. This compares how the invocation
uses the event. Trigger delivery, authentication and the contents of the JSON remain external.

The transfer syscall can trap before enqueueing. Exact execution compares the
synchronous scope lookup as an opaque predicate of the queued prefix, definition and
optional dataspace. This includes definitions changed by an earlier registration or
child invocation. Admission of a positive transfer and sufficient funds at settlement
are separate from the scope lookup.

The comparison supports calls following ordinary four-argument transfers and
rolled-back views. A call following a mutating child has a separate restriction.
All preceding effects must be calls to the same symbolic address and the same
authenticated code hash as the current call. The methods can differ. Directly
queued instructions close this second option, including transfers both before
and after a child. At a join, an empty history permits the other arm's receiver.
Distinct receivers or a closed arm close the option for the joined history.
Caller-local storage can change before dispatch.
This requires distinct contract state namespaces, no child visibility of uncommitted
caller writes and no reentry. These assumptions correspond to the host's address-scoped
state and active-address guard. The caller's final maps and scalars are still compared. The comparison checks the exact
literal binding to the admitted code hash and entrypoint ordinal, destination address,
argument and result widths, parameter order and typed values. Arguments are absent or
occupy a heap table. The result must fit the current stack frame. The supported fields are
accounts, asset definitions, names, bytes, integers, decimals, quantities and Booleans.
A result may also be a nonempty tuple of those fields.

The child's acceptance and typed result are opaque functions of the complete ordered
effect history, binding, receiver and arguments at a fixed invocation context. Even a
failed call must match all these inputs on the source failure path, so a local trap or
a call with different prefunding cannot stand in for a child error. A successful call
enters the effect trace at that position. A kotoage invalidates the projected principal
balances, totals and NFT owners. A view rolls back. Executable host reads still use the
invocation's query snapshot. This comparison assumes deterministic authenticated child
execution, no reentry, isolated caller storage and sufficient resources. Given
the same context, initial state and ordered history, earlier mutations, nested
descendants, provisional storage and queued effects must determine the same
observable child behavior on a later call. It establishes
the caller's dispatch and ordering, without proving the child's behavior or successful
settlement.

Not covered, and reported as `unsupported`: lists in events, JSON values and `StateMap` values;
numbers that become machine words outside `0..=64`; other calls to another seiyaku;
other recoverable numeric operations; private (`Secret`)
values and the zero-knowledge host calls; other ledger operations and queries; other JSON readers
and generic encodings; raw state paths; bytes accessed as words; loops whose bound is not constant;
functions still exceeding the bytecode path budgets, 256 joined source outcomes or 4,096 iterations of one
loop.

The result relies on the symbolic executor (`kotodama_lang::verify::bytecode`) describing the
instructions, the host calls and the calling convention as the engine executes them, on the source
executor, and on the kernel. Both executors compute numeric, state and ledger operations with the
same functions, so they share their meaning: a misunderstanding of what an operation does is a
matter of sections 3 and 8, not of the comparison. Outside it are executions that run out of gas,
memory, stack or state size, entries at which a durable scalar does not exist (other than
`hajimari`), what the network does after the invocation, and access hints, which only schedule.

## 10. Production host and four-validator qualification

Run the [qualification script](../scripts/qualify_kotodama.py) with Python 3.11
or newer, the repository Rust toolchain and pinned Lean. Use a fresh evidence
directory, with space for both builds. For example, from the repository root run

```sh
python3 scripts/qualify_kotodama.py ../kotodama-evidence \
  --bin-target ../kotodama-daemons --test-target ../kotodama-tests
```

The script builds `iroha3d`, `kagami` and `koto` with ordinary features and
the native bundle profile (`--locked --profile deploy`). It checks Cargo's
reported optimization level and debug assertions for each executable.
For each selected program and test, the Cargo artifact must identify the
expected workspace source and target kind. Its executable must be a regular
file under the requested target directory, listed exactly once among that
artifact’s outputs. The gate rejects duplicate JSON keys and path aliases.
For the governed [AXT pair profile](runtime/ivm_host_profiles.md#paired-axt-spending)
the runner requires named tests for ABI isolation, compilation, root input
validation, pricing, profile activation and atomic redemption after restart.
It records the compiler used by the CLI smoke test as `test-bin/koto`,
separately from the `koto` unit tests and the `bin/koto` deploy build.
It recomputes the single-file graph and source hashes, toolchain fingerprint
and image hash from the exact `drain.ko`, `koto` and reported bytes. It checks
the ABI header, compiler policy, C10 profile and pricing inputs against reviewed
constants. A separate test build enables Core fixtures and emits its own
profile values. The harness checks agreement with those values. This comparison
does not attest a running daemon's build or rule out host implementation errors.
It checks Lean certificates for the [driver](../integration_tests/tests/threshold_escrow/drain.ko)
and its [conditional liveness theorem](kotodama_liveness.md), compares the
deployed image with the proof, and requires a prepared normal-return bound
within the signed 10,000,000 gas budget. Both entries must have a reachable
success case. The script compares the verifier's JSON output byte for byte
with a freshly written regular report file. It checks the four assumptions,
checker versions and all 20 expected obligations independently of reported
totals. Two establish conditional progress and driver readiness, two cover
initialization, four cover `tick` and six per entry compare the bytecode.
Each summary must identify the expected claim, contain a positive node count
and a canonical certificate digest, and have no counterexample or failure
detail. These checks identify the evidence. The kernel and Lean perform the
proof checks. The script publishes locally at the largest reported entry
bound and compares every byte. Publication checks the exact
proof digest and the manifest's domain-separated code hash, ABI, features
and contract name. Duplicate keys in the proof or manifest fail the gate.
A second build using the same
cache and one unit less must reject with `E_GAS_BOUND` and leave neither an
image nor a manifest at the requested output paths. The diagnostic must
identify the same source, normal-return scope, reduced limit and both proved
entry bounds. An unsupported calculation can produce the same error code
and fails this check. The independently checked receipt
reports whole-transaction gas. Do not compare that number directly to the
prepared-call bound.

The runner checks exact test names before execution. It requires 17 ABI
and pointer policy cases, nine private call execution regressions, seven
compiler probes, 13 ledger and progress checks, one cross-file test and
two private call gas checks. It also requires six CLI verification cases.
The module filters also pick up new cases.
An unrelated test in the same module cannot fill a missing requirement.
The Core selection includes all eleven output measurement cases, including
refused and interrupted queues, child rollback and retry. A separate billing
case must discard all five staged instructions when the reserve is short.
Seven additional pointer tests cover constructor typing, specialized
calls and signed AXT spend arguments. Two Core cases require refusal
of an unverified claim and one redemption of a signed contract after
restart. These use a certified test chain inside Core.

The host cases exercise signed calls, charged rollback, exhaustion and
sponsorship. The paid scenario uses two independent networks of four real
permissioned validators. Both charge one plus 0.00005 per unit of gas with
a genesis block gas budget matching the signed limit. The first checks
progress, terminal rollback and release of ten units from escrow. On a fresh
ledger the payer deposits three against a target of ten and cancels through
`refund`. The contract returns three units of principal and retains the
funded amount as history. Both terminal actions reject a charged duplicate.

Both networks restart all validators after deposit and again after rejection.
They recheck the certified receipts, payer and sink balances, supply, principal
and all nine escrow fields. Strict replay from each stopped store checks the
deposit, closure and charged retry against adjacent World views and the original
signed genesis. The four stores must agree on all three blocks and settlements.
The runner requires eight ordered paid calls for progress and release and four
for cancellation, with distinct marked transaction hashes, canonical amounts
and three replay rows per network. Driver initialization follows at least
three finalized blocks for upload, registration and deployment. Opening
escrow requires those three steps plus ledger setup, separate grants from
Alice and Bob, and the constructor. All seven must finalize after the last
driver call on the release network or after genesis on the refund network.
Additional upload blocks are allowed. The retained replay limit is height 32.
The direct calls use an existing controller and a gas limit of 10,000,000.
The signed fee ceiling must equal 501 and independently match the burn plus
unused capacity. This remainder establishes neither reserved funds nor a
credit to the payer.

The counter test requires two signed calls in each of two distinct certified
blocks. After genesis, Bob's witness, one or more upload transactions,
registration and deployment finalize separately. The first pair shares
key 7 at height 6 or later. The second writes keys 8 and 9 at a later height.
Each voter must apply both calls and report the exact counter values,
including the preserved sum at key 7. The runner checks both ordered
`KOTODAMA_COUNTER` records against the test name, heights, transaction
identities, keys, values and validator count. These observations test
the committed results under concurrency. They do not measure simultaneous
execution on different workers.

Other scenarios exercise restarts and leader replacement. On Unix the gate also
requires the signed RS16
transport test. Four validators finalize paid work while inbound traffic
to an observer is held for at least one second. The original observer must
acquire signed rows, apply that block and agree on the ledger after release.
A separate Unix case holds the observer while four voters apply a paid
`tick` to the verified driver. The earliest initialization is at height 5,
after genesis, upload, registration and deployment. The next block must
contain the tick. Initialization and the first tick must each use exactly
the same gas and fee as their counterparts on the ordinary paid network.
Both start with the same fresh image and call sequence. Later ticks run
against a different rank. The measured second starts after validator
settlement. The original observer must then catch up within the same
60-second deadline. Replay from all five stopped stores must agree on the
two adjacent calls, block identity, receipts, balances and the transition
of `pending` from 2 to 1. Validator fault injection belongs to the
deterministic simulator. The report records the Git revision, source and lockfile
digests, stage and hashes of the test inventories. The inventories identify
selected, filtered and normally ignored cases separately. The runner
checks the row counts and unique names in each listing. It recomputes the
selection from the complete listing, checks each serial start and result
against the final successes, and reconciles the filtered count. The normally
ignored IvmProved refusal must run in the mandatory network suite.

The runner hashes each inventory and the exact transcript it validated.
It keeps the image and manifest digests from the successful build and checks
them again after the underfunded build. Before reporting success it rereads
the proof, logs, inventories and published artifacts. Missing, redirected or
changed files fail the run. Both underfunded output paths must remain absent.

Read `qualification.json` together with the proof and transcripts. A passing
run identifies the tested inputs and binaries on that machine. Its scope is
`local_kotodama_acceptance` and `signatures_verified` is false. Production
signing, release packaging, other host profiles and hardware, and service under
network faults require separate evidence. Treat raw test logs as local diagnostic data.
