//! Syntactic completion sites and the keyword vocabulary shown by completion and hover.
//!
//! Classification reads only the significant token stream before the cursor, so it works on
//! incomplete buffers. Branded keywords are offered in both spellings; neither script is
//! preferred, and hover echoes the spelling written at the hovered site.
use super::{EditorCompletion, Token, TokenKind};
use crate::glossary;

/// Kind of the innermost source unit around the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UnitKind {
    /// `seiyaku`/`誓約` body.
    Seiyaku,
    /// `module` body.
    Module,
    /// Bare declaration fragment included by a seiyaku or module.
    Fragment,
}

/// What may be written at the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompletionSite {
    /// Outside every source unit of a file that has no source unit yet.
    TopLevel {
        /// The file already holds bare fragment declarations.
        fragment: bool,
        /// No significant token precedes the cursor, so a `seiyaku`/`誓約` or `module` header
        /// may still start the file.
        unit_start: bool,
    },
    /// Start of a declaration inside a source unit or fragment.
    ItemStart(UnitKind),
    /// After `kotoage`/`言挙げ` or `view`: only `fn` may follow.
    AfterEntrypointModifier,
    /// After `export` in a module.
    AfterExport,
    /// After `error`: only `enum` may follow.
    AfterError,
    /// A type is expected.
    Type,
    /// Inside a `kotoage`/`言挙げ` or `view` header after its parameter list or return type,
    /// where `authorize(...)` may follow.
    FunctionHeader,
    /// After a complete signature or a specification clause, where `requires(...)` and
    /// `ensures(...)` may follow.
    FunctionClause {
        /// The function is a public entry, whose `requires` names an error.
        public: bool,
    },
    /// After a `for ... in range(N)` header or one of its clauses, where `invariant(...)` may
    /// follow.
    LoopClause,
    /// Inside the parentheses of a specification.
    Specification,
    /// After `#[`, where a function attribute is expected.
    Attribute,
    /// The explicit caller policy in a public function header.
    Authorization,
    /// A declared native event name after `emit`.
    Event,
    /// Start of a statement in a function body.
    Statement,
    /// Inside an expression.
    Expression,
    /// Directly after `else`.
    AfterElse,
    /// No word completion applies (declared names, error variants, trigger metadata).
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Unit(UnitKind),
    Function,
    Struct,
    Other,
}

/// Whether the token is one of the V1 keywords of the generated `grammar/v1.lex` table.
pub(super) fn is_keyword(kind: &TokenKind) -> bool {
    crate::lexer::v1_keyword_spelling(kind).is_some()
}

/// Whether the token is one of the glossary's branded keywords, in either spelling. Both
/// spellings lex to one token kind, so the script never affects the answer.
pub(super) fn is_branded_keyword(kind: &TokenKind) -> bool {
    crate::lexer::v1_keyword_spelling(kind)
        .is_some_and(|spelling| glossary::by_spelling(spelling).is_some())
}

