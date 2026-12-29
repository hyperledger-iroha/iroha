//! Choices that replace earlier choices for the same last old block.
//!
//! A fault of a program, or the end of a transaction's lifetime, can make a second operation 2
//! necessary. The new choices name the ones that they replace, so all choices for one block form
//! a chain. Nothing that shapes the converted State may differ in it: its receipt, operation 1,
//! is a part of that State. Only the programs with their source, and the two transactions, may.
//!
//! New choices may always name new transactions, also when a seat holds a block with an old one
//! already. An old block that has a certificate is finished with its old transaction, because the
//! four signed the earlier links too: see [`super::AllowedTransactions`].
//!
//! Every earlier link stays in the seat's private folder with its four signatures and with the
//! two files that describe its programs. [`Earlier`] checks them all. It refuses a missing link,
//! a fork, and replaced choices in the place of the present ones. It cannot see a fork whose
//! files somebody else keeps: that needs four validators who sign two replacements for the same
//! choices.
//!
//! [`super::AllowedTransactions`]: crate::taira_cut::AllowedTransactions

use std::fmt;

use iroha_fs::PrivateDirectory;

#[cfg(feature = "native-successor")]
use super::transactions::{self, Checked};
use super::{
    CHOICES_FILE, CHOICES_LIMIT, Choices, CutError, SignedChoices, refuse,
    release::{Release, SourceRecord},
    sha,
};

/// Folder of the earlier links in a seat's private folder. Each link has a folder of its own
/// there, named by the SHA-256 of its signed choices.
pub const FOLDER: &str = "replaced";
/// The release descriptor of a link.
const DESCRIPTOR: &str = "release.norito";
const DESCRIPTOR_LIMIT: usize = 1 << 20;
/// What people state about the tests of the programs in one descriptor. Operation 1 names the
/// file of the first link, and each choices name the file of their own programs.
pub const EVIDENCE_FILE: &str = "runtime-qualification.evidence";
/// Longest accepted [`EVIDENCE_FILE`].
pub const EVIDENCE_LIMIT: usize = 64 << 10;
/// Far more than a cut can need.
const LINKS: usize = 16;

/// One value that new choices may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difference {
    /// The node program, or what it says about itself.
    Node,
    /// The program that opens a validator's key.
    SeatSigner,
    /// The program that makes A+1 and A+2.
    CutRun,
    /// The program that converts the State and prepares every request.
    StateConverter,
    /// The program that makes the two transactions.
    TransactionProgram,
    /// The source commit or its tree.
    Commit,
    /// The key that signed the commit.
    CommitKey,
    /// The build record.
    BuildRecord,
    /// The independent review list of the package.
    Review,
    /// What people state about the tests of the programs.
    Evidence,
    /// The transaction in A+1.
    FirstTransaction,
    /// The transaction in A+2.
    SecondTransaction,
}

impl fmt::Display for Difference {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        text.write_str(match self {
            Self::Node => "the node",
            Self::SeatSigner => "the seat signer",
            Self::CutRun => "the run program",
            Self::StateConverter => "the State converter",
            Self::TransactionProgram => "the program that makes the two transactions",
            Self::Commit => "the source commit",
            Self::CommitKey => "the key that signed the commit",
            Self::BuildRecord => "the build record",
            Self::Review => "the review list of the package",
            Self::Evidence => "the evidence about the tests",
            Self::FirstTransaction => "the transaction in A+1",
            Self::SecondTransaction => "the transaction in A+2",
        })
    }
}

