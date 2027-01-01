//! Streaming object and array visitors with shared delimiter handling.
use super::{
    CoerceKey, Error, JsonDeserialize, KeyRef, Parser, Visitor, try_decode_string_copy, visit_value,
};
// Suspending a visitor for an iterative child moves only this state, leaving
// the original parser available to the child. Keep array and object states
// distinct so they cannot be resumed against the wrong closing delimiter.
pub(super) type MapState = State<b'}'>;
pub(super) type SeqState = State<b']'>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Ready,
    AfterComma,
    PendingValue,
    Finished,
}

pub(super) struct State<const END: u8> {
    position: Position,
    total_entries: usize,
}

impl<const END: u8> State<END> {
    fn open(parser: &mut Parser<'_>) -> Result<Self, Error> {
        let total_entries = parser.preflight_container_entries(Self::START)?;
        Self::enter(parser, total_entries)
    }

    const START: u8 = if END == b']' { b'[' } else { b'{' };

    fn enter(parser: &mut Parser<'_>, total_entries: usize) -> Result<Self, Error> {
        parser.expect(Self::START)?;
        let position = if parser.try_consume_char(END)? {
            Position::Finished
        } else {
            Position::Ready
        };
        Ok(Self {
            position,
            total_entries,
        })
    }

    // A comma belongs to the preceding value. Inspect what follows only
    // when the caller requests another entry or finishes the container.
    fn prepare(&self, parser: &mut Parser<'_>) -> Result<(), Error> {
        parser.skip_ws();
        if self.position == Position::AfterComma && parser.peek() == Some(END) {
            let syntax = if END == b']' {
                super::JsonPreflightSyntax::TrailingArrayComma
            } else {
                super::JsonPreflightSyntax::TrailingObjectComma
            };
            return Err(parser.err_here(syntax.message()));
        }
        Ok(())
    }

    fn complete(&mut self, parser: &mut Parser<'_>) -> Result<(), Error> {
        parser.skip_ws();
        self.position = match parser.peek() {
            Some(b',') => Position::AfterComma,
            Some(end) if end == END => Position::Finished,
            Some(_) => return Err(parser.err_expected_separator_or_end(END)),
            None => {
                let (byte, line, col) = parser.pos_meta(parser.position());
                return Err(Error::UnexpectedEof { byte, line, col });
            }
        };
        parser.bump();
        Ok(())
    }

    fn finish(self, parser: &mut Parser<'_>) -> Result<(), Error> {
        if self.position != Position::Finished {
            self.prepare(parser)?;
            if !parser.try_consume_char(END)? {
                return Err(parser.err_expected_separator_or_end(END));
            }
        }
        Ok(())
    }
}

/// Streaming visitor for a JSON object.
pub struct MapVisitor<'a, 'p> {
    parser: &'p mut Parser<'a>,
    state: MapState,
}

