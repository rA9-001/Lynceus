//! Drawings. They have no pixels of their own and get as many as there is room for.

use super::{Picture, Pixels, Result, broken, room_for};
use resvg::{
    tiny_skia::{PixmapMut, Transform},
    usvg::{FontdbResolver, ImageHrefResolver, Options, Resolvers, Tree, fontdb::Database},
};
use std::{path::Path, sync::OnceLock};

/// How many pixels a drawing gets at most.
const MOST: f32 = 48_000_000.0;

pub struct Drawing(Tree);

pub fn is_svg(data: &[u8], extension: &str) -> bool {
    if data.starts_with(b"\x1F\x8B") {
        return extension == "svgz" || extension == "svg";
    }
    let start = &data[..data.len().min(4096)];
    let contains = |text: &[u8]| start.windows(text.len()).any(|part| part == text);
    contains(b"<svg") || extension == "svg" && start.contains(&b'<')
}

pub fn read(data: &[u8], name: &Path, fit: (u32, u32)) -> Result<Picture> {
    let options = Options {
        resources_dir: std::path::absolute(name)
            .ok()
            .and_then(|name| name.parent().map(Path::to_path_buf)),
        font_family: "Segoe UI".into(),
        ..Options::default()
    };
    let resolvers = Resolvers {
        image_href: ImageHrefResolver {
            // Only pictures next to it. A drawing from the internet has no business anywhere
            // else, least of all on another PC.
            resolve_string: Box::new(|link, options, resolvers| {
                let inside = !link.contains([':', '\\'])
                    && !link.starts_with('/')
                    && !link.split('/').any(|part| part == "..");
                let default = ImageHrefResolver::default_string_resolver();
                inside.then(|| default(link, options, resolvers)).flatten()
            }),
            ..Default::default()
        },
        font: fonts(),
    };
    // Some programs write it in the way Windows used to save text.
    let text = match data {
        [0xFF, 0xFE, rest @ ..] => Some(decode_wide(rest, u16::from_le_bytes)),
        [0xFE, 0xFF, rest @ ..] => Some(decode_wide(rest, u16::from_be_bytes)),
        data if data.starts_with(b"\x1F\x8B") => None,
        data => std::str::from_utf8(data).is_err().then(|| {
            // Latin-1 has the same numbers as Unicode.
            data.iter().map(|&byte| byte as char).collect()
        }),
    };
    let tree = match &text {
        Some(text) => Tree::from_str(text, &options, &resolvers),
        None => Tree::from_data(data, &options, &resolvers),
    };
    let drawing = Drawing(tree.map_err(broken)?);
    let (width, height) = drawing.size();
    let zoom = (fit.0 as f32 / width).min(fit.1 as f32 / height).max(1.0);
    let mut picture = Picture::new("SVG", drawing.render(zoom)?);
    picture.width = width.round().max(1.0) as u32;
    picture.height = height.round().max(1.0) as u32;
    picture.drawing = Some(drawing.into());
    Ok(picture)
}

fn decode_wide(data: &[u8], number: fn([u8; 2]) -> u16) -> String {
    let words = data.as_chunks::<2>().0.iter().map(|&bytes| number(bytes));
    char::decode_utf16(words)
        .map(|c| c.unwrap_or('\u{FFFD}'))
        .collect()
}

/// Reading them takes a moment, so that happens when the first text needs it.
fn fonts() -> &'static FontdbResolver {
    static FONTS: OnceLock<FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(|| {
        FontdbResolver::new(|| {
            let mut fonts = Database::new();
            fonts.load_system_fonts();
            fonts.set_sans_serif_family("Segoe UI");
            fonts
        })
    })
}

impl Drawing {
    fn size(&self) -> (f32, f32) {
        let size = self.0.size();
        (size.width(), size.height())
    }

    /// The zoom that is drawn if that one is asked for. More than some would take forever.
    pub fn possible(&self, zoom: f32) -> f32 {
        let (width, height) = self.size();
        zoom.min((MOST / (width * height)).sqrt())
    }

    pub fn render(&self, zoom: f32) -> Result<Pixels> {
        let (width, height) = self.size();
        let zoom = self.possible(zoom);
        let across = (width * zoom).round().max(1.0) as u32;
        let down = (height * zoom).round().max(1.0) as u32;
        room_for(across, down, 8)?;
        let mut pixels = Pixels::new(across, down)?;
        if let Some(mut target) = PixmapMut::from_bytes(pixels.bytes_mut(), across, down) {
            let scale = Transform::from_scale(across as f32 / width, down as f32 / height);
            resvg::render(&self.0, scale, &mut target);
        }
        // Red and blue are the other way round there.
        for pixel in &mut pixels.data {
            *pixel = *pixel & 0xFF00_FF00 | (*pixel & 0xFF) << 16 | *pixel >> 16 & 0xFF;
        }
        pixels.opaque = pixels.is_opaque();
        Ok(pixels)
    }
}
