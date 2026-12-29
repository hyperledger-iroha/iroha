//! `submit-first`: the one command that ends the way back.
//!
//! It holds no key and reads no file of a seat. It reads the four reports on BOARD twice and
//! requires four live, idle seats with the same signed choices. Then the operator types the
//! digest of the choices, and the program creates the order file.

use super::{
    Path, Result,
    board::{Board, Phase, Report},
    digest,
};
use std::{
    io::{BufRead, Write},
    time::Duration,
};

/// Longer than the time between two reports of a seat.
const BETWEEN_READS: Duration = Duration::from_secs(5);
const TYPED_LIMIT: u64 = 200;

pub(super) fn run(board: &Path) -> Result<()> {
    let board = Board::open(board)?;
    let choices = give(
        &board,
        &mut std::io::stdout(),
        &mut std::io::stdin().lock(),
        || {
            std::thread::sleep(BETWEEN_READS);
        },
    )?;
    // The order has already been recorded, even if the last line cannot be shown.
    let _ = writeln!(
        std::io::stdout().lock(),
        "ordered: every seat now hands in its transactions. choices={}\n\
         From here there is only a way forward. Watch the four `vote` programs until each \
         says `done`.",
        hex::encode(choices)
    );
    Ok(())
}

/// Check, ask and create the order. `wait` passes the time between two reads.
pub(super) fn give(
    board: &Board,
    prompt: &mut impl Write,
    typed: &mut impl BufRead,
    mut wait: impl FnMut(),
) -> Result<[u8; 32]> {
    let mut ready = || -> Result<[u8; 32]> {
        let before = idle(board)?;
        wait();
        let after = idle(board)?;
        for (old, new) in before.iter().zip(&after) {
            if new.beat <= old.beat {
                return Err(format!(
                    "seat {} has stopped reporting. Nothing was ordered",
                    new.seat
                )
                .into());
            }
        }
        Ok(after[0].choices)
    };
    let choices = ready()?;
    if board.ordered(&choices)? {
        return Err("the order was given already".into());
    }
    writeln!(
        prompt,
        "All four seats are idle at the last old block. They have signed only timeouts.\n\
         signed choices: {}\n\
         After this step there is only a way forward: the old release can never run again.\n\
         Type the digest of the signed choices from your own record, then press Enter:",
        hex::encode(choices)
    )?;
    prompt.flush()?;
    let mut line = String::new();
    std::io::Read::take(&mut *typed, TYPED_LIMIT).read_line(&mut line)?;
    if digest(line.trim()).ok() != Some(choices) {
        return Err(
            "the typed digest is not the one of the signed choices. Nothing was ordered".into(),
        );
    }
    // The operator can take minutes to type. All four must still be idle.
    if ready()? != choices {
        return Err("the signed choices changed meanwhile. Nothing was ordered".into());
    }
    board.order(&choices)?;
    Ok(choices)
}

/// The four reports, if every seat is idle under the same choices.
fn idle(board: &Board) -> Result<Vec<Report>> {
    let mut reports: Vec<Report> = Vec::with_capacity(4);
    for seat in 1..=4 {
        let report = board
            .report(seat)?
            .ok_or_else(|| format!("seat {seat} has not reported. Nothing was ordered"))?;
        if report.phase != Phase::Idle || report.connected != 4 {
            return Err(format!(
                "seat {seat} is {} with {} of 4 connected. Nothing was ordered",
                report.phase.name(),
                report.connected
            )
            .into());
        }
        if reports
            .first()
            .is_some_and(|first| first.choices != report.choices)
        {
            return Err(
                format!("seat {seat} runs with other signed choices. Nothing was ordered").into(),
            );
        }
        reports.push(report);
    }
    Ok(reports)
}
