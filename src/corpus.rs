//! Opens every file of a folder and writes down what came out of it. Not part of the normal
//! tests, because it needs pictures:
//!
//! ```text
//! set LYNCEUS_PICTURES=C:\Pictures
//! cargo test --release corpus -- --ignored --nocapture
//! ```
//!
//! With `LYNCEUS_THUMBNAILS`, it also saves small versions in that folder, to look at them.

use crate::decode::{self, Pixels};
use fast_image_resize::{PixelType, Resizer, images::Image, images::ImageRef};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

fn collect(folder: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, files);
        } else if decode::is_picture(&path) {
            files.push(path);
        }
    }
}

fn thumbnail(pixels: &Pixels) -> Pixels {
    let zoom = (160.0 / pixels.width.max(pixels.height) as f32).min(1.0);
    let size = |full: u32| ((full as f32 * zoom) as u32).max(1);
    let mut small = Pixels::new(size(pixels.width), size(pixels.height)).unwrap();
    let kind = PixelType::U8x4;
    let from = ImageRef::new(pixels.width, pixels.height, pixels.bytes(), kind).unwrap();
    let (width, height) = (small.width, small.height);
    let mut to = Image::from_slice_u8(width, height, small.bytes_mut(), kind).unwrap();
    Resizer::new().resize(&from, &mut to, None).unwrap();
    small
}

#[test]
#[ignore = "needs a folder with pictures"]
fn corpus() {
    let folder = PathBuf::from(std::env::var_os("LYNCEUS_PICTURES").expect("LYNCEUS_PICTURES"));
    let thumbnails = std::env::var_os("LYNCEUS_THUMBNAILS").map(PathBuf::from);
    let mut files = Vec::new();
    collect(&folder, &mut files);
    files.sort();
    for (index, path) in files.iter().enumerate() {
        let name = path.strip_prefix(&folder).unwrap().display();
        let start = Instant::now();
        let result = decode::open(path, 0, (1600, 900));
        let time = start.elapsed().as_secs_f32() * 1000.0;
        let picture = match result {
            Ok(picture) => picture,
            Err(error) => {
                println!("FAIL\t{name}\t{error}");
                continue;
            }
        };
        let (width, height) = (picture.width, picture.height);
        let frames = picture
            .animation
            .as_ref()
            .map_or(1, |moving| moving.frames().count());
        let (format, pages) = (picture.format, picture.pages);
        println!("ok\t{name}\t{format}\t{width}x{height}\t{pages}\t{frames}\t{time:.0} ms");
        if let Some(folder) = &thumbnails {
            let file = folder.join(format!("{index:04}.png"));
            decode::save(&thumbnail(&picture.pixels), &file).unwrap();
        }
    }
}
