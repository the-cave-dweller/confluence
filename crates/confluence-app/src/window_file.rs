//! How large the window was left, kept in a file of this program: another one
//! that shows the same chats has a size of its own.

use std::path::Path;

use gtk::glib;
use serde::{Deserialize, Serialize};

/// The file, in the folder for the state.
pub const FILE: &str = "window-gtk.json";

/// The least that the window can be made.
pub const LEAST: (i32, i32) = (300, 360);

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct WindowSize {
    pub width: i32,
    pub height: i32,
    /// It filled the screen. The size is the one it has when it no longer does.
    pub maximized: bool,
}

impl Default for WindowSize {
    fn default() -> WindowSize {
        WindowSize { width: 1000, height: 700, maximized: false }
    }
}

impl WindowSize {
    /// What the file says. The usual size when it is missing or cannot be
    /// understood.
    pub fn read(file: &Path) -> WindowSize {
        let written = match std::fs::read_to_string(file) {
            Ok(written) => written,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("[ui] reading the size of the window: {e}");
                }
                return WindowSize::default();
            }
        };
        serde_json::from_str(&written).unwrap_or_else(|e| {
            log::warn!("[ui] the file with the size of the window is not readable: {e}");
            WindowSize::default()
        })
    }

    /// The same with a place on a screen: it may have been another one, that
    /// was larger.
    pub fn within(self, screen: Option<(i32, i32)>) -> WindowSize {
        let (widest, highest) = screen.unwrap_or((i32::MAX, i32::MAX));
        let of = |size: i32, most: i32, least: i32| size.min(most).max(least);
        WindowSize {
            width: of(self.width, widest, LEAST.0),
            height: of(self.height, highest, LEAST.1),
            maximized: self.maximized,
        }
    }

    pub fn write(&self, file: &Path) {
        let written = || -> Result<(), String> {
            if let Some(folder) = file.parent() {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            }
            let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
            glib::file_set_contents(file, text.as_bytes()).map_err(|e| e.to_string())
        };
        if let Err(e) = written() {
            log::warn!("[ui] keeping the size of the window: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("confluence-window-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn a_window_comes_back_as_it_was_left() {
        let folder = folder("kept");
        // The folder is made when there is something to keep.
        let file = folder.join("confluence").join(FILE);
        assert_eq!(WindowSize::read(&file), WindowSize::default());
        let left = WindowSize { width: 1234, height: 777, maximized: true };
        left.write(&file);
        assert_eq!(WindowSize::read(&file), left);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_that_makes_no_sense_is_as_none() {
        let folder = folder("broken");
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(FILE);
        for broken in ["", "{", "7", r#"{"width": "wide"}"#] {
            std::fs::write(&file, broken).unwrap();
            assert_eq!(WindowSize::read(&file), WindowSize::default(), "{broken:?}");
        }
        // What is there counts, and what else there is does not matter.
        std::fs::write(&file, r#"{"width": 900, "place": "left"}"#).unwrap();
        assert_eq!(WindowSize::read(&file), WindowSize { width: 900, ..WindowSize::default() });
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_window_is_not_larger_than_the_screen() {
        let large = WindowSize { width: 3000, height: 1900, maximized: false };
        assert_eq!(large.within(Some((1920, 1080))), WindowSize { width: 1920, height: 1080, maximized: false });
        assert_eq!(large.within(None), large);
        let usual = WindowSize::default();
        assert_eq!(usual.within(Some((1920, 1080))), usual);
        assert_eq!(usual.within(Some((360, 720))), WindowSize { width: 360, height: 700, maximized: false });
        // Nor smaller than it can be made.
        let none = WindowSize { width: 0, height: -5, maximized: true };
        assert_eq!(none.within(Some((1920, 1080))), WindowSize { width: 300, height: 360, maximized: true });
    }
}
