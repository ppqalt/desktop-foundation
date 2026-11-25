//! Compatibility guard for previously installed greetd PAM templates.

fn main() {
    // Older DF stacks skip the following password handoff if this exits nonzero.
    // Keep that guard during upgrades until the new PAM template is installed.
    std::process::exit(1);
}