impl<'a, 'p> MapVisitor<'a, 'p> {
    pub(super) fn suspend(self) -> MapState {
        self.state
    }
    pub(super) fn resume(parser: &'p mut Parser<'a>, state: MapState) -> Self {
        Self { parser, state }
    }
    pub(super) fn complete_value(&mut self) -> Result<(), Error> {
        self.state.complete(self.parser)
    }
    /// Begin visiting an object at the parser's current position.
    pub fn new(parser: &'p mut Parser<'a>) -> Result<Self, Error> {
        let state = MapState::open(parser)?;
        Ok(Self { parser, state })
    }
    /// Begin an object inside a container whose preflight already covered it.
    ///
    /// The caller counts and charges the entries; `total_entries` stays zero.
    pub(super) fn covered(parser: &'p mut Parser<'a>) -> Result<Self, Error> {
        let state = MapState::enter(parser, 0)?;
        Ok(Self { parser, state })
    }
    /// Access the underlying parser.
    #[inline]
    pub fn parser(&mut self) -> &mut Parser<'a> {
        self.parser
    }
    /// Return whether the closing delimiter has been consumed.
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.state.position == Position::Finished
    }
    /// Number of entries lexically admitted for this object.
    #[doc(hidden)]
    #[inline]
    pub fn total_entries(&self) -> usize {
        self.state.total_entries
    }
    /// Parse the next object key without materializing its value.
    pub fn next_key(&mut self) -> Result<Option<KeyRef<'a>>, Error> {
        self.next_key_with(Parser::parse_key)
    }
    /// Read the next key while preserving an original escaped-text admission owner.
    ///
    /// The ordinary object lifecycle/colon/escape checks remain shared. Unescaped
    /// text is borrowed from the original source; only escaped text invokes the
    /// exact initialized destination callback. This adds no duplicate, unknown-field
    /// or record policy and funds no enclosing source, record/control or diagnostic.
    ///
    /// # Errors
    /// Preserves original JSON syntax and the caller's exact typed refusal.
    pub fn next_key_with_buffer<B, E>(
        &mut self,
        allocate: impl FnOnce(usize) -> Result<B, E>,
    ) -> Result<Option<KeyRef<'a, B>>, E>
    where
        B: AsMut<[u8]>,
        E: From<Error>,
    {
        self.next_key_with(|parser| parser.parse_key_with_buffer(allocate))
    }
    fn next_key_with<K, E: From<Error>>(
        &mut self,
        parse: impl FnOnce(&mut Parser<'a>) -> Result<K, E>,
    ) -> Result<Option<K>, E> {
        if self.is_finished() {
            return Ok(None);
        }
        if self.state.position == Position::PendingValue {
            return Err(Error::Message(
                "attempted to read a new key before consuming the previous value".into(),
            )
            .into());
        }
        self.state.prepare(self.parser)?;
        if self.parser.try_consume_char(b'}')? {
            self.state.position = Position::Finished;
            return Ok(None);
        }
        let key = parse(self.parser)?;
        self.state.position = Position::PendingValue;
        Ok(Some(key))
    }
    /// Parse the value belonging to the current key.
    pub fn parse_value<T: JsonDeserialize>(&mut self) -> Result<T, Error> {
        self.parse_value_with_parser(T::json_deserialize)
    }
    /// Parse the pending value directly from the underlying parser.
    ///
    /// The closure must consume exactly one JSON value. Object delimiter handling remains owned by
    /// this visitor, so custom seeded decoders can stream into typed owners without constructing an
    /// intermediate [`crate::json::Value`].
    pub fn parse_value_with_parser<T>(
        &mut self,
        parse: impl FnOnce(&mut Parser<'a>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.parse_value_with_parser_typed(parse)
    }
    /// Parse one pending value while retaining an original typed caller refusal.
    ///
    /// Syntax and delimiter errors use the same kernel as ordinary field parsing;
    /// no owned intermediate JSON value is created. `E` must retain conversion
    /// from the original JSON error rather than relabel a local refusal as syntax.
    pub fn parse_value_with_parser_typed<T, E: From<Error>>(
        &mut self,
        parse: impl FnOnce(&mut Parser<'a>) -> Result<T, E>,
    ) -> Result<T, E> {
        if self.state.position != Position::PendingValue {
            return Err(Error::Message("no pending value for current key".into()).into());
        }
        let value = parse(self.parser)?;
        self.complete_value()?;
        Ok(value)
    }
    /// Parse the current value with a custom streaming visitor.
    pub fn parse_value_with<V>(&mut self, visitor: V) -> Result<V::Value, Error>
    where
        V: Visitor<'a>,
    {
        self.parse_value_with_parser(|parser| visit_value(parser, visitor))
    }
    /// Skip the value belonging to the current key.
    pub fn skip_value(&mut self) -> Result<(), Error> {
        self.parse_value_with_parser(Parser::skip_value_lexical)
    }
    /// Parse the next key and typed value as one owned entry.
    pub fn next_entry<T: JsonDeserialize>(&mut self) -> Result<Option<(String, T)>, Error> {
        let Some(key) = self.next_key()? else {
            return Ok(None);
        };
        let owned = match key {
            KeyRef::Borrowed(s) => try_decode_string_copy(s)?,
            KeyRef::Owned(s) => s,
        };
        Ok(Some((owned, self.parse_value()?)))
    }
    /// Fetch the next key and coerce it into `T` using `FromStr`.
    ///
    /// Returns `Ok(None)` when the object has no more entries. Any parse failure from `T::from_str`
    /// is wrapped in a deterministic JSON [`Error`].
    pub fn coerce_key<T>(&mut self) -> Result<Option<T>, Error>
    where
        T: core::str::FromStr,
        T::Err: core::fmt::Display,
    {
        self.next_key()?
            .map(|key| CoerceKey::from(key).parse())
            .transpose()
    }
    /// Fetch the next key/value pair, coercing the key via `FromStr` and
    /// deserializing the value using `JsonDeserialize`.
    pub fn next_entry_coerced<T, V>(&mut self) -> Result<Option<(T, V)>, Error>
    where
        T: core::str::FromStr,
        T::Err: core::fmt::Display,
        V: JsonDeserialize,
    {
        let Some(key) = self.coerce_key()? else {
            return Ok(None);
        };
        Ok(Some((key, self.parse_value()?)))
    }
    /// Finish the object and require its closing delimiter.
    pub fn finish(self) -> Result<(), Error> {
        if self.state.position == Position::PendingValue {
            return Err(Error::Message(
                "object ended before consuming value for current key".into(),
            ));
        }
        self.state.finish(self.parser)
    }
    /// Construct a missing-field error.
    #[inline]
    pub fn missing_field(field: &'static str) -> Error {
        Error::missing_field(field)
    }
    /// Construct a duplicate-field error.
    #[inline]
    pub fn duplicate_field(field: &str) -> Error {
        Error::duplicate_field(field)
    }
    /// Construct an unknown-field error.
    #[inline]
    pub fn unknown_field(field: &str) -> Error {
        Error::unknown_field(field)
    }
}
/// Streaming visitor for a JSON array.
pub struct SeqVisitor<'a, 'p> {
    parser: &'p mut Parser<'a>,
    state: SeqState,
}
impl<'a, 'p> SeqVisitor<'a, 'p> {
    pub(super) fn suspend(self) -> SeqState {
        self.state
    }
    pub(super) fn resume(parser: &'p mut Parser<'a>, state: SeqState) -> Self {
        Self { parser, state }
    }
    pub(super) fn begin_element(&mut self) -> Result<bool, Error> {
        if self.is_finished() {
            return Ok(false);
        }
        self.state.prepare(self.parser)?;
        self.state.position = Position::Ready;
        Ok(true)
    }
    pub(super) fn complete_element(&mut self) -> Result<(), Error> {
        self.state.complete(self.parser)
    }
    /// Begin visiting an array at the parser's current position.
    pub fn new(parser: &'p mut Parser<'a>) -> Result<Self, Error> {
        let state = SeqState::open(parser)?;
        Ok(Self { parser, state })
    }
    /// Begin an array inside a container whose preflight already covered it.
    ///
    /// The caller counts and charges the entries; `total_entries` stays zero.
    pub(super) fn covered(parser: &'p mut Parser<'a>) -> Result<Self, Error> {
        let state = SeqState::enter(parser, 0)?;
        Ok(Self { parser, state })
    }
    /// Access the underlying parser.
    #[inline]
    pub fn parser(&mut self) -> &mut Parser<'a> {
        self.parser
    }
    /// Return whether the closing delimiter has been consumed.
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.state.position == Position::Finished
    }
    /// Exact entries admitted by the original lexical/count preflight.
    #[doc(hidden)]
    pub fn total_entries(&self) -> usize {
        self.state.total_entries
    }
    /// Parse the next typed array element.
    pub fn next_element<T: JsonDeserialize>(&mut self) -> Result<Option<T>, Error> {
        self.next_element_with_parser_typed(T::json_deserialize)
    }
    /// Parse one element with no intermediate value or erasure of caller refusal.
    pub fn next_element_with_parser_typed<T, E: From<Error>>(
        &mut self,
        parse: impl FnOnce(&mut Parser<'a>) -> Result<T, E>,
    ) -> Result<Option<T>, E> {
        if !self.begin_element()? {
            return Ok(None);
        }
        let value = parse(self.parser)?;
        self.complete_element()?;
        Ok(Some(value))
    }
    /// Parse the next element with a custom streaming visitor.
    pub fn next_element_with<V>(&mut self, visitor: V) -> Result<Option<V::Value>, Error>
    where
        V: Visitor<'a>,
    {
        self.next_element_with_parser_typed(|parser| visit_value(parser, visitor))
    }
    /// Skip the next array element.
    pub fn skip_element(&mut self) -> Result<(), Error> {
        self.next_element_with_parser_typed(Parser::skip_value_lexical)
            .map(|_| ())
    }
    /// Finish the array and require its closing delimiter.
    pub fn finish(self) -> Result<(), Error> {
        self.state.finish(self.parser)
    }
}

#[cfg(test)]
#[path = "visitors/destination_tests.rs"]
mod destination_tests;
