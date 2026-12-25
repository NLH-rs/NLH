//! `room.look`: ready-made looks a room can wear as they are or build on.
//!
//! `looks.json` is their one source, in the shape of the `[room]` section. The
//! clients bundle the same file, so a visitor can choose one for the rooms that
//! have no look of their own. Its `art` holds SVG markup;
//! here it becomes the `data:` URIs `[room.art]` takes.

use std::sync::LazyLock;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use toml::{Table, Value};

/// One entry of `looks.json`.
#[derive(Debug, Deserialize)]
struct Look {
    id: String,
    /// The `layout`, `art`, `avatars` and `theme` of the look.
    #[serde(flatten)]
    room: Table,
}

static LOOKS: LazyLock<Vec<Look>> = LazyLock::new(|| {
    let mut looks: Vec<Look> =
        serde_json::from_str(include_str!("looks.json")).expect("looks.json is valid");
    for look in &mut looks {
        // The display name is for the clients' pickers, not the room's name.
        look.room.remove("name");
        if let Some(Value::Table(art)) = look.room.get_mut("art") {
            for (_, image) in art.iter_mut() {
                if let Value::String(svg) = image {
                    *svg = format!("data:image/svg+xml;base64,{}", STANDARD.encode(&*svg));
                }
            }
        }
    }
    looks
});

/// The built-in look, which rooms without a look of their own wear.
pub(super) const STOCK: &str = "club";

/// The `[room.avatars]` section of the look `id`.
pub(super) fn avatars(id: &str) -> Option<Value> {
    let look = LOOKS.iter().find(|look| look.id == id)?;
    look.room.get("avatars").cloned()
}

/// The ids `room.look` takes, in the order clients show them.
pub(super) fn ids() -> impl Iterator<Item = &'static str> {
    LOOKS.iter().map(|look| look.id.as_str())
}

/// The `[room]` section `room` on top of the look `id`: a key the operator
/// set wins, at any depth. Unchanged if there is no such look.
pub(super) fn dress(room: Table, id: &str) -> Table {
    match LOOKS.iter().find(|look| look.id == id) {
        Some(look) => merge(look.room.clone(), room),
        None => room,
    }
}

fn merge(mut base: Table, over: Table) -> Table {
    for (key, value) in over {
        let value = match (base.remove(&key), value) {
            (Some(Value::Table(base)), Value::Table(over)) => Value::Table(merge(base, over)),
            (_, value) => value,
        };
        base.insert(key, value);
    }
    base
}
