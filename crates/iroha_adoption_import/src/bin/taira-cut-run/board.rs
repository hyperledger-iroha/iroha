//! What the four seats tell each other outside the consensus messages.
//!
//! Each `vote` writes one small text file into BOARD, a private folder on the host of the four
//! seats. `submit-first` reads all four and then creates the order file. The order is the one
//! point after which there is no way back. The consensus itself never depends on this folder.
//!
//! Working choice, question 32 in `cut-run.md`: one folder and one operating system account for
//! the four seats, because all four run on one host.

use super::{Path, Result, digest};
use iroha_adoption_import::taira_cut::RunBlock;
use iroha_fs::{PrivateDirectory, PublishMode};
use std::{fmt::Write as _, path::PathBuf};

/// The order of `submit-first`. Its content is the digest of the signed choices.
const ORDER: &str = "submit-first";
const ORDER_LIMIT: usize = 80;
const REPORT_LIMIT: usize = 2048;
const HEADER: &str = "taira-cut-seat-v1";
/// Reads can meet the moment in which another seat replaces its file.
const READS: usize = 5;

/// What a seat is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    /// Not all four seats are connected, or something else is not ready.
    Waiting,
    /// Four of four connected at A, and this seat has signed only timeouts at A+1.
    Idle,
    /// The order was given, and the two blocks are not both final here.
    Voting,
    /// A+1 and A+2 are final and stored here.
    Done,
}

impl Phase {
    const ALL: [(Self, &'static str); 4] = [
        (Self::Waiting, "waiting"),
        (Self::Idle, "idle"),
        (Self::Voting, "voting"),
        (Self::Done, "done"),
    ];

    pub(super) fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find_map(|(phase, name)| (*phase == self).then_some(*name))
            .unwrap_or("unknown")
    }
}

/// The public state of one seat. It holds no key, no address and no setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Report {
    /// 1 to 4, the order of the validators in the signed choices.
    pub(super) seat: usize,
    pub(super) choices: [u8; 32],
    /// Grows with every report, so a reader sees that the seat is alive without any clock.
    pub(super) beat: u64,
    pub(super) phase: Phase,
    /// Seats that are connected, with this one.
    pub(super) connected: usize,
    pub(super) blocks: [Option<RunBlock>; 2],
}

impl Report {
    fn text(&self) -> String {
        let mut text = format!(
            "{HEADER}\nseat {}\nchoices {}\nbeat {}\nphase {}\nconnected {}\n",
            self.seat,
            hex::encode(self.choices),
            self.beat,
            self.phase.name(),
            self.connected
        );
        for block in &self.blocks {
            // Writing to a string cannot fail.
            let _ = match block {
                None => writeln!(text, "block -"),
                Some(made) => writeln!(
                    text,
                    "block {} {} {}",
                    made.height,
                    hex::encode(made.block),
                    hex::encode(made.result)
                ),
            };
        }
        text
    }

    fn parse(text: &str) -> Result<Self> {
        let lines: Vec<&str> = text.lines().collect();
        let [header, seat, choices, beat, phase, connected, first, second] = lines[..] else {
            return Err("a report on BOARD has another form".into());
        };
        let field = |line: &str, name: &str| -> Result<String> {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix(' '))
                .map(str::to_owned)
                .ok_or_else(|| "a report on BOARD has another form".into())
        };
        let block = |line: &str| -> Result<Option<RunBlock>> {
            let value = field(line, "block")?;
            if value == "-" {
                return Ok(None);
            }
            let parts: Vec<&str> = value.split(' ').collect();
            let [height, block, result] = parts[..] else {
                return Err("a report on BOARD has another form".into());
            };
            Ok(Some(RunBlock {
                height: height.parse()?,
                block: digest(block)?,
                result: digest(result)?,
            }))
        };
        let phase = field(phase, "phase")?;
        let report = Self {
            seat: field(seat, "seat")?.parse()?,
            choices: digest(&field(choices, "choices")?)?,
            beat: field(beat, "beat")?.parse()?,
            phase: Phase::ALL
                .iter()
                .find_map(|(value, name)| (*name == phase).then_some(*value))
                .ok_or("a report on BOARD has an unknown phase")?,
            connected: field(connected, "connected")?.parse()?,
            blocks: [block(first)?, block(second)?],
        };
        if header != HEADER || report.text() != text {
            return Err("a report on BOARD has another form".into());
        }
        Ok(report)
    }
}

