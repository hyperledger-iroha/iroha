//! CLI output helpers for text/JSON normalization.

use eyre::Result;
use norito::json::JsonSerialize;

use crate::{CliOutputFormat, RunContext};

/// Emit JSON output or a text summary, depending on the CLI output format.
pub fn print_with_optional_text<C, T>(context: &mut C, text: Option<String>, json: &T) -> Result<()>
where
    C: RunContext,
    T: JsonSerialize + ?Sized,
{
    match context.output_format() {
        CliOutputFormat::Json => context.print_data(json),
        CliOutputFormat::Text => {
            if let Some(line) = text {
                context.println(line)
            } else {
                context.print_data(json)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_context::TestContext;

    #[test]
    fn print_with_optional_text_prefers_json_in_json_mode() {
        let mut ctx = TestContext::new(CliOutputFormat::Json);
        let payload = norito::json!({"ok": true});
        print_with_optional_text(&mut ctx, Some("hello".into()), &payload).expect("emit");
        assert_eq!(ctx.printed.len(), 1);
        let value: norito::json::Value =
            norito::json::from_str(&ctx.printed[0]).expect("json output");
        assert_eq!(
            value.get("ok").and_then(norito::json::Value::as_bool),
            Some(true)
        );
    }

    #[test]
    fn print_with_optional_text_uses_text_in_text_mode() {
        let mut ctx = TestContext::new(CliOutputFormat::Text);
        let payload = norito::json!({"ok": true});
        print_with_optional_text(&mut ctx, Some("hello".into()), &payload).expect("emit");
        assert_eq!(ctx.printed, vec!["hello"]);
    }

    #[test]
    fn print_with_optional_text_falls_back_to_json_when_missing_text() {
        let mut ctx = TestContext::new(CliOutputFormat::Text);
        let payload = norito::json!({"ok": true});
        print_with_optional_text(&mut ctx, None, &payload).expect("emit");
        assert_eq!(ctx.printed.len(), 1);
        let value: norito::json::Value =
            norito::json::from_str(&ctx.printed[0]).expect("json output");
        assert_eq!(
            value.get("ok").and_then(norito::json::Value::as_bool),
            Some(true)
        );
    }
}
