//! Unit tests of the `[room]` section.

use std::fs;

use super::*;

fn errors(room: &RoomConfig) -> Vec<String> {
    let mut e = Errs::default();
    room.validate(&mut e);
    e.into_vec().into_iter().map(|x| x.key).collect()
}

#[test]
fn defaults_are_valid() {
    assert!(errors(&RoomConfig::default()).is_empty());
}

#[test]
fn localized_brand_and_design_round_trip_as_public_room_fields() {
    let mut room: RoomConfig = toml::from_str(
        r#"
[[links]]
label = "Rules"
url = "/rules"

[locales.pt-BR]
name = "Clube"
description = ""
[locales.pt-BR.links]
"/rules" = "Regras"
[locales.pt-BR.messages]
"title.cashGames" = "Mesas"

[theme.design.shape]
surface = 32
[theme.design.layout]
page_width = 1440
[theme.design.elevation]
overlay = 0
"#,
    )
    .unwrap();
    assert!(errors(&room).is_empty());
    let public = serde_json::to_value(&room).unwrap();
    assert_eq!(public["name"], "NLH");
    assert_eq!(public["locales"]["pt-BR"]["links"]["/rules"], "Regras");
    assert_eq!(public["theme"]["design"]["shape"]["surface"], 32);
    room.locales.insert("pt-br".into(), RoomLocale::default());
    room.theme.design.shape.insert("unknown".into(), 4);
    room.theme.design.layout.insert("page_width".into(), 4);
    let invalid = errors(&room);
    assert_eq!(invalid.len(), 3, "{invalid:?}");
}

#[test]
fn colors_are_served_as_hex_whatever_the_notation() {
    let parse = |text: &str| text.parse::<Color>().map(|c| c.as_str().to_owned());
    for (text, hex) in [
        ("#fff", "#ffffff"),
        ("#D6B26A", "#d6b26a"),
        ("#d6b26a80", "#d6b26a80"),
        ("#d6b26aff", "#d6b26a"),
        ("rgb(214 178 106)", "#d6b26a"),
        ("rgba(0, 0, 0, .5)", "#00000080"),
        ("hsl(0deg 100% 50%)", "#ff0000"),
        ("oklch(1 0 0)", "#ffffff"),
        ("oklab(0 0 0)", "#000000"),
    ] {
        assert_eq!(parse(text).as_deref(), Ok(hex), "{text}");
    }
    for bad in [
        "",
        "red",
        "d6b26a",
        "#ggg",
        "#12345",
        "url(x)",
        "var(--x)",
        "rgb(,,,)",
        "rgb(1 2 3); color: red",
        "expression(alert(1))",
        "rgb()",
        "hsl(1 2 3",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    let theme: RoomTheme = toml::from_str("[dark]\naccent = \"hsl(0 100% 50%)\"").unwrap();
    let public = serde_json::to_value(&theme).unwrap();
    assert_eq!(public["dark"]["accent"], "#ff0000");
    assert!(toml::from_str::<RoomTheme>("[dark]\naccent = \"url(x)\"").is_err());
}

#[test]
fn images_and_paths_stay_on_the_site() {
    assert!(valid_image("/logo.svg"));
    assert!(valid_image("data:image/svg+xml;base64,PHN2Zy8+"));
    assert!(valid_image("data:image/png;base64,iVBORw0KGgo="));
    assert!(!valid_image("//evil.example/logo.svg"));
    assert!(!valid_image("https://evil.example/logo.svg"));
    assert!(!valid_image("javascript:alert(1)"));
    assert!(!valid_image("data:text/html;base64,PGgxPg=="));
    assert!(!valid_image("/a\"b.svg"));
    assert!(valid_path("/rules"));
    assert!(!valid_path("/rules onload=x"));
    assert!(valid_https("https://example.com/rules"));
    assert!(!valid_https("http://example.com"));
}

#[test]
fn reports_each_bad_key() {
    let mut room = RoomConfig {
        name: String::new(),
        logo: Some("https://cdn.example/logo.png".into()),
        website: Some("bad host".into()),
        links: vec![RoomLink {
            label: "Rules".into(),
            url: "javascript:alert(1)".into(),
        }],
        ..RoomConfig::default()
    };
    room.theme.default = Some("blue".into());
    room.theme.felt = Some("room".into());
    room.theme.font = vec!["x; } body { display: none".into()];
    room.theme.font_mono = vec!["monospace".into(); 9];
    room.theme
        .dark
        .insert("background-image".into(), "#fff".parse().unwrap());
    let keys = errors(&room);
    for key in [
        "room.name",
        "room.logo",
        "room.website",
        "room.links[0].url",
        "room.theme.default",
        "room.theme.felt",
        "room.theme.font",
        "room.theme.font_mono",
        "room.theme.dark.background-image",
    ] {
        assert!(keys.iter().any(|k| k == key), "{key} missing from {keys:?}");
    }
}

#[test]
fn room_felt_with_colors_is_valid() {
    let mut room = RoomConfig::default();
    room.theme.felt = Some("room".into());
    for k in ["felt_hi", "felt_mid", "felt_lo"] {
        room.theme.dark.insert(k.into(), "#224466".parse().unwrap());
    }
    assert!(errors(&room).is_empty());
}

fn asset_dir(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, body) in files {
        fs::write(dir.path().join(name), body).unwrap();
    }
    dir
}

