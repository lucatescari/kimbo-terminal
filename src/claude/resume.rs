//! Continuing a Claude Code session in a pane.

use kimbo_claude::SessionId;

/// The arguments that continue `session`. Claude decides what the session may
/// do: no option of an earlier run is added.
pub fn resume_command(session: &SessionId) -> Vec<String> {
    vec!["claude".into(), "--resume".into(), session.to_string()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_these_three_arguments() {
        let id = SessionId::parse("d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d").unwrap();
        assert_eq!(
            resume_command(&id),
            ["claude", "--resume", "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d"]
        );
    }
}
