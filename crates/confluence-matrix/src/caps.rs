//! What this backend offers, as the daemon and the interfaces are told.

use confluence_core::model::Features;

pub fn features() -> Features {
    Features {
        reply_media: true,
        edit: true,
        delete: true,
        download_progress: true,
        upload_progress: true,
        copies_apart: true,
        ..Default::default()
    }
}
