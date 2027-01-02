//! Print the `h2c` hint of signed messages, one hex message per line of standard input.
use sccp_solana::bls::host;
use std::io::{BufRead, Write};

fn main() {
    let out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("read stdin");
        let text = line.trim().trim_start_matches("0x");
        if text.len() != 64 || !text.is_ascii() {
            eprintln!("expected 32 hex bytes per line");
            std::process::exit(2);
        }
        let mut message = [0u8; 32];
        for (i, byte) in message.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap_or_else(|_| {
                eprintln!("expected 32 hex bytes per line");
                std::process::exit(2)
            });
        }
        let hint = host::hint(&message).expect("a message outside the refused exceptional set");
        let hex: String = hint.iter().map(|b| format!("{b:02x}")).collect();
        writeln!(out.lock(), "{hex}").expect("write stdout");
    }
}
