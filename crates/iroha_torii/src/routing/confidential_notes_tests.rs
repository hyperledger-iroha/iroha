use super::*;
#[test]
fn confidential_notes_cursor_rejects_invalid_values() {
    assert!(confidential_notes_cursor(Some("not-a-height")).is_err());
    assert_eq!(confidential_notes_cursor(Some("42")).unwrap(), Some(42));
    assert_eq!(confidential_notes_cursor(Some("")).unwrap(), None);
}
