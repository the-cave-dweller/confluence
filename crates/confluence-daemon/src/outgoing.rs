//! What happens to a file before its network gets it: a voice note leaves as
//! mono Opus in Ogg or not at all, and an audio file for WhatsApp in a format
//! that is played there.

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use confluence_convert::voice::{self, VoiceError};
use confluence_core::backend::{Refused, RetryAfter, SendFailed};
use confluence_core::model::*;

use crate::hub::lock;
use crate::storage;

/// Tells which program converts audio, when there is one. Blocks.
type Look = Box<dyn Fn() -> Option<&'static str> + Send + Sync>;

/// The program of this device that converts audio. One that was found is
/// remembered; until then every look is a new one, since it may have been
/// installed meanwhile.
pub struct Converter {
    look: Look,
    found: OnceLock<&'static str>,
    /// One look at a time.
    looking: Mutex<()>,
}

impl Converter {
    pub fn of_this_device() -> Self {
        Self::new(Box::new(|| voice::converter().map(voice::Converter::name)))
    }

    pub fn new(look: Look) -> Self {
        Converter { look, found: OnceLock::new(), looking: Mutex::new(()) }
    }

    /// Its name, as far as it is known now.
    pub fn known(&self) -> Option<String> {
        self.found.get().map(|name| name.to_string())
    }

    /// Looks for one, unless it is known. Returns whether it was found just
    /// now. Runs a few short programs: not for the async threads.
    pub fn look(&self) -> bool {
        let _turn = lock(&self.looking);
        self.found.get().is_none() && (self.look)().is_some_and(|name| self.found.set(name).is_ok())
    }
}

/// Makes the file of a message fit for the network it leaves for, and writes
/// down in `media` what has become of it. A new file is put into `dir`, or
/// into a folder there that is called as the message, `id`; then the answer is
/// yes. An error is the reason why the message cannot leave: a recording never
/// turns into a document by itself. Blocks while it converts.
pub fn make_fit(media: &mut Media, network: &str, dir: &Path, id: &str) -> Result<bool, VoiceError> {
    let Some(path) = media.path.clone() else { return Ok(false) };
    let path = Path::new(&path);
    match media.kind {
        MediaKind::Voice => {
            let note = voice::prepare(path, dir, media.waveform.clone())?;
            media.mime = voice::MIME.into();
            media.waveform = note.waveform;
            if note.duration_ms > 0 {
                media.duration_ms = Some(note.duration_ms);
            }
            if note.converted {
                replace_file(media, &note.path);
            }
            Ok(note.converted)
        }
        MediaKind::Audio if network == "whatsapp" => {
            if let Some(mime) = voice::audio_mime(path) {
                media.mime = mime.into();
                return Ok(false);
            }
            match voice::prepare_audio(path, dir) {
                Ok(audio) => {
                    media.mime = voice::MIME.into();
                    media.duration_ms = Some(audio.duration_ms);
                    replace_file(media, &audio.path);
                    keep_name(media, &dir.join(id));
                    Ok(true)
                }
                // Something the user attached arrives, if only as a document.
                Err(e) => {
                    log::info!("[hub] an audio file leaves as a document: {e}");
                    media.kind = MediaKind::File;
                    Ok(false)
                }
            }
        }
        _ => Ok(false),
    }
}

/// Puts a converted file in the place of the one it was made from, which
/// stays where it is. Its name is kept, but for the ending.
fn replace_file(media: &mut Media, path: &Path) {
    media.size = std::fs::metadata(path).ok().map(|about| about.len());
    media.file_name = media.file_name.take().map(|name| Path::new(&name).with_extension("ogg").to_string_lossy().into_owned());
    media.path = Some(path.to_string_lossy().into_owned());
}

/// Moves a converted file into a folder of its own, where it can have the name
/// that is shown: a backend may take the name for the network from the path.
/// One that cannot have it leaves under the name it was made with.
fn keep_name(media: &mut Media, folder: &Path) {
    let (Some(path), Some(name)) = (&media.path, &media.file_name) else { return };
    let named = folder.join(name);
    crate::private_dir(folder);
    match std::fs::rename(path, &named) {
        Ok(()) => media.path = Some(named.to_string_lossy().into_owned()),
        Err(e) => {
            log::warn!("[hub] a converted file does not get its name: {e}");
            storage::drop_folder_of(&named);
        }
    }
}

