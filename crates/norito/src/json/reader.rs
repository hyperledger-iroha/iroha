//! Forward-only JSON tokenization with input-borrowed strings and numbers.

use super::{
    Error, MAX_JSON_VALUE_NESTING_DEPTH, Parser, document_json_value_depth,
    ensure_json_value_depth, number,
};

/// A lexical token borrowing its original spelling from the input.
#[derive(Debug, PartialEq)]
pub enum Token<'a> {
    /// Opening object brace.
    StartObject,
    /// Closing object brace.
    EndObject,
    /// Opening array bracket.
    StartArray,
    /// Closing array bracket.
    EndArray,
    /// Object key without quotes, retaining JSON escapes.
    KeyBorrowed(&'a str),
    /// String value without quotes, retaining JSON escapes.
    StringBorrowed(&'a str),
    /// Original JSON number, without a conversion to a machine numeric type.
    Number(&'a str),
    /// Boolean literal.
    Bool(bool),
    /// Null literal.
    Null,
}

/// A zero-copy token stream. The reader tracks enclosing delimiters without
/// building a structural index or collecting object keys.
pub struct Reader<'a> {
    parser: Parser<'a>,
    document_depth: usize,
    closers: [u8; MAX_JSON_VALUE_NESTING_DEPTH],
    depth: usize,
    after_key: bool,
    finished: bool,
}

impl<'a> Reader<'a> {
    /// Start reading at the beginning of the input.
    pub fn new(input: &'a str) -> Self {
        Self {
            parser: Parser::new(input),
            document_depth: document_json_value_depth(input),
            closers: [0; MAX_JSON_VALUE_NESTING_DEPTH],
            depth: 0,
            after_key: false,
            finished: false,
        }
    }

    /// Return the next token. End of input or an error ends the stream.
    pub fn next_token(&mut self) -> Result<Option<Token<'a>>, Error> {
        if self.finished {
            return Ok(None);
        }
        let result = self.read_token();
        self.finished = !matches!(result, Ok(Some(_)));
        result
    }

    fn read_token(&mut self) -> Result<Option<Token<'a>>, Error> {
        // The active decode budget can change between calls. The document's
        // depth is independent of that budget and needs only one scan.
        ensure_json_value_depth(self.document_depth)?;
        let closer = self.closers[..self.depth].last().copied();
        let p = &mut self.parser;
        p.skip_ws();
        if closer.is_some() && !self.after_key && p.peek() == Some(b',') {
            p.bump();
            p.skip_ws();
        }
        let start = p.position();
        let token = match p.peek() {
            Some(open @ (b'{' | b'[')) => {
                p.bump();
                // The complete-document depth check bounds every opening delimiter.
                let object = open == b'{';
                self.closers[self.depth] = if object { b'}' } else { b']' };
                self.depth += 1;
                if object {
                    Token::StartObject
                } else {
                    Token::StartArray
                }
            }
            Some(close @ (b'}' | b']')) if Some(close) == closer => {
                p.bump();
                self.depth -= 1;
                if close == b'}' {
                    Token::EndObject
                } else {
                    Token::EndArray
                }
            }
            Some(b'"') => {
                let key = closer == Some(b'}') && !self.after_key;
                // Validate escapes in place. Raw token slices are never charged
                // as decoded fields or unescaped into scratch storage.
                if let Err(error) = p.skip_string() {
                    if matches!(error, Error::UnterminatedString { .. }) {
                        let (byte, line, col) = p.pos_meta(start);
                        return Err(if key {
                            Error::UnterminatedKey { byte, line, col }
                        } else {
                            Error::UnexpectedEof { byte, line, col }
                        });
                    }
                    return Err(error);
                }
                let text = &p.input()[start + 1..p.position() - 1];
                if key {
                    p.skip_ws();
                    if p.peek() != Some(b':') {
                        let (byte, line, col) = p.pos_meta(p.position());
                        return Err(if p.peek() == Some(b'"') {
                            Error::UnexpectedQuote { byte, line, col }
                        } else {
                            Error::ExpectedColon { byte, line, col }
                        });
                    }
                    p.bump();
                    Token::KeyBorrowed(text)
                } else {
                    Token::StringBorrowed(text)
                }
            }
            Some(b't' | b'f') => Token::Bool(p.parse_bool()?),
            Some(b'n') => {
                p.parse_null()?;
                Token::Null
            }
            Some(b'-' | b'0'..=b'9') => {
                let raw = number::token(p.input(), start)?;
                p.i += raw.len();
                Token::Number(raw)
            }
            None if closer.is_none() => return Ok(None),
            other => {
                let (byte, line, col) = p.pos_meta(start);
                return Err(match other {
                    Some(b'}') => Error::UnexpectedObjectEnd { byte, line, col },
                    Some(b']') => Error::UnexpectedArrayEnd { byte, line, col },
                    Some(b',') => Error::UnexpectedComma { byte, line, col },
                    Some(b':') => Error::UnexpectedColon { byte, line, col },
                    None => Error::UnexpectedEof { byte, line, col },
                    _ => Error::UnexpectedValue { byte, line, col },
                });
            }
        };
        // Only the token immediately after a key can be that key's value.
        // A closing delimiter finishes a nested value just like a scalar.
        self.after_key = matches!(token, Token::KeyBorrowed(_));
        Ok(Some(token))
    }

    /// Iterate over the remaining tokens, yielding at most one error.
    pub fn tokens(&mut self) -> Tokens<'_, 'a> {
        Tokens { reader: self }
    }

    /// Return the next token, or no token once the stream has ended.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Token<'a>>, Error> {
        self.next_token()
    }
}

