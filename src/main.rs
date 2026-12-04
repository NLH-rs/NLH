//! The `nlh` binary: all logic lives in the library crate.

fn main() -> std::process::ExitCode {
    nlh::cli::main()
}
