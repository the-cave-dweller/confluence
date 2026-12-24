//! What the sound server says about its devices, asked with `pactl`.

use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

const PATIENCE: Duration = Duration::from_secs(1);

/// Runs `pactl`. Tests answer in its place.
pub trait Runner {
    /// The list of "sources" or "sinks"; `None` when it cannot be had.
    fn list(&self, what: &'static str) -> impl Future<Output = Option<Value>> + Send;
}

pub struct Pactl;

impl Runner for Pactl {
    async fn list(&self, what: &'static str) -> Option<Value> {
        let output = tokio::process::Command::new("pactl")
            .args(["-f", "json", "list", what])
            // In other languages it writes numbers that are no JSON.
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = match tokio::time::timeout(PATIENCE, output).await {
            Ok(Ok(output)) if output.status.success() => output,
            Ok(Ok(output)) => {
                log::warn!("[sound] pactl: {}", output.status);
                return None;
            }
            Ok(Err(e)) => {
                log::warn!("[sound] pactl: {e}");
                return None;
            }
            Err(_) => {
                log::warn!("[sound] pactl does not answer");
                return None;
            }
        };
        serde_json::from_slice(&output.stdout).ok()
    }
}

/// Whether there is any microphone, or `None` when nobody can tell.
pub async fn has_microphone(runner: &impl Runner) -> Option<bool> {
    let sources = runner.list("sources").await?;
    Some(sources.as_array()?.iter().any(is_microphone))
}

/// A sound server also lists what each speaker plays as a source.
fn is_microphone(source: &Value) -> bool {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let class = text(&source["properties"]["device.class"]);
    let monitor = text(&source["monitor_source"]);
    class != "monitor" && matches!(monitor.as_str(), "" | "n/a") && !text(&source["name"]).ends_with(".monitor")
}

/// The ports in use of a source and a sink, "-" for what is not known.
pub async fn ports(runner: &impl Runner, source: &str, sink: &str) -> (String, String) {
    let (sources, sinks) = tokio::join!(runner.list("sources"), runner.list("sinks"));
    (port(sources, source), port(sinks, sink))
}

fn port(devices: Option<Value>, name: &str) -> String {
    let devices = devices.as_ref().and_then(Value::as_array);
    let device = devices.and_then(|d| d.iter().find(|d| d["name"] == name));
    device.and_then(|d| d["active_port"].as_str()).unwrap_or("-").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fake(Option<Value>);

    impl Runner for Fake {
        async fn list(&self, _: &'static str) -> Option<Value> {
            self.0.clone()
        }
    }

    fn device(name: &str, class: &str, monitor: &str) -> Value {
        json!({
            "name": name, "monitor_source": monitor, "active_port": "input-builtin_mic",
            "properties": { "device.class": class },
        })
    }

    #[tokio::test]
    async fn what_a_speaker_plays_is_no_microphone() {
        let monitor = device("sink.primary.monitor", "monitor", "sink.primary");
        let microphone = device("source.primary", "sound", "");
        assert_eq!(has_microphone(&Fake(Some(json!([monitor, microphone])))).await, Some(true));
        assert_eq!(has_microphone(&Fake(Some(json!([monitor])))).await, Some(false));
        assert_eq!(has_microphone(&Fake(Some(json!([])))).await, Some(false));
        assert_eq!(has_microphone(&Fake(Some(json!([device("old", "sound", "n/a")])))).await, Some(true));
        assert_eq!(has_microphone(&Fake(None)).await, None);
        assert_eq!(has_microphone(&Fake(Some(json!("broken")))).await, None);
    }

    #[tokio::test]
    async fn ports_are_found_by_the_name_of_the_device() {
        let list = Fake(Some(json!([device("source.primary", "sound", "")])));
        let found = ports(&list, "source.primary", "sink.primary").await;
        assert_eq!(found, ("input-builtin_mic".into(), "-".into()));
        assert_eq!(ports(&Fake(None), "a", "b").await, ("-".into(), "-".into()));
    }
}