#[test]
fn room_files_load_and_references_must_exist() {
    let dir = asset_dir(&[
        ("logo.svg", b"<svg/>"),
        ("body.woff2", b"wOF2"),
        (".DS_Store", b"x"),
    ]);
    let mut room: RoomConfig = toml::from_str(
        r#"
assets = "."
logo = "/v1/room/assets/logo.svg"
[art]
card_back = "/v1/room/assets/logo.svg"
coin = "/v1/room/assets/logo.svg"
[[fonts]]
family = "Body"
src = "/v1/room/assets/body.woff2"
weight = "200 800"
"#,
    )
    .unwrap();
    assert_eq!(
        errors(&room),
        [
            "room.logo",
            "room.art.card_back",
            "room.art.coin",
            "room.fonts[0].src"
        ],
        "nothing is loaded yet"
    );
    room.load_assets(dir.path()).unwrap();
    assert!(errors(&room).is_empty());
    let logo = room.files.get("logo.svg").unwrap();
    assert_eq!(logo.content_type, "image/svg+xml");
    assert_eq!(logo.body.as_ref(), b"<svg/>");
    assert!(room.files.get(".DS_Store").is_none());
    let public = serde_json::to_value(&room).unwrap();
    for private in ["assets", "files", "prints"] {
        assert!(public.get(private).is_none(), "{private}");
    }
    let print = "data:image/svg+xml;base64,PHN2Zy8+";
    assert_eq!(room.prints.logo.as_deref(), Some(print));
    assert_eq!(room.prints.card_back.as_deref(), Some(print));
    assert_eq!(room.prints.table, None);
    assert_eq!(public["fonts"][0]["weight"], "200 800");
}

#[test]
fn only_formats_the_renderer_draws_are_printed() {
    let dir = asset_dir(&[("logo.avif", b"x")]);
    let mut room = RoomConfig {
        assets: Some(".".into()),
        logo: Some("/v1/room/assets/logo.avif".into()),
        ..RoomConfig::default()
    };
    room.art.card_back = Some("data:image/png;base64,AAAA".into());
    room.load_assets(dir.path()).unwrap();
    assert_eq!(room.prints.logo, None);
    assert_eq!(
        room.prints.card_back.as_deref(),
        room.art.card_back.as_deref()
    );
}

#[test]
fn room_files_are_bounded_and_typed() {
    for name in ["notes.txt", "Logo.svg", "a b.svg", "noextension"] {
        let dir = asset_dir(&[(name, b"x")]);
        let error = RoomAssets::load(dir.path()).unwrap_err();
        assert!(error.starts_with(name), "{error}");
    }
    let big = vec![0; 512 * 1024 + 1];
    assert!(RoomAssets::load(asset_dir(&[("a.png", &big)]).path()).is_err());
    let names: Vec<String> = (0..33).map(|i| format!("{i}.svg")).collect();
    let many: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    assert!(RoomAssets::load(asset_dir(&many).path()).is_err());
    assert!(RoomAssets::load(std::path::Path::new("/nonexistent")).is_err());
}

#[test]
fn layout_names_known_arrangements() {
    let room: RoomConfig = toml::from_str(
        r#"
[layout]
home = "benchmarks"
sections = ["benchmarks", "cash"]
navigation = "side"
hero = "banner"
leaderboard = "podium"
ranking = "models"
table = "octagon"
rail = "wood"
cards = "mirrored"
"#,
    )
    .unwrap();
    assert!(errors(&room).is_empty());
    let public = serde_json::to_value(&room).unwrap();
    assert_eq!(public["layout"]["sections"][1], "cash");
    assert_eq!(public["layout"]["catalog"], "grid");
    assert_eq!(public["layout"]["rail"], "wood");
    assert_eq!(public["layout"]["cards"], "mirrored");
    assert!(toml::from_str::<RoomConfig>("[layout]\ntable = \"triangle\"").is_err());
    for (layout, key) in [
        (
            "home = \"tournaments\"\nsections = [\"cash\"]",
            "room.layout.home",
        ),
        ("home = \"cashier\"", "room.layout.home"),
        ("sections = [\"cash\", \"cash\"]", "room.layout.sections"),
        ("sections = []", "room.layout.home"),
    ] {
        let room: RoomConfig = toml::from_str(&format!("[layout]\n{layout}")).unwrap();
        assert_eq!(errors(&room), [key], "{layout}");
    }
}

