//! A small KF8 reader, written from the format and not from the writer.
use std::collections::HashMap;

pub struct Kindle {
    pub records: Vec<Vec<u8>>,
    pub text: Vec<u8>,
    /// Chapters with their fragments in place.
    pub chapters: Vec<Chapter>,
    pub fragments: Vec<Fragment>,
    pub flows: Vec<String>,
    pub contents: Vec<ContentsEntry>,
    pub extended: Vec<(u32, Vec<u8>)>,
    pub first_resource: usize,
}

pub struct Chapter {
    pub start: usize,
    pub html: String,
}

pub struct Fragment {
    pub chapter: usize,
    /// Where it goes in the whole book, put together.
    pub position: usize,
    pub length: usize,
}

#[derive(Debug)]
pub struct ContentsEntry {
    pub title: String,
    pub position: usize,
    pub depth: usize,
    pub parent: Option<usize>,
    pub fragment: usize,
    pub offset: usize,
}

fn short(b: &[u8], at: usize) -> usize {
    u16::from_be_bytes(b[at..at + 2].try_into().unwrap()) as usize
}

fn long(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
}

fn number(b: &[u8], at: &mut usize) -> usize {
    let mut value = 0;
    loop {
        let byte = b[*at];
        *at += 1;
        value = value << 7 | (byte & 0x7f) as usize;
        if byte & 0x80 != 0 {
            return value;
        }
    }
}

/// Size of the notes after the text of a record, for both kinds in use.
fn trailing(record: &[u8], flags: usize) -> usize {
    assert_eq!(flags, 3);
    let mut size = 0;
    let end = record.len();
    for (i, &byte) in record[end - 4..].iter().enumerate() {
        size = if byte & 0x80 != 0 {
            (byte & 0x7f) as usize
        } else if i == 0 {
            0
        } else {
            size << 7 | byte as usize
        };
    }
    size + (record[end - size - 1] & 3) as usize + 1
}

fn decompress(record: &[u8], out: &mut Vec<u8>) {
    let base = out.len();
    let mut i = 0;
    while i < record.len() {
        let byte = record[i] as usize;
        i += 1;
        match byte {
            0 | 9..=0x7f => out.push(byte as u8),
            1..=8 => {
                out.extend_from_slice(&record[i..i + byte]);
                i += byte;
            }
            0x80..=0xbf => {
                let pair = byte << 8 | record[i] as usize;
                i += 1;
                let distance = (pair & 0x3fff) >> 3;
                assert!(distance > 0 && distance <= out.len() - base);
                for _ in 0..(pair & 7) + 3 {
                    out.push(out[out.len() - distance]);
                }
            }
            _ => out.extend([b' ', byte as u8 ^ 0x80]),
        }
    }
}

type Entry = (String, HashMap<u8, Vec<usize>>);

/// Entries of an index and the records of its strings.
fn index(records: &[Vec<u8>], at: usize) -> (Vec<Entry>, &[Vec<u8>]) {
    let first = &records[at];
    assert_eq!(&first[..4], b"INDX");
    let (count, strings) = (long(first, 24), long(first, 52));
    let tagx = long(first, 180);
    assert_eq!(&first[tagx..tagx + 4], b"TAGX");
    let tags: Vec<&[u8]> =
        first[tagx + 12..tagx + long(first, tagx + 4)].chunks(4).take_while(|t| t[3] == 0).collect();
    let mut entries = Vec::new();
    for record in &records[at + 1..=at + count] {
        assert_eq!(&record[..4], b"INDX");
        let table = long(record, 20);
        assert_eq!(&record[table..table + 4], b"IDXT");
        for i in 0..long(record, 24) {
            let start = short(record, table + 4 + 2 * i);
            let length = record[start] as usize;
            let label = String::from_utf8(record[start + 1..start + 1 + length].to_vec()).unwrap();
            let control = record[start + 1 + length];
            let mut p = start + 2 + length;
            let mut values: HashMap<u8, Vec<usize>> = HashMap::new();
            for tag in &tags {
                let times = (control & tag[2]) >> tag[2].trailing_zeros();
                for _ in 0..times as usize * tag[1] as usize {
                    values.entry(tag[0]).or_default().push(number(record, &mut p));
                }
            }
            entries.push((label, values));
        }
    }
    assert_eq!(entries.len(), long(first, 36));
    (entries, &records[at + count + 1..at + count + 1 + strings])
}

fn string(strings: &[Vec<u8>], offset: usize) -> String {
    let record = &strings[offset >> 16];
    let mut at = offset & 0xffff;
    let length = number(record, &mut at);
    String::from_utf8(record[at..at + length].to_vec()).unwrap()
}

