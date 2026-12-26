//! Detects a clock that was ahead when a replay store last saw it.

use std::time::Duration;

/// Tickets with the default minimum lifetime still pass with this lead, and it covers the ordinary
/// corrections of a synchronised clock.
const MAX_LEAD: Duration = Duration::from_secs(30);

/// Refuse to work with a replay store that has already seen a much later time than the clock shows.
///
/// The store refuses every credential that expires before that time. Without this check, a relay
/// whose clock was a day ahead for a moment would call all honest clients expired for a day.
///
/// # Errors
/// Explains to the operator how to continue.
pub(crate) fn check(store: &str, lead: Duration) -> Result<(), String> {
    if lead <= MAX_LEAD {
        return Ok(());
    }
    Err(format!(
        "the {store} has seen a time that is {} s ahead of the present clock, and refuses \
         everything that expires before it. If the present clock is wrong, correct it. Otherwise \
         follow \"After a wrong clock\" in the relay deployment guide",
        lead.as_secs()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_large_lead_is_refused() {
        for lead in [Duration::ZERO, MAX_LEAD] {
            check("store", lead).expect("an ordinary correction");
        }
        let error = check("ticket replay store", Duration::from_secs(86_400)).expect_err("a day");
        assert!(error.contains("ticket replay store") && error.contains("86400 s"));
    }
}
