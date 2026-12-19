//! XML and XHTML in and out.
mod parse;
mod repair;
mod sanitize;
mod write;

pub(crate) use parse::{parse_content, parse_xml, Content, RawStyle};
pub(crate) use sanitize::{clean_id, is_void};
#[cfg(test)]
pub(crate) use write::Plain;
pub(crate) use write::{write_nodes, Output, Rewrite, Step};
