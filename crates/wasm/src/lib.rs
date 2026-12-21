//! `lyceum-convert` for JavaScript. It blocks while it works: call it in a worker.
use lyceum_convert::{Format, Paper, CHOICES};
use std::sync::Arc;
use wasm_bindgen::prelude::*;

/// Every field has a default; lengths are in points.
#[wasm_bindgen]
#[derive(Default)]
pub struct Options {
    inner: lyceum_convert::Options,
}

#[wasm_bindgen]
impl Options {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Options {
        Options::default()
    }

    /// Seconds since 1970, the date written in the file.
    #[wasm_bindgen(js_name = setTimestamp)]
    pub fn set_timestamp(&mut self, seconds: f64) {
        self.inner.timestamp = seconds as u64;
    }

    /// For a book that states no title.
    #[wasm_bindgen(js_name = setTitle)]
    pub fn set_title(&mut self, title: String) {
        self.inner.title = Some(title);
    }

    /// Replaces a fact of the book: `title`, `title-sort`, `author`, `author-sort`,
    /// `language`, `publisher`, `description`, `published`, `subjects`, `series`,
    /// `series-position`, `isbn`, `asin` or `identifier`.
    #[wasm_bindgen(js_name = setMetadata)]
    pub fn set_metadata(&mut self, field: String, value: String) {
        self.inner.metadata.push((field, value));
    }

    #[wasm_bindgen(js_name = setPage)]
    pub fn set_page(&mut self, width: f32, height: f32) {
        self.inner.paper = Paper { width, height, ..self.inner.paper };
    }

    #[wasm_bindgen(js_name = setMargins)]
    pub fn set_margins(&mut self, top: f32, right: f32, bottom: f32, left: f32) {
        self.inner.paper.margins = [top, right, bottom, left];
    }

    #[wasm_bindgen(js_name = setFontSize)]
    pub fn set_font_size(&mut self, size: f32) {
        self.inner.paper.font_size = size;
    }

    /// Pages of the printed edition, for a Kindle. Used when the book does not
    /// mark its pages; without it they are estimated.
    #[wasm_bindgen(js_name = setPageCount)]
    pub fn set_page_count(&mut self, pages: u32) {
        self.inner.page_count = Some(pages).filter(|n| *n > 0);
    }

    /// Sets any choice of `choices()` from its text, as a person writes it.
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), JsError> {
        self.inner.set(name, value).map_err(|e| JsError::new(&e.to_string()))
    }

    /// A picture to use as the cover.
    #[wasm_bindgen(js_name = setCover)]
    pub fn set_cover(&mut self, data: Vec<u8>) {
        self.inner.cover = Some(Arc::new(data));
    }

    /// A font for scripts that the built-in ones do not cover. There are no
    /// system fonts here.
    #[wasm_bindgen(js_name = addFont)]
    pub fn add_font(&mut self, data: Vec<u8>) {
        self.inner.fonts.push(Arc::new(data));
    }
}

#[wasm_bindgen]
pub struct Conversion {
    inner: lyceum_convert::Conversion,
}

#[wasm_bindgen]
impl Conversion {
    /// The file. It is handed over: a second call gives an empty array.
    #[wasm_bindgen(js_name = takeData)]
    pub fn take_data(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.inner.data)
    }

    /// The page numbers that go next to an AZW3 (`.apnx`).
    #[wasm_bindgen(js_name = takePages)]
    pub fn take_pages(&mut self) -> Option<Vec<u8>> {
        let at = self.inner.sidecars.iter().position(|s| s.0 == "apnx")?;
        Some(self.inner.sidecars.swap_remove(at).1)
    }

    pub fn warnings(&self) -> Vec<String> {
        self.inner.warnings.iter().map(ToString::to_string).collect()
    }
}

/// Converts to `"epub"`, `"pdf"` or `"azw3"`. The input is recognised by its content.
#[wasm_bindgen]
pub fn convert(data: &[u8], to: &str, options: &Options) -> Result<Conversion, JsError> {
    let format = Format::from_extension(to).filter(|f| f.can_write());
    let format = format.ok_or_else(|| JsError::new(&format!("cannot write {to:?}")))?;
    let inner = lyceum_convert::convert(data, format, &options.inner)?;
    Ok(Conversion { inner })
}

/// The formats read and written, by every extension they have, as JSON:
/// `{"read": ["epub", ...], "write": [...]}`.
#[wasm_bindgen]
pub fn formats() -> String {
    let list = |test: fn(Format) -> bool| {
        let names: Vec<String> = Format::ALL
            .into_iter()
            .filter(|f| test(*f))
            .flat_map(|f| f.extensions())
            .map(|e| format!("\"{e}\""))
            .collect();
        names.join(",")
    };
    format!("{{\"read\":[{}],\"write\":[{}]}}", list(Format::can_read), list(Format::can_write))
}

/// Every choice `Options.set` takes, as JSON: name, value, help and the
/// formats written that heed it (none for all).
#[wasm_bindgen]
pub fn choices() -> String {
    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let items: Vec<String> = CHOICES
        .iter()
        .map(|c| {
            let formats: Vec<String> = c.formats.iter().map(|f| quote(f.extension())).collect();
            format!(
                "{{\"name\":{},\"value\":{},\"help\":{},\"formats\":[{}]}}",
                quote(c.name),
                quote(c.value),
                quote(c.help),
                formats.join(",")
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// Like `convert`, for a book whose name says its format (`"txt"`, `"md"`,
/// `"html"`…): the name settles what the bytes cannot tell.
#[wasm_bindgen(js_name = convertFrom)]
pub fn convert_from(data: &[u8], from: &str, to: &str, options: &Options) -> Result<Conversion, JsError> {
    let format = Format::from_extension(to).filter(|f| f.can_write());
    let format = format.ok_or_else(|| JsError::new(&format!("cannot write {to:?}")))?;
    let inner = lyceum_convert::convert_from(data, Format::from_extension(from), format, &options.inner)?;
    Ok(Conversion { inner })
}