/// The shared folder. Each access opens it again, so a folder that comes back is used again.
pub(super) struct Board {
    path: PathBuf,
}

impl Board {
    /// Name the folder without a look at it. After the order a seat needs no BOARD.
    pub(super) fn at(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
        }
    }

    pub(super) fn open(path: &Path) -> Result<Self> {
        let board = Self::at(path);
        board.folder()?;
        Ok(board)
    }

    fn folder(&self) -> Result<PrivateDirectory> {
        PrivateDirectory::open(&self.path)
            .map_err(|error| format!("cannot open BOARD as a private folder: {error}").into())
    }

    fn name(seat: usize) -> String {
        format!("seat-{seat}")
    }

    fn read(&self, name: &str, limit: usize) -> Result<Option<String>> {
        let folder = self.folder()?;
        let mut last = None;
        for _ in 0..READS {
            match folder.read_optional(name, limit) {
                Ok(Some(bytes)) => return Ok(Some(String::from_utf8(bytes.to_vec())?)),
                Ok(None) => return Ok(None),
                Err(error) => last = Some(error),
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err(format!(
            "cannot read {name} on BOARD: {}",
            last.map(|error| error.to_string()).unwrap_or_default()
        )
        .into())
    }

    /// Replace this seat's own report.
    pub(super) fn write(&self, report: &Report) -> Result<()> {
        self.folder()?
            .write_atomic(
                Self::name(report.seat),
                report.text().as_bytes(),
                PublishMode::Replace,
            )
            .map_err(|error| format!("cannot write on BOARD: {error}").into())
    }

    /// The report of one seat, 1 to 4.
    pub(super) fn report(&self, seat: usize) -> Result<Option<Report>> {
        let Some(text) = self.read(&Self::name(seat), REPORT_LIMIT)? else {
            return Ok(None);
        };
        let report = Report::parse(&text)?;
        if report.seat != seat {
            return Err("a report on BOARD belongs to another seat".into());
        }
        Ok(Some(report))
    }

    /// Whether the order for these choices was given. An order for other choices is refused.
    pub(super) fn ordered(&self, choices: &[u8; 32]) -> Result<bool> {
        self.ordered_for(choices, &[])
    }

    /// [`Self::ordered`] for choices that replace earlier ones. The order for an earlier link
    /// counts: it ended the way back for this last old block, not for one file of choices.
    pub(super) fn ordered_for(&self, choices: &[u8; 32], replaced: &[[u8; 32]]) -> Result<bool> {
        let Some(text) = self.read(ORDER, ORDER_LIMIT)? else {
            return Ok(false);
        };
        let given = digest(text.trim_end())?;
        if given != *choices && !replaced.contains(&given) {
            return Err("BOARD holds the order of a run with other signed choices".into());
        }
        Ok(true)
    }

    /// Create the order file. It is never replaced and never removed by this program.
    ///
    /// A seat that knows the order from its own marks also calls it, for a new BOARD.
    pub(super) fn order(&self, choices: &[u8; 32]) -> Result<()> {
        let folder = self.folder()?;
        folder
            .write_atomic(
                ORDER,
                hex::encode(choices).as_bytes(),
                PublishMode::CreateNew,
            )
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::AlreadyExists => "the order was given already".to_owned(),
                _ => format!(
                    "cannot tell whether the order was given: {error}. Look for the file \
                     `submit-first` on BOARD before you do anything else"
                ),
            })?;
        folder.sync()?;
        Ok(())
    }
}
