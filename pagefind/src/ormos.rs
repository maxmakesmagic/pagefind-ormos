//! Parse a batch of pages independently, then build one index in the caller's order.
//!
//! Records contain the full parser output, including word weights that Pagefind
//! omits from the browser fragments. Reuse them only with the same parser.

use std::collections::HashSet;
use std::path::PathBuf;

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::{FossickedData, Fossicker, PagefindInboundConfig, SearchOptions, SearchState};

/// Change this when the parser, its configuration or the record format changes.
const SCHEMA: &str = concat!("pagefind-ormos/1/extended/", env!("CARGO_PKG_VERSION"));

/// One independently reusable page, before Pagefind assigns page numbers.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParsedPage {
    /// Identifies the record format and the Pagefind version.
    schema: String,
    /// Everything needed to index this page without its HTML.
    data: FossickedData,
}

impl ParsedPage {
    /// Language from the rendered HTML, in the form used by the browser index.
    pub fn language(&self) -> &str {
        &self.data.language
    }
}

/// The default Pagefind service configuration shared by all parser threads.
pub struct Index {
    /// Pagefind settings shared by every page in this index.
    options: SearchOptions,
}

impl Index {
    /// Use the same defaults as the Node service, with no terminal output.
    ///
    /// # Errors
    /// Returns an error if Pagefind cannot load its configuration.
    pub fn new() -> Result<Self> {
        let mut config: PagefindInboundConfig = serde_json::from_str("{}")?;
        config.service = true;
        Ok(Self {
            options: SearchOptions::load(config)?,
        })
    }

    /// Parse HTML with a path relative to the site root.
    ///
    /// # Errors
    /// Returns an error if Pagefind cannot parse the page.
    pub fn parse(&self, path: PathBuf, html: String) -> Result<ParsedPage> {
        let file = Fossicker::new_synthetic(Some(path), None, html);
        Ok(ParsedPage {
            schema: SCHEMA.into(),
            data: file.fossick_sync(&self.options)?,
        })
    }

    /// Build a complete Ormos shard in a new or empty directory.
    ///
    /// # Errors
    /// Rejects incompatible records, duplicate URLs, incomplete indexes and
    /// nonempty output directories.
    pub async fn write(self, pages: Vec<ParsedPage>, output: PathBuf) -> Result<()> {
        ensure!(!pages.is_empty(), "empty shard");
        ensure!(
            !output.try_exists()? || output.read_dir()?.next().is_none(),
            "output directory must be empty: {}",
            output.display()
        );

        let mut urls = HashSet::new();
        for page in &pages {
            ensure!(page.schema == SCHEMA, "incompatible parsed page");
            let data = &page.data;
            let url = &data.url;
            ensure!(urls.insert(url), "duplicate URL: {url}");
            ensure!(
                url == &data.fragment.data.url && data.fragment.page_number == 0,
                "invalid fragment for {url}"
            );
            // Pagefind uses the language in filenames and field IDs as array indexes.
            ensure!(
                !data.language.contains(['/', '\\', '\0']),
                "invalid language for {url}"
            );
            ensure!(
                data.meta_word_data
                    .values()
                    .flatten()
                    .all(|word| { usize::from(word.field_id) < data.fragment.data.meta.len() }),
                "invalid metadata field for {url}"
            );
        }

        let count = pages.len();
        let mut state = SearchState::new(self.options);
        let pages = pages.into_iter().map(|page| page.data).collect();
        state
            .build_indexes_from(pages)
            .await
            .context("building the search index")?;
        let indexed: usize = state
            .built_indexes
            .iter()
            .map(|index| index.page_count)
            .sum();
        ensure!(indexed == count, "indexed {indexed} of {count} pages");
        state.write_files(Some(output)).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_parser_output_before_page_numbers_are_assigned() -> Result<()> {
        let index = Index::new()?;
        let html = r#"<html lang="en"><head>
            <meta data-pagefind-filter="year[content]" content="2003">
            <meta data-pagefind-sort="part[content]" content="5">
            </head><body><article data-pagefind-body>
            <h1 data-pagefind-meta="title">Café</h1>
            <h2 id="intro">Story</h2>
            <h2 id="end" data-pagefind-title="The end">Ending</h2>
            <p data-pagefind-weight="4">Café café</p>
            </article></body></html>"#;
        let parsed = index.parse("story/index.html".into(), html.into())?;
        let encoded = serde_json::to_vec(&parsed)?;
        let restored: ParsedPage = serde_json::from_slice(&encoded)?;
        assert_eq!(restored, parsed);
        assert_eq!(serde_json::to_vec(&restored)?, encoded);

        let data = restored.data;
        assert_eq!(data.url, "/story/");
        assert_eq!(data.language, "en");
        assert!(data.has_custom_body);
        assert_eq!(data.sort["part"], "5");
        assert_eq!(data.fragment.data.filters["year"], ["2003"]);
        assert_eq!(data.fragment.data.anchors[0].title, None);
        assert_eq!(
            data.fragment.data.anchors[1].title.as_deref(),
            Some("The end")
        );
        assert_eq!(
            data.meta_word_data["cafe"][0].original_word.as_deref(),
            Some("café")
        );
        let hits = &data.word_data["cafe"];
        assert_eq!(hits.len(), 3);
        assert_ne!(hits[0].weight, hits[1].weight);
        assert_eq!(hits[1].position + 1, hits[2].position);
        Ok(())
    }
}