pub fn read(data: &[u8]) -> Kindle {
    assert_eq!(&data[60..68], b"BOOKMOBI");
    let count = short(data, 76);
    let mut starts: Vec<usize> = (0..count).map(|i| long(data, 78 + 8 * i)).collect();
    starts.push(data.len());
    let records: Vec<Vec<u8>> = starts.windows(2).map(|w| data[w[0]..w[1]].to_vec()).collect();
    assert_eq!(records[count - 1], b"\xe9\x8e\x0d\x0a");

    let zero = &records[0];
    let mut text = Vec::new();
    let last = short(zero, 8);
    for (number, record) in records[1..=last].iter().enumerate() {
        let before = text.len();
        decompress(&record[..record.len() - trailing(record, long(zero, 240))], &mut text);
        // A Kindle finds the record of a place by dividing.
        let length = text.len() - before;
        assert!(length == 4096 || number + 1 == last && length <= 4096, "record {number}: {length}");
    }
    assert_eq!(text.len(), long(zero, 4));

    let flow_map = &records[long(zero, 192)];
    assert_eq!((&flow_map[..4], long(flow_map, 8)), (&b"FDST"[..], long(zero, 196)));
    let flow = |i: usize| long(flow_map, 12 + 8 * i)..long(flow_map, 16 + 8 * i);
    let body = &text[flow(0)];
    let flows = (1..long(flow_map, 8)).map(|i| String::from_utf8(text[flow(i)].to_vec()).unwrap()).collect();

    let (skeletons, _) = index(&records, long(zero, 252));
    let (pieces, selectors) = index(&records, long(zero, 248));
    let mut pieces = pieces.iter();
    let (mut chapters, mut fragments) = (Vec::new(), Vec::new());
    let mut at = 0;
    for (number, (_, values)) in skeletons.iter().enumerate() {
        let (start, length) = (values[&6][0], values[&6][1]);
        assert_eq!(start, at);
        let mut html = body[start..start + length].to_vec();
        at += length;
        for _ in 0..values[&1][0] {
            let (label, values) = pieces.next().unwrap();
            let (position, size) = (label.parse::<usize>().unwrap(), values[&6][1]);
            assert_eq!((values[&3][0], values[&4][0]), (number, fragments.len()));
            assert!(string(selectors, values[&2][0]).starts_with("P-//*[@aid='"));
            let insert = position - start;
            html.splice(insert..insert, body[at..at + size].iter().copied());
            fragments.push(Fragment { chapter: number, position, length: size });
            at += size;
        }
        chapters.push(Chapter { start, html: String::from_utf8(html).unwrap() });
    }
    assert!(pieces.next().is_none());
    assert_eq!(at, body.len());

    let (entries, titles) = index(&records, long(zero, 244));
    let contents = entries
        .iter()
        .map(|(_, v)| ContentsEntry {
            title: string(titles, v[&3][0]),
            position: v[&1][0],
            depth: v[&4][0],
            parent: v.get(&21).map(|p| p[0]),
            fragment: v[&6][0],
            offset: v[&6][1],
        })
        .collect();

    let exth = 16 + long(zero, 20);
    assert_eq!(&zero[exth..exth + 4], b"EXTH");
    let mut p = exth + 12;
    let mut extended = Vec::new();
    for _ in 0..long(zero, exth + 8) {
        extended.push((long(zero, p) as u32, zero[p + 8..p + long(zero, p + 4)].to_vec()));
        p += long(zero, p + 4);
    }
    let first_resource = long(zero, 108);
    Kindle { text, chapters, fragments, flows, contents, extended, first_resource, records }
}

impl Kindle {
    /// The text that follows a place in the book.
    pub fn at(&self, fragment: usize, offset: usize) -> (usize, &str) {
        let f = &self.fragments[fragment];
        assert!(offset < f.length, "offset outside its fragment");
        let chapter = &self.chapters[f.chapter];
        (f.chapter, &chapter.html[f.position - chapter.start + offset..])
    }

    /// The same for `kindle:pos:fid:XXXX:off:YYYYYYYYYY`.
    pub fn follow(&self, link: &str) -> (usize, &str) {
        let parts: Vec<&str> = link.split(':').collect();
        assert_eq!((parts[0], parts[1], parts[2], parts[4], parts.len()), ("kindle", "pos", "fid", "off", 6));
        let number = |digits| usize::from_str_radix(digits, 32).unwrap();
        self.at(number(parts[3]), number(parts[5]))
    }

    pub fn resource(&self, number: usize) -> &[u8] {
        &self.records[self.first_resource + number - 1]
    }

    pub fn fact(&self, kind: u32) -> Vec<&str> {
        self.extended.iter().filter(|e| e.0 == kind).map(|e| std::str::from_utf8(&e.1).unwrap()).collect()
    }
}
