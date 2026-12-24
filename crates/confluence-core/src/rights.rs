//! What an account or a chat allows, asked in one place by the service and the
//! interfaces.

use crate::model::{Account, Chat};

/// Whether a chat allows something: its own list when it has one, else the
/// account's list. `cap` is a name of `model::cap`.
pub fn allows(account: &Account, chat: &Chat, cap: &str) -> bool {
    match &chat.caps {
        Some(caps) => caps.iter().any(|c| c == cap),
        None => account.caps.iter().any(|c| c == cap),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::cap;

    #[test]
    fn allows_reads_the_chat_list_first() {
        let mut account: Account = serde_json::from_value(json!({
            "id": "demo-1", "protocol": "demo", "label": "demo@localhost", "display_name": null,
            "state": { "state": "online" },
        }))
        .unwrap();
        let mut chat = Chat::default();
        assert!(!allows(&account, &chat, cap::MSG_EDIT));

        // Without a list of its own the chat follows the account.
        account.caps = vec![cap::MSG_EDIT.into()];
        assert!(allows(&account, &chat, cap::MSG_EDIT) && !allows(&account, &chat, cap::MSG_PIN));

        // With one, the account is not asked: neither to add nor to take away.
        chat.caps = Some(Vec::new());
        assert!(!allows(&account, &chat, cap::MSG_EDIT));
        chat.caps = Some(vec![cap::MSG_PIN.into()]);
        assert!(allows(&account, &chat, cap::MSG_PIN) && !allows(&account, &chat, cap::MSG_EDIT));
    }
}