/// Compare new choices with the ones that they replace. Returns what differs, in a fixed order.
///
/// Each object is taken apart without `..`, so a new field does not compile before somebody
/// decides whether it may differ. `replaces` is not looked at: [`Earlier::admit`] checks it.
///
/// # Errors
/// Refuses if anything differs that shapes the State at A or the approval of it.
pub fn compare(
    old: (&Choices, &Release),
    new: (&Choices, &Release),
) -> Result<Vec<Difference>, CutError> {
    let was = old.0;
    let Choices {
        source,
        chain,
        carried,
        runtime_certificate_sha256,
        // The descriptors themselves are compared below.
        release_sha256: _,
        dispositions_sha256,
        refused_triggers,
        stopped_sponsorships,
        lanes,
        lanes_sha256,
        reservations,
        accepted_offline_remainders,
        transactions: [first, second],
        evidence,
        replaces: _,
    } = new.0;
    for (equal, reason) in [
        (
            *source == was.source && *chain == was.chain,
            "the new choices name another last old block or other validators than the replaced ones",
        ),
        (
            *carried == was.carried,
            "the new choices name another converted State than the replaced ones",
        ),
        (
            *runtime_certificate_sha256 == was.runtime_certificate_sha256,
            "the new choices name another operation 1 than the replaced ones",
        ),
        (
            *dispositions_sha256 == was.dispositions_sha256
                && *refused_triggers == was.refused_triggers
                && *stopped_sponsorships == was.stopped_sponsorships,
            "the new choices treat a contract otherwise than the replaced ones",
        ),
        (
            *lanes == was.lanes && *lanes_sha256 == was.lanes_sha256,
            "the new choices name other lanes than the replaced ones",
        ),
        (
            *reservations == was.reservations,
            "the new choices reserve other multisig names than the replaced ones",
        ),
        (
            *accepted_offline_remainders == was.accepted_offline_remainders,
            "the new choices give up other offline money than the replaced ones",
        ),
    ] {
        if !equal {
            return refuse(reason);
        }
    }
    let mut changes = compare_release(old.1, new.1)?;
    // The statements about tests belong to exact programs.
    match (changes.is_empty(), *evidence == was.evidence) {
        (true, true) => {}
        (false, false) => changes.push(Difference::Evidence),
        (true, false) => {
            return refuse("the programs are the same, so the evidence about them must be too");
        }
        (false, true) => return refuse("the new programs need an evidence file of their own"),
    }
    if *first != was.transactions[0] {
        changes.push(Difference::FirstTransaction);
    }
    if *second != was.transactions[1] {
        changes.push(Difference::SecondTransaction);
    }
    Ok(changes)
}

fn compare_release(was: &Release, new: &Release) -> Result<Vec<Difference>, CutError> {
    let Release {
        network,
        validator,
        image_size,
        image_sha256,
        build_sha256,
        source:
            SourceRecord {
                record_sha256,
                commit,
                tree,
                signer,
                features_sha256,
                seat_signer_sha256,
                cut_run_sha256,
                verify_history_sha256,
                cut_transactions_sha256,
            },
        review_sha256,
        runtime_release,
        selection,
        selection_sha256,
        published_sha256,
        controllers,
        keyed_schema,
        stock_selected,
    } = new;
    if *network != was.network || *validator != was.validator {
        return refuse(
            "the new release is for another network or another program than the old one",
        );
    }
    // The State at A holds the selection and the definitions of the first release.
    if *selection != was.selection
        || *selection_sha256 != was.selection_sha256
        || *published_sha256 != was.published_sha256
        || *controllers != was.controllers
        || *keyed_schema != was.keyed_schema
        || *stock_selected != was.stock_selected
    {
        return refuse("the new release has other runtime definitions than the replaced one");
    }
    let from = &was.source;
    let changed = [
        (
            Difference::Node,
            *image_size != was.image_size
                || *image_sha256 != was.image_sha256
                || *build_sha256 != was.build_sha256
                || *features_sha256 != from.features_sha256
                // It covers the build and therefore the commit.
                || *runtime_release != was.runtime_release,
        ),
        (
            Difference::SeatSigner,
            *seat_signer_sha256 != from.seat_signer_sha256,
        ),
        (Difference::CutRun, *cut_run_sha256 != from.cut_run_sha256),
        (
            Difference::StateConverter,
            *verify_history_sha256 != from.verify_history_sha256,
        ),
        (
            Difference::TransactionProgram,
            *cut_transactions_sha256 != from.cut_transactions_sha256,
        ),
        (
            Difference::Commit,
            *commit != from.commit || *tree != from.tree,
        ),
        (Difference::CommitKey, *signer != from.signer),
        (
            Difference::BuildRecord,
            *record_sha256 != from.record_sha256,
        ),
        (Difference::Review, *review_sha256 != was.review_sha256),
    ];
    Ok(changed
        .into_iter()
        .filter_map(|(what, differs)| differs.then_some(what))
        .collect())
}

/// The two files that describe the programs of one link, in their exact bytes.
#[derive(Clone, Copy, Debug)]
pub struct Programs<'a> {
    /// The release descriptor.
    pub descriptor: &'a [u8],
    /// The file [`EVIDENCE_FILE`]. Only its first lines are read here. The importer reads all of
    /// it and shows it to the validators before they sign.
    pub evidence: &'a [u8],
}