/// Iterator over the remaining tokens of a reader.
pub struct Tokens<'r, 'a> {
    reader: &'r mut Reader<'a>,
}

impl<'a> Iterator for Tokens<'_, 'a> {
    type Item = Result<Token<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        self.reader.next_token().transpose()
    }
}

impl std::iter::FusedIterator for Tokens<'_, '_> {}

#[cfg(test)]
mod tests {
    use super::{Error, Reader, Token::*};
    use crate::core::{DecodeLimits, with_decode_limits_scope};

    #[test]
    fn reader_resumes_object_keys_after_nested_values() {
        let input = r#"{"a":[{"n":[],"b":false}],"b":{},"c":"x"}"#;
        let mut reader = Reader::new(input);
        assert_eq!(reader.next().unwrap(), Some(StartObject));
        assert_eq!(
            reader.tokens().collect::<Result<Vec<_>, _>>().unwrap(),
            [
                KeyBorrowed("a"),
                StartArray,
                StartObject,
                KeyBorrowed("n"),
                StartArray,
                EndArray,
                KeyBorrowed("b"),
                Bool(false),
                EndObject,
                EndArray,
                KeyBorrowed("b"),
                StartObject,
                EndObject,
                KeyBorrowed("c"),
                StringBorrowed("x"),
                EndObject,
            ]
        );
        assert_eq!(reader.next_token().unwrap(), None);
    }

    #[test]
    fn reader_borrows_raw_tokens_without_decoded_field_charges() {
        let input = r#"{"\u0061":"雪\"\\","a":-2.5E+999}"#;
        let limits = DecodeLimits::new(usize::MAX, 0, 0, 0, 1);
        with_decode_limits_scope(limits, || {
            let mut reader = Reader::new(input);
            for expected in [
                StartObject,
                KeyBorrowed(r#"\u0061"#),
                StringBorrowed(r#"雪\"\\"#),
                KeyBorrowed("a"),
                Number("-2.5E+999"),
                EndObject,
            ] {
                let actual = reader.next_token().unwrap().unwrap();
                assert_eq!(actual, expected);
                if let KeyBorrowed(text) | StringBorrowed(text) | Number(text) = actual {
                    assert!(input.as_bytes().as_ptr_range().contains(&text.as_ptr()));
                }
            }
            assert_eq!(reader.next().unwrap(), None);
        });
    }

    #[test]
    fn reader_checks_the_active_depth_budget_each_time() {
        let mut reader = Reader::new("[0]");
        assert_eq!(reader.next().unwrap(), Some(StartArray));
        let limits = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 0);
        assert!(with_decode_limits_scope(limits, || reader.next_token()).is_err());
        assert_eq!(reader.next_token().unwrap(), None);
    }

    #[test]
    fn reader_surfaces_malformed_input_once() {
        for input in ["?", "[", r#"{"a""#, r#""\q""#, "01", "[1,,2]"] {
            let mut reader = Reader::new(input);
            let mut tokens = reader.tokens();
            assert!(tokens.any(|token| token.is_err()), "{input:?}");
            assert!(tokens.next().is_none());
            assert_eq!(reader.next().unwrap(), None);
        }
        let input = format!("{{\"key\":{}1}}", ":".repeat(100_000));
        let mut reader = Reader::new(&input);
        assert_eq!(reader.next().unwrap(), Some(StartObject));
        assert_eq!(reader.next().unwrap(), Some(KeyBorrowed("key")));
        assert!(matches!(
            reader.next(),
            Err(Error::UnexpectedColon { byte: 7, .. })
        ));
        assert_eq!(reader.next().unwrap(), None);
    }
}
