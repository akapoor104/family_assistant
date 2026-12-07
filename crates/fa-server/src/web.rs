//! The built web app (`web/build`, from WP-0.4).
//!
//! Files are served as they are. Any other path gets `200.html` with status
//! 200, so client-side routes load on a fresh visit. `/api/*` and `/auth/*`
//! are matched before this and never fall through to it.

use std::path::Path;

use tower_http::services::{ServeDir, ServeFile};

pub(crate) fn static_files(dir: &Path) -> ServeDir<ServeFile> {
    if !dir.join("200.html").is_file() {
        tracing::warn!(dir = %dir.display(), "web app not found; run `npm run build` in web/");
    }
    ServeDir::new(dir).fallback(ServeFile::new(dir.join("200.html")))
}
