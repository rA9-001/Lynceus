//! The boxes that HEIF and AVIF files are made of (ISO/IEC 14496-12 and 23008-12).

use super::{Error, Result, be16, be32, be64, cut_short};
use std::{borrow::Cow, collections::HashMap};

pub type Name = [u8; 4];

/// The boxes in some piece of data, one after the other.
#[derive(Clone)]
pub struct Boxes<'a>(pub &'a [u8]);

impl<'a> Iterator for Boxes<'a> {
    type Item = (Name, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let data = self.0;
        let name = *data.get(4..)?.first_chunk()?;
        let (head, size) = match be32(data, 0)? {
            // Reaches to the end of the file.
            0 => (8, data.len()),
            1 => (16, usize::try_from(be64(data, 8)?).ok()?),
            size => (8, size as usize),
        };
        let size = size.min(data.len());
        let content = data.get(head..size)?;
        self.0 = &data[size..];
        Some((name, content))
    }
}

pub fn find<'a>(data: &'a [u8], name: &Name) -> Option<&'a [u8]> {
    Boxes(data)
        .find(|(found, _)| found == name)
        .map(|(_, content)| content)
}

/// Follows a path of boxes that contain nothing but boxes.
fn follow<'a>(data: &'a [u8], path: &[&Name]) -> Option<&'a [u8]> {
    path.iter().try_fold(data, |data, name| find(data, name))
}

/// Reads numbers of different sizes one after the other.
struct Numbers<'a>(&'a [u8]);

impl Numbers<'_> {
    fn next(&mut self, bytes: usize) -> Option<u64> {
        let (number, rest) = self.0.split_at_checked(bytes)?;
        self.0 = rest;
        Some(number.iter().fold(0, |all, &byte| all << 8 | byte as u64))
    }

    /// An identifier, which newer versions of a box have twice as large.
    fn id(&mut self, large: bool) -> Option<u32> {
        self.next(if large { 4 } else { 2 }).map(|id| id as u32)
    }
}

#[derive(Default)]
struct Item {
    kind: Name,
    /// Where in the file, or in the box for small things.
    parts: Vec<(usize, usize)>,
    inside: bool,
    properties: Vec<usize>,
    /// What it is for, and for which items.
    references: Vec<(Name, Vec<u32>)>,
}

/// A file with one or more pictures.
pub struct Heif<'a> {
    data: &'a [u8],
    small: &'a [u8],
    properties: Vec<(Name, &'a [u8])>,
    items: HashMap<u32, Item>,
    pub primary: u32,
}

