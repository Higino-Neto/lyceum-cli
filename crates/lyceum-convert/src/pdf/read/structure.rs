//! From the blocks of each page to a book: paragraphs that go on over the page,
//! titles, notes and chapters.
use super::blocks::{first_word, is_closed, marker, Align, Block, Content, Habits};
use super::document::{OutlineItem, Place};
use super::lines::Line;
use rustc_hash::FxHashMap;

pub struct Section {
    pub title: String,
    pub blocks: Vec<Block>,
}

/// An entry of the contents: what it says and the block it leads to.
#[derive(Clone, Debug)]
pub struct Entry {
    pub title: String,
    pub level: usize,
    pub block: usize,
}

/// Letters and digits only, to compare titles.
pub fn normal(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Joins what a page or column break separated.
pub fn join_pages(blocks: Vec<Block>, habits: &Habits) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    for block in blocks {
        // Figures and notes may stand between the two halves.
        let open =
            out.iter().rposition(|b| matches!(b.content, Content::Text(_) | Content::Code(_)) && !b.note);
        let target = open.filter(|&i| {
            let between = &out[i + 1..];
            let formula =
                between.iter().any(|b| matches!(&b.content, Content::Figure { formula: Some(_), .. }));
            between.len() <= 6 && !formula && continues(&out[i], &block, !between.is_empty(), habits)
        });
        match (target, block.content) {
            (Some(i), Content::Text(more)) => {
                out[i].room = block.room;
                if let Content::Text(lines) = &mut out[i].content {
                    lines.extend(more);
                }
            }
            (_, content) => out.push(Block { content, ..block }),
        }
    }
    out
}

/// `apart` tells that something else was drawn between the two.
fn continues(a: &Block, b: &Block, apart: bool, habits: &Habits) -> bool {
    let (Some(last), Some(first)) = (a.lines().last(), b.lines().first()) else { return false };
    let moved =
        apart || a.lines().last().map(|l| (l.page, l.column_index)) != Some((first.page, first.column_index));
    let usual =
        a.align == Align::Start && b.align == Align::Start && a.heading.is_none() && b.heading.is_none();
    if !moved
        || !usual
        || (a.size - b.size).abs() > 0.06 * a.size
        || b.note
        || a.broken_lines
        || b.broken_lines
    {
        return false;
    }
    if first.page > last.page + 1 && first.page > last.page + 2 {
        return false;
    }
    let bold = |l: &Line| l.mostly(|s| s.look.bold) && !habits.bold;
    if bold(last) != bold(first) {
        return false;
    }
    let (before, after) = (last.text(), first.text());
    let before = before.trim_end();
    if before.ends_with(['-', '\u{AD}']) && after.starts_with(char::is_lowercase) {
        return true;
    }
    if marker(&after).is_some() {
        return false;
    }
    let closed = is_closed(before);
    let lower = after.trim_start_matches(['"', '“', '«', '(', '‘']).starts_with(char::is_lowercase);
    if lower && !closed {
        return true;
    }
    if habits.verse {
        return false;
    }
    let full = a.room < first_word(first) + 0.8 * last.size;
    if b.indented || (!full && closed) {
        return false;
    }
    // With indents, no indent means no new paragraph. Without them, a full line
    // that ends a sentence is most likely the end of one.
    (full && habits.indents) || (!closed && last.letters() > 20 && after.chars().count() > 20)
}

/// Titles that announce a chapter by themselves.
fn announces(text: &str) -> bool {
    const WORDS: [&str; 39] = [
        "chapter",
        "part",
        "book",
        "prologue",
        "epilogue",
        "preface",
        "introduction",
        "foreword",
        "afterword",
        "appendix",
        "acknowledgments",
        "acknowledgements",
        "contents",
        "capítulo",
        "parte",
        "livro",
        "prólogo",
        "epílogo",
        "prefácio",
        "introdução",
        "apêndice",
        "agradecimentos",
        "sumário",
        "chapitre",
        "partie",
        "avant-propos",
        "kapitel",
        "teil",
        "capitulo",
        "índice",
        "abstract",
        "references",
        "bibliography",
        "conclusion",
        "conclusions",
        "resumo",
        "referências",
        "conclusão",
        "résumé",
    ];
    let lower = text.to_lowercase();
    let first = lower.split_whitespace().next().unwrap_or("").trim_end_matches([':', '.', '—']);
    WORDS.contains(&first) && text.split_whitespace().count() <= 12 && !text.trim_end().ends_with([',', ';'])
}

