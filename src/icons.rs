//! Monochrome 24px vector glyphs, tinted at draw time (svg::Style::color).
//! Hand-drawn so every platform renders identical icons without system icon fonts.

macro_rules! glyph {
    ($name:ident, $body:literal) => {
        pub const $name: &[u8] = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
            $body,
            "</svg>"
        )
        .as_bytes();
    };
}

glyph!(BOLT, r#"<path d="M13 2.5 4.5 13.5h6.5l-1 8 8.5-11h-6.5l1-8z" fill="black"/>"#);
glyph!(LAYERS, r#"<path d="M12 3.5 21 8.5 12 13.5 3 8.5z" fill="black"/><path d="M3.5 12.5 12 17.3l8.5-4.8M3.5 16.5 12 21.3l8.5-4.8"/>"#);
glyph!(TRASH, r#"<path d="M4 6.5h16M9.5 3.5h5M6 6.5l1 13.5h10l1-13.5M10 10.5v6M14 10.5v6"/>"#);
glyph!(SEARCH, r#"<circle cx="10.5" cy="10.5" r="6.2" stroke-width="2.3"/><path d="M15.2 15.2 20.5 20.5" stroke-width="2.6"/>"#);
glyph!(DRIVE, r#"<rect x="2.5" y="7" width="19" height="10.5" rx="2.6"/><circle cx="17" cy="12.25" r="1.3" fill="black" stroke="none"/><path d="M5.5 12.25h6"/>"#);
glyph!(GRID, r#"<rect x="3.5" y="3.5" width="7" height="7" rx="1.8" fill="black"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.8" fill="black"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.8" fill="black"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.8" fill="black"/>"#);
glyph!(DOC, r#"<path d="M6.5 2.5h7.5l4.5 4.5v14.5h-12z"/><path d="M13.5 2.5v5h5M9 12.5h6M9 16.5h6"/>"#);
glyph!(SHIELD, r#"<path d="M12 2.5 19.5 5.5v6c0 4.8-3.2 8.3-7.5 10-4.3-1.7-7.5-5.2-7.5-10v-6z" fill="black"/>"#);
glyph!(UPDATE, r#"<path d="M20 12a8 8 0 1 1-2.6-5.9"/><path d="M20.5 3.5v5h-5"/>"#);
glyph!(CLOCK, r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>"#);
glyph!(CHECK, r#"<circle cx="12" cy="12" r="10" fill="black" stroke="none"/><path d="m7.5 12.3 3 3 6-6.3" stroke="white" stroke-width="2.4"/>"#);
glyph!(X, r#"<path d="M6 6 18 18M18 6 6 18" stroke-width="3.2"/>"#);
glyph!(MINUS, r#"<path d="M5 12h14" stroke-width="3.2"/>"#);
glyph!(PLUS, r#"<path d="M12 5v14M5 12h14" stroke-width="3.2"/>"#);

/// Window caption glyphs, each drawn centred on a 46×40 canvas the size of its button, at
/// the 10 px / 1 px weight Windows 11 uses, so they stay crisp and line up with the hover box.
macro_rules! caption {
    ($name:ident, $body:literal) => {
        pub const $name: &[u8] = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="46" height="40" viewBox="0 0 46 40" fill="none" stroke="black" stroke-width="1" shape-rendering="crispEdges">"#,
            $body,
            "</svg>"
        )
        .as_bytes();
    };
}

caption!(CAPTION_MINIMIZE, r#"<path d="M18 20.5h10"/>"#);
caption!(CAPTION_MAXIMIZE, r#"<rect x="18.5" y="15.5" width="9" height="9"/>"#);
caption!(CAPTION_CLOSE, r#"<path d="M18 15 28 25M28 15 18 25" shape-rendering="geometricPrecision"/>"#);
