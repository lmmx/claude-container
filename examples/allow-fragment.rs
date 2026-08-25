//! Print the squid fragment a `--allow` selection compiles to.
//!
//! The CI job that runs `squid -k parse` needs the fragment as a file, and emitting it
//! from the function the runner itself calls is what makes that check worth running: a
//! fixture pasted into the workflow would keep passing while the generated file failed.
//!
//! `cargo run --example allow-fragment -- github npm > allow.conf`

fn main() {
    let selected: Vec<String> = std::env::args().skip(1).collect();
    print!("{}", claude_container::allow::fragment(&selected));
}
