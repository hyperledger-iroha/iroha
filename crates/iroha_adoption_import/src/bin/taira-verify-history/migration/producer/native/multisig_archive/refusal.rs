//! Why the multisig rows of a State refuse the cut, in words for the operator.
use iroha_crypto::Hash;
use iroha_model_base::state_path::StatePath;
use std::collections::BTreeSet;

/// The code is the one that the other checks of this importer return. The text names the rows
/// and says what the operator can still do.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    pub(super) code: u32,
    pub(super) text: String,
    // The codes that [`Self::with`] added, in their order.
    further: Vec<u32>,
    // Whether a check ended at its first reason. Then there can be more reasons.
    stopped: bool,
}

impl From<u32> for Refusal {
    fn from(code: u32) -> Self {
        Self::stop(code, String::new())
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.code)?;
        if !self.text.is_empty() {
            write!(f, ": {}", self.text)?;
        }
        Ok(())
    }
}

/// A proposal that nobody closed.
#[derive(Clone, Copy)]
pub(super) struct Open {
    pub(super) proposal: Hash,
    pub(super) account: Hash,
}

/// The text of every item in one line, or nothing without an item.
fn list<T>(items: &[T], text: impl Fn(&T) -> String) -> Option<String> {
    let texts: Vec<_> = items.iter().map(text).collect();
    (!texts.is_empty()).then(|| texts.join("; "))
}

impl Refusal {
    /// A check that ended here.
    fn stop(code: u32, text: String) -> Self {
        Self {
            code,
            text,
            further: Vec::new(),
            stopped: true,
        }
    }

    /// A reason that its check found among all rows.
    fn found(code: u32, text: String) -> Self {
        Self {
            stopped: false,
            ..Self::stop(code, text)
        }
    }

    /// Name the row where a check without its own text failed.
    pub(super) fn at(mut self, path: &StatePath) -> Self {
        if self.text.is_empty() {
            self.text = format!("the row `{path}` is not a consistent multisig record");
        }
        self
    }

    /// One refusal for several reasons: the code of this one, and the texts of all.
    pub(super) fn with(mut self, others: impl IntoIterator<Item = Self>) -> Self {
        for other in others {
            self.text = format!("{}\nAlso {other}", self.text);
            self.further.push(other.code);
            self.further.extend(other.further);
            self.stopped |= other.stopped;
        }
        self
    }

    /// What the operator reads: one line for each reason, and a short last line with all codes.
    pub(super) fn report(&self) -> String {
        let codes: Vec<_> = std::iter::once(&self.code)
            .chain(&self.further)
            .map(u32::to_string)
            .collect();
        let rest = if self.stopped {
            "a check stopped early, so there can be more"
        } else {
            "no check stopped early"
        };
        format!(
            "multisig_refused={self}\nmultisig_codes={} ({rest})",
            codes.join(" ")
        )
    }

    pub(super) fn missing(key: &str) -> Self {
        Self::stop(1300, format!("the row `{key}` is missing"))
    }

    pub(super) fn touched(path: &StatePath) -> Self {
        Self::found(
            1296,
            format!(
                "block A changed the multisig row `{path}`. The last block of the old release must \
                 not propose, approve, cancel or invalidate a multisig proposal. It must not \
                 register a multisig account, change the signers, the quorum or the time limit of \
                 one, or finish an account recovery of one. Let the old network make one more block \
                 without such a transaction and use that block as A"
            ),
        )
    }

    pub(super) fn unknown_status(proposal: Hash, status: u32) -> Self {
        Self::stop(
            1323,
            format!("a record of proposal {proposal} has the unknown status {status}"),
        )
    }

    /// A closed proposal whose time does not fit its status.
    pub(super) fn untimely(proposal: Hash, status: u32, closed: u64, expires: u64) -> Self {
        let status = match status {
            0 => "finalized",
            1 => "canceled",
            _ => "expired",
        };
        Self::stop(
            1327,
            format!(
                "proposal {proposal} is recorded as {status} at {closed} ms, but its deadline is \
                 {expires} ms. The old release records a proposal as expired only from its \
                 deadline on, and as finalized or canceled only before it, so no transaction is \
                 known that causes this. Keep this State and give the code to the developers"
            ),
        )
    }

    /// Open proposals without a registered account.
    pub(super) fn unregistered(proposals: &[Open]) -> Option<Self> {
        let list = list(proposals, |open| {
            format!(
                "proposal {} of multisig account {} is not closed, but its account is not registered",
                open.proposal, open.account
            )
        })?;
        Some(Self::found(
            1325,
            format!(
                "{list}. The old release closes every open proposal of an account before it removes \
                 the registration, so no transaction is known that causes this. Keep this State and \
                 give the code to the developers"
            ),
        ))
    }

    /// A refusal of the registry conversion. `unlisted` are the accounts that a registration
    /// names and the address table does not hold.
    pub(super) fn registry(code: u32, unlisted: &BTreeSet<String>) -> Self {
        let text = if unlisted.is_empty() {
            "the registrations of the multisig accounts in this State do not fit together. No \
             transaction is known that causes this. Keep this State and give the code to the \
             developers"
                .to_owned()
        } else {
            let list = unlisted.iter().map(String::as_str).collect::<Vec<_>>();
            format!(
                "a registered multisig account names accounts that this State does not hold: {}. \
                 Such an account was removed, or its owner changed its key while it had no alias. \
                 Register the same account again on the old network and use a later block as A",
                list.join(", ")
            )
        };
        Self::stop(
            code,
            format!(
                "{text}. Not checked because of this: the other registrations, the index of their \
                 signers, and whether each open proposal has its account under the new ID. The other \
                 checks of the proposals do not depend on this"
            ),
        )
    }

    /// Approval outcomes that belong to no proposal.
    pub(super) fn outcomes(paths: &[&StatePath]) -> Option<Self> {
        let list = list(paths, |path| format!("`{path}`"))?;
        Some(Self::found(
            1326,
            format!(
                "no proposal of this State has the same account, instructions and result as these \
                 approval outcomes: {list}"
            ),
        ))
    }

    /// Closed proposals without the record of the transaction that closed them.
    pub(super) fn closed(paths: &[&StatePath]) -> Option<Self> {
        let list = list(paths, |path| format!("`{path}`"))?;
        Some(Self::found(
            1303,
            format!(
                "these closed proposals have no record of the transaction that closed them: {list}"
            ),
        ))
    }
}
