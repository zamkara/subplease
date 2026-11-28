//! Integration tests: the real binary against fixtures and a local mock of
//! the SubSource API. No test touches the network or a real API key.

mod common;

mod cli;
mod config;
mod e2e;
mod paths;
mod update;
