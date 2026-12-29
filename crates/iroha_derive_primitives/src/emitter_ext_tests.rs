//! Tests for the shared diagnostic-emitter extension.

use manyhow::{Emitter, Error, error_message};
use quote::quote;

use crate::EmitterExt;

#[test]
fn handles_success_and_error_results() {
    let mut emitter = Emitter::new();
    let value: Option<i32> = emitter.handle::<Error, _>(Ok(42));
    assert_eq!(value, Some(42));
    assert!(emitter.finish_token_stream().is_empty());

    let mut emitter = Emitter::new();
    let value: Option<i32> = emitter.handle::<Error, _>(Err(error_message!("oops").into()));
    assert!(value.is_none());
    assert!(!emitter.finish_token_stream().is_empty());
}

#[test]
fn supports_default_and_existing_tokens() {
    let mut emitter = Emitter::new();
    let value: i32 = emitter.handle_or_default::<Error, _>(Err(error_message!("oops").into()));
    assert_eq!(value, 0);

    let mut emitter = Emitter::new();
    emitter.emit(Error::from(error_message!("err")));
    let tokens = emitter.finish_token_stream_with(quote! { initial });
    let token_string = tokens.to_string();
    assert!(token_string.contains("initial"));
    assert!(token_string.len() > "initial".len());
}
