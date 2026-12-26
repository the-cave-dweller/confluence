//! What linking an account takes, step by step, for each network and each way.
//! Nothing here knows of widgets.

use confluence_core::model::{LoginStart, LoginStep};

/// A network and a way to link an account of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Route {
    WhatsappQr,
    WhatsappNumber,
    /// With the WhatsApp for Android of this very device.
    WhatsappAndroid,
    TelegramQr,
    TelegramNumber,
    Beeper,
    MatrixBrowser,
    MatrixPassword,
}

impl Route {
    /// The demo account has none: it is there at once.
    pub fn of(start: &LoginStart, android: bool) -> Option<Route> {
        Some(match start {
            LoginStart::WhatsappQr => Route::WhatsappQr,
            LoginStart::WhatsappCode { .. } if android => Route::WhatsappAndroid,
            LoginStart::WhatsappCode { .. } => Route::WhatsappNumber,
            LoginStart::TelegramQr { .. } => Route::TelegramQr,
            LoginStart::Telegram { .. } => Route::TelegramNumber,
            LoginStart::Beeper { .. } => Route::Beeper,
            LoginStart::MatrixSso { .. } => Route::MatrixBrowser,
            LoginStart::MatrixPassword { .. } => Route::MatrixPassword,
            _ => return None,
        })
    }

    /// What the user does, in this order.
    pub fn steps(self) -> &'static [&'static str] {
        match self {
            Route::WhatsappQr => {
                &["Open WhatsApp on your phone", "Tap Linked devices, then Link a device", "Point your phone at this code"]
            }
            Route::WhatsappNumber => &[
                "Open WhatsApp on your phone",
                "Tap Linked devices, Link a device, and Link with phone number",
                "Type this code",
            ],
            Route::WhatsappAndroid => {
                &["Open WhatsApp for Android", "Paste the code where WhatsApp asks for it", "Wait here until it is linked"]
            }
            Route::TelegramQr => {
                &["Open Telegram on your phone", "Tap Settings, Devices, then Link desktop device", "Point your phone at this code"]
            }
            Route::TelegramNumber => &[
                "Type your number with its country code",
                "Type the code Telegram sends you",
                "If you use two-step verification, type your password",
            ],
            Route::Beeper => &[
                "Type the e-mail of your Beeper account",
                "Type the code Beeper sends to it",
                "Type your recovery key to read old messages",
            ],
            Route::MatrixBrowser => &["Choose your server", "Sign in with the browser", "Come back here"],
            Route::MatrixPassword => &["Choose your server", "Type your user name and password"],
        }
    }

    /// The step the user is at, from zero, by what the service is at. None where
    /// all of them are done elsewhere, and nothing here can tell how far that is.
    pub fn at(self, step: &LoginStep) -> Option<usize> {
        let asks = match step {
            LoginStep::NeedInput { prompt } => Some(prompt),
            _ => None,
        };
        match self {
            // Something that is asked for comes after all of that, as the
            // password of Telegram does.
            Route::WhatsappQr | Route::WhatsappNumber | Route::WhatsappAndroid | Route::TelegramQr => asks.map(|_| self.steps().len()),
            Route::TelegramNumber => Some(if asks.is_some_and(|prompt| is_secret(prompt)) { 2 } else { 1 }),
            Route::Beeper => Some(1),
            Route::MatrixBrowser | Route::MatrixPassword if asks.is_some_and(|prompt| prompt.contains("server")) => Some(0),
            Route::MatrixBrowser => Some(1),
            // Both are filled in before it begins.
            Route::MatrixPassword => Some(if asks.is_some() { 1 } else { 2 }),
        }
    }
}

/// Whether what is asked for is typed hidden, and sent as it is.
pub fn is_secret(prompt: &str) -> bool {
    prompt.contains("password")
}

/// The field for an answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Password,
    /// A code of digits. One of a length that is known goes by itself.
    Code { length: Option<usize> },
    /// A word, a phrase or an address.
    Words,
}

/// Lengths of the codes that always have the same one.
const TELEGRAM_CODE: usize = 5;
const BEEPER_CODE: usize = 6;

