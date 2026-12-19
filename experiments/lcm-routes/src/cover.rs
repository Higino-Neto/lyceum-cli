//! The typographic cover of books that have none.
use sha1::{Digest, Sha1};

const PALETTES: [(&str, &str, &str); 8] = [
    ("#1f2a44", "#f4efe6", "#c9a96e"),
    ("#2e4a3f", "#f2efe4", "#d8b26e"),
    ("#5b2333", "#f7efe9", "#e0b98a"),
    ("#f1ebdd", "#24292e", "#9c3d2e"),
    ("#e8e4d8", "#1d3557", "#b5838d"),
    ("#2b2d42", "#edf2f4", "#ef8354"),
    ("#3d405b", "#f4f1de", "#e07a5f"),
    ("#f6f1e7", "#3a2e39", "#4f6d7a"),
];

fn wrap(text: &str, max: usize, lines: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match out.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= max => {
                line.push(' ');
                line.push_str(word);
            }
            _ => out.push(word.into()),
        }
    }
    if out.len() > lines {
        out.truncate(lines);
        let last = out.last_mut().unwrap();
        *last = format!("{}…", last.trim_end_matches([' ', ',', ';', ':', '.', '-']));
    }
    out
}

fn escape(s: &str) -> String {
    let mut out = Vec::new();
    crate::text::push_text(&mut out, s);
    String::from_utf8(out).unwrap()
}

pub fn draw(title: &str, author: &str) -> Result<String, String> {
    let digest = Sha1::digest(format!("{title}\0{author}").as_bytes());
    let (background, ink, accent) = PALETTES[digest[0] as usize % 8];
    let fits = |size: usize| {
        let max = (1240.0 / (size as f64 * 0.6)) as usize;
        let lines = wrap(title, max, 6);
        (lines.len() as f64 * size as f64 * 1.18 <= 1150.0 && lines.iter().all(|l| l.chars().count() <= max + 2)).then_some((size, lines))
    };
    let (size, lines) = [190, 170, 150, 132, 116, 100, 88, 76].into_iter().find_map(fits).unwrap_or_else(|| (76, wrap(title, 27, 8)));
    let step = size as f64 * 1.18;
    let top = 900.0 - lines.len() as f64 * step / 2.0 + size as f64;
    let text: String = lines.iter().enumerate().map(|(i, l)| format!("<text x=\"800\" y=\"{}\" font-size=\"{size}\">{}</text>", (top + i as f64 * step).round(), escape(l))).collect();
    let rule = (top + (lines.len() as f64 - 1.0) * step + size as f64 * 0.75).round();
    let by: String = wrap(author, 30, 2).iter().enumerate().map(|(i, l)| format!("<text x=\"800\" y=\"{}\" font-size=\"80\" letter-spacing=\"6\">{}</text>", 2050 + i * 100, escape(&l.to_uppercase()))).collect();
    Ok(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="2560" viewBox="0 0 1600 2560">
<rect width="1600" height="2560" fill="{background}"/>
<rect x="90" y="90" width="1420" height="2380" fill="none" stroke="{accent}" stroke-width="6"/>
<rect x="120" y="120" width="1360" height="2320" fill="none" stroke="{accent}" stroke-width="2"/>
<g fill="{ink}" font-family="Noto Serif, DejaVu Serif, Liberation Serif, Georgia, serif" text-anchor="middle" font-weight="600">{text}</g>
<line x1="620" y1="{rule}" x2="980" y2="{rule}" stroke="{accent}" stroke-width="6"/>
<circle cx="800" cy="{rule}" r="14" fill="{accent}"/>
<g fill="{ink}" font-family="Noto Sans, DejaVu Sans, Liberation Sans, Helvetica, Arial, sans-serif" text-anchor="middle">{by}</g>
</svg>"##
    ))
}