/// `2`, `2.1`, `A.3`: how deep the number of a title says it is.
fn numbered(text: &str) -> Option<usize> {
    let mut words = text.split_whitespace();
    let first = words.next()?.trim_end_matches('.');
    words.next()?.chars().next().filter(|c| c.is_uppercase() || c.is_ascii_digit())?;
    let parts: Vec<&str> = first.split('.').collect();
    let good = parts.iter().enumerate().all(|(i, p)| {
        !p.is_empty()
            && p.len() <= 3
            && (p.bytes().all(|b| b.is_ascii_digit())
                || (i == 0 && p.len() == 1 && p.bytes().all(|b| b.is_ascii_uppercase())))
    });
    (good && parts.len() <= 4).then_some(parts.len())
}

/// How much a block looks like a title, from its type alone.
fn looks_like_title(block: &Block, habits: &Habits) -> Option<i32> {
    let lines = block.lines();
    let text = block.text();
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    if lines.is_empty()
        || lines.len() > 4
        || letters == 0
        || text.chars().count() > 160
        || block.note
        || block.item
    {
        return None;
    }
    let ratio = block.size / habits.size.max(1.0);
    let bold = !habits.bold && lines.iter().all(|l| l.mostly(|s| s.look.bold));
    let capitals = letters >= 4 && !text.chars().any(char::is_lowercase);
    // Among few lines the edge of the text is not known, but a size this large is enough.
    let short = block.align != Align::Start
        || lines.len() > 1
        || block.room > 2.0 * block.size
        || ratio >= 1.3 && text.chars().count() < 80;
    let spaced = block.spaced;
    let sentence =
        text.trim_end().ends_with(['.', ',', ';']) && numbered(&text).is_none() && !announces(&text);
    let number = numbered(&text).is_some();
    if ratio >= 1.14 && short && (!sentence || ratio > 1.4) {
        return Some((ratio * 10.0).round() as i32 * 10 + bold as i32 * 4 + capitals as i32 * 2);
    }
    if ratio < 0.92 || !short || !spaced || sentence {
        return None;
    }
    let alone = announces(&text) && text.chars().count() < 60;
    ((bold && (number || alone || !block.indented || block.align == Align::Center))
        || (capitals
            && letters >= 5
            && (number || alone || block.align == Align::Center || !habits.indents && !block.indented))
        || (alone && block.align == Align::Center))
        .then_some(100 + bold as i32 * 4 + capitals as i32 * 2)
}

/// Marks the titles and gives the contents of the book, by the ids of the blocks.
pub fn titles(blocks: &mut Vec<Block>, outline: &[OutlineItem], habits: &Habits, pages: usize) -> Vec<Entry> {
    let mut entries = find_titles(blocks, outline, habits, pages);
    entries.iter_mut().for_each(|e| e.block = blocks.get(e.block).map_or(0, |b| b.id));
    entries
}

