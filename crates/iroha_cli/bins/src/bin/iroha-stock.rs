//! Stock proof operator. No spending keys or transaction submission.
fn main() -> std::process::ExitCode {
    iroha_cli::stock_operator::main_entry()
}