impl Programs<'_> {
    /// The release, if these are the files that the choices name.
    fn of(self, choices: &Choices) -> Result<Release, CutError> {
        if sha(self.descriptor) != choices.release_sha256 {
            return refuse("the release descriptor is not the one that the choices name");
        }
        if sha(self.evidence) != choices.evidence {
            return refuse("the evidence about the tests is not the one that the choices name");
        }
        let release = Release::open(self.descriptor)?;
        if !self
            .evidence
            .starts_with(release.evidence_head().as_bytes())
        {
            return refuse("the evidence about the tests names other programs than the descriptor");
        }
        Ok(release)
    }
}

/// One earlier link: choices with four valid signatures, and the two files that they name.
#[derive(Debug, PartialEq, Eq)]
pub struct Link {
    signed: SignedChoices,
    release: Release,
    descriptor: Vec<u8>,
    evidence: Vec<u8>,
}

impl Link {
    /// Open the three files of one link.
    ///
    /// The four keys come from the choices themselves. [`Earlier::admit`] compares them with the
    /// next link, and the caller compares the last one with its archive.
    ///
    /// # Errors
    /// Refuses everything that [`SignedChoices::open`] refuses, another descriptor, and other
    /// evidence or evidence about other programs.
    pub fn open(choices: &[u8], programs: Programs<'_>) -> Result<Self, CutError> {
        let signed = SignedChoices::open(choices)?;
        Ok(Self {
            release: programs.of(signed.choices())?,
            signed,
            descriptor: programs.descriptor.to_vec(),
            evidence: programs.evidence.to_vec(),
        })
    }

    /// The choices with their signatures.
    #[must_use]
    pub const fn signed(&self) -> &SignedChoices {
        &self.signed
    }

    /// The release that they approved.
    #[must_use]
    pub const fn release(&self) -> &Release {
        &self.release
    }

    fn programs(&self) -> Programs<'_> {
        Programs {
            descriptor: &self.descriptor,
            evidence: &self.evidence,
        }
    }
}

/// All earlier links from the first to the last. Empty for the first choices.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Earlier {
    links: Vec<Link>,
}

impl Earlier {
    /// Read the folder [`FOLDER`] in the private folder of this seat. No folder means that no
    /// choices were replaced.
    ///
    /// # Errors
    /// Refuses unsafe file custody, a link without one of its three files, a folder with another
    /// name than the SHA-256 of its choices, and everything that [`Self::join`] refuses.
    pub fn read(local: &PrivateDirectory) -> Result<Self, String> {
        let unreadable = |error| format!("cannot read LOCAL/{FOLDER}: {error}");
        let Some(folder) = local.open_child_optional(FOLDER).map_err(unreadable)? else {
            return Ok(Self::default());
        };
        let mut links = Vec::new();
        for name in folder.entries(LINKS).map_err(unreadable)? {
            let place = format!("LOCAL/{FOLDER}/{}", name.to_string_lossy());
            let (choices, descriptor, evidence) = folder
                .open_child(&name)
                .and_then(|link| {
                    let files = (
                        link.read(CHOICES_FILE, CHOICES_LIMIT)?,
                        link.read(DESCRIPTOR, DESCRIPTOR_LIMIT)?,
                        link.read(EVIDENCE_FILE, EVIDENCE_LIMIT)?,
                    );
                    link.revalidate()?;
                    Ok(files)
                })
                .map_err(|error| {
                    format!(
                        "{place} must hold {CHOICES_FILE}, {DESCRIPTOR} and {EVIDENCE_FILE}: \
                         {error}"
                    )
                })?;
            let programs = Programs {
                descriptor: &descriptor,
                evidence: &evidence,
            };
            let link =
                Link::open(&choices, programs).map_err(|error| format!("{place}: {error}"))?;
            let sha256 = hex::encode(link.signed.sha256());
            if name.to_str() != Some(sha256.as_str()) {
                return Err(format!(
                    "{place} holds the choices {sha256}. A link has the name of its choices"
                ));
            }
            links.push(link);
        }
        folder.revalidate().map_err(unreadable)?;
        Self::join(links).map_err(|error| format!("LOCAL/{FOLDER}: {error}"))
    }