fn without_attributes<'a>(run: &'a [&'a TokenKind]) -> &'a [&'a TokenKind] {
    let mut rest = run;
    while let [TokenKind::Hash, TokenKind::LBracket, tail @ ..] = rest {
        let Some(close) = tail.iter().position(|kind| **kind == TokenKind::RBracket) else {
            return rest;
        };
        rest = &tail[close + 1..];
    }
    rest
}

fn item_block(run: &[&TokenKind]) -> Block {
    let run = without_attributes(run);
    if run.iter().any(|kind| {
        matches!(
            kind,
            TokenKind::Fn | TokenKind::Hajimari | TokenKind::Kaizen
        )
    }) {
        Block::Function
    } else if run.first() == Some(&&TokenKind::Event)
        || run.first() == Some(&&TokenKind::Struct)
        || run.starts_with(&[&TokenKind::Export, &TokenKind::Struct])
    {
        Block::Struct
    } else {
        Block::Other
    }
}

fn is_ident(kind: &TokenKind, spelling: &str) -> bool {
    matches!(kind, TokenKind::Ident(name) if name == spelling)
}

/// Whether a `(` after `run` opens a specification: a function clause, an `invariant`
/// declaration, a loop `invariant` or a `prove` statement.
fn opens_specification(block: Option<&Block>, run: &[&TokenKind]) -> bool {
    let Some((last, head)) = run.split_last() else {
        return false;
    };
    match block {
        None | Some(Block::Unit(_)) => {
            let head = without_attributes(head);
            let header = head.iter().any(|kind| {
                matches!(
                    kind,
                    TokenKind::Fn | TokenKind::Hajimari | TokenKind::Kaizen
                )
            });
            if header {
                head.contains(&&TokenKind::RParen)
                    && (is_ident(last, "requires") || is_ident(last, "ensures"))
            } else {
                matches!((head, last), ([keyword], TokenKind::Ident(_)) if is_ident(keyword, "invariant") || is_ident(keyword, "transition") || is_ident(keyword, "progress"))
            }
        }
        Some(Block::Function) => {
            (head.is_empty() && is_ident(last, "prove"))
                || (head.first() == Some(&&TokenKind::For) && is_ident(last, "invariant"))
        }
        Some(Block::Struct | Block::Other) => false,
    }
}

fn item_site(unit: UnitKind, run: &[&TokenKind], parens: usize) -> CompletionSite {
    let run = without_attributes(run);
    let Some(last) = run.last() else {
        return CompletionSite::ItemStart(unit);
    };
    if run == [&TokenKind::Hash, &TokenKind::LBracket] {
        return CompletionSite::Attribute;
    }
    let header = run.iter().any(|kind| {
        matches!(
            kind,
            TokenKind::Fn | TokenKind::Hajimari | TokenKind::Kaizen
        )
    });
    if parens > 0
        && run
            .iter()
            .rev()
            .take_while(|kind| !matches!(kind, TokenKind::RParen))
            .any(|kind| matches!(kind, TokenKind::Authorize))
    {
        return CompletionSite::Authorization;
    }
    if parens > 0 {
        return if header && matches!(last, TokenKind::LParen | TokenKind::Comma) {
            CompletionSite::Type
        } else {
            CompletionSite::Nothing
        };
    }
    // Only public entrypoints declare `authorize(...)`, at most once; private functions and
    // lifecycle hooks never do.
    let entrypoint = header
        && !run.contains(&&TokenKind::Authorize)
        && !run.contains(&&TokenKind::Arrow)
        && run
            .iter()
            .any(|kind| matches!(kind, TokenKind::Kotoage | TokenKind::View));
    let after_return_type = run.contains(&&TokenKind::Arrow);
    // Clauses follow a complete signature: a public function declares its policy first.
    let public = run
        .iter()
        .any(|kind| matches!(kind, TokenKind::Kotoage | TokenKind::View));
    let lifecycle = run
        .iter()
        .any(|kind| matches!(kind, TokenKind::Hajimari | TokenKind::Kaizen));
    let complete = header
        && run.contains(&&TokenKind::RParen)
        && (!public || run.contains(&&TokenKind::Authorize));
    match last {
        TokenKind::Kotoage | TokenKind::View if run.len() == 1 => {
            CompletionSite::AfterEntrypointModifier
        }
        TokenKind::Export if run.len() == 1 => CompletionSite::AfterExport,
        TokenKind::Error => CompletionSite::AfterError,
        TokenKind::State | TokenKind::Const | TokenKind::Arrow => CompletionSite::Type,
        // `-> Option<|` and `-> StateMap<int, |` still expect a type argument.
        TokenKind::Less | TokenKind::Comma if header && after_return_type => CompletionSite::Type,
        // `)` closes the parameter list or a `-> ()` return type.
        TokenKind::RParen if entrypoint => CompletionSite::FunctionHeader,
        TokenKind::Ident(_) | TokenKind::Greater if entrypoint && after_return_type => {
            CompletionSite::FunctionHeader
        }
        TokenKind::RParen if complete => CompletionSite::FunctionClause {
            public: public || lifecycle,
        },
        TokenKind::Ident(_) | TokenKind::Greater if complete && after_return_type => {
            CompletionSite::FunctionClause {
                public: public || lifecycle,
            }
        }
        _ => CompletionSite::Nothing,
    }
}

/// Classify the cursor using the significant tokens before it. A word that ends exactly at the
/// cursor is the completion prefix, not context.
pub(super) fn completion_site(tokens: &[Token], offset: u32) -> CompletionSite {
    let mut before = tokens
        .iter()
        .filter(|token| token.kind != TokenKind::EOF && token.range.end <= offset)
        .collect::<Vec<_>>();
    let prefix = before
        .last()
        .filter(|token| {
            token.range.end == offset
                && (matches!(token.kind, TokenKind::Ident(_)) || is_keyword(&token.kind))
        })
        .map(|token| token.range);
    if prefix.is_some() {
        before.pop();
    }
    let context_tokens = || {
        tokens
            .iter()
            .filter(move |token| token.kind != TokenKind::EOF && Some(token.range) != prefix)
    };
    let unit_start = before.is_empty();
    let mut stack = Vec::<Block>::new();
    let mut run = Vec::<&TokenKind>::new();
    let mut parens = 0_usize;
    // Whether the outermost open parenthesis belongs to a specification.
    let mut specification = false;
    for token in before {
        match &token.kind {
            TokenKind::LBrace => {
                let block = match stack.last() {
                    None if run.contains(&&TokenKind::Seiyaku) => Block::Unit(UnitKind::Seiyaku),
                    None if run.contains(&&TokenKind::Module) => Block::Unit(UnitKind::Module),
                    None | Some(Block::Unit(_)) => item_block(&run),
                    Some(Block::Function) => Block::Function,
                    Some(Block::Struct | Block::Other) => Block::Other,
                };
                stack.push(block);
                run.clear();
                parens = 0;
            }
            TokenKind::RBrace => {
                stack.pop();
                run.clear();
                parens = 0;
            }
            TokenKind::Semicolon if parens == 0 => run.clear(),
            kind @ (TokenKind::LParen | TokenKind::LBracket) => {
                if parens == 0 {
                    specification = matches!(kind, TokenKind::LParen)
                        && opens_specification(stack.last(), &run);
                }
                parens += 1;
                run.push(kind);
            }
            kind @ (TokenKind::RParen | TokenKind::RBracket) => {
                parens = parens.saturating_sub(1);
                run.push(kind);
            }
            kind => run.push(kind),
        }
    }
    if (parens > 0 && specification)
        || (matches!(stack.last(), Some(Block::Function))
            && matches!(run.as_slice(), [keyword, TokenKind::Let, TokenKind::Ident(_), TokenKind::Equal, ..] if is_ident(keyword, "ghost")))
    {
        return CompletionSite::Specification;
    }
    match stack.last() {
        None => {
            let has_unit = context_tokens()
                .any(|token| matches!(token.kind, TokenKind::Seiyaku | TokenKind::Module));
            if has_unit {
                CompletionSite::Nothing
            } else if run.is_empty() {
                CompletionSite::TopLevel {
                    fragment: context_tokens().next().is_some(),
                    unit_start,
                }
            } else {
                item_site(UnitKind::Fragment, &run, parens)
            }
        }
        Some(Block::Unit(unit)) => item_site(*unit, &run, parens),
        Some(Block::Function) => match run.last() {
            _ if parens > 0 => CompletionSite::Expression,
            None => CompletionSite::Statement,
            Some(TokenKind::Else) => CompletionSite::AfterElse,
            Some(TokenKind::Emit) => CompletionSite::Event,
            Some(TokenKind::Let | TokenKind::Var) => CompletionSite::Type,
            Some(TokenKind::RParen) if range_loop_header(&run) => CompletionSite::LoopClause,
            Some(_) => CompletionSite::Expression,
        },
        Some(Block::Struct) => match run.last() {
            None | Some(TokenKind::Comma) => CompletionSite::Type,
            Some(_) => CompletionSite::Nothing,
        },
        Some(Block::Other) => CompletionSite::Nothing,
    }
}

/// Settlement expressions occur only inside `ensures` and outside `old`.
/// The caller has already established that this is a specification position.
pub(super) fn settlement_position(tokens: &[Token], offset: u32) -> bool {
    let before = tokens.partition_point(|token| token.range.end <= offset);
    let mut closed = 0usize;
    for index in (1..before).rev() {
        match tokens[index].kind {
            TokenKind::RParen => closed += 1,
            TokenKind::LParen if closed > 0 => closed -= 1,
            TokenKind::LParen if is_ident(&tokens[index - 1].kind, "old") => return false,
            TokenKind::LParen if is_ident(&tokens[index - 1].kind, "ensures") => return true,
            TokenKind::Semicolon | TokenKind::LBrace | TokenKind::RBrace => break,
            _ => {}
        }
    }
    false
}

/// Whether `run` is a complete `for name in range(...)` header, with or without clauses.
fn range_loop_header(run: &[&TokenKind]) -> bool {
    matches!(
        run,
        [TokenKind::For, TokenKind::Ident(_), TokenKind::In, range, TokenKind::LParen, ..]
            if is_ident(range, "range")
    )
}

/// Statement keywords offered at the start of a statement.
pub(super) const STATEMENT_KEYWORDS: &[&str] = &[
    "let", "var", "if", "for", "match", "return", "break", "continue", "emit",
];
/// Keywords that are complete expressions.
pub(super) const EXPRESSION_KEYWORDS: &[&str] = &["true", "false", "if", "match"];

/// One-line documentation for ordinary (non-branded) V1 keywords.
const KEYWORD_DOCS: &[(&str, &str)] = &[
    (
        "event",
        "Declares a seiyaku-owned native event payload: `event Transfer { AccountId from; quantity amount; }`. Event payloads contain canonical public values and cannot be used as ordinary value types.",
    ),
    (
        "emit",
        "Emits one checked native event record: `emit Transfer { from: owner, amount: total };`. Fields evaluate once in source order; views cannot emit events.",
    ),
    (
        "as",
        "Names the alias of an import: `import \"./math.ko\" as math;`.",
    ),
    (
        "authorize",
        "Declares caller policy: `authorize(Admin)` uses a declared permission and `authorize(anyone)` explicitly permits every caller. Every `kotoage`/`言挙げ` fn and `view fn` declares a policy before the return type; lifecycle hooks never do.",
    ),
    (
        "break",
        "Leaves the innermost bounded `for` loop: `break;`.",
    ),
    (
        "const",
        "Declares a typed constant: `const Type NAME = expression;`.",
    ),
    (
        "continue",
        "Skips to the next iteration of the innermost bounded `for` loop: `continue;`.",
    ),
    ("else", "Introduces the alternative branch of an `if`."),
    (
        "enum",
        "Declares a closed nominal data type: `enum Name { Variant = 1 }`. Every variant has an explicit nonzero code; ordinary variants cannot reject execution.",
    ),
    (
        "error",
        "Begins an error enum: `error enum Name { Variant = 1 }`. Every variant has an explicit, non-zero numeric code used to reject execution with `require`.",
    ),
    (
        "export",
        "Makes a module declaration reachable through `import`: `export fn`, `export struct`, `export const`, `export enum` or `export error enum`.",
    ),
    ("false", "The boolean constant `false`."),
    (
        "fn",
        "Declares a function: `fn name(Type parameter) -> Type { ... }`. A plain `fn` is internal; `view fn` and `kotoage fn`/`言挙げ fn` are public entrypoints.",
    ),
    (
        "for",
        "Bounded loop: `for item in values { ... }` or `for index in range(limit) { ... }`.",
    ),
    (
        "if",
        "Conditional: `if condition { ... } else { ... }`; `if let` matches an `Option` or `Result` payload.",
    ),
    (
        "import",
        "Imports a named local module under an alias: `import \"./math.ko\" as math;`. Only its `export`ed declarations are reachable as `math::name`.",
    ),
    (
        "in",
        "Separates the binding from the iterated value in a `for` loop.",
    ),
    (
        "include",
        "Includes a declaration fragment into this source unit: `include \"./part.ko\";`. Fragment declarations share the owner's scope.",
    ),
    (
        "let",
        "Declares an immutable local binding: `let name = expression;` or `let Type name = expression;`.",
    ),
    (
        "match",
        "Matches an `Option` or `Result` value: `match value { Option::some(x) => x, Option::none => 0 }`.",
    ),
    (
        "module",
        "Declares a reusable library source unit: `module Name { ... }`. A module is not deployable; other sources `import` its `export`ed declarations.",
    ),
    (
        "permission",
        "Declares an instance permission: `permission Admin;`. Chain permissions use `import permission` with an explicit token string and alias.",
    ),
    (
        "return",
        "Returns from the current function: `return expression;` or `return;`.",
    ),
    (
        "state",
        "Declares durable seiyaku state: `state Type name;`. State persists between calls; scalar state is initialized by `hajimari`/`始まり`.",
    ),
    (
        "struct",
        "Declares a record type with named, typed fields: `struct Name { Type field; }`.",
    ),
    (
        "trigger",
        "Declares a seiyaku trigger recorded in the manifest: `trigger name -> callback { on <filter>; }`.",
    ),
    ("true", "The boolean constant `true`."),
    (
        "var",
        "Declares a mutable local binding: `var name = expression;`.",
    ),
    (
        "view",
        "Declares a read-only public function: `view fn name() authorize(anyone) -> Type { ... }`. Use a declared permission instead of `anyone` to restrict callers. Views cannot mutate durable state, emit ledger instructions or perform host side effects.",
    ),
];

/// One-line documentation of the contextual specification names.
///
/// They are ordinary identifiers outside the positions described here, so they are never part of
/// the keyword vocabulary.
const SPECIFICATION_DOCS: &[(&str, &str)] = &[
    (
        "requires",
        "States a precondition. On `kotoage`/`言挙げ` fn, `view fn`, `hajimari`/`始まり` and `kaizen`/`改善` the clause also names a nominal error and compiles to `require(condition, error)` at entry: `requires(amount > 0, VaultError::NotPositive)`. On a private `fn` it takes the condition only, emits nothing, and every call must prove it.",
    ),
    (
        "ensures",
        "States what holds at every normal return: `ensures(total == old(total) + amount)`. `result` is the returned value and `old(e)` the value of `e` at entry. Emits no code; the verifier proves it.",
    ),
    (
        "invariant",
        "`invariant name(condition);` in a seiyaku holds between invocations and mentions durable state and constants only. `invariant(condition)` after a `for` header holds when the loop starts and after every iteration. Emits no code; the verifier proves it.",
    ),
    (
        "prove",
        "`prove(condition);` states a fact that holds whenever execution reaches it. Emits no code; once proved it may be used afterwards.",
    ),
    (
        "lemma",
        "`#[lemma]` proves a private boolean predicate for all scalar inputs. Use its name only in proof expressions.",
    ),
    (
        "verified",
        "`#[verified]` proves that no reachable implicit fault exists in the function: out-of-domain or inexact arithmetic, division by zero, `quantity` underflow, an out-of-range list operation or a read of absent durable state.",
    ),
    (
        "old",
        "`old(e)`: the value of `e` at function entry. Available in `ensures`, `transition`, loop `invariant`, `ghost let` and `prove`.",
    ),
    (
        "result",
        "`result`: the value returned by the function. Available in `ensures`.",
    ),
    (
        "implies",
        "`implies(a, b)`: `b` whenever `a` holds; `b` is only meaningful under `a`.",
    ),
    (
        "forall",
        "`forall(Type name, ...: condition)`: the condition holds for every value of the variables.",
    ),
    (
        "exists",
        "`exists(Type name, ...: condition)`: the condition holds for some value of the variables.",
    ),
    (
        "settlement::balance",
        "Global account balance after applying or reverting this invocation and burning the supplied actual fee from its payer.",
    ),
    (
        "settlement::total_supply",
        "Global asset supply after applying or reverting this invocation and burning the supplied fee in its fee asset.",
    ),
    (
        "unchanged",
        "Proves that a durable value or every key and value in a StateMap is unchanged since entry.",
    ),
    (
        "unchanged_except",
        "Proves that keys other than one or two exceptions retain both their presence and their values.",
    ),
    (
        "transition",
        "Checks a relation between entry and exit state for every kotoage, including rollback.",
    ),
    (
        "progress",
        "A nonnegative integer rank never grows. While positive it must decrease on the named verified kotoage. Reaching zero requires fair submission and settlement.",
    ),
    (
        "ghost",
        "`ghost let name = expression;` captures an immutable value for subsequent proofs in this scope.",
    ),
    (
        "sum",
        "`sum(map)`: the sum of every value of a `StateMap` whose values are `int`, `decimal` or `quantity`.",
    ),
    (
        "ledger::asset::balance",
        "The balance after the effects this invocation has queued so far, and the entry balance under `old`. In a public `requires` it is the executed ledger read.",
    ),
    (
        "ledger::asset::total_supply",
        "The total of one asset definition after the effects this invocation has queued so far, and the entry total under `old`.",
    ),
    (
        "ledger::nft::owner",
        "The owner of one NFT after the effects this invocation has queued so far, and the entry owner under `old`.",
    ),
];

/// Documentation of one contextual specification name.
pub(super) fn specification_documentation(name: &str) -> Option<&'static str> {
    SPECIFICATION_DOCS
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, text)| *text)
}