/// What a text that asks for something wants to have typed.
pub fn field(prompt: &str) -> Field {
    if is_secret(prompt) {
        return Field::Password;
    }
    if ["the word", "the phrase", "the address"].iter().any(|what| prompt.contains(what)) {
        return Field::Words;
    }
    let last = |prompt: &str| prompt.split_once("the last ")?.1.split_once(" digits")?.0.parse().ok();
    // After a mistake the user sends it: what came may be longer than thought.
    let again = !prompt.starts_with("Enter ");
    let length = match prompt {
        _ if again => None,
        _ if prompt.contains("Telegram sent to your other devices") => Some(TELEGRAM_CODE),
        _ if prompt.contains("Beeper sent to your e-mail") => Some(BEEPER_CODE),
        _ => last(prompt),
    };
    Field::Code { length }
}

/// What is sent of what was typed. Nothing is when that is nothing.
pub fn answer(field: Field, typed: &str) -> Option<String> {
    let text = match field {
        Field::Password => typed.to_string(),
        // As it is often written, in groups.
        Field::Code { .. } => typed.chars().filter(|c| !c.is_whitespace() && *c != '-').collect(),
        Field::Words => typed.trim().to_string(),
    };
    Some(text).filter(|text| !text.is_empty())
}

/// Whether a code is complete, and need not wait for a button.
pub fn goes_by_itself(field: Field, typed: &str) -> bool {
    match (field, answer(field, typed)) {
        (Field::Code { length: Some(length) }, Some(code)) => code.len() == length && code.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    }
}

/// A code in the groups it is read in.
pub fn groups(code: &str) -> Vec<String> {
    let code: Vec<char> = code.chars().filter(|c| c.is_alphanumeric()).collect();
    let size = if code.len().is_multiple_of(4) { 4 } else { 3 };
    code.chunks(size).map(|group| group.iter().collect()).collect()
}

/// Seconds left until `end`, at `now`, both in milliseconds. One that has begun
/// counts.
pub fn left(end: i64, now: i64) -> u64 {
    u64::try_from(end - now).unwrap_or(0).div_ceil(1000)
}

