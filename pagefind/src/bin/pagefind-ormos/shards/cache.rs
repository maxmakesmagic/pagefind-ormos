//! Cache finished indexes and optional compressed records for individual pages.

use std::env;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use pagefind::ormos::ParsedPage;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use tempfile::{tempdir_in, NamedTempFile};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use super::Member;

/// Skip unusually large cached entries and reparse their sources instead.
const MAX_PAGE_BYTES: usize = 64 * 1024 * 1024;

/// A private cache directory for the current site build.
pub(super) struct Cache {
    /// One ZIP per shard. GitHub Actions compresses the directory for transfer.
    root: PathBuf,
    /// A separate directory for opt-in per-page records.
    records: Option<PathBuf>,
    /// Bind both types of cache entry to this exact executable and its settings.
    seed: Sha256,
}

/// File and input fingerprints for one shard.
pub(super) struct Shard {
    /// ZIP path, stable across edits.
    archive: PathBuf,
    /// Fingerprint of every page in the order used for indexing.
    key: [u8; 32],
    /// Persistent record path and current input digest for each page.
    records: Vec<(PathBuf, [u8; 32])>,
}

impl Cache {
    /// Keep cached source data out of the published search directory.
    pub(super) fn new(root: &Path, output: &Path, pages: bool) -> Result<Self> {
        fs::create_dir_all(root)?;
        let root = root.canonicalize()?;
        let output = output.canonicalize()?;
        ensure!(
            !root.starts_with(&output) && !output.starts_with(&root),
            "cache and output must be separate directories"
        );
        let records = pages.then(|| root.join("records"));
        if let Some(dir) = &records {
            fs::create_dir_all(dir)?;
        }
        let seed = Sha256::new()
            .chain_update(fs::read(env::current_exe()?)?)
            .chain_update(
                env::var("PAGEFIND_UNSTABLE_INDEX_CHUNK_SIZE")
                    .unwrap_or_default()
                    .as_bytes(),
            );
        Ok(Self {
            root,
            records,
            seed,
        })
    }

    /// A cache restored from any commit must match the rendered inputs.
    pub(super) fn shard(
        &self,
        name: &str,
        lang: &str,
        site: &Path,
        pages: &[Member],
    ) -> Result<Shard> {
        let seed = self
            .seed
            .clone()
            .chain_update([0])
            .chain_update(lang.as_bytes());
        let keys = pages
            .par_iter()
            .map(|member| {
                // A caller that just wrote the HTML can save a second read on a hit.
                let computed;
                let digest = if let Some(hash) = &member.source.html_sha256 {
                    hash
                } else {
                    let path = site.join(&member.source.source_path);
                    let html =
                        fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
                    computed = hex::encode(Sha256::digest(html));
                    &computed
                };
                let key: [u8; 32] = seed
                    .clone()
                    .chain_update(member.position)
                    .chain_update(serde_json::to_vec(&member.source)?)
                    .chain_update(digest.as_bytes())
                    .finalize()
                    .into();
                Ok(key)
            })
            .collect::<Result<Vec<_>>>()?;
        let mut digest = Sha256::new();
        let mut records = Vec::new();
        for (member, key) in pages.iter().zip(keys) {
            digest.update(key);
            if let Some(dir) = &self.records {
                let id = URL_SAFE_NO_PAD.encode(member.position);
                records.push((dir.join(format!("{id}.page")), key));
            }
        }
        Ok(Shard {
            archive: self.root.join(format!("{name}.zip")),
            key: digest.finalize().into(),
            records,
        })
    }
}

impl Shard {
    /// Treat absent, stale or damaged entries as misses. Extract into a scratch
    /// directory, so a bad ZIP cannot leave partial files in the output.
    pub(super) fn restore(&self, output: &Path) -> bool {
        self.extract(output).is_ok()
    }

    /// Copy ordinary files only and read each to the end to check its CRC.
    fn extract(&self, output: &Path) -> Result<()> {
        let mut zip = ZipArchive::new(BufReader::new(File::open(&self.archive)?))?;
        ensure!(zip.comment() == self.key, "different shard inputs");
        let temp = tempdir_in(output.parent().context("missing output parent")?)?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            ensure!(entry.is_file(), "unexpected ZIP entry");
            let path = entry.enclosed_name().context("invalid ZIP path")?;
            super::relative_path(&path)?;
            let dest = temp.path().join(path);
            fs::create_dir_all(dest.parent().context("missing entry parent")?)?;
            io::copy(&mut entry, &mut File::create_new(dest)?)?;
        }
        for file in ["pagefind-entry.json", "pagefind.js", "pagefind-worker.js"] {
            ensure!(temp.path().join(file).is_file(), "missing {file}");
        }
        fs::rename(temp.path(), output)?;
        Ok(())
    }

    /// Replace the previous archive only after the complete index is available.
    pub(super) fn save(&self, output: &Path) -> Result<()> {
        let mut temp =
            NamedTempFile::new_in(self.archive.parent().context("missing cache parent")?)?;
        let mut zip = ZipWriter::new(BufWriter::new(&mut temp));
        zip.set_raw_comment(Box::new(self.key))?;
        let mut directories = vec![output.to_owned()];
        while let Some(dir) = directories.pop() {
            for entry in dir.read_dir()? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    directories.push(path);
                    continue;
                }
                let options =
                    SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
                zip.start_file_from_path(path.strip_prefix(output)?, options)?;
                io::copy(&mut File::open(path)?, &mut zip)?;
            }
        }
        zip.finish()?.flush()?;
        temp.persist(&self.archive)?;
        Ok(())
    }

    /// Bind the compressed record to its inputs and detect damage before decoding.
    fn checksum(key: &[u8; 32], encoded: &[u8]) -> [u8; 32] {
        Sha256::new()
            .chain_update(key)
            .chain_update(encoded)
            .finalize()
            .into()
    }

    /// A permanent ID can move to another shard, including after a split.
    pub(super) fn read_page(&self, i: usize) -> Option<ParsedPage> {
        let (path, key) = self.records.get(i)?;
        let bytes = fs::read(path).ok()?;
        let (saved, encoded) = bytes.split_at_checked(32)?;
        if saved != Self::checksum(key, encoded) {
            return None;
        }
        let size = zstd::zstd_safe::get_frame_content_size(encoded).ok()??;
        if size > MAX_PAGE_BYTES as u64 {
            return None;
        }
        let json = zstd::bulk::decompress(encoded, size as usize).ok()?;
        serde_json::from_slice(&json).ok()
    }

    /// Keep at most one saved record per permanent ID.
    pub(super) fn save_page(&self, i: usize, page: &ParsedPage) -> Result<()> {
        if let Some((path, key)) = self.records.get(i) {
            let json = serde_json::to_vec(page)?;
            if json.len() > MAX_PAGE_BYTES {
                return Ok(());
            }
            let encoded = zstd::bulk::compress(&json, 1)?;
            let mut temp = NamedTempFile::new_in(path.parent().context("missing record parent")?)?;
            temp.write_all(&Self::checksum(key, &encoded))?;
            temp.write_all(&encoded)?;
            temp.persist(path)?;
        }
        Ok(())
    }
}
