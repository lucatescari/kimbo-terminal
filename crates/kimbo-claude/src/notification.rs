//! What Claude Code's `Notification` hook is about.

/// What Claude waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// The user's permission.
    Permission,
    /// An answer, or a key.
    Answer,
}

/// What a notification of type `kind` (`notification_type`) asks for. `None`
/// when Claude waits for nothing: it is idle, a login ended, a background
/// agent is done. An older Claude sends no type, so its message decides.
pub fn asks(kind: Option<&str>, message: Option<&str>) -> Option<Ask> {
    match kind {
        Some("permission_prompt") => Some(Ask::Permission),
        Some(
            "elicitation_dialog"
            | "elicitation_url_dialog"
            | "agent_needs_input"
            | "quota_auto_resume_stale",
        ) => Some(Ask::Answer),
        Some(_) => None,
        None => message
            .is_some_and(|m| m.to_lowercase().contains("permission"))
            .then_some(Ask::Permission),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_type_decides_and_not_the_words() {
        let idle = Some("Claude is waiting for your input");
        let perm = Some("Claude needs your permission");
        assert_eq!(asks(Some("permission_prompt"), idle), Some(Ask::Permission));
        assert_eq!(asks(Some("elicitation_dialog"), None), Some(Ask::Answer));
        assert_eq!(asks(Some("agent_needs_input"), perm), Some(Ask::Answer));
        for quiet in ["idle_prompt", "auth_success", "agent_completed", "new", ""] {
            assert_eq!(asks(Some(quiet), perm), None, "{quiet}");
        }
    }

    #[test]
    fn without_a_type_the_message_decides() {
        assert_eq!(asks(None, Some("Needs Permission")), Some(Ask::Permission));
        assert_eq!(asks(None, Some("Claude is waiting")), None);
        assert_eq!(asks(None, None), None);
    }
}
