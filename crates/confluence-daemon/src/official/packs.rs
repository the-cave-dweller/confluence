//! Create a temporary, read-only handoff for one user-selected WhatsApp pack.
//! Only catalog IDs enter over the socket. Resolve paths from our own store.
use super::{Hub, sticker};
use crate::hub::lock;
use anyhow::{Context, Result, ensure};
use confluence_core::{model::Sticker, paths};
use image::ImageEncoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, os::unix::fs::DirBuilderExt, path::PathBuf};

pub(crate) struct Assets {
    pub root: PathBuf,
    pub id: String,
    pub count: usize,
    pub version: String,
}

impl Drop for Assets {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn tags(words: &[String]) -> Vec<&str> {
    let mut emoji = Vec::new();
    for word in words {
        // Ignore search keywords. Keep emoji sequences (including modifiers,
        // joiners and flag pairs) intact, without sending private labels.
        let value = word.trim();
        if value.chars().count() <= 20
            && value.chars().any(|c| matches!(c as u32, 0x2300..=0x27ff | 0x1f000..=0x1faff))
            && value.chars().all(|c| matches!(c as u32, 0x200d | 0xfe0f | 0x2300..=0x27ff | 0x1f000..=0x1faff | 0xe0020..=0xe007f))
            && !emoji.contains(&value)
        {
            emoji.push(value);
            if emoji.len() == 3 { break; }
        }
    }
    if emoji.is_empty() {
        emoji.push("🙂");
    }
    emoji
}

fn selection(input: &Value) -> Result<(String, BTreeSet<String>)> {
    let name = input["name"].as_str().unwrap_or("").trim();
    ensure!(
        (1..=128).contains(&name.encode_utf16().count()) && !name.chars().any(char::is_control),
        "Invalid pack name"
    );
    let list = input["ids"]
        .as_array()
        .context("Expected a sticker selection")?;
    let ids: BTreeSet<_> = list
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    ensure!(
        ids.len() == list.len() && (3..=30).contains(&ids.len()),
        "Choose 3–30 different stickers"
    );
    ensure!(
        ids.iter()
            .all(|id| id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit())),
        "Invalid sticker identifier"
    );
    Ok((name.into(), ids))
}

pub(crate) fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn prepare(hub: &Hub, input: Value) -> Result<Assets> {
    let (name, ids) = selection(&input)?;
    let mut chosen: Vec<_> = lock(&hub.store)
        .stickers()?
        .into_iter()
        .filter(|s| ids.contains(&s.id))
        .collect();
    ensure!(
        chosen.len() == ids.len(),
        "Some stickers are no longer in the library"
    );
    let order = input["ids"].as_array().unwrap();
    chosen.sort_by_key(|s| order.iter().position(|id| id == &s.id));
    let animated = chosen[0].animated;
    ensure!(
        chosen.iter().all(|s| s.animated == animated),
        "Mixed sticker types"
    );
    let kind = if animated { "animated" } else { "static" };
    let id = format!("cf-{}-{kind}-1", &digest(name.as_bytes())[..32]);
    let count = chosen.len();
    let assets = build(&name, id, animated, chosen)?;
    ensure!(assets.count == count, "A sticker could not be converted");
    Ok(assets)
}

/// Writes one pack as WhatsApp takes it. A sticker that cannot be converted,
/// or that is the same as another one then, is left out.
pub(crate) fn build(name: &str, id: String, animated: bool, chosen: Vec<Sticker>) -> Result<Assets> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let root = paths::runtime_dir().join(format!("pack-{}-{stamp}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    let mut assets = Assets { root, id, count: 0, version: String::new() };
    let dir = assets.root.join(&assets.id);
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    let mut version = Sha256::new();
    for entry in chosen {
        let converted = || {
            let bytes = fs::read(sticker(&entry.path)?)?;
            ensure!(digest(&bytes) == entry.id, "Sticker changed on disk");
            confluence_convert::pack_webp(&bytes, animated)
        };
        let webp = match converted() {
            Ok(webp) => webp,
            Err(e) => {
                log::warn!("[official] a sticker was left out of a pack: {e:#}");
                continue;
            }
        };
        let file = format!("{}.webp", digest(&webp));
        if !seen.insert(file.clone()) {
            continue;
        }
        if items.is_empty() {
            let tray = image::load_from_memory_with_format(&webp, image::ImageFormat::WebP)?
                .resize_exact(96, 96, image::imageops::FilterType::Lanczos3)
                .to_rgba8();
            let mut png = Vec::new();
            image::codecs::png::PngEncoder::new(&mut png).write_image(
                &tray,
                96,
                96,
                image::ExtendedColorType::Rgba8,
            )?;
            ensure!(png.len() <= 50_000, "Tray icon too large");
            fs::write(dir.join("tray_icon.png"), &png)?;
            version.update(&png);
        }
        fs::write(dir.join(&file), webp)?;
        items.push(json!({"image_file": file, "emojis": tags(&entry.keywords)}));
    }
    ensure!(items.len() >= 3, "WhatsApp needs at least three stickers of a kind");
    version.update(name.as_bytes());
    version.update(serde_json::to_vec(&items)?);
    let version: String = version
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let manifest = json!({"sticker_packs": [{
        "identifier": assets.id, "name": name, "publisher": "Confluence",
        "animated_sticker_pack": animated, "tray_image_file": "tray_icon.png",
        "image_data_version": version, "stickers": items
    }]});
    fs::write(
        assets.root.join("contents.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    (assets.count, assets.version) = (seen.len(), version);
    Ok(assets)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_user_chosen_distinct_library_ids() {
        let ids: Vec<_> = (0..31).map(|i| digest(&[i])).collect();
        for n in [0, 1, 2, 3, 30, 31] {
            assert_eq!(
                selection(&json!({"name":"Hojas","ids": &ids[..n]})).is_ok(),
                (3..=30).contains(&n)
            );
        }
        assert!(selection(&json!({"name":"  ","ids": &ids[..3]})).is_err());
        assert!(selection(&json!({"name":"x","ids":[ids[0], ids[1], ids[0]]})).is_err());
        assert!(selection(&json!({"name":"x","ids":[ids[0], ids[1], "../secret"]})).is_err());
    }
    #[test]
    fn sticker_metadata_excludes_search_terms() {
        assert_eq!(
            tags(&["family".into(), "🧑‍🚀".into(), "🧑‍🚀".into(), "🙏".into()]),
            ["🧑‍🚀", "🙏"]
        );
        assert_eq!(tags(&["name😍".into()]), ["🙂"]);
    }
}