fn find_titles(
    blocks: &mut Vec<Block>,
    outline: &[OutlineItem],
    habits: &Habits,
    pages: usize,
) -> Vec<Entry> {
    let outline = trusted(outline, pages);
    let mut entries = Vec::new();
    let mut matched_levels: FxHashMap<i32, Vec<usize>> = FxHashMap::default();
    if !outline.is_empty() {
        let mut lead = 0;
        for item in outline {
            let found = find_title(blocks, item, lead);
            // "Chapter 3" above the name the contents give it is part of the title.
            let found = found.map(|(from, to)| {
                let above = from
                    .checked_sub(1)
                    .map(|i| &blocks[i])
                    .filter(|b| b.page == blocks[from].page && b.heading.is_none());
                let part =
                    above.is_some_and(|b| announces(&b.text()) && looks_like_title(b, habits).is_some());
                (from - part as usize, to)
            });
            let Some((from, to)) = found else {
                let at = first_at(blocks, item.place);
                entries.push(Entry { title: item.title.clone(), level: item.level, block: at });
                continue;
            };
            merge(blocks, from, to);
            shift(&mut entries, from, to);
            lead = from;
            if let Some(look) = looks_like_title(&blocks[from], habits) {
                matched_levels.entry(look).or_default().push(item.level);
            }
            blocks[from].heading = Some(item.level.min(6));
            entries.push(Entry { title: item.title.clone(), level: item.level, block: from });
        }
        entries.sort_by_key(|e| e.block);
        fix_levels(&mut entries);
    }
    let looks: Vec<Option<i32>> =
        blocks.iter().map(|b| if b.heading.is_some() { None } else { looks_like_title(b, habits) }).collect();
    let count = looks.iter().flatten().count();
    // When everything looks like a title, nothing is one.
    if count > 6 * pages.max(4) {
        return entries;
    }
    if entries.is_empty() {
        return titles_by_type(blocks, looks, habits);
    }
    // Titles the outline does not list go below those it does.
    let mut level = 1;
    for (i, look) in looks.iter().enumerate() {
        if let Some(h) = blocks[i].heading {
            level = h;
        } else if let Some(look) = look {
            let same = matched_levels.get(look).and_then(|l| l.iter().min());
            blocks[i].heading = Some(same.copied().unwrap_or(level + 1).clamp(2, 6));
        }
    }
    entries
}

/// Some programs list every page, or only the name of the file.
fn trusted(outline: &[OutlineItem], pages: usize) -> &[OutlineItem] {
    let page_names = outline
        .iter()
        .filter(|o| {
            let t = o.title.to_lowercase();
            let t = t.trim_start_matches(
                ["page", "página", "pagina"].iter().find(|p| t.starts_with(**p)).copied().unwrap_or(""),
            );
            t.trim().chars().all(|c| c.is_ascii_digit())
        })
        .count();
    if outline.len() < 2 && pages > 12 || page_names * 2 > outline.len() && outline.len() > pages / 2 {
        return &[];
    }
    outline
}

fn first_at(blocks: &[Block], place: Place) -> usize {
    let here = |b: &&(usize, &Block)| b.1.page == place.page;
    let on_page: Vec<(usize, &Block)> = blocks.iter().enumerate().filter(|b| here(&b)).collect();
    let below = on_page.iter().find(|(_, b)| b.y + 1.5 * b.size.max(8.0) >= place.y);
    let found = below.or(on_page.last()).map(|b| b.0);
    found.unwrap_or_else(|| {
        blocks.iter().position(|b| b.page >= place.page).unwrap_or(blocks.len().saturating_sub(1))
    })
}

/// The blocks, one to three in a row, that say what an outline entry says.
fn find_title(blocks: &[Block], item: &OutlineItem, lead: usize) -> Option<(usize, usize)> {
    let wanted = normal(&item.title);
    if wanted.is_empty() {
        return None;
    }
    let page = item.place.page;
    let start = blocks.partition_point(|b| b.page + 1 < page.max(1)).max(lead.min(blocks.len()));
    let mut best: Option<(i32, usize, usize)> = None;
    for from in start..blocks.len() {
        if blocks[from].page > page + 1 {
            break;
        }
        if blocks[from].lines().is_empty() || blocks[from].heading.is_some() {
            continue;
        }
        let mut text = String::new();
        for to in from..(from + 4).min(blocks.len()) {
            let part = normal(&blocks[to].text());
            if blocks[to].lines().is_empty()
                || part.len() > 2 * wanted.len() + 60
                || blocks[to].page != blocks[from].page
            {
                break;
            }
            text.push_str(&part);
            if text.is_empty() {
                continue;
            }
            let near = (blocks[from].y - item.place.y).abs() as i32 / 40;
            let away = (blocks[from].page as i32 - page as i32).abs() * 30;
            let score = if text == wanted {
                200
            } else if text.len() < 2 * wanted.len() + 20 && text.contains(&wanted) && wanted.len() >= 4 {
                150 - (text.len() - wanted.len()) as i32
            } else if wanted.contains(&text) && text.len() * 2 >= wanted.len() {
                140 - (wanted.len() - text.len()) as i32
            } else {
                continue;
            };
            let score = score - near - away - (to - from) as i32;
            if score > 60 && best.is_none_or(|b| score > b.0) {
                best = Some((score, from, to));
            }
        }
    }
    best.map(|b| (b.1, b.2))
}