/// Makes what is handed to a backend agree with the message that shows it.
pub fn follow(outgoing: &mut OutgoingMedia, media: &Media) {
    outgoing.kind = media.kind;
    if let Some(path) = &media.path {
        outgoing.path = path.clone();
    }
    outgoing.mime = Some(media.mime.clone()).filter(|mime| !mime.is_empty());
    outgoing.duration_ms = media.duration_ms;
    outgoing.waveform = media.waveform.clone();
}

/// What a backend is given of a file: that of a message, as it is shown.
pub fn file_of(message: &Message) -> Option<OutgoingMedia> {
    let Content::Media(media) = &message.content else { return None };
    Some(OutgoingMedia {
        kind: media.kind,
        path: media.path.clone().unwrap_or_default(),
        mime: Some(media.mime.clone()).filter(|mime| !mime.is_empty()),
        caption: media.caption.clone(),
        duration_ms: media.duration_ms,
        waveform: media.waveform.clone(),
        reply_to: message.reply_to.clone(),
        local_id: Some(message.id.clone()),
        entities: message.entities.clone(),
        motion_path: media.motion_path.clone(),
        quality: media.quality,
        gif: media.gif,
        round: media.round,
        view_once: media.view_once,
        spoiler: media.spoiler,
    })
}

/// Why a message was not sent, in the words of the program (`model::fail`), and
/// whether trying again can help.
pub fn failure(error: &anyhow::Error) -> SendState {
    let code = if let Some(failed) = error.downcast_ref::<SendFailed>() {
        failed.code
    } else if error.is::<RetryAfter>() {
        fail::RATE
    } else if error.is::<Refused>() {
        fail::NOT_ALLOWED
    } else {
        fail::UNCONFIRMED
    };
    failed_with(code)
}

/// The same for a reason that is known.
pub fn failed_with(code: &str) -> SendState {
    let retry = !matches!(code, fail::CHAT_GONE | fail::ACCOUNT | fail::NEEDS_PLAN);
    SendState { phase: SendPhase::Failed, code: code.into(), retry, ..Default::default() }
}

/// Why a message was not sent, in a sentence for the user.
pub fn reason(error: &anyhow::Error) -> String {
    if let Some(SendFailed { detail: Some(detail), .. }) = error.downcast_ref() {
        return detail.clone();
    }
    if let Some(refused) = error.downcast_ref::<Refused>() {
        return refused.to_string();
    }
    if let Some(wait) = error.downcast_ref::<RetryAfter>() {
        return wait.to_string();
    }
    format!("{error:#}")
}

#[cfg(test)]
pub(crate) mod tests {
    use anyhow::anyhow;

    use super::*;
    use crate::samples::{Sample, tone};
    use crate::stickers::tests::{ENV, folder};
    use crate::transfers::{BROKE_OFF, CANCELLED, TOO_LATE};

    /// While it lives there is no converter on this device.
    pub(crate) struct NoConverter;

    impl NoConverter {
        pub(crate) fn new() -> Self {
            // SAFETY: the tests that use it hold `ENV`, as those that point the
            // daemon's directories elsewhere do.
            unsafe { std::env::set_var("CONFLUENCE_NO_CONVERTER", "1") };
            NoConverter
        }
    }

    impl Drop for NoConverter {
        fn drop(&mut self) {
            // SAFETY: as above.
            unsafe { std::env::remove_var("CONFLUENCE_NO_CONVERTER") };
        }
    }

    /// Whether audio can be converted here. Where the programs for it are
    /// expected, as when the packages are built, their absence is a failure:
    /// `CONFLUENCE_REQUIRE_TOOLS=1` says so.
    pub(crate) fn converts() -> bool {
        if voice::converter().is_some() {
            return true;
        }
        let required = std::env::var_os("CONFLUENCE_REQUIRE_TOOLS").is_some_and(|value| !value.is_empty() && value != "0");
        assert!(!required, "neither ffmpeg nor gstreamer converts audio here");
        println!("skipped: neither ffmpeg nor gstreamer converts audio here");
        false
    }

    /// A file as the interface describes it, written for the test.
    pub(crate) fn file(dir: &Path, name: &str, bytes: &[u8], kind: MediaKind, mime: &str) -> Media {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        Media {
            kind,
            mime: mime.into(),
            file_name: Some(name.into()),
            size: Some(bytes.len() as u64),
            path: Some(path.to_string_lossy().into_owned()),
            ..Default::default()
        }
    }

