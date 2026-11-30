//! Path exporters. Each format turns the document into a text file; add new
//! formats by implementing [`Exporter`] and listing it in [`EXPORTERS`].

mod capek;
mod json;

use anyhow::Result;

use crate::model::Doc;

/// Every export format, in the order the UI offers them.
pub const EXPORTERS: &[&dyn Exporter] = &[&json::JsonExporter, &capek::CapekExporter];

pub trait Exporter {
    /// Shown in the UI.
    fn name(&self) -> &'static str;
    /// File extension without the dot.
    fn extension(&self) -> &'static str;
    /// One sentence shown under the format choice.
    fn description(&self) -> &'static str;
    /// Code to paste rather than a file: Export shows it with a copy button.
    fn shows_code(&self) -> bool {
        false
    }
    fn export(&self, doc: &Doc) -> Result<String>;
}
