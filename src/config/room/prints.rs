//! The room's artwork as the server prints it: exported hands and share cards
//! are self-contained pictures, so they embed images as `data:` URIs.

use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};

use super::{ASSET_PREFIX, RoomArt, RoomAssets};

/// Media types the picture renderer can draw.
const PRINTABLE: &[&str] = &["image/svg+xml", "image/png", "image/jpeg", "image/webp"];

/// Embedded copies of the images that appear in exported pictures. One that is
/// unset, or in a format the renderer cannot draw, leaves the built-in art.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoomPrints {
    pub logo: Option<Arc<str>>,
    pub table: Option<Arc<str>>,
    pub card_back: Option<Arc<str>>,
}

impl RoomPrints {
    pub(super) fn load(logo: Option<&str>, art: &RoomArt, files: &RoomAssets) -> Self {
        let print = |image: Option<&str>| embed(image?, files);
        Self {
            logo: print(logo),
            table: print(art.table.as_deref()),
            card_back: print(art.card_back.as_deref()),
        }
    }
}

fn embed(image: &str, files: &RoomAssets) -> Option<Arc<str>> {
    if let Some(data) = image.strip_prefix("data:") {
        let media = data.split([';', ',']).next()?;
        return PRINTABLE.contains(&media).then(|| image.into());
    }
    let file = files.get(image.strip_prefix(ASSET_PREFIX)?)?;
    PRINTABLE.contains(&file.content_type).then(|| {
        let body = STANDARD.encode(&file.body);
        format!("data:{};base64,{body}", file.content_type).into()
    })
}
