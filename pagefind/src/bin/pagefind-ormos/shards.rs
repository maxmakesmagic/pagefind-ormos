//! Assign documents to independent indexes without a persistent shard plan.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{ensure, Context, Result};
use clap::Args;
use pagefind::ormos::Index;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod cache;

use self::cache::Cache;
use super::{relative_path, Source};

/// Inputs to a complete full-text build.
#[derive(Args)]
pub(super) struct Options {
    /// Directory containing rendered HTML.
    site: PathBuf,
    /// New or empty directory served at /pagefind/.
    output: PathBuf,
    /// Restore and save finished shards in this directory outside the output.
    #[arg(long)]
    cache: Option<PathBuf>,
    /// Also save parsed pages to reuse when a shard changes.
    #[arg(long, requires = "cache")]
    cache_pages: bool,
    /// Split a shard when it contains more than this many pages.
    #[arg(long, default_value = "5000")]
    max_pages: NonZeroUsize,
}

/// An Ormos document after the caller applies its search exclusions.
#[derive(Deserialize)]
struct Document {
    /// Permanent document ID, independent of the current path.
    id: String,
    /// HTML language code used to select the search index.
    lang: String,
    /// Path and filters accepted by the single-shard command.
    #[serde(flatten)]
    source: Source,
}

/// The ID determines the shard and position even when the URL changes.
struct Member {
    /// SHA-256 of the permanent ID.
    position: [u8; 32],
    /// Current rendered page and its filters.
    source: Source,
}

/// Validate the whole manifest before writing any indexes.
fn group(documents: Vec<Document>) -> Result<BTreeMap<String, Vec<Member>>> {
    ensure!(!documents.is_empty(), "empty manifest");
    let mut languages = BTreeMap::new();
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    for Document { id, lang, source } in documents {
        relative_path(&source.source_path)?;
        ensure!(!id.trim().is_empty(), "empty document ID");
        ensure!(
            !lang.is_empty()
                && lang
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
            "invalid language for {id}: {lang}"
        );
        ensure!(
            paths.insert(source.source_path.clone()),
            "duplicate source path: {}",
            source.source_path.display()
        );
        let position = Sha256::digest(id.as_bytes()).into();
        ensure!(ids.insert(position), "duplicate document ID: {id}");
        languages
            .entry(lang.to_ascii_lowercase())
            .or_insert_with(Vec::new)
            .push(Member { position, source });
    }
    for members in languages.values_mut() {
        members.sort_unstable_by_key(|m| m.position);
    }
    Ok(languages)
}

/// Split only the overloaded prefix. The same inputs give the same leaves
/// after a cold start, regardless of manifest order or previous builds.
fn partition<'a>(
    members: &'a [Member],
    limit: usize,
    prefix: String,
    leaves: &mut Vec<(String, &'a [Member])>,
) {
    if members.is_empty() {
        return;
    }
    if members.len() <= limit {
        leaves.push((prefix, members));
        return;
    }
    // Positions are unique and limit is positive, so a split always exists.
    let bit = prefix.len();
    let middle = members.partition_point(|m| m.position[bit / 8] & (0x80 >> (bit % 8)) == 0);
    let (left, right) = members.split_at(middle);
    partition(left, limit, format!("{prefix}0"), leaves);
    partition(right, limit, format!("{prefix}1"), leaves);
}

/// Report work on stdout so a CI job can distinguish the two kinds of reuse.
#[derive(Default, Serialize)]
struct Report {
    /// Names of shards that needed indexing.
    built: Vec<String>,
    /// Names of shards copied from the cache.
    restored: Vec<String>,
    /// HTML files parsed in rebuilt shards.
    parsed_pages: usize,
    /// Previously parsed pages in rebuilt shards.
    reused_pages: usize,
}

impl Options {
    /// Build one language and one bounded group of pages at a time.
    pub(super) async fn run(self) -> Result<()> {
        let languages = group(serde_json::from_reader(io::stdin().lock())?)?;
        fs::create_dir_all(&self.output)?;
        ensure!(
            self.output.read_dir()?.next().is_none(),
            "output directory must be empty: {}",
            self.output.display()
        );
        let cache = self
            .cache
            .as_ref()
            .map(|dir| Cache::new(dir, &self.output, self.cache_pages))
            .transpose()?;
        let mut manifest = BTreeMap::new();
        let mut report = Report::default();
        for (lang, members) in languages {
            let mut leaves = Vec::new();
            partition(&members, self.max_pages.get(), String::new(), &mut leaves);
            let mut paths = Vec::new();
            for (prefix, pages) in leaves {
                let suffix = if prefix.is_empty() { "root" } else { &prefix };
                let name = format!("part-{lang}-{suffix}");
                self.index_shard(&name, &lang, pages, cache.as_ref(), &mut report)
                    .await
                    .with_context(|| format!("building {name}"))?;
                if manifest.is_empty() && paths.is_empty() {
                    for file in ["pagefind.js", "pagefind-worker.js"] {
                        fs::copy(self.output.join(&name).join(file), self.output.join(file))?;
                    }
                }
                paths.push(format!("/pagefind/{name}/"));
            }
            manifest.insert(lang, paths);
        }

        fs::write(
            self.output.join("shards.json"),
            serde_json::to_vec(&manifest)?,
        )?;
        println!("{}", serde_json::to_string(&report)?);
        Ok(())
    }

