//! Offline verifier for the populated native-payment value in a Torii ISO journal record.
use std::{io, process::ExitCode};

fn main() -> ExitCode {
    if iroha_torii::verify_iso_native_payment(io::stdin().lock()) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
