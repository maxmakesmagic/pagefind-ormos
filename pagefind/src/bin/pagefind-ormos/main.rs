//! Command-line interface for Ormos full-text search shards.

mod shards;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context, Result};
use clap::Parser;
use pagefind::ormos::{Index, ParsedPage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Use the same allocator as the upstream static binary.
#[cfg(all(target_env = "musl", target_pointer_width = "64"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// The fork version is independent of the version in Pagefind's browser assets.
const VERSION: &str = concat!("0.3.0 (Pagefind ", env!("CARGO_PKG_VERSION"), ", extended)");

/// Index an ordered JSON array from standard input.
#[derive(Parser)]
#[command(name = "pagefind-ormos", version = VERSION)]
enum Command {
    /// Parse an Ormos manifest into reusable JSON records on stdout.
    Parse {
        /// Site root. Omit it to read [path, HTML] pairs instead.
        site: Option<PathBuf>,
    },
    /// Build a shard from parsed records in the supplied order.
    Write {
        /// New or empty output directory.
        output: PathBuf,
    },
    /// Parse an Ormos manifest and build the shard in memory.
    Build {
        /// Directory containing the rendered HTML.
        site: PathBuf,
        /// New or empty output directory.
        output: PathBuf,
        /// Save individual parsed pages while the caller manages the finished shards.
        #[arg(long)]
        page_cache: Option<PathBuf>,
    },
    /// Build all language shards from one manifest of documents with permanent IDs.
    Shard(shards::Options),
}

/// An HTML record from Ormos's SearchIndex.
#[derive(Deserialize, Serialize)]
struct Source {
    /// HTML file relative to the site root.
    source_path: PathBuf,
    /// Digest of the final HTML before filter insertion, supplied by the renderer.
    /// The cache key includes this separately so callers can omit it.
    #[serde(skip_serializing)]
    html_sha256: Option<String>,
    /// Values for each filter in the order supplied by Ormos.
    filters: BTreeMap<String, Vec<String>>,
}

/// Accept paths within the site for both disk and inline input.
fn relative_path(path: &Path) -> Result<()> {
    ensure!(
        !path.as_os_str().is_empty()
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "expected a site-relative path: {}",
        path.display()
    );
    Ok(())
}

impl Source {
    /// Match the metadata insertion and escaping in Ormos's pagefind.mjs.
    fn read(&self, site: &Path) -> Result<(PathBuf, String)> {
        let path = &self.source_path;
        relative_path(path)?;
        let mut html = fs::read_to_string(site.join(path))
            .with_context(|| format!("reading {}", path.display()))?;
        if let Some(expected) = &self.html_sha256 {
            ensure!(
                *expected == hex::encode(Sha256::digest(html.as_bytes())),
                "HTML digest mismatch for {}",
                path.display()
            );
        }
        if let Some(pos) = html.find("</head>") {
            let mut meta = String::new();
            for (name, values) in &self.filters {
                ensure!(
                    !name.is_empty()
                        && name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')),
                    "invalid filter name: {name}"
                );
                for value in values {
                    let escaped = value
                        .replace('&', "&amp;")
                        .replace('"', "&quot;")
                        .replace('<', "&lt;");
                    meta.push_str(&format!(
                        r#"<meta data-pagefind-filter="{name}[content]" content="{escaped}">"#
                    ));
                }
            }
            html.insert_str(pos, &meta);
        }
        Ok((path.clone(), html))
    }
}

/// Rayon collects the results in input order, regardless of which page finishes first.
fn parse(index: &Index, site: Option<&Path>) -> Result<Vec<ParsedPage>> {
    let input = io::stdin().lock();
    if let Some(site) = site {
        let sources: Vec<Source> = serde_json::from_reader(input)?;
        sources
            .into_par_iter()
            .map(|source| {
                let (path, html) = source.read(site)?;
                index.parse(path, html)
            })
            .collect()
    } else {
        let sources: Vec<(PathBuf, String)> = serde_json::from_reader(input)?;
        sources
            .into_par_iter()
            .map(|(path, html)| {
                relative_path(&path)?;
                index.parse(path, html)
            })
            .collect()
    }
}

/// Keep the full build in one process so it can skip the JSON round trip.
#[tokio::main]
async fn main() -> Result<()> {
    let command = Command::parse();
    match command {
        Command::Parse { site } => {
            let pages = parse(&Index::new()?, site.as_deref())?;
            let mut out = BufWriter::new(io::stdout().lock());
            serde_json::to_writer(&mut out, &pages)?;
            out.flush()?;
        }
        Command::Write { output } => {
            let pages = serde_json::from_reader(io::stdin().lock())?;
            Index::new()?.write(pages, output).await?;
        }
        Command::Build {
            site,
            output,
            page_cache,
        } => {
            if let Some(directory) = page_cache {
                shards::build_planned(site, output, directory).await?;
            } else {
                let index = Index::new()?;
                let pages = parse(&index, Some(&site))?;
                index.write(pages, output).await?;
            }
        }
        Command::Shard(options) => options.run().await?,
    }
    Ok(())
}