    #[test]
    fn a_converter_is_looked_for_until_there_is_one() {
        let answers = Mutex::new(vec![Some("ffmpeg"), None, None]);
        let converter = Converter::new(Box::new(move || lock(&answers).pop().expect("no need to look again")));
        assert!(!converter.look() && converter.known().is_none());
        assert!(!converter.look() && converter.known().is_none());
        assert!(converter.look());
        assert!(!converter.look());
        assert_eq!(converter.known().as_deref(), Some("ffmpeg"));
    }

    #[test]
    fn ogg_opus_mono_passes_untouched() {
        let _guard = lock(&ENV);
        let _none = NoConverter::new();
        let dir = folder("fit-voice");
        let note = file(&dir, "note.oga", &Sample::VoiceA.bytes().unwrap(), MediaKind::Voice, "audio/ogg");
        for network in ["matrix", "whatsapp", "telegram"] {
            let given = Media { waveform: vec![5; 48], ..note.clone() };
            let mut media = given.clone();
            assert!(!make_fit(&mut media, network, &dir.join("out"), "local-1").unwrap());
            let duration_ms = media.duration_ms;
            assert!(duration_ms.is_some_and(|ms| (6900..7100).contains(&ms)), "{duration_ms:?}");
            assert_eq!(media, Media { mime: "audio/ogg; codecs=opus".into(), duration_ms, ..given });
        }
        assert!(!dir.join("out").exists());
    }

    #[test]
    fn wav_without_converter_fails_with_the_documented_text() {
        let _guard = lock(&ENV);
        let _none = NoConverter::new();
        let dir = folder("fit-none");
        let given = file(&dir, "Tone.wav", &tone(), MediaKind::Voice, "audio/x-wav");
        let mut media = given.clone();
        let error = make_fit(&mut media, "matrix", &dir.join("out"), "local-1").unwrap_err();
        assert_eq!(
            error.to_string(),
            "This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)"
        );
        // Still the voice note the user made.
        assert_eq!(media, given);
    }

    #[test]
    fn a_voice_note_is_converted_when_it_can_be() {
        let _guard = lock(&ENV);
        if !converts() {
            return;
        }
        let dir = folder("fit-converted");
        let wav = file(&dir, "Tone.wav", &tone(), MediaKind::Voice, "audio/x-wav");
        let mut media = wav.clone();
        assert!(make_fit(&mut media, "telegram", &dir.join("out"), "local-1").unwrap());
        let made = Path::new(media.path.as_ref().unwrap());
        assert_eq!(made.parent(), Some(&*dir.join("out")));
        assert!(matches!(voice::inspect(made).unwrap(), voice::Inspection::Voice { duration_ms: Some(2900..=3100) }));
        assert_eq!((media.kind, media.mime.as_str()), (MediaKind::Voice, "audio/ogg; codecs=opus"));
        assert_eq!(media.file_name.as_deref(), Some("Tone.ogg"));
        assert_eq!(media.size, Some(std::fs::metadata(made).unwrap().len()));
        assert!(media.duration_ms.is_some_and(|ms| (2900..3100).contains(&ms)), "{:?}", media.duration_ms);
        assert!(!media.waveform.is_empty());
        assert!(Path::new(wav.path.as_ref().unwrap()).is_file());

        // Something that is no sound is not sent either.
        let mut noise = file(&dir, "note.ogg", b"no sound at all", MediaKind::Voice, "audio/ogg");
        assert_eq!(make_fit(&mut noise, "matrix", &dir.join("out"), "local-1").unwrap_err().to_string(), "Could not convert the audio");
        assert_eq!(noise.kind, MediaKind::Voice);
    }

    #[test]
    fn audio_for_whatsapp_gets_a_supported_mime() {
        let _guard = lock(&ENV);
        let _none = NoConverter::new();
        let dir = folder("fit-audio");
        let song = file(&dir, "song.mp3", b"ID3\x04\0\0\0\0\0\0", MediaKind::Audio, "audio/x-mp3");
        let mut media = song.clone();
        assert!(!make_fit(&mut media, "whatsapp", &dir.join("out"), "local-1").unwrap());
        assert_eq!(media, Media { mime: "audio/mpeg".into(), ..song.clone() });
        // The others take every format.
        for network in ["matrix", "telegram", "signal"] {
            let mut media = song.clone();
            assert!(!make_fit(&mut media, network, &dir.join("out"), "local-1").unwrap());
            assert_eq!(media, song);
        }
        // A document stays what it is, whatever it holds.
        let given = Media { kind: MediaKind::File, ..song };
        let mut media = given.clone();
        make_fit(&mut media, "whatsapp", &dir.join("out"), "local-1").unwrap();
        assert_eq!(media, given);
    }