/// Contextual specification name at `offset`, when the cursor is on one in a position that gives
/// it its specification meaning.
pub(super) fn specification_name_at(tokens: &[Token], offset: u32) -> Option<&'static str> {
    let index = tokens
        .iter()
        .position(|token| token.range.start <= offset && offset < token.range.end)?;
    let TokenKind::Ident(_) = &tokens[index].kind else {
        return None;
    };
    // Extend the name over its whole `a::b::c` path.
    let mut first = index;
    while first >= 2
        && tokens[first - 1].kind == TokenKind::ColonColon
        && matches!(tokens[first - 2].kind, TokenKind::Ident(_))
    {
        first -= 2;
    }
    let mut last = index;
    while tokens.get(last + 1).map(|token| &token.kind) == Some(&TokenKind::ColonColon)
        && matches!(
            tokens.get(last + 2).map(|token| &token.kind),
            Some(TokenKind::Ident(_))
        )
    {
        last += 2;
    }
    let name = tokens[first..=last]
        .iter()
        .filter_map(|token| match &token.kind {
            TokenKind::Ident(segment) => Some(segment.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("::");
    let (name, _) = SPECIFICATION_DOCS
        .iter()
        .find(|(candidate, _)| *candidate == name)?;
    let next = |offset: usize| tokens.get(last + offset).map(|token| &token.kind);
    let called = next(1) == Some(&TokenKind::LParen);
    let previous = first.checked_sub(1).map(|index| &tokens[index].kind);
    let site = completion_site(tokens, tokens[first].range.start);
    let applies = match *name {
        "requires" | "ensures" => called && matches!(site, CompletionSite::FunctionClause { .. }),
        "invariant" => match site {
            CompletionSite::ItemStart(UnitKind::Seiyaku | UnitKind::Fragment) => {
                matches!(next(1), Some(TokenKind::Ident(_))) && next(2) == Some(&TokenKind::LParen)
            }
            CompletionSite::LoopClause | CompletionSite::Expression => {
                called && loop_clause_at(tokens, first)
            }
            _ => false,
        },
        "transition" | "progress" => {
            matches!(
                site,
                CompletionSite::ItemStart(UnitKind::Seiyaku | UnitKind::Fragment)
            ) && matches!(next(1), Some(TokenKind::Ident(_)))
                && next(2) == Some(&TokenKind::LParen)
        }
        "ghost" => site == CompletionSite::Statement && next(1) == Some(&TokenKind::Let),
        "prove" => called && site == CompletionSite::Statement,
        "verified" | "lemma" => site == CompletionSite::Attribute,
        "result" => {
            !called && site == CompletionSite::Specification && previous != Some(&TokenKind::Dot)
        }
        _ => called && site == CompletionSite::Specification && previous != Some(&TokenKind::Dot),
    };
    applies.then_some(*name)
}

/// Whether the token at `index` follows a loop header: every token back to `for` belongs to the
/// same statement.
fn loop_clause_at(tokens: &[Token], index: usize) -> bool {
    tokens[..index]
        .iter()
        .rev()
        .find(|token| {
            matches!(
                token.kind,
                TokenKind::For | TokenKind::Semicolon | TokenKind::LBrace | TokenKind::RBrace
            )
        })
        .is_some_and(|token| token.kind == TokenKind::For)
}

fn specification_snippet(name: &str, detail: &str, body: &str) -> EditorCompletion {
    snippet(
        name,
        detail,
        body.to_owned(),
        specification_documentation(name)
            .unwrap_or_default()
            .to_owned(),
    )
}

/// Clauses that may follow a complete function signature.
fn function_clause_items(public: bool) -> Vec<EditorCompletion> {
    vec![
        specification_snippet(
            "requires",
            "precondition",
            if public {
                "requires(${1:condition}, ${2:Error::Variant})"
            } else {
                "requires(${1:condition})"
            },
        ),
        specification_snippet("ensures", "postcondition", "ensures(${1:condition})"),
    ]
}

/// Code-free proof statements.
pub(super) fn proof_statement_items() -> [EditorCompletion; 2] {
    [
        specification_snippet(
            "ghost",
            "proof snapshot",
            "ghost let ${1:name} = ${2:expression};",
        ),
        specification_snippet("prove", "stated fact", "prove(${1:condition});"),
    ]
}

/// Forms available only inside a specification. `namespace` is the path already written before
/// the cursor, empty for a bare name.
pub(super) fn specification_items(namespace: &str) -> Vec<EditorCompletion> {
    if namespace.is_empty() {
        return vec![
            specification_snippet("old", "entry value", "old(${1:expression})"),
            specification_snippet("result", "returned value", "result"),
            specification_snippet("implies", "implication", "implies(${1:a}, ${2:b})"),
            specification_snippet(
                "forall",
                "universal quantifier",
                "forall(${1:int} ${2:name}: ${3:condition})",
            ),
            specification_snippet(
                "exists",
                "existential quantifier",
                "exists(${1:int} ${2:name}: ${3:condition})",
            ),
            specification_snippet("sum", "sum of a StateMap", "sum(${1:map})"),
            specification_snippet("unchanged", "state frame", "unchanged(${1:state})"),
            specification_snippet(
                "unchanged_except",
                "map frame",
                "unchanged_except(${1:map}, ${2:key})",
            ),
        ];
    }
    [
        (
            "ledger::asset::total_supply",
            "total_supply(asset_definition: ${1:asset_definition})",
        ),
        ("ledger::nft::owner", "owner(nft: ${1:nft})"),
        (
            "settlement::balance",
            "balance(account: ${1:account}, payer: ${2:payer}, asset_definition: ${3:asset_definition}, fee_asset: ${4:fee_asset}, applied: ${5:applied}, charge: ${6:charge})",
        ),
        (
            "settlement::total_supply",
            "total_supply(asset_definition: ${1:asset_definition}, fee_asset: ${2:fee_asset}, applied: ${3:applied}, charge: ${4:charge})",
        ),
    ]
    .into_iter()
    .filter_map(|(path, body)| {
        let label = path.strip_prefix(namespace)?.strip_prefix("::")?;
        (!label.contains("::")).then(|| {
            snippet(
                label,
                path,
                body.to_owned(),
                specification_documentation(path)
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
    })
    .collect()
}

/// Markdown documentation for a keyword spelling. Both spellings of a branded keyword share
/// the glossary entry.
pub(super) fn keyword_documentation(spelling: &str) -> Option<String> {
    if let Some(entry) = glossary::by_spelling(spelling) {
        return Some(entry.hover_markdown());
    }
    KEYWORD_DOCS
        .iter()
        .find(|(keyword, _)| *keyword == spelling)
        .map(|(_, text)| (*text).to_owned())
}

fn keyword_item(label: &str, detail: &str, documentation: String) -> EditorCompletion {
    EditorCompletion {
        label: label.into(),
        kind: 14,
        detail: detail.into(),
        insert_text: label.into(),
        snippet: false,
        documentation,
        filter_text: None,
        sort_text: None,
    }
}

/// A plain keyword completion documented from the keyword table.
pub(super) fn plain_keyword(keyword: &str) -> EditorCompletion {
    keyword_item(
        keyword,
        "Kotodama keyword",
        keyword_documentation(keyword).unwrap_or_default(),
    )
}

fn snippet(label: &str, detail: &str, body: String, documentation: String) -> EditorCompletion {
    EditorCompletion {
        label: label.into(),
        kind: 15,
        detail: detail.into(),
        insert_text: body,
        snippet: true,
        documentation,
        filter_text: None,
        sort_text: None,
    }
}

/// Both spellings of one branded keyword as adjacent completions. The Japanese item also
/// filters on the romanized spelling, so typing either script finds both.
fn branded_pair(
    romaji: &str,
    label_suffix: &str,
    detail: &str,
    body: impl Fn(&str) -> String,
) -> [EditorCompletion; 2] {
    let entry = glossary::by_spelling(romaji).expect("branded keyword");
    [entry.romaji, entry.kanji].map(|spelling| {
        let label = format!("{spelling}{label_suffix}");
        let mut item = snippet(&label, detail, body(spelling), entry.hover_markdown());
        item.sort_text = Some(format!(
            "{}{label_suffix} {}",
            entry.romaji,
            usize::from(spelling == entry.kanji)
        ));
        if spelling == entry.kanji {
            item.filter_text = Some(format!("{label} {}{label_suffix}", entry.romaji));
        }
        item
    })
}

/// Source-unit declarations offered at the top level of a file.
pub(super) fn source_unit_items() -> Vec<EditorCompletion> {
    let mut items = branded_pair("seiyaku", "", "deployable source unit", |spelling| {
        format!("{spelling} ${{1:Name}} {{\n\t$0\n}}")
    })
    .to_vec();
    items.push(snippet(
        "module",
        "library source unit",
        "module ${1:Name} {\n\t$0\n}".into(),
        keyword_documentation("module").unwrap_or_default(),
    ));
    items
}

/// Declarations offered at the start of an item in the given source unit.
pub(super) fn item_start_items(unit: UnitKind) -> Vec<EditorCompletion> {
    let doc = |keyword: &str| keyword_documentation(keyword).unwrap_or_default();
    let mut items = vec![
        snippet(
            "fn",
            "internal function",
            "fn ${1:name}($2) {\n\t$0\n}".into(),
            doc("fn"),
        ),
        snippet(
            "const",
            "constant",
            "const ${1:int} ${2:NAME} = $0;".into(),
            doc("const"),
        ),
        snippet(
            "struct",
            "record type",
            "struct ${1:Name} {\n\t${2:int} ${3:field};\n}".into(),
            doc("struct"),
        ),
        snippet(
            "enum",
            "nominal data variants",
            "enum ${1:Name} {\n\t${2:Variant} = ${3:1},\n}".into(),
            doc("enum"),
        ),
        snippet(
            "error enum",
            "error codes",
            "error enum ${1:Name} {\n\t${2:Variant} = ${3:1},\n}".into(),
            doc("error"),
        ),
        snippet(
            "include",
            "declaration fragment",
            "include \"${1:./part.ko}\";".into(),
            doc("include"),
        ),
        snippet(
            "import",
            "local module import",
            "import \"${1:./module.ko}\" as ${2:alias};".into(),
            doc("import"),
        ),
    ];
    if matches!(unit, UnitKind::Module | UnitKind::Fragment) {
        items.push(plain_keyword("export"));
    }
    if matches!(unit, UnitKind::Seiyaku | UnitKind::Fragment) {
        items.push(snippet(
            "event",
            "native event declaration",
            "event ${1:Name} {\n\t${2:int} ${3:field};\n}".into(),
            doc("event"),
        ));
        items.push(snippet(
            "permission",
            "instance permission",
            "permission ${1:Admin};".into(),
            doc("permission"),
        ));
        items.push(snippet(
            "import permission",
            "chain permission import",
            "import permission \"${1:CanSetParameters}\" as ${2:ChainAdmin};".into(),
            doc("permission"),
        ));
        items.push(snippet(
            "state",
            "durable state",
            "state ${1:int} ${2:name};".into(),
            doc("state"),
        ));
        items.push(snippet(
            "view fn",
            "read-only public function",
            "view fn ${1:name}($2) authorize(${3:anyone}) -> ${4:int} {\n\t$0\n}".into(),
            doc("view"),
        ));
        items.push(plain_keyword("trigger"));
        items.push(specification_snippet(
            "invariant",
            "durable-state invariant",
            "invariant ${1:name}(${2:condition});",
        ));
        items.push(specification_snippet(
            "transition",
            "transaction property",
            "transition ${1:name}(${2:condition});",
        ));
        items.push(specification_snippet(
            "progress",
            "progress under fair settlement",
            "progress ${1:name}(${2:rank}, ${3:driver});",
        ));
        items.extend(branded_pair(
            "kotoage",
            " fn",
            "authorized public function",
            |spelling| {
                format!("{spelling} fn ${{1:name}}($2) authorize(${{3:Admin}}) {{\n\t$0\n}}")
            },
        ));
        for (romaji, detail) in [
            ("hajimari", "activation hook"),
            ("kaizen", "code-replacement migration hook"),
        ] {
            items.extend(branded_pair(romaji, "", detail, |spelling| {
                format!("{spelling}() {{\n\t$0\n}}")
            }));
        }
    }
    items
}

/// Keywords that may follow `kotoage`/`言挙げ`, `view`, `export` or `error`.
pub(super) fn modifier_items(site: CompletionSite) -> Vec<EditorCompletion> {
    match site {
        CompletionSite::AfterEntrypointModifier => vec![plain_keyword("fn")],
        CompletionSite::AfterExport => ["fn", "const", "struct", "enum", "error"]
            .into_iter()
            .map(plain_keyword)
            .collect(),
        CompletionSite::AfterError => vec![plain_keyword("enum")],
        CompletionSite::FunctionHeader => vec![snippet(
            "authorize",
            "caller authorization",
            "authorize(${1:Admin})".into(),
            keyword_documentation("authorize").unwrap_or_default(),
        )],
        CompletionSite::AfterElse => vec![plain_keyword("if")],
        CompletionSite::FunctionClause { public } => function_clause_items(public),
        CompletionSite::LoopClause => vec![specification_snippet(
            "invariant",
            "loop invariant",
            "invariant(${1:condition})",
        )],
        CompletionSite::Attribute => vec![
            snippet(
                "asset",
                "seiyaku struct attribute",
                r#"asset("${1:definition}")"#.into(),
                "Binds a struct with one `quantity value` field to a literal asset definition for mint, burn and transfer.".into(),
            ),
            snippet(
                "effects",
                "function attribute",
                "effects(${1})".into(),
                "Limits direct and transitive effects to a subset of `state`, `ledger`, `event`, `call` and `host`. An empty list forbids all five.".into(),
            ),
            keyword_item(
                "lemma",
                "proof-only function attribute",
                specification_documentation("lemma").unwrap_or_default().to_owned(),
            ),
            keyword_item(
                "test",
                "function attribute",
                "`#[test]` marks a local test function, run by `koto test`.".to_owned(),
            ),
            keyword_item(
                "verified",
                "function attribute",
                specification_documentation("verified")
                    .unwrap_or_default()
                    .to_owned(),
            ),
        ],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glossary::BRANDED_KEYWORDS;

    fn tokens(text: &str) -> Vec<Token> {
        let file = crate::source::SourceFile::new(crate::source::SourceId(0), "site.ko", text);
        let budget = crate::source::FrontendBudget::v1();
        crate::lexer::lower_lexed_recovering(&file, budget, crate::syntax::lex(&file, budget)).0
    }

    fn site(source: &str) -> CompletionSite {
        let marker = source.find('|').expect("cursor marker");
        let text = source.replacen('|', "", 1);
        completion_site(&tokens(&text), u32::try_from(marker).expect("short source"))
    }

    #[test]
    fn sites_follow_the_grammar_position() {
        let empty_file = CompletionSite::TopLevel {
            fragment: false,
            unit_start: true,
        };
        assert_eq!(site("|"), empty_file);
        assert_eq!(site("se|"), empty_file);
        assert_eq!(site("// note\n誓|"), empty_file);
        assert_eq!(
            site("seiyaku A { | }"),
            CompletionSite::ItemStart(UnitKind::Seiyaku)
        );
        assert_eq!(
            site("誓約 A { kot| }"),
            CompletionSite::ItemStart(UnitKind::Seiyaku)
        );
        assert_eq!(
            site("module M { | }"),
            CompletionSite::ItemStart(UnitKind::Module)
        );
        assert_eq!(
            site("seiyaku A { 言挙げ | }"),
            CompletionSite::AfterEntrypointModifier
        );
        assert_eq!(site("seiyaku A { state | }"), CompletionSite::Type);
        assert_eq!(site("seiyaku A { fn f(int a, | }"), CompletionSite::Type);
        assert_eq!(
            site("seiyaku A { kotoage fn f() | {} }"),
            CompletionSite::FunctionHeader
        );
        // Authorization belongs before the return type; completed guards never offer it again.
        let public_clause = CompletionSite::FunctionClause { public: true };
        assert_eq!(
            site("seiyaku A { 言挙げ fn f() authorize(anyone) -> int | {} }"),
            public_clause
        );
        assert_eq!(
            site("seiyaku A { view fn f() authorize(anyone) -> Option<int> | {} }"),
            public_clause
        );
        assert_eq!(
            site("seiyaku A { view fn f() authorize(anyone) -> () | {} }"),
            public_clause
        );
        assert_eq!(
            site("seiyaku A { view fn f() authorize(anyone) -> Option<| {} }"),
            CompletionSite::Type
        );
        assert_eq!(
            site("seiyaku A { kotoage fn f() authorize(Ad|) {} }"),
            CompletionSite::Authorization
        );
        let private_clause = CompletionSite::FunctionClause { public: false };
        assert_eq!(site("seiyaku A { fn f() | {} }"), private_clause);
        assert_eq!(site("seiyaku A { fn f() -> int | {} }"), private_clause);
        assert_eq!(site("module A { export fn f() | {} }"), private_clause);
        assert_eq!(site("seiyaku A { 始まり() | {} }"), public_clause);
        assert_eq!(
            site("seiyaku A { permission P;  kotoage fn f() authorize(P) | {} }"),
            public_clause
        );
        assert_eq!(
            site("seiyaku A { fn f(int a) requires(a > 0) | {} }"),
            private_clause
        );
        assert_eq!(
            site("seiyaku A { fn f(int a) requires(a > 0) ensures(| {} }"),
            CompletionSite::Specification
        );
        assert_eq!(
            site("seiyaku A { fn f(int a) ensures(implies(a > 0, | {} }"),
            CompletionSite::Specification
        );
        assert_eq!(
            site("seiyaku A { invariant i(| }"),
            CompletionSite::Specification
        );
        assert_eq!(
            site("seiyaku A { fn f() { prove(| } }"),
            CompletionSite::Specification
        );
        assert_eq!(
            site("seiyaku A { fn f() { for i in range(2) | } }"),
            CompletionSite::LoopClause
        );
        assert_eq!(
            site("seiyaku A { fn f() { for i in range(2) invariant(i >= 0) invariant(| } }"),
            CompletionSite::Specification
        );
        assert_eq!(site("seiyaku A { #[| }"), CompletionSite::Attribute);
        assert_eq!(
            site("seiyaku A { transition preserves(| }"),
            CompletionSite::Specification
        );
        assert_eq!(
            site("seiyaku A { progress drains(| }"),
            CompletionSite::Specification
        );
        assert_eq!(
            site("seiyaku A { fn f() { ghost let before = | } }"),
            CompletionSite::Specification
        );
        assert_eq!(
            site("seiyaku A { fn f() { | } }"),
            CompletionSite::Statement
        );
        assert_eq!(
            site("seiyaku A { 始まり() { let x = 1; | } }"),
            CompletionSite::Statement
        );
        assert_eq!(
            site("seiyaku A { fn f() { let x = | } }"),
            CompletionSite::Expression
        );
        assert_eq!(
            site("seiyaku A { fn f() { require(| } }"),
            CompletionSite::Expression
        );
        assert_eq!(
            site("seiyaku A { fn f() { if true {} else | } }"),
            CompletionSite::AfterElse
        );
        assert_eq!(site("seiyaku A { struct S { | } }"), CompletionSite::Type);
        assert_eq!(
            site("seiyaku A { error enum E { | } }"),
            CompletionSite::Nothing
        );
        assert_eq!(site("seiyaku A {} |"), CompletionSite::Nothing);
        // A fragment file can no longer start with a source-unit header.
        assert_eq!(
            site("fn helper() {} |"),
            CompletionSite::TopLevel {
                fragment: true,
                unit_start: false,
            }
        );
        assert_eq!(
            site("| fn helper() {}"),
            CompletionSite::TopLevel {
                fragment: true,
                unit_start: true,
            }
        );
        assert_eq!(
            site("seiyaku A { #[test] | }"),
            CompletionSite::ItemStart(UnitKind::Seiyaku)
        );
    }

    #[test]
    fn branded_items_offer_both_spellings_with_romaji_filtering() {
        let items = item_start_items(UnitKind::Seiyaku);
        for keyword in &BRANDED_KEYWORDS[1..] {
            let romaji = items
                .iter()
                .find(|item| item.label.starts_with(keyword.romaji))
                .expect("romaji item");
            let kanji = items
                .iter()
                .find(|item| item.label.starts_with(keyword.kanji))
                .expect("kanji item");
            assert!(romaji.insert_text.starts_with(keyword.romaji));
            assert!(kanji.insert_text.starts_with(keyword.kanji));
            assert!(
                kanji
                    .filter_text
                    .as_deref()
                    .is_some_and(|text| text.contains(keyword.romaji))
            );
            assert_eq!(romaji.documentation, kanji.documentation);
            assert!(romaji.sort_text < kanji.sort_text);
        }
        let module = item_start_items(UnitKind::Module);
        assert!(
            module
                .iter()
                .all(|item| !item.label.contains("kotoage") && item.label != "state")
        );
        let units = source_unit_items();
        assert_eq!(
            units
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            ["seiyaku", "誓約", "module"]
        );
    }

    #[test]
    fn keyword_predicates_follow_the_generated_table_in_both_scripts() {
        for spelling in crate::lexer::V1_KEYWORDS {
            let kind = crate::lexer::v1_keyword_kind(spelling).expect("V1 keyword");
            assert!(is_keyword(&kind), "`{spelling}` is a keyword");
            assert_eq!(
                is_branded_keyword(&kind),
                glossary::by_spelling(spelling).is_some(),
                "`{spelling}` branding"
            );
        }
        for keyword in &BRANDED_KEYWORDS {
            let romaji = crate::lexer::v1_keyword_kind(keyword.romaji).expect("romaji");
            let kanji = crate::lexer::v1_keyword_kind(keyword.kanji).expect("kanji");
            assert_eq!(romaji, kanji, "both spellings are one token");
            assert!(is_branded_keyword(&kanji));
        }
        for kind in [
            TokenKind::Ident("kotoage_total".into()),
            TokenKind::Semicolon,
            TokenKind::String("seiyaku".into()),
        ] {
            assert!(!is_keyword(&kind) && !is_branded_keyword(&kind), "{kind:?}");
        }
    }

    #[test]
    fn progress_is_contextual_and_describes_the_settlement_assumption() {
        let source = "seiyaku A { progress done(n, tick); fn progress() {} }";
        let tokens = tokens(source);
        let names: Vec<_> = tokens
            .iter()
            .filter_map(|token| specification_name_at(&tokens, token.range.start))
            .collect();
        assert_eq!(names, ["progress"]);
        assert!(
            item_start_items(UnitKind::Seiyaku)
                .iter()
                .any(|item| item.label == "progress" && item.insert_text.contains("driver"))
        );
        assert!(
            specification_documentation("progress")
                .unwrap()
                .contains("settlement")
        );
    }

    #[test]
    fn specification_names_are_documented_only_in_their_positions() {
        let source = "seiyaku A { invariant i(sum(m) == n); #[verified] fn f(int a) -> int requires(a > 0) ensures(result == old(n)) { for i in range(2) invariant(i >= 0) { prove(forall(int x: x == x)); } let result = sum(a); for x in xs invariant(true) {} old.result }";
        let tokens = tokens(source);
        let mut found = Vec::new();
        for token in &tokens {
            if let Some(name) = specification_name_at(&tokens, token.range.start) {
                found.push((token.range.start, name));
            }
        }
        assert_eq!(
            found.iter().map(|(_, name)| *name).collect::<Vec<_>>(),
            [
                "invariant",
                "sum",
                "verified",
                "requires",
                "ensures",
                "result",
                "old",
                "invariant",
                "prove",
                "forall",
                "invariant",
            ],
            "{source}"
        );
        for (name, text) in SPECIFICATION_DOCS {
            assert!(!crate::lexer::V1_KEYWORDS.contains(name), "{name}");
            assert!(!text.is_empty(), "{name}");
        }
        for operation in crate::ast::SpecOp::ALL {
            assert!(
                specification_documentation(operation.source_name()).is_some(),
                "{operation:?}"
            );
        }
        assert_eq!(
            specification_items("ledger::asset")
                .iter()
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            ["total_supply"]
        );
        assert!(
            item_start_items(UnitKind::Module)
                .iter()
                .all(|item| item.label != "invariant")
        );
        assert!(
            item_start_items(UnitKind::Seiyaku)
                .iter()
                .any(|item| item.label == "invariant")
        );
        let requires = |public| {
            modifier_items(CompletionSite::FunctionClause { public })
                .into_iter()
                .find(|item| item.label == "requires")
                .expect("requires clause")
                .insert_text
        };
        assert!(requires(true).contains("Error::Variant"));
        assert!(!requires(false).contains("Error"));
    }

    #[test]
    fn keyword_vocabulary_is_documented_from_v1_keywords() {
        for keyword in crate::lexer::V1_KEYWORDS {
            assert!(
                keyword_documentation(keyword).is_some(),
                "keyword `{keyword}` has no editor documentation"
            );
        }
        for (keyword, _) in KEYWORD_DOCS {
            assert!(crate::lexer::V1_KEYWORDS.contains(keyword));
        }
        for keyword in STATEMENT_KEYWORDS.iter().chain(EXPRESSION_KEYWORDS) {
            assert!(crate::lexer::V1_KEYWORDS.contains(keyword));
        }
        assert_eq!(
            keyword_documentation("言挙げ"),
            keyword_documentation("kotoage")
        );
        for spelling in BRANDED_KEYWORDS
            .iter()
            .flat_map(|keyword| keyword.spellings())
        {
            assert!(
                keyword_documentation(spelling).is_some_and(|text| text.contains("mixed freely"))
            );
        }
        assert!(plain_keyword("view").documentation.contains("read-only"));
    }
}