    /// Put the links in their order. They may come in any order.
    ///
    /// # Errors
    /// Refuses a missing link, two links that replace the same choices, and a link that changes
    /// more than [`compare`] allows.
    pub fn join(mut links: Vec<Link>) -> Result<Self, CutError> {
        let mut chain = Self::default();
        while !links.is_empty() {
            let wanted = chain.replaces();
            let mut next = links
                .iter()
                .enumerate()
                .filter(|(_, link)| link.signed.choices().replaces == wanted);
            let at = match (next.next(), next.next()) {
                (Some((at, _)), None) => at,
                (None, _) => {
                    return refuse(
                        "a link of the chain is missing: other choices replace a file that is \
                         not there",
                    );
                }
                (Some(_), Some(_)) => {
                    return refuse(
                        "two choices replace the same choices, or two are the first ones. A fork \
                         is never allowed",
                    );
                }
            };
            let link = links.remove(at);
            chain.admit(link.signed.choices(), link.programs())?;
            chain.links.push(link);
        }
        Ok(chain)
    }

    /// The links from the first to the last.
    #[must_use]
    pub fn links(&self) -> &[Link] {
        &self.links
    }

    /// What the next choices must name in `replaces`. Zero without an earlier link.
    #[must_use]
    pub fn replaces(&self) -> [u8; 32] {
        self.links
            .last()
            .map_or([0; 32], |link| link.signed.sha256())
    }

    /// The programs that operations 1 and 3 name. Both were signed for the first link, and the
    /// State at A holds operation 1. `own` are the programs of the choices at hand.
    #[must_use]
    pub fn first<'a>(&'a self, own: Programs<'a>) -> Programs<'a> {
        self.links.first().map_or(own, Link::programs)
    }

    /// Require that `choices` are the present ones: the next link after all earlier ones.
    /// Returns what they change; nothing for the first choices.
    ///
    /// # Errors
    /// Refuses other files than the named ones, choices that lie among the earlier links or were
    /// replaced by one of them, choices that replace other choices than the last link, an earlier
    /// transaction of the other new block, a change that [`compare`] refuses, and choices that
    /// change nothing.
    pub fn admit(
        &self,
        choices: &Choices,
        programs: Programs<'_>,
    ) -> Result<Vec<Difference>, CutError> {
        let release = programs.of(choices)?;
        if self
            .links
            .iter()
            .any(|link| link.signed.choices() == choices)
        {
            return refuse("these choices were replaced. Only the last ones of the chain count");
        }
        // Then no transaction of the chain is ever allowed in both blocks.
        let [first, second] = &choices.transactions;
        if self.links.iter().any(|link| {
            let [old_first, old_second] = &link.signed.choices().transactions;
            first == old_second || second == old_first
        }) {
            return refuse("the choices name an earlier transaction for the other new block");
        }
        let Some(last) = self.links.last() else {
            if choices.replaces != [0; 32] {
                return refuse("the choices replace earlier ones, and those files are missing");
            }
            return Ok(Vec::new());
        };
        if choices.replaces == [0; 32] {
            return refuse("there are earlier choices, but these ones do not replace them");
        }
        if choices.replaces != last.signed.sha256() {
            let known = |link: &Link| link.signed.sha256() == choices.replaces;
            return refuse(if self.links.iter().any(known) {
                "the choices replace an earlier link that was replaced already. A fork is never \
                 allowed"
            } else {
                "a link of the chain is missing: the choices replace a file that is not there"
            });
        }
        let changes = compare((last.signed.choices(), &last.release), (choices, &release))?;
        if changes.is_empty() {
            return refuse("the new choices change nothing, so the earlier ones stay in force");
        }
        Ok(changes)
    }

    /// Check both transaction files. `commit` is the release commit of the choices at hand.
    ///
    /// Each text must name the commit of the first link that chose exactly this transaction for
    /// this block. So a transaction that the new choices name again keeps the commit of its own
    /// link, and a new one must name the new commit.
    ///
    /// # Errors
    /// Refuses everything that [`transactions::check`] refuses.
    #[cfg(feature = "native-successor")]
    pub fn check_transactions(
        &self,
        files: [&[u8]; 2],
        commit: &str,
    ) -> Result<[Checked; 2], CutError> {
        let commit_of = |at: usize| {
            let digest = sha(files[at]);
            self.links
                .iter()
                .find(|link| link.signed.choices().transactions[at] == digest)
                .map_or(commit, |link| link.release.source.commit.as_str())
        };
        transactions::check_each(files, [commit_of(0), commit_of(1)])
    }
}

#[cfg(test)]
mod tests;