#[test]
fn font_faces_take_one_family_and_a_weight_or_range() {
    let face = |family: &str, src: &str, weight: &str| {
        let mut room = RoomConfig::default();
        room.fonts.push(RoomFont {
            family: family.into(),
            src: src.into(),
            weight: weight.into(),
        });
        errors(&room)
    };
    for file in ["/f.woff2", "/f.ttf", "/f.otf"] {
        assert!(face("Body Face", file, "200 800").is_empty());
    }
    assert_eq!(
        face("A, B", "https://cdn.example/f.woff2", "800 200"),
        [
            "room.fonts[0].family",
            "room.fonts[0].src",
            "room.fonts[0].weight"
        ]
    );
    for family in ["", " Body", "\"Body\"", "Body; x"] {
        assert_eq!(face(family, "/f.ttf", "400"), ["room.fonts[0].family"]);
    }
}

#[test]
fn portraits_are_put_together_from_the_rooms_parts() {
    let kit = |colors: &str, shape: &str| {
        toml::from_str::<RoomConfig>(&format!(
            "[avatars]\ncolors = {colors}\nplayer = [[[{shape}]]]\nagent = [[[]]]"
        ))
    };
    const COLORS: &str = r##"[[{ skin = "rgb(255 0 0)" }, { skin = "#00ff00" }]]"##;
    let room = kit(
        COLORS,
        r##"{ d = "M8 8h4z", fill = "skin", stroke = "#ABC", width = 2.5 }"##,
    )
    .unwrap();
    assert!(errors(&room).is_empty());
    let public = serde_json::to_value(&room).unwrap();
    assert_eq!(public["avatars"]["colors"][0][0]["skin"], "#ff0000");
    assert_eq!(
        public["avatars"]["player"][0][0][0],
        serde_json::json!({ "d": "M8 8h4z", "fill": "skin", "stroke": "#aabbcc", "width": 2.5 })
    );
    for (colors, shape, key) in [
        (
            COLORS,
            r#"{ d = "M0 0", fill = "hair" }"#,
            "room.avatars.player[0][0][0].fill",
        ),
        (
            COLORS,
            r#"{ d = "url(#x)" }"#,
            "room.avatars.player[0][0][0].d",
        ),
        (COLORS, r#"{ d = "" }"#, "room.avatars.player[0][0][0].d"),
        ("[[]]", "", "room.avatars.colors[0]"),
        (
            r##"[[{ a = "#000000" }, { b = "#000000" }]]"##,
            "",
            "room.avatars.colors[0]",
        ),
        (
            r##"[[{ Skin = "#000000" }]]"##,
            "",
            "room.avatars.colors[0]",
        ),
        (
            r##"[[{ a = "#000000" }], [{ a = "#000000" }]]"##,
            "",
            "room.avatars.colors",
        ),
    ] {
        assert_eq!(
            errors(&kit(colors, shape).unwrap()),
            [key],
            "{colors} {shape}"
        );
    }
    for shape in [
        r#"{ d = "M0 0", width = 0 }"#,
        r#"{ d = "M0 0", width = nan }"#,
        r#"{ d = "M0 0", fill = "url(#x)" }"#,
        r#"{ d = "M0 0", href = "/x.svg" }"#,
    ] {
        assert!(kit(COLORS, shape).is_err(), "{shape}");
    }
    let empty: RoomConfig =
        toml::from_str("[avatars]\ncolors = []\nplayer = []\nagent = [[]]").unwrap();
    assert_eq!(
        errors(&empty),
        ["room.avatars.player", "room.avatars.agent[0]"]
    );
}

fn wearing(id: &str, rest: &str) -> RoomConfig {
    let room = toml::from_str(&format!("look = \"{id}\"\n{rest}")).unwrap();
    RoomConfig::from_table(room).unwrap()
}

#[test]
fn every_look_is_valid_and_reads_in_both_themes() {
    let ids: Vec<_> = looks::ids().collect();
    assert_eq!(
        ids,
        ["club", "royal", "neon", "minimal", "saloon", "candy"],
        "the order clients show; the built-in look first"
    );
    let contrast = |a: &Color, b: &Color| {
        let luminance = |color: &Color| {
            let [r, g, b, _] = csscolorparser::parse(color.as_str())
                .unwrap()
                .to_linear_rgba()
                .map(f64::from);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    };
    const READABLE: &[(&str, &[&str])] = &[
        ("text", &["bg", "surface", "surface_2"]),
        ("text_2", &["bg", "surface", "surface_2"]),
        ("muted", &["bg", "surface", "surface_2"]),
        ("ok", &["surface"]),
        ("warn", &["surface"]),
        ("danger", &["surface"]),
        ("info", &["surface"]),
        ("on_nav", &["nav"]),
        ("on_hero", &["hero"]),
        ("suit_black", &["card_face"]),
        ("suit_red", &["card_face"]),
        (
            "ink",
            &[
                "tint_violet",
                "tint_mint",
                "tint_coral",
                "tint_sky",
                "fold",
                "call",
            ],
        ),
    ];
    for id in ids {
        let mut room = wearing(id, "");
        room.load_assets(Path::new("")).unwrap();
        assert_eq!(errors(&room), [""; 0], "{id}");
        assert!(room.themed(), "{id}");
        assert!(
            room.avatars.is_some(),
            "{id}: every look has its own portraits"
        );
        assert_eq!(room.name, "NLH", "{id}: a look does not name the room");
        if id == "club" {
            assert_eq!(room.theme, RoomTheme::default());
            assert_eq!(room.portraits(), RoomConfig::default().portraits());
            continue;
        }
        assert_eq!(
            room.theme.default, None,
            "{id}: the visitor's device decides"
        );
        let art = room.art.images();
        for (key, image) in art
            .iter()
            .filter_map(|(key, image)| Some((key, image.as_ref()?)))
        {
            assert!(
                image.starts_with("data:image/svg+xml;base64,"),
                "{id} {key}"
            );
        }
        assert_eq!(
            room.prints.card_back,
            room.art.card_back.as_deref().map(Into::into)
        );
        for (mode, colors) in [("dark", &room.theme.dark), ("light", &room.theme.light)] {
            for (text, surfaces) in READABLE {
                for surface in *surfaces {
                    let (Some(text_color), Some(surface_color)) =
                        (colors.get(*text), colors.get(*surface))
                    else {
                        assert!(
                            *text == "on_hero",
                            "{id} {mode}: {text} or {surface} is unset"
                        );
                        continue;
                    };
                    let ratio = contrast(text_color, surface_color);
                    assert!(
                        ratio >= 4.5,
                        "{id} {mode}: {text} on {surface} is {ratio:.2}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_room_builds_on_a_look() {
    let plain = wearing("royal", "");
    let room = wearing(
        "royal",
        r##"
name = "Royal Star"
[layout]
navigation = "side"
[theme]
font = ["Star Sans"]
[theme.dark]
accent = "#ff0000"
[theme.design.shape]
surface = 20
"##,
    );
    assert!(errors(&room).is_empty());
    assert_eq!(room.name, "Royal Star");
    assert_eq!(room.theme.dark["accent"].as_str(), "#ff0000");
    assert_eq!(room.theme.dark["bg"], plain.theme.dark["bg"]);
    assert_eq!(room.theme.light, plain.theme.light);
    assert_eq!(room.theme.font, ["Star Sans"]);
    assert_eq!(room.theme.font_display, plain.theme.font_display);
    assert_eq!(room.theme.design.shape["surface"], 20);
    assert_eq!(
        room.theme.design.shape["modal"],
        plain.theme.design.shape["modal"]
    );
    assert_ne!(room.layout.navigation, plain.layout.navigation);
    assert_eq!(room.layout.table, plain.layout.table);
    assert_eq!(errors(&wearing("casino", "")), ["room.look"]);
}

#[test]
fn only_a_look_makes_a_room_themed() {
    let themed = |text: &str| toml::from_str::<RoomConfig>(text).unwrap().themed();
    for plain in [
        "",
        "name = \"Plain\"\nlogo = \"/logo.svg\"\nplay_money_default = true",
        "[layout]\nhome = \"benchmarks\"\nsections = [\"benchmarks\"]\nranking = \"models\"",
        "[theme]\n[theme.dark]\n[theme.design.shape]",
    ] {
        assert!(!themed(plain), "{plain}");
    }
    for own in [
        "look = \"club\"",
        "[layout]\ntable = \"oval\"",
        "[theme]\nshadow = \"soft\"",
        "[theme.light]\naccent = \"#123456\"",
        "[art]\ncoin = \"/coin.svg\"",
        "[avatars]\ncolors = []\nplayer = [[[]]]\nagent = [[[]]]",
    ] {
        assert!(themed(own), "{own}");
    }
}
