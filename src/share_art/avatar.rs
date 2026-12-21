//! The replay's deterministic portraits (see the browser's `ui/avatar.js`).
use std::fmt::Write;

pub(super) fn draw(svg: &mut String, id: &str, agent: bool) {
    const PALETTES: [[&str; 3]; 8] = [
        ["#174d43", "#268675", "#b9efc1"],
        ["#713340", "#ad4a5d", "#ffd0b4"],
        ["#263e74", "#3c67a5", "#c8e1ff"],
        ["#533963", "#88589b", "#f6d2ff"],
        ["#674624", "#ab7636", "#ffe0a3"],
        ["#155169", "#25849c", "#b6f5f3"],
        ["#3e4e36", "#647e45", "#e3efae"],
        ["#603b52", "#9c5d79", "#ffd1e7"],
    ];
    let mut bits = id.bytes().fold(2166136261_u32, |bits, ch| {
        (bits ^ u32::from(ch)).wrapping_mul(16777619)
    });
    let mut pick = |count| {
        bits = bits.wrapping_add(0x6d2b79f5);
        let mut v = (bits ^ (bits >> 15)).wrapping_mul(bits | 1);
        v ^= v.wrapping_add((v ^ (v >> 7)).wrapping_mul(v | 61));
        ((v ^ (v >> 14)) as usize) % count
    };
    let [base, shade, trim] = PALETTES[pick(PALETTES.len())];
    if agent {
        let visor = [
            "M20 25h24v11l-5 4H25l-5-4Z",
            "M18 26l9-4h10l9 4-4 12H22Z",
            "M20 24h24l-2 15-10 4-10-4Z",
        ][pick(3)];
        let eyes = ["M25 30h3m8 0h3", "M25 29v3m14-3v3", "M25 31l3-2m8 0 3 2"][pick(3)];
        let antenna = ["M32 18V9", "M32 18V9h7"][pick(2)];
        let _ = write!(
            svg,
            r##"
            <path d="M15 2h34l13 13v34L49 62H15L2 49V15Z" fill="{base}" stroke="{trim}" stroke-width="2"/>
            <path d="M7 19l12-12h26l12 12v26L45 57H19L7 45Z" fill="{shade}"/>
            <path d="M19 55v-8l7-4h12l7 4v8Z" fill="{base}"/>
            <path d="{antenna}" fill="none" stroke="{trim}" stroke-width="2.5" stroke-linecap="round"/>
            <circle cx="32" cy="9" r="2.5" fill="{trim}"/>
            <path d="M10 27h6v11h-6Zm38 0h6v11h-6ZM21 16h22l6 7v17l-7 7H22l-7-7V23Z" fill="{trim}"/>
            <path d="{visor}" fill="#151b2c"/>
            <path d="{eyes}" stroke="{trim}" stroke-width="2.8" stroke-linecap="round" fill="none"/>
            <path d="M30 36h4" stroke="{trim}" stroke-width="1.5" stroke-linecap="round"/>"##
        );
    } else {
        const SKIN: [&str; 6] = [
            "#ffdbba", "#eab287", "#ce966f", "#aa6d4c", "#88553e", "#754831",
        ];
        const HAIR: [&str; 7] = [
            "#221d24", "#412923", "#682d32", "#633e26", "#513957", "#f3d0a0", "#e4d6d2",
        ];
        const CUT: [&str; 5] = [
            "M16 26v-3a16 16 0 0 1 32 0v3c-8-1-15-4-19-9-3 5-8 8-13 9Z",
            "M16 28c-3-5-3-14 3-15 1-6 9-8 14-4 7-4 16 2 16 10l-1 9-5-7c-8 2-14-1-17-4l-10 11Z",
            "M15 30v-7c0-17 22-19 28-9 6 1 7 6 6 14l-5-8-22 2-7 8Z",
            "M15 30V18c0-11 12-15 18-10 11-3 18 4 18 15v12l-6-5-3-12c-6 6-13 8-22 7l-2 9Z",
            "M16 25v-2a16 16 0 0 1 32-1v3l-5-5H21Z",
        ];
        let skin = SKIN[pick(SKIN.len())];
        let hair = HAIR[pick(HAIR.len())];
        let cut = CUT[pick(CUT.len())];
        let eyes = if pick(4) == 0 {
            r#"<path d="M19 26h11v6h-8Zm15 0h11l-3 6h-8Z"/><path d="M30 28h4" stroke="currentColor" stroke-width="2"/>"#
        } else {
            r#"<circle cx="26" cy="29" r="1.7"/><circle cx="38" cy="29" r="1.7"/>"#
        };
        let mouth = ["M29 36h6", "M28 36q4 4 8 0"][pick(2)];
        let _ = write!(
            svg,
            r##"
            <circle cx="32" cy="32" r="31" fill="{base}"/>
            <circle cx="32" cy="31" r="24" fill="{shade}"/>
            <path d="M8 52c5-8 12-11 24-11s19 3 24 11a30 30 0 0 1-48 0Z" fill="{shade}"/>
            <path d="M23 43l9 12 9-12-9-3Z" fill="{trim}"/>
            <g fill="{skin}"><path d="M27 39h10v7l-5 4-5-4Z"/>
            <circle cx="17" cy="29" r="4"/><circle cx="47" cy="29" r="4"/>
            <path d="M16 24a16 16 0 1 1 32 0v5c0 10-8 16-16 16s-16-6-16-16Z"/></g>
            <path d="{cut}" fill="{hair}"/>
            <g color="#221d24" fill="#221d24">{eyes}</g>
            <path d="{mouth}" fill="none" stroke="#602e30" stroke-width="1.6" stroke-linecap="round"/>
            <circle cx="32" cy="32" r="30" fill="none" stroke="{trim}" stroke-width="2"/>"##
        );
    }
}