/// Turns a run of blocks into one.
fn merge(blocks: &mut Vec<Block>, from: usize, to: usize) {
    for next in blocks.drain(from + 1..=to).collect::<Vec<_>>() {
        if let (Content::Text(lines), Content::Text(more)) = (&mut blocks[from].content, next.content) {
            lines.extend(more);
        }
        blocks[from].broken_lines = true;
    }
}

/// Entries after a merge lead some blocks back.
fn shift(entries: &mut [Entry], from: usize, to: usize) {
    for entry in entries.iter_mut().filter(|e| e.block > from) {
        entry.block = if entry.block <= to { from } else { entry.block - (to - from) };
    }
}

/// Levels that start at 1 and go down one at a time.
fn fix_levels(entries: &mut [Entry]) {
    let mut path: Vec<usize> = Vec::new();
    for entry in entries {
        while path.last().is_some_and(|l| *l >= entry.level) {
            path.pop();
        }
        path.push(entry.level);
        entry.level = path.len();
    }
}

/// Contents from the look of the titles, larger ones above smaller ones.
fn titles_by_type(blocks: &mut Vec<Block>, looks: Vec<Option<i32>>, habits: &Habits) -> Vec<Entry> {
    // "Chapter 1" and its name below are one title.
    let mut at = 0;
    let mut found: Vec<(usize, i32)> = Vec::new();
    let mut gone = 0;
    while at < looks.len() {
        let Some(look) = looks[at] else {
            at += 1;
            continue;
        };
        let from = at - gone;
        let mut to = from;
        let mut best = look;
        while to - from < 2 && looks.get(to + gone + 1).copied().flatten().is_some() {
            let (a, b) = (&blocks[to], &blocks[to + 1]);
            let near = b.page == a.page && b.y - a.y < 7.0 * a.size.max(b.size);
            let pair = announces(&a.text())
                || normal(&a.text()).chars().all(char::is_numeric)
                || looks[to + gone + 1] == looks[to + gone];
            if !near || !pair || numbered(&b.text()).is_some() && numbered(&a.text()).is_some() {
                break;
            }
            to += 1;
            best = best.max(looks[to + gone].unwrap_or(0));
        }
        merge(blocks, from, to);
        found.push((from, best));
        at = to + gone + 1;
        gone += to - from;
    }
    // In an article, what stands between its name and its first section is the
    // names of the authors.
    let sections = found.iter().filter(|f| numbered(&blocks[f.0].text()).is_some()).count();
    if let (Some(&(first, _)), true) = (found.first(), sections >= 3) {
        let page = blocks[first].page;
        let opens = |b: &Block| numbered(&b.text()).is_some() || announces(&b.text());
        let body = found.iter().position(|f| f.0 != first && opens(&blocks[f.0])).unwrap_or(0);
        let mut at = 0;
        found.retain(|f| {
            at += 1;
            at == 1 || at > body || blocks[f.0].page != page
        });
    }
    // The first large line of the first page is the name of the book.
    let mut ranks: Vec<i32> = found
        .iter()
        .filter(|f| blocks[f.0].page > 0 || blocks.last().is_some_and(|b| b.page < 3))
        .map(|f| f.1)
        .collect();
    ranks.sort_unstable_by(|a, b| b.cmp(a));
    ranks.dedup();
    // Sizes a hair apart are the same title in another mood.
    let mut steps: Vec<i32> = Vec::new();
    for rank in ranks {
        if steps.last().is_none_or(|s| s - rank > 8) {
            steps.push(rank);
        }
    }
    let mut entries = Vec::new();
    for (block, look) in found {
        let text = blocks[block].text();
        let level = match numbered(&text) {
            Some(depth) if blocks[block].size < 1.6 * habits.size => depth,
            _ if announces(&text) => 1,
            _ => steps.iter().position(|s| *s <= look + 8 && *s >= look - 8).unwrap_or(0) + 1,
        };
        let level = level.min(6);
        blocks[block].heading = Some(level);
        if level <= 3 {
            let title = text.split_whitespace().collect::<Vec<_>>().join(" ");
            entries.push(Entry { title, level, block });
        }
    }
    fix_levels(&mut entries);
    entries
}