    #[test]
    fn audio_for_whatsapp_without_converter_leaves_as_a_file() {
        let _guard = lock(&ENV);
        let _none = NoConverter::new();
        let dir = folder("fit-file");
        let song = file(&dir, "Tone.wav", &tone(), MediaKind::Audio, "audio/x-wav");
        let mut media = song.clone();
        assert!(!make_fit(&mut media, "whatsapp", &dir.join("out"), "local-1").unwrap());
        assert_eq!(media, Media { kind: MediaKind::File, ..song });
    }

    #[test]
    fn audio_for_whatsapp_is_converted_when_it_can_be() {
        let _guard = lock(&ENV);
        if !converts() {
            return;
        }
        let dir = folder("fit-whatsapp");
        let mut media = file(&dir, "Tone.wav", &tone(), MediaKind::Audio, "audio/x-wav");
        assert!(make_fit(&mut media, "whatsapp", &dir.join("out"), "local-1").unwrap());
        // An audio file still, not a voice note.
        assert_eq!((media.kind, media.mime.as_str()), (MediaKind::Audio, "audio/ogg; codecs=opus"));
        assert_eq!(media.file_name.as_deref(), Some("Tone.ogg"));
        assert!(media.duration_ms.is_some_and(|ms| (2900..3100).contains(&ms)), "{:?}", media.duration_ms);
        // The file has the name that is shown, for the networks that take it
        // from there, and nothing else is left.
        let made = dir.join("out/local-1/Tone.ogg");
        assert_eq!(media.path.as_deref(), Some(&*made.to_string_lossy()));
        assert_eq!(media.size, Some(std::fs::metadata(&made).unwrap().len()));
        assert_eq!(std::fs::read_dir(dir.join("out")).unwrap().count(), 1);

        // One that cannot be read leaves as it came.
        let broken = file(&dir, "broken.flac", b"fLaC and nothing else", MediaKind::Audio, "audio/flac");
        let mut media = broken.clone();
        assert!(!make_fit(&mut media, "whatsapp", &dir.join("out"), "local-1").unwrap());
        assert_eq!(media, Media { kind: MediaKind::File, ..broken });
    }

    #[test]
    fn a_name_that_cannot_be_given_keeps_no_file_back() {
        let dir = folder("fit-name");
        let out = dir.join(storage::OUTGOING);
        std::fs::create_dir(&out).unwrap();
        let made = file(&out, "audio-1.ogg", b"OggS", MediaKind::Audio, voice::MIME);
        // The ending has made it longer than a name can be.
        let mut media = Media { file_name: Some(format!("{}.ogg", "x".repeat(254))), ..made.clone() };
        keep_name(&mut media, &out.join("local-1"));
        assert_eq!(media.path, made.path);
        assert!(!out.join("local-1").exists());
        let mut media = Media { file_name: Some("Tone.ogg".into()), ..made };
        keep_name(&mut media, &out.join("local-1"));
        let named = out.join("local-1/Tone.ogg");
        assert_eq!(media.path.as_deref(), Some(&*named.to_string_lossy()));
        // The folder goes with the file.
        storage::delete(&named).unwrap();
        assert!(!out.join("local-1").exists() && out.exists());
    }

    #[test]
    fn a_failure_is_told_in_words_for_the_user() {
        let failed = |detail: Option<&str>| SendFailed { code: "other", detail: detail.map(Into::into), retry_at: None };
        assert_eq!(reason(&failed(Some("Slow mode is on")).into()), "Slow mode is on");
        assert_eq!(reason(&anyhow!("rpc 420").context(failed(Some("Slow mode is on")))), "Slow mode is on");
        assert_eq!(reason(&anyhow!("400").context(Refused("The file is too large".into()))), "The file is too large");
        assert_eq!(reason(&RetryAfter(std::time::Duration::from_secs(30)).into()), "The network asks to wait 30 seconds");
        assert_eq!(reason(&anyhow!("no route").context("connecting")), "connecting: no route");
    }

    #[test]
    fn why_a_message_was_not_sent_can_be_translated() {
        let texts = include_str!("../TEXTS.md");
        let failures = [VoiceError::NoConverter, VoiceError::TooLong, VoiceError::Failed("why".into())].map(|e| e.to_string());
        let others = [crate::store::STOPPED, CANCELLED, TOO_LATE, BROKE_OFF].map(str::to_string);
        for text in failures.into_iter().chain(others) {
            assert!(texts.contains(&format!("\n{text}\t")), "{text}");
        }
    }
}
