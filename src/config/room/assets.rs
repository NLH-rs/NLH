//! `room.assets`: the images and fonts a room serves to the web client from
//! its own API origin, so its look does not depend on where the client is
//! hosted. The directory is read once at startup; a request never touches the
//! file system and can only name a file that was loaded.

use std::{collections::BTreeMap, fs, io::Read, path::Path, sync::Arc};

use axum::body::Bytes;
use sha2::{Digest, Sha256};

/// Public path of the room's files.
pub const ASSET_PREFIX: &str = "/v1/room/assets/";

const MAX_FILES: usize = 32;
const MAX_FILE_BYTES: u64 = 512 * 1024;
const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;
const MAX_FILE_NAME: usize = 64;

/// One file, ready to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomAsset {
    pub content_type: &'static str,
    /// Quoted entity tag derived from the contents.
    pub etag: String,
    pub body: Bytes,
}

/// The files of `room.assets` by name; cheap to clone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoomAssets(Arc<BTreeMap<String, RoomAsset>>);

impl RoomAssets {
    /// Reads every file of `dir`. Hidden files are skipped; anything else that
    /// cannot be served is an error, so a typo does not surface as a 404.
    pub(super) fn load(dir: &Path) -> Result<Self, String> {
        let unreadable = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
        let mut files = BTreeMap::new();
        let mut total = 0;
        for entry in fs::read_dir(dir).map_err(|e| unreadable(dir, e))? {
            let path = entry.map_err(|e| unreadable(dir, e))?.path();
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| format!("{}: the file name is not UTF-8", path.display()))?;
            if name.starts_with('.') {
                continue;
            }
            let content_type = content_type(name).ok_or_else(|| {
                format!(
                    "{name}: must be a lowercase .svg, .png, .jpg, .webp, .avif, .woff2, .ttf or .otf name of at most {MAX_FILE_NAME} letters, digits, dots, hyphens and underscores"
                )
            })?;
            if files.len() == MAX_FILES {
                return Err(format!("must have at most {MAX_FILES} files"));
            }
            let mut body = Vec::new();
            fs::File::open(&path)
                .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut body))
                .map_err(|e| unreadable(&path, e))?;
            if body.len() as u64 > MAX_FILE_BYTES {
                return Err(format!("{name}: must be at most {MAX_FILE_BYTES} bytes"));
            }
            total += body.len();
            if total > MAX_TOTAL_BYTES {
                return Err(format!("must total at most {MAX_TOTAL_BYTES} bytes"));
            }
            let etag = format!("\"{}\"", hex::encode(&Sha256::digest(&body)[..16]));
            files.insert(
                name.to_owned(),
                RoomAsset {
                    content_type,
                    etag,
                    body: body.into(),
                },
            );
        }
        Ok(Self(Arc::new(files)))
    }

    /// The file called `name`.
    pub fn get(&self, name: &str) -> Option<&RoomAsset> {
        self.0.get(name)
    }

    /// Whether `path` is outside [`ASSET_PREFIX`] or names a loaded file.
    pub(super) fn resolves(&self, path: &str) -> bool {
        path.strip_prefix(ASSET_PREFIX)
            .is_none_or(|name| self.get(name).is_some())
    }
}

fn content_type(name: &str) -> Option<&'static str> {
    let plain = name.len() <= MAX_FILE_NAME
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')
        });
    if !plain {
        return None;
    }
    match name.rsplit_once('.')?.1 {
        "svg" => Some("image/svg+xml"),
        "png" => Some("image/png"),
        "jpg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "avif" => Some("image/avif"),
        "woff2" => Some("font/woff2"),
        "ttf" => Some("font/ttf"),
        "otf" => Some("font/otf"),
        _ => None,
    }
}