/// That as it is shown. None once there is nothing left.
pub fn countdown(seconds: u64) -> Option<String> {
    (seconds > 0).then(|| format!("{}:{:02}", seconds / 60, seconds % 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks(prompt: &str) -> LoginStep {
        LoginStep::NeedInput { prompt: prompt.into() }
    }

    #[test]
    fn each_start_has_its_steps() {
        let phone = || String::new();
        let of = |start: LoginStart, android| Route::of(&start, android);
        assert_eq!(of(LoginStart::WhatsappQr, false), Some(Route::WhatsappQr));
        assert_eq!(of(LoginStart::WhatsappCode { phone: phone() }, false), Some(Route::WhatsappNumber));
        assert_eq!(of(LoginStart::WhatsappCode { phone: phone() }, true), Some(Route::WhatsappAndroid));
        assert_eq!(of(LoginStart::TelegramQr { api_id: None, api_hash: None }, false), Some(Route::TelegramQr));
        let number = LoginStart::Telegram { phone: phone(), api_id: None, api_hash: None };
        assert_eq!(of(number, false), Some(Route::TelegramNumber));
        assert_eq!(of(LoginStart::Beeper { email: phone() }, false), Some(Route::Beeper));
        assert_eq!(of(LoginStart::MatrixSso { homeserver: phone() }, false), Some(Route::MatrixBrowser));
        let password = LoginStart::MatrixPassword { homeserver: phone(), user: phone(), password: phone() };
        assert_eq!(of(password, false), Some(Route::MatrixPassword));
        assert_eq!(of(LoginStart::Demo, false), None);
    }

    #[test]
    fn the_steps_of_each_route() {
        let last = |route: Route| *route.steps().last().unwrap();
        assert_eq!(last(Route::WhatsappQr), "Point your phone at this code");
        assert_eq!(last(Route::WhatsappNumber), "Type this code");
        assert_eq!(last(Route::WhatsappAndroid), "Wait here until it is linked");
        assert_eq!(last(Route::TelegramQr), "Point your phone at this code");
        assert_eq!(last(Route::TelegramNumber), "If you use two-step verification, type your password");
        assert_eq!(last(Route::Beeper), "Type your recovery key to read old messages");
        assert_eq!(last(Route::MatrixBrowser), "Come back here");
        assert_eq!(last(Route::MatrixPassword), "Type your user name and password");
        assert_eq!(Route::MatrixPassword.steps().len(), 2);
        assert_eq!(Route::WhatsappQr.steps()[0], Route::WhatsappNumber.steps()[0]);
    }

    #[test]
    fn the_step_is_the_one_that_is_asked_for() {
        let code = asks("Enter the code Telegram sent to your other devices");
        let password = asks("Enter your two-step verification password (hint: dog)");
        assert_eq!(Route::TelegramNumber.at(&code), Some(1));
        assert_eq!(Route::TelegramNumber.at(&password), Some(2));
        assert_eq!(Route::Beeper.at(&asks("Enter the code Beeper sent to your e-mail")), Some(1));
        assert_eq!(Route::MatrixBrowser.at(&LoginStep::OpenUrl { url: String::new() }), Some(1));
        assert_eq!(Route::MatrixPassword.at(&asks("Enter the address of your server")), Some(0));
        assert_eq!(Route::MatrixPassword.at(&asks("Enter your password")), Some(1));
        // On the phone they are all still to be done, as far as can be told.
        assert_eq!(Route::WhatsappQr.at(&LoginStep::ShowQr { data: String::new() }), None);
        assert_eq!(Route::TelegramQr.at(&password), Some(3));
        // While the service works, what was filled in is done.
        let working = LoginStep::Working { message: String::new() };
        assert_eq!(Route::TelegramNumber.at(&working), Some(1));
        assert_eq!(Route::MatrixPassword.at(&working), Some(2));
        assert_eq!(Route::WhatsappNumber.at(&working), None);
    }

    #[test]
    fn a_field_takes_what_is_asked_for() {
        let digits = |length| Field::Code { length };
        for (prompt, expected) in [
            ("Enter the code Telegram sent to your other devices", digits(Some(5))),
            ("Enter the code Beeper sent to your e-mail", digits(Some(6))),
            ("Enter the last 4 digits of the number that has just called you", digits(Some(4))),
            // How long these are is not told.
            ("Enter the code you got by SMS", digits(None)),
            ("Enter the number that has just called you", digits(None)),
            // After a mistake nothing goes by itself.
            ("That code is not right. Enter the code Telegram sent to your other devices", digits(None)),
            ("That code is not valid. Enter the code Beeper sent to your e-mail", digits(None)),
            ("Enter the word you got by SMS", Field::Words),
            ("Enter the phrase you got by SMS", Field::Words),
            ("Enter the address of your server", Field::Words),
            ("Enter your two-step verification password (hint: the word)", Field::Password),
            ("That password is not right. Enter your two-step verification password", Field::Password),
        ] {
            assert_eq!(field(prompt), expected, "{prompt}");
        }
    }

    #[test]
    fn an_answer_is_sent_as_it_is_wanted() {
        let code = Field::Code { length: Some(5) };
        assert_eq!(answer(code, " 123-45 ").as_deref(), Some("12345"));
        assert_eq!(answer(Field::Words, " two words "), Some("two words".into()));
        // A password may begin with a space.
        assert_eq!(answer(Field::Password, " a "), Some(" a ".into()));
        assert_eq!(answer(code, " - "), None);
        assert!(goes_by_itself(code, "12 345"));
        assert!(!goes_by_itself(code, "1234"));
        assert!(!goes_by_itself(code, "abcde"));
        assert!(!goes_by_itself(Field::Code { length: None }, "12345"));
        assert!(!goes_by_itself(Field::Words, "12345"));
    }

    #[test]
    fn a_code_is_read_in_groups() {
        assert_eq!(groups("DEMO2468"), ["DEMO", "2468"]);
        assert_eq!(groups("DEMO-2468"), ["DEMO", "2468"]);
        assert_eq!(groups("123456"), ["123", "456"]);
        assert!(groups("").is_empty());
    }

    #[test]
    fn a_countdown_ends_at_zero() {
        assert_eq!(countdown(61).as_deref(), Some("1:01"));
        assert_eq!(countdown(60).as_deref(), Some("1:00"));
        assert_eq!(countdown(1).as_deref(), Some("0:01"));
        assert_eq!(countdown(0), None);
        assert_eq!(left(60_000, 0), 60);
        assert_eq!(left(60_000, 100), 60);
        assert_eq!(left(60_000, 1_000), 59);
        assert_eq!(left(60_000, 59_999), 1);
        assert_eq!(left(60_000, 60_000), 0);
        assert_eq!(left(60_000, 90_000), 0);
    }
}
