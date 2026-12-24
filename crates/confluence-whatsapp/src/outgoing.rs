//! Messages on their way out.

use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::reporting_token::generate_message_secret;

/// A secret of one message.
pub fn new_secret() -> [u8; 32] {
    generate_message_secret()
}

/// Puts the secret into a message before it is sent. The library keeps one
/// that is there; one it makes itself is never told, and without it nobody's
/// vote or answer to the message can be read.
pub fn with_secret(mut message: wa::Message, secret: [u8; 32]) -> wa::Message {
    let mut beside = message.message_context_info.take().unwrap_or_default();
    beside.message_secret = Some(secret.to_vec());
    message.message_context_info = MessageField::some(beside);
    message
}
