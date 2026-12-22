//! Jupyter notebooks: text in Markdown, code, and what the code gave.
use crate::book::build::escape;
use crate::util::json::Json;

/// A field that is a string, or a list of lines.
fn joined(value: &Json) -> String {
    match value.text() {
        Some(text) => text.to_owned(),
        None => value.list().iter().filter_map(Json::text).collect(),
    }
}

/// Colours for a terminal, taken out.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut parts = text.split("\u{1b}[");
    out.push_str(parts.next().unwrap_or(""));
    for part in parts {
        out.push_str(part.find(|c: char| c.is_ascii_alphabetic()).map_or("", |end| &part[end + 1..]));
    }
    out
}

pub(super) fn to_html(text: &str) -> Option<(String, Vec<(&'static str, String)>)> {
    let notebook = Json::parse(text)?;
    let mut cells = notebook.get("cells").list();
    if cells.is_empty() {
        // The older layout, with worksheets.
        cells = notebook.get("worksheets").list().first()?.get("cells").list();
    }
    let mut facts = Vec::new();
    let about = notebook.get("metadata");
    if let Some(title) = about.get("title").text().or(about.get("name").text()).filter(|t| !t.is_empty()) {
        facts.push(("title", title.to_owned()));
    }
    let names: Vec<&str> = about.get("authors").list().iter().filter_map(|a| a.get("name").text()).collect();
    if !names.is_empty() {
        facts.push(("author", names.join(" & ")));
    }
    let mut out = String::new();
    for cell in cells {
        let mut source = joined(cell.get("source"));
        match cell.get("cell_type").text().unwrap_or("") {
            "markdown" => {
                if let Json::Map(files) = cell.get("attachments") {
                    for (name, kinds) in files {
                        let Json::Map(kinds) = kinds else { continue };
                        if let Some((kind, data)) = kinds.first() {
                            let url = format!("data:{kind};base64,{}", joined(data).replace('\n', ""));
                            source = source.replace(&format!("attachment:{name}"), &url);
                        }
                    }
                }
                out.push_str(&super::markdown::to_html(&source));
            }
            "heading" => {
                let level = if let Json::Number(n) = cell.get("level") { n.clamp(1.0, 6.0) as u8 } else { 1 };
                out.push_str(&format!("<h{level}>{}</h{level}>\n", escape(&source)));
            }
            "code" => {
                if source.is_empty() {
                    source = joined(cell.get("input"));
                }
                if !source.trim().is_empty() {
                    out.push_str(&format!("<pre class=\"box\"><code>{}</code></pre>\n", escape(&source)));
                }
                cell.get("outputs").list().iter().for_each(|o| output(o, &mut out));
            }
            _ => out.push_str(&format!("<pre>{}</pre>\n", escape(&source))),
        }
    }
    Some((out, facts))
}

fn output(value: &Json, out: &mut String) {
    let pre = |text: &str, out: &mut String| {
        if !text.trim().is_empty() {
            out.push_str(&format!("<pre>{}</pre>\n", escape(text.trim_end())));
        }
    };
    match value.get("output_type").text().unwrap_or("") {
        "stream" => return pre(&plain(&joined(value.get("text"))), out),
        "error" | "pyerr" => {
            let trace: Vec<&str> = value.get("traceback").list().iter().filter_map(Json::text).collect();
            return pre(&plain(&trace.join("\n")), out);
        }
        _ => {}
    }
    let data = match value.get("data") {
        Json::Null => value,
        data => data,
    };
    for (kind, old) in [("image/png", "png"), ("image/jpeg", "jpeg")] {
        let picture = joined(data.get(kind)) + &joined(data.get(old));
        if !picture.is_empty() {
            let picture: String = picture.split_whitespace().collect();
            return out.push_str(&format!("<p><img src=\"data:{kind};base64,{picture}\" alt=\"\"/></p>\n"));
        }
    }
    let svg = joined(data.get("image/svg+xml"));
    if let Some(at) = svg.find("<svg") {
        return out.push_str(&format!("<p>{}</p>\n", &svg[at..]));
    }
    // Pages with programs in them show nothing in a book; their plain form does.
    let html = joined(data.get("text/html"));
    if !html.is_empty() && !html.contains("<script") {
        return out.push_str(&format!("<div>{html}</div>\n"));
    }
    let markdown = joined(data.get("text/markdown"));
    if !markdown.is_empty() {
        return out.push_str(&super::markdown::to_html(&markdown));
    }
    pre(&(joined(data.get("text/plain")) + &joined(data.get("text"))), out);
}

#[cfg(test)]
mod tests {
    #[test]
    fn shows_text_code_and_results() {
        let (html, facts) = super::to_html(
            r##"{"metadata":{"title":"N"},"cells":[{"cell_type":"markdown","source":["# One\n","*x*"]},
            {"cell_type":"code","source":"a < 1","outputs":[{"output_type":"stream","text":["\u001b[31mred\u001b[0m"]},
            {"output_type":"display_data","data":{"image/png":"aGk=\n","text/plain":"<Figure>"}}]}]}"##,
        )
        .unwrap();
        for piece in ["<h1>One</h1>", "<code>a &lt; 1</code>", "<pre>red</pre>", "data:image/png;base64,aGk="]
        {
            assert!(html.contains(piece), "{piece}\n{html}");
        }
        assert!(!html.contains("Figure"));
        assert_eq!(facts[0].1, "N");
    }
}