impl<'a> Heif<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let meta = find(data, b"meta").and_then(|meta| meta.get(4..));
        let meta = meta.ok_or(Error::Unknown)?;
        let mut heif = Self {
            data,
            small: find(meta, b"idat").unwrap_or_default(),
            properties: Vec::new(),
            items: HashMap::new(),
            primary: 0,
        };
        heif.fill(meta).ok_or_else(cut_short)?;
        Ok(heif)
    }

    fn fill(&mut self, meta: &'a [u8]) -> Option<()> {
        let full = |name: &Name| {
            let content = find(meta, name)?;
            Some((*content.first()?, Numbers(content.get(4..)?)))
        };
        let (version, mut numbers) = full(b"pitm")?;
        self.primary = numbers.id(version > 0)?;

        let (version, mut numbers) = full(b"iinf")?;
        numbers.id(version > 0)?;
        for (name, content) in Boxes(numbers.0) {
            let version = *content.first()?;
            if &name != b"infe" || version < 2 {
                continue;
            }
            let mut numbers = Numbers(content.get(4..)?);
            let id = numbers.id(version > 2)?;
            numbers.next(2)?;
            self.items.entry(id).or_default().kind = *numbers.0.first_chunk()?;
        }

        let (version, mut numbers) = full(b"iloc")?;
        let sizes = numbers.next(2)? as usize;
        let (offsets, lengths, bases) = (sizes >> 12, sizes >> 8 & 15, sizes >> 4 & 15);
        let indices = if version > 0 { sizes & 15 } else { 0 };
        for _ in 0..numbers.id(version > 1)? {
            let id = numbers.id(version > 1)?;
            let inside = version > 0 && numbers.next(2)? & 15 == 1;
            numbers.next(2)?;
            let base = numbers.next(bases)?;
            let item = self.items.entry(id).or_default();
            item.inside = inside;
            for _ in 0..numbers.next(2)? {
                numbers.next(indices)?;
                let start = base.checked_add(numbers.next(offsets)?)?;
                item.parts
                    .push((start as usize, numbers.next(lengths)? as usize));
            }
        }

        if let Some((version, numbers)) = full(b"iref") {
            for (name, content) in Boxes(numbers.0) {
                let mut numbers = Numbers(content);
                let from = numbers.id(version > 0)?;
                let count = numbers.next(2)?;
                let to = (0..count).map_while(|_| numbers.id(version > 0)).collect();
                self.items
                    .entry(from)
                    .or_default()
                    .references
                    .push((name, to));
            }
        }

        let Some(properties) = find(meta, b"iprp") else {
            return Some(());
        };
        self.properties = Boxes(find(properties, b"ipco")?).collect();
        for (_, content) in Boxes(properties).filter(|(name, _)| name == b"ipma") {
            let (version, large) = (*content.first()?, content.get(3)? & 1 == 1);
            let mut numbers = Numbers(&content[4..]);
            for _ in 0..numbers.next(4)? {
                let id = numbers.id(version > 0)?;
                for _ in 0..numbers.next(1)? {
                    let index = match large {
                        true => numbers.next(2)? & 0x7FFF,
                        false => numbers.next(1)? & 0x7F,
                    };
                    let item = self.items.entry(id).or_default();
                    item.properties.extend((index as usize).checked_sub(1));
                }
            }
        }
        Some(())
    }

    pub fn kind(&self, item: u32) -> Name {
        self.items.get(&item).map_or([0; 4], |item| item.kind)
    }

    pub fn bytes(&self, item: u32) -> Result<Cow<'a, [u8]>> {
        let item = self.items.get(&item).ok_or(Error::Unknown)?;
        let from = if item.inside { self.small } else { self.data };
        let part = |&(start, length): &(usize, usize)| {
            let rest = from.get(start..)?;
            // Zero means everything that is left.
            if length == 0 {
                Some(rest)
            } else {
                rest.get(..length)
            }
        };
        if let [only] = &item.parts[..] {
            return part(only).map(Cow::Borrowed).ok_or_else(cut_short);
        }
        let parts: Option<Vec<_>> = item.parts.iter().map(part).collect();
        Ok(parts.ok_or_else(cut_short)?.concat().into())
    }

    /// In the order in which they apply.
    pub fn properties(&self, item: u32) -> impl Iterator<Item = (Name, &'a [u8])> {
        let indices = self
            .items
            .get(&item)
            .map_or(&[][..], |item| &item.properties);
        indices
            .iter()
            .filter_map(|&index| self.properties.get(index).copied())
    }

    pub fn property(&self, item: u32, name: &Name) -> Option<&'a [u8]> {
        let mut properties = self.properties(item);
        properties
            .find(|(found, _)| found == name)
            .map(|(_, content)| content)
    }

    /// The items this one is made of or belongs to.
    pub fn references(&self, item: u32, name: &Name) -> &[u32] {
        let references = self
            .items
            .get(&item)
            .map_or(&[][..], |item| &item.references);
        let found = references.iter().find(|(found, _)| found == name);
        found.map_or(&[], |(_, to)| to)
    }

    /// The items that belong to this one.
    pub fn referring(&self, to: u32, name: &Name) -> impl Iterator<Item = u32> {
        let items = self.items.keys().copied();
        items.filter(move |&item| self.references(item, name).contains(&to))
    }
}

/// What the numbers mean, if the box for colours says it with a profile or with codes.
pub enum Colours<'a> {
    Profile(&'a [u8]),
    Codes(Codes),
}

