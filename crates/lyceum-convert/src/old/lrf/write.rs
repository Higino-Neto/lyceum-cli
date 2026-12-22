//! LRF out: each run of paragraphs that look the same is a block with its
//! text, and each part that starts on a new page a page.
use crate::book::build::escape;
use crate::book::Book;
use crate::docx::made::Look;
use crate::error::Error;
use crate::images;
use crate::old::lines::{self, Bit, Line};
use crate::old::pml::write::deflate;
use crate::util::media;
use rustc_hash::FxHashMap;

const PAGE: u16 = 2;
const PAGE_LOOK: u16 = 5;
const BLOCK: u16 = 6;
const BLOCK_LOOK: u16 = 7;
const TEXT_LOOK: u16 = 11;
const BOOK_LOOK: u16 = 0x1c;
/// The screen the format was made for, and its text, in pixels.
const DPI: f32 = 166.0;
const WIDTH: f32 = 576.0;
const HEIGHT: f32 = 740.0;
/// Letters after which a block ends.
const LONG: usize = 24_000;
const SERIF: &str = "Dutch801 Rm BT Roman";
const SANS: &str = "Swis721 BT Roman";
const MONO: &str = "Courier10 BT Roman";

fn tag(out: &mut Vec<u8>, tag: u8, data: &[u8]) {
    out.extend_from_slice(&[tag, 0xf5]);
    out.extend_from_slice(data);
}

fn small(out: &mut Vec<u8>, name: u8, value: u16) {
    tag(out, name, &value.to_le_bytes());
}

fn large(out: &mut Vec<u8>, name: u8, value: u32) {
    tag(out, name, &value.to_le_bytes());
}

/// Letters after their size.
fn words(out: &mut Vec<u8>, name: u8, text: &str) {
    let units: Vec<u16> = text.encode_utf16().collect();
    for part in units.chunks(0x3000) {
        small(out, name, 2 * part.len() as u16);
        part.iter().for_each(|u| out.extend_from_slice(&u.to_le_bytes()));
    }
}

fn stream(out: &mut Vec<u8>, kind: u16, data: &[u8]) {
    small(out, 0x54, kind);
    large(out, 4, data.len() as u32);
    tag(out, 5, data);
    tag(out, 6, &[]);
}