    /// A complete cache hit skips all HTML parsing and indexing for this shard.
    async fn index_shard(
        &self,
        name: &str,
        lang: &str,
        pages: &[Member],
        cache: Option<&Cache>,
        report: &mut Report,
    ) -> Result<()> {
        let output = self.output.join(name);
        let saved = cache
            .map(|c| c.shard(name, lang, &self.site, pages))
            .transpose()?;
        if saved.as_ref().is_some_and(|s| s.restore(&output)) {
            report.restored.push(name.to_owned());
            return Ok(());
        }

        let reused = assemble(
            &self.site,
            output.clone(),
            pages,
            saved.as_ref(),
            Some(lang),
        )
        .await?;
        report.reused_pages += reused;
        report.parsed_pages += pages.len() - reused;
        if let Some(saved) = saved {
            saved.save(&output)?;
        }
        report.built.push(name.to_owned());
        Ok(())
    }
}

/// Parse changed pages, then pass the complete shard to Pagefind in its original order.
async fn assemble(
    site: &Path,
    output: PathBuf,
    pages: &[Member],
    saved: Option<&cache::Shard>,
    lang: Option<&str>,
) -> Result<usize> {
    let index = Index::new()?;
    let reused = AtomicUsize::new(0);
    let records = pages
        .par_iter()
        .enumerate()
        .map(|(i, member)| {
            if let Some(page) = saved.and_then(|s| s.read_page(i)) {
                reused.fetch_add(1, Ordering::Relaxed);
                return Ok(page);
            }
            let (path, html) = member.source.read(site)?;
            let page = index.parse(path, html)?;
            if let Some(lang) = lang {
                ensure!(
                    page.language() == lang,
                    "expected {lang} in {}, found {}",
                    member.source.source_path.display(),
                    page.language()
                );
            }
            if let Some(saved) = saved {
                saved.save_page(i, &page)?;
            }
            Ok(page)
        })
        .collect::<Result<Vec<_>>>()?;
    index.write(records, output).await?;
    Ok(reused.into_inner())
}

/// Page in a caller-defined shard. A stable ID lets the page move between shards.
#[derive(Deserialize)]
struct PlannedPage {
    /// Use the path if the manifest omits the permanent ID.
    id: Option<String>,
    /// Input file and search filters.
    #[serde(flatten)]
    source: Source,
}

/// Cache one record per source without grouping or sorting the caller's manifest.
pub(super) async fn build_planned(site: PathBuf, output: PathBuf, root: PathBuf) -> Result<()> {
    let sources: Vec<PlannedPage> = serde_json::from_reader(io::stdin().lock())?;
    ensure!(!sources.is_empty(), "empty manifest");
    let mut seen = HashSet::new();
    let mut paths = HashSet::new();
    let mut pages = Vec::with_capacity(sources.len());
    for PlannedPage { id, source } in sources {
        relative_path(&source.source_path)?;
        let position: [u8; 32] = if let Some(id) = id {
            ensure!(!id.trim().is_empty(), "empty document ID");
            Sha256::digest(id.as_bytes()).into()
        } else {
            Sha256::new()
                .chain_update([0])
                .chain_update(source.source_path.as_os_str().as_encoded_bytes())
                .finalize()
                .into()
        };
        ensure!(seen.insert(position), "duplicate document ID");
        ensure!(
            paths.insert(source.source_path.clone()),
            "duplicate source path: {}",
            source.source_path.display()
        );
        pages.push(Member { position, source });
    }
    fs::create_dir_all(&output)?;
    ensure!(
        output.read_dir()?.next().is_none(),
        "output directory must be empty: {}",
        output.display()
    );
    let cache = Cache::new(&root, &output, true)?;
    let saved = cache.shard("planned", "", &site, &pages)?;
    let reused = assemble(&site, output, &pages, Some(&saved), None).await?;
    println!(
        "{}",
        serde_json::json!({"parsed_pages": pages.len()-reused, "reused_pages": reused})
    );
    Ok(())
}
