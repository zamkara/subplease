//! `subplease` command-line entry point.

fn main() -> std::process::ExitCode {
    subplease::app::run(std::env::args_os().skip(1).collect())
}