/// Notes at the foot of a page: small text that starts with a mark found, raised,
/// in the text above. Gives each the mark it answers to.
pub fn mark_notes(blocks: &mut [Block], habits: &Habits, height: f32) {
    // From the bottom up, while it is small text.
    let mut first = blocks.len();
    while first > 0 {
        let block = &blocks[first - 1];
        let small =
            block.size < 0.93 * habits.size && !block.lines().is_empty() && block.align == Align::Start;
        if !small || block.y < 0.3 * height {
            break;
        }
        first -= 1;
    }
    let raised: Vec<String> = blocks[..first]
        .iter()
        .flat_map(Block::lines)
        .flat_map(|l| &l.spans)
        .filter(|s| s.look.rise == 1)
        .map(|s| s.text.trim().to_owned())
        .collect();
    let mut open = false;
    for block in &mut blocks[first..] {
        let mark = note_mark(block);
        if mark.is_some_and(|m| {
            raised.contains(&m) || raised.iter().any(|r| r.split([',', ' ']).any(|p| p == m))
        }) {
            open = true;
        }
        block.note = open;
    }
}

/// The mark a note starts with.
pub fn note_mark(block: &Block) -> Option<String> {
    let first = block.lines().first()?;
    let span = first.spans.first()?;
    let word = span.text.split_whitespace().next()?;
    let mark = word.trim_end_matches(['.', ')']);
    let digits = mark.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits <= 3 && (digits == mark.len() || span.look.rise == 1) {
        return Some(mark[..digits].to_owned());
    }
    let sign = mark.chars().next().filter(|c| matches!(c, '*' | '†' | '‡' | '§' | '¶'))?;
    Some(mark.chars().take_while(|c| *c == sign).collect())
}

/// Splits the book where its chapters start.
pub fn sections(blocks: Vec<Block>, entries: &[Entry], title: &str) -> (Vec<Section>, Vec<(usize, usize)>) {
    const LARGE: usize = 250_000;
    let length = |b: &Block| {
        b.lines().iter().map(|l| l.spans.iter().map(|s| s.text.len() + 8).sum::<usize>()).sum::<usize>() + 200
    };
    let total: usize = blocks.iter().map(length).sum();
    let mut starts: FxHashMap<usize, &str> = FxHashMap::default();
    // The shallowest level that cuts the book into parts of a good size.
    for level in 1..=3 {
        for entry in entries.iter().filter(|e| e.level == level) {
            starts.entry(entry.block).or_insert(&entry.title);
        }
        if starts.len() >= 2 && total / (starts.len() + 1) < LARGE {
            break;
        }
    }
    let mut out: Vec<Section> = Vec::new();
    let mut places = Vec::with_capacity(blocks.len());
    let mut size = 0;
    let mut page = usize::MAX;
    for (i, block) in blocks.into_iter().enumerate() {
        let start = starts.get(&i);
        // A chapter too long for a reading app goes on in another file.
        let long = size > LARGE && block.page != page && !block.note;
        // Several titles close together on one page belong in one file.
        let crowded = block.page == page && size < 2500;
        // Several entries may start on the same block or have nothing in between.
        if out.is_empty() || (start.is_some() && !crowded) || long {
            let name = start.map(|s| s.to_string()).or_else(|| out.last().map(|s| s.title.clone()));
            out.push(Section { title: name.unwrap_or_else(|| title.to_owned()), blocks: Vec::new() });
            size = 0;
        }
        page = block.page;
        size += length(&block);
        let section = out.len() - 1;
        places.push((section, out[section].blocks.len()));
        out[section].blocks.push(block);
    }
    (out, places)
}