/// See ITU-T H.273.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Codes {
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
    pub full: bool,
}

pub fn colours(content: &[u8]) -> Option<Colours<'_>> {
    let (kind, rest) = content.split_at_checked(4)?;
    match kind {
        b"prof" | b"rICC" => Some(Colours::Profile(rest)),
        b"nclx" => Some(Colours::Codes(Codes {
            primaries: be16(rest, 0)? as u8,
            transfer: be16(rest, 2)? as u8,
            matrix: be16(rest, 4)? as u8,
            full: *rest.get(6)? & 0x80 != 0,
        })),
        _ => None,
    }
}

/// Pictures one after the other, as in a video.
pub struct Track<'a> {
    /// The box that describes how to decode it, such as "av01".
    pub kind: Name,
    pub details: &'a [u8],
    /// Where each picture is, and for how many milliseconds it is shown.
    pub samples: Vec<(usize, usize, u64)>,
    pub is_alpha: bool,
}

pub fn tracks(data: &[u8]) -> Vec<Track<'_>> {
    let Some(movie) = find(data, b"moov") else {
        return Vec::new();
    };
    let tracks = Boxes(movie).filter(|(name, _)| name == b"trak");
    tracks.filter_map(|(_, content)| track(content)).collect()
}

fn track(data: &[u8]) -> Option<Track<'_>> {
    let media = find(data, b"mdia")?;
    let handler = find(media, b"hdlr")?.get(8..12)?;
    if !matches!(handler, b"pict" | b"vide" | b"auxv") {
        return None;
    }
    let header = find(media, b"mdhd")?;
    let scale = be32(header, if header[0] == 1 { 20 } else { 12 })?.max(1) as u64;
    let table = follow(media, &[b"minf", b"stbl"])?;
    let (kind, entry) = Boxes(find(table, b"stsd")?.get(8..)?).next()?;
    // What follows after the fields every kind has.
    let details = entry.get(78..)?;
    // The second track can also say how far away things are.
    let says_alpha = |auxiliary: &[u8]| auxiliary.windows(5).any(|part| part == b"alpha");
    let is_alpha = handler == b"auxv";
    if is_alpha && !find(details, b"auxi").is_none_or(says_alpha) {
        return None;
    }
    let list = |name: &Name| {
        let content = find(table, name)?;
        Some((be32(content, 4)? as usize, content.get(8..)?))
    };

    let sizes = find(table, b"stsz")?;
    let (same, count) = (be32(sizes, 4)? as usize, be32(sizes, 8)? as usize);
    let size = |sample: usize| match same {
        0 => be32(sizes, 12 + sample * 4).map(|size| size as usize),
        _ => Some(same),
    };
    let (_, times) = list(b"stts")?;
    let mut times = times.as_chunks::<8>().0.iter().flat_map(|entry| {
        let (count, time) = (be32(entry, 0).unwrap(), be32(entry, 4).unwrap());
        std::iter::repeat_n(time as u64 * 1000 / scale, count as usize)
    });
    let (chunks, places, wide) = match list(b"stco") {
        Some((chunks, places)) => (chunks, places, false),
        None => list(b"co64").map(|(chunks, places)| (chunks, places, true))?,
    };
    let (_, groups) = list(b"stsc")?;
    let mut groups = groups.as_chunks::<12>().0.iter().peekable();
    let (mut samples, mut together) = (Vec::new(), 0);
    'all: for chunk in 0..chunks {
        while let Some(group) = groups.next_if(|group| be32(*group, 0) <= Some(chunk as u32 + 1)) {
            together = be32(group, 4)?;
        }
        let mut place = match wide {
            true => be64(places, chunk * 8)? as usize,
            false => be32(places, chunk * 4)? as usize,
        };
        for _ in 0..together {
            if samples.len() == count {
                break 'all;
            }
            let size = size(samples.len())?;
            samples.push((place, size, times.next().unwrap_or(100)));
            place = place.checked_add(size)?;
        }
    }
    Some(Track {
        kind,
        details,
        samples,
        is_alpha,
    })
}