fn packed(out: &mut Vec<u8>, data: &[u8]) {
    let mut all = (data.len() as u32).to_le_bytes().to_vec();
    all.extend(deflate(data));
    stream(out, 0x100, &all);
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Shape {
    title: u8,
    align: &'static str,
    /// In pixels.
    left: u16,
    before: u16,
    /// In tenths of a point.
    first: u16,
}

struct Writer {
    objects: Vec<(u32, u16, Vec<u8>)>,
    last: u32,
    page_look: u32,
    looks: FxHashMap<Shape, (u32, u32)>,
    /// Page and block of each mark.
    places: FxHashMap<String, (u32, u32)>,
    /// Buttons and the marks they lead to.
    buttons: Vec<(u32, String)>,
    /// Each picture as a file, and its size in pixels.
    pictures: Vec<Option<(u32, f32, f32)>>,
    tree: u32,
    pages: Vec<u32>,
    /// The page being written, and its blocks.
    page: (u32, Vec<u32>),
}

impl Writer {
    fn id(&mut self) -> u32 {
        self.last += 1;
        self.last
    }

    fn looks(&mut self, shape: &Shape) -> (u32, u32) {
        if let Some(known) = self.looks.get(shape) {
            return *known;
        }
        let ids = (self.id(), self.id());
        let mut block = Vec::new();
        for (name, value) in
            [(0x2e, 1), (0x31, WIDTH as u16), (0x32, 100), (0x33, 0x12), (0x35, 0x34), (0x36, 0)]
        {
            small(&mut block, name, value);
        }
        large(&mut block, 0x37, 0);
        small(&mut block, 0x38, shape.before);
        small(&mut block, 0x39, shape.left);
        small(&mut block, 0x3a, 0);
        large(&mut block, 0x34, 0xff);
        tag(&mut block, 0x29, &[1, 0, 0, 0, 0, 0]);
        self.objects.push((ids.0, BLOCK_LOOK, block));

        let size = title_size(shape.title);
        let mut text = Vec::new();
        for (name, value) in [(0x3e, 0), (0xdd, 0), (0xf1, 2)] {
            small(&mut text, name, value);
        }
        small(
            &mut text,
            0x3c,
            match shape.align {
                "center" => 4,
                "right" => 8,
                _ => 1,
            },
        );
        large(&mut text, 0xf2, 0);
        small(&mut text, 0x3d, 1);
        small(&mut text, 0x11, size);
        small(&mut text, 0x12, (-10i16) as u16);
        small(&mut text, 0x13, 0);
        small(&mut text, 0x14, 0);
        small(&mut text, 0x15, if shape.title > 0 { 700 } else { 400 });
        words(&mut text, 0x16, SERIF);
        large(&mut text, 0x17, 0);
        for (name, value) in
            [(0x19, size / 4), (0x1a, 0), (0x1b, size * 6 / 5), (0x1c, 10), (0x1d, shape.first), (0x1e, 0)]
        {
            small(&mut text, name, value);
        }
        large(&mut text, 0x18, 0xff);
        self.objects.push((ids.1, TEXT_LOOK, text));
        self.looks.insert(shape.clone(), ids);
        ids
    }

    fn end_page(&mut self) {
        let blocks = std::mem::take(&mut self.page.1);
        let id = self.page.0;
        if blocks.is_empty() {
            return;
        }
        let mut body = Vec::new();
        large(&mut body, 3, self.page_look);
        large(&mut body, 0x7c, self.tree);
        let mut list = Vec::new();
        blocks.iter().for_each(|b| large(&mut list, 3, *b));
        stream(&mut body, 0, &list);
        self.objects.push((id, PAGE, body));
        self.pages.push(id);
        self.page.0 = self.id();
    }

    fn block(&mut self, id: u32, shape: &Shape, text: &[u8]) {
        let looks = self.looks(shape);
        let inner = self.id();
        let mut block = Vec::new();
        large(&mut block, 3, looks.0);
        let mut list = Vec::new();
        large(&mut list, 3, inner);
        stream(&mut block, 0, &list);
        self.objects.push((id, BLOCK, block));
        let mut body = Vec::new();
        large(&mut body, 3, looks.1);
        packed(&mut body, text);
        self.objects.push((inner, super::TEXT as u16, body));
        self.page.1.push(id);
    }

    fn lines(&mut self, all: &[Line]) {
        let mut at = 0;
        while at < all.len() {
            let first = &all[at];
            if first.page {
                self.end_page();
            }
            let (shape, block) = (shape(first), self.id());
            let mut text = Vec::new();
            loop {
                self.line(&all[at], &shape, block, &mut text);
                at += 1;
                // What a link leads to starts a block of its own.
                let goes_on = all.get(at).is_some_and(|l| {
                    let marked = l.bits.iter().any(|b| matches!(b, Bit::Mark(_)));
                    !l.page && !marked && self::shape(l) == shape
                });
                if !goes_on || text.len() > 2 * LONG || shape.title > 0 {
                    break;
                }
            }
            self.block(block, &shape, &text);
        }
    }

    fn line(&mut self, line: &Line, shape: &Shape, block: u32, out: &mut Vec<u8>) {
        large(out, 0xa1, 0);
        if line.rule {
            words(out, 0xcc, "* * *");
        }
        for bit in &line.bits {
            match bit {
                Bit::Text(look, text) => letters(out, look, text, shape),
                Bit::Break => tag(out, 0xd2, &[]),
                Bit::Picture(file, points) => {
                    let Some(Some((id, width, height))) = self.pictures.get(*file).copied() else { continue };
                    // As large as in the book, if the page has room.
                    let asked = points * DPI / 72.0;
                    let room = (WIDTH / width).min(HEIGHT / height);
                    let share = (asked / width).min(room);
                    let units = |pixels: f32| ((pixels * share * 720.0 / DPI) as u16).max(1).to_le_bytes();
                    let mut data = units(width).to_vec();
                    data.extend(units(height));
                    data.extend(id.to_le_bytes());
                    data.extend(4u32.to_le_bytes());
                    tag(out, 0xd1, &data);
                }
                Bit::Link(to) => self.button(to.clone(), out),
                Bit::Call(note) => self.button(format!("\0note{note}"), out),
                Bit::LinkEnd => tag(out, 0xa8, &[]),
                Bit::Mark(mark) => {
                    self.places.entry(mark.clone()).or_insert((self.page.0, block));
                }
            }
        }
        tag(out, 0xa2, &[]);
        tag(out, 0xd2, &[]);
    }

    fn button(&mut self, to: String, out: &mut Vec<u8>) {
        let id = self.id();
        large(out, 0xa7, id);
        self.buttons.push((id, to));
    }

    fn picture(&mut self, data: &[u8]) -> Option<(u32, f32, f32)> {
        let kind = media::sniff(data)?;
        let (width, height) = images::dimensions(data, kind).filter(|d| d.0 >= 1.0 && d.1 >= 1.0)?;
        let code = match kind {
            "image/jpeg" => 0x11,
            "image/png" => 0x12,
            "image/gif" => 0x14,
            _ => return None,
        };
        let (file, id) = (self.id(), self.id());
        let mut body = Vec::new();
        stream(&mut body, code, data);
        self.objects.push((file, super::PICTURE_DATA as u16, body));
        let size = [(width as u16).to_le_bytes(), (height as u16).to_le_bytes()].concat();
        let mut body = Vec::new();
        tag(&mut body, 0x4a, &[&[0; 4], &size[..]].concat());
        tag(&mut body, 0x4b, &size);
        large(&mut body, 0x4c, file);
        self.objects.push((id, super::PICTURE as u16, body));
        Some((id, width, height))
    }
}

/// In tenths of a point.
fn title_size(level: u8) -> u16 {
    match level {
        0 => 100,
        1 => 180,
        2 => 150,
        3 => 130,
        4 => 120,
        _ => 110,
    }
}

fn shape(line: &Line) -> Shape {
    let pixels = |twips: i32| (twips.clamp(0, 2880) as f32 / 1440.0 * DPI) as u16;
    Shape {
        title: line.title.unwrap_or(0),
        align: line.align,
        left: pixels(line.left).min(160),
        before: pixels(line.before),
        first: if line.align.is_empty() { (line.first.clamp(0, 1440) / 2) as u16 } else { 0 },
    }
}

fn letters(out: &mut Vec<u8>, look: &Look, text: &str, shape: &Shape) {
    let usual = title_size(shape.title);
    // The usual letters are 12 points in the book, and 10 here.
    let mut size = if look.size > 0 && shape.title == 0 { look.size * 100 / 24 } else { usual };
    let font = [None, Some(SANS), Some(MONO)][usize::from(look.font.min(2))];
    let raised = match look.raised {
        0 => None,
        1.. => Some((0xb7, 0xb8)),
        _ => Some((0xb9, 0xba)),
    };
    if raised.is_some() {
        size = usual * 7 / 10;
    }
    let bold = look.bold && shape.title == 0;
    font.into_iter().for_each(|f| words(out, 0x16, f));
    if size != usual {
        small(out, 0x11, size);
    }
    if bold {
        small(out, 0x15, 700);
    }
    let turned = [(look.italic, 0x81), (look.underline, 0xc1)];
    turned.iter().filter(|t| t.0).for_each(|t| tag(out, t.1, &[]));
    raised.iter().for_each(|r| tag(out, r.0, &[]));
    if look.small_caps {
        words(out, 0xcc, &text.to_uppercase());
    } else {
        words(out, 0xcc, text);
    }
    raised.iter().for_each(|r| tag(out, r.1, &[]));
    turned.iter().rev().filter(|t| t.0).for_each(|t| tag(out, t.1 + 1, &[]));
    if bold {
        small(out, 0x15, 400);
    }
    if size != usual {
        small(out, 0x11, usual);
    }
    if font.is_some() {
        words(out, 0x16, SERIF);
    }
}

fn info(book: &Book, timestamp: u64) -> Vec<u8> {
    let metadata = &book.metadata;
    let author: Vec<&str> = metadata.authors().map(|a| a.name.as_str()).collect();
    let date = crate::docx::write::date(timestamp);
    let text = format!(
        "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Info version=\"1.1\"><BookInfo>\
         <Title reading=\"\">{}</Title><Author reading=\"\">{}</Author><BookID>{:08x}</BookID>\
         <Publisher reading=\"\">{}</Publisher><Label reading=\"\"/><Category/><Classification/>\
         <FreeText>{}</FreeText></BookInfo><DocInfo><Language>{}</Language><Creator/>\
         <CreationDate>{}</CreationDate><Producer>lyceum</Producer><Page>0</Page></DocInfo></Info>\n",
        escape(&metadata.title),
        escape(&author.join(" & ")),
        crate::kf8::header::book_id(metadata),
        escape(metadata.publisher.as_deref().unwrap_or_default()),
        escape(metadata.description.as_deref().unwrap_or_default()),
        escape(metadata.language()),
        date.get(..10).unwrap_or_default(),
    );
    text.into_bytes()
}

pub(crate) fn write(book: &Book, timestamp: u64, out: &mut dyn std::io::Write) -> Result<(), Error> {
    let made = crate::docx::write::made(book);
    let mut lines = lines::lines(&made);
    lines.lines.retain(|l| l.says() || l.page || l.bits.iter().any(|b| matches!(b, Bit::Mark(_))));
    let mut w = Writer {
        objects: Vec::new(),
        last: 0,
        page_look: 0,
        looks: FxHashMap::default(),
        places: FxHashMap::default(),
        buttons: Vec::new(),
        pictures: Vec::new(),
        tree: 0,
        pages: Vec::new(),
        page: (0, Vec::new()),
    };
    let (book_look, contents) = (w.id(), w.id());
    w.tree = w.id();
    w.page_look = w.id();
    w.page.0 = w.id();
    w.pictures = made.files.iter().map(|f| w.picture(&f.1.bytes())).collect();
    w.lines(&lines.lines);
    // Each note has a place of its own, on pages after the text.
    w.end_page();
    for (n, note) in lines.notes.iter_mut().enumerate() {
        static PLAIN: Look = Look {
            font: 0,
            bold: false,
            italic: false,
            caps: false,
            small_caps: false,
            strike: false,
            underline: false,
            color: None,
            size: 0,
            raised: 0,
        };
        if let Some(first) = note.first_mut() {
            first.bits.insert(0, Bit::Text(&PLAIN, format!("[{}] ", n + 1).into()));
            first.bits.insert(0, Bit::Mark(format!("\0note{n}")));
        }
        w.lines(note);
    }
    w.end_page();
    let start = w.pages.first().copied().ok_or(Error::Damaged("the book has no text"))?;

    for (id, to) in std::mem::take(&mut w.buttons) {
        // A link to nowhere leads to the start.
        let (page, block) = w.places.get(&to).copied().unwrap_or((start, 0));
        let mut body = Vec::new();
        small(&mut body, 0x61, 0x10);
        tag(&mut body, 0x66, &[]);
        tag(&mut body, 0x6a, &[]);
        tag(&mut body, 0x6c, &[page.to_le_bytes(), block.to_le_bytes()].concat());
        tag(&mut body, 0x6b, &[]);
        tag(&mut body, 0x67, &[]);
        w.objects.push((id, super::BUTTON as u16, body));
    }
    let mut body = Vec::new();
    let mut entries: (Vec<u8>, Vec<u8>, u32) = Default::default();
    for (_, title, mark) in &lines.contents {
        let Some((page, block)) = w.places.get(mark) else { continue };
        entries.0.extend((entries.1.len() as u32).to_le_bytes());
        entries.2 += 1;
        let units: Vec<u16> = title.encode_utf16().take(1000).collect();
        entries.1.extend([page.to_le_bytes(), block.to_le_bytes()].concat());
        entries.1.extend((2 * units.len() as u16).to_le_bytes());
        entries.1.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    }
    stream(&mut body, 0x51, &[&entries.2.to_le_bytes()[..], &entries.0, &entries.1].concat());
    w.objects.push((contents, super::CONTENTS as u16, body));

    let mut body = Vec::new();
    tag(&mut body, 0x5c, &(w.pages.len() as u16).to_le_bytes());
    w.pages.iter().for_each(|p| body.extend(p.to_le_bytes()));
    w.objects.push((w.tree, super::TREE as u16, body));

    let mut body = Vec::new();
    for (name, value) in [
        (0x21, 11),
        (0x22, 0),
        (0x23, 0),
        (0x24, 11),
        (0x25, 751),
        (0x26, WIDTH as u16),
        (0x27, 0),
        (0x2c, 11),
        (0x28, 0),
        (0x35, 0x34),
        (0x2b, 0),
        (0xda, 2),
        (0x2a, 1),
    ] {
        small(&mut body, name, value);
    }
    tag(&mut body, 0x29, &[0; 6]);
    w.objects.push((w.page_look, PAGE_LOOK, body));

    let mut body = Vec::new();
    large(&mut body, 0x7b, w.tree);
    for (name, value) in [(0x76, 0), (0x77, 1), (0x79, 2), (0x7a, 16), (0xda, 2), (0x75, 1)] {
        small(&mut body, name, value);
    }
    large(&mut body, 0x78, 0);
    let from = body.len();
    words(&mut body, 0x16, SERIF);
    let length = body.len() - from + 2;
    body.extend((length as u16).to_le_bytes());
    w.objects.push((book_look, BOOK_LOOK, body));

    let info = info(book, timestamp);
    let mut head = vec![0; 0x54];
    head[..8].copy_from_slice(super::MAGIC);
    let packed = deflate(&info);
    let cover = book.cover.as_ref().and_then(|_| made.files.first());
    let small_cover = cover.and_then(|c| images::thumbnail(&c.1.bytes(), 60, 80).ok()).unwrap_or_default();
    let mut put = |at: usize, data: &[u8]| head[at..at + data.len()].copy_from_slice(data);
    put(8, &1000u16.to_le_bytes());
    put(10, &0xfe00u16.to_le_bytes());
    put(12, &book_look.to_le_bytes());
    put(16, &(w.objects.len() as u64).to_le_bytes());
    put(0x24, &[1]);
    for (at, value) in [(0x26, 1660u16), (0x2a, 600), (0x2c, 775), (0x2e, 24)] {
        put(at, &value.to_le_bytes());
    }
    put(0x44, &contents.to_le_bytes());
    let large_info = || Error::TooLarge("what the book says of itself does not fit in this format");
    put(0x4c, &u16::try_from(packed.len() + 4).map_err(|_| large_info())?.to_le_bytes());
    if !small_cover.is_empty() {
        put(0x4e, &0x11u16.to_le_bytes());
        put(0x50, &(small_cover.len() as u32).to_le_bytes());
    }
    let mut file = head;
    file.extend((info.len() as u32).to_le_bytes());
    file.extend(packed);
    file.extend(small_cover);
    let mut index = Vec::new();
    for (id, kind, body) in &w.objects {
        let at = u32::try_from(file.len()).map_err(|_| Error::TooLarge("the file would pass 4 GB"))?;
        if *id == contents {
            file[0x48..0x4c].copy_from_slice(&at.to_le_bytes());
        }
        tag(&mut file, 0, &id.to_le_bytes());
        file.extend(kind.to_le_bytes());
        file.extend_from_slice(body);
        tag(&mut file, 1, &[]);
        let size = file.len() as u32 - at;
        [*id, at, size, 0].iter().for_each(|v| index.extend(v.to_le_bytes()));
    }
    let at = file.len() as u64;
    file[24..32].copy_from_slice(&at.to_le_bytes());
    file.extend(index);
    out.write_all(&file).map_err(Error::output)
}
