//! Names and icons of the networks accounts connect to.

use confluence_core::model::{Account, Protocol};

use crate::i18n::tr;

pub fn name(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Matrix => tr("Matrix"),
        Protocol::Whatsapp => tr("WhatsApp"),
        Protocol::Telegram => tr("Telegram"),
        Protocol::Demo => tr("Demo"),
    }
}

/// The name the user knows a network by: a Matrix account on Beeper's
/// server is Beeper to them.
pub fn name_for(protocol: Protocol, accounts: &[Account]) -> &'static str {
    let beeper = protocol == Protocol::Matrix
        && accounts.iter().any(|a| a.protocol == Protocol::Matrix && a.label.to_lowercase().ends_with(":beeper.com"));
    if beeper { tr("Beeper") } else { name(protocol) }
}

pub fn icon(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Matrix => "confluence-matrix-symbolic",
        Protocol::Whatsapp => "confluence-whatsapp-symbolic",
        Protocol::Telegram => "confluence-telegram-symbolic",
        Protocol::Demo => "applications-science-symbolic",
    }
}

/// The networks with a linked account, each once, in the order linked.
pub fn linked(accounts: &[Account]) -> Vec<Protocol> {
    let mut out = Vec::new();
    for account in accounts {
        if !out.contains(&account.protocol) {
            out.push(account.protocol);
        }
    }
    out
}
