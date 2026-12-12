//! Track metadata: title / artist / album read from the file's own tags, plus
//! the duration probe.
//!
//! Both come out of the same symphonia pass, so a track costs exactly one
//! file open. The playlist scan runs on a background thread (see
//! [`MetaLoader`]) so a folder with hundreds of files never freezes the UI.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataRevision, StandardTagKey, Value};
use symphonia::core::probe::Hint;
use symphonia::core::meta::MetadataOptions;

/// Everything we can learn about a track without decoding its audio.
#[derive(Clone, Debug, Default)]
pub struct TrackMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<Duration>,
}

impl TrackMeta {
    /// Title to show in the UI: the tag title, else the file name.
    pub fn display_title(&self, path: &Path) -> String {
        self.title.clone().unwrap_or_else(|| {
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        })
    }

    /// "Artist — Title", or just the title when the artist is unknown.
    pub fn display_line(&self, path: &Path) -> String {
        let title = self.display_title(path);
        match &self.artist {
            Some(a) if !a.is_empty() => format!("{a} — {title}"),
            _ => title,
        }
    }
}

/// Read the tags and duration of `path` in a single pass over the file.
///
/// Missing or unreadable metadata is not an error: the caller simply gets
/// whatever could be determined.
pub fn probe(path: &Path) -> TrackMeta {
    let mut meta = TrackMeta::default();
    let Ok(file) = File::open(path) else {
        return meta;
    };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }
    let Ok(mut probed) = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    ) else {
        return meta;
    };

    // Metadata that lives *outside* the container (ID3v2 in front of an MP3).
    if let Some(m) = probed.metadata.get() {
        if let Some(rev) = m.current() {
            collect(rev, &mut meta);
        }
    }
    // Metadata that lives *inside* the container (Vorbis comments, MP4 ilst).
    let inner = probed.format.metadata();
    if let Some(rev) = inner.current() {
        collect(rev, &mut meta);
    }
    // Duration from the default track's frame count.
    if let Some(track) = probed.format.default_track() {
        if let (Some(tb), Some(n)) = (track.codec_params.time_base, track.codec_params.n_frames) {
            let ts = tb.calc_time(n);
            meta.duration = Some(Duration::from_secs_f64(ts.seconds as f64 + ts.frac));
        }
    }
    meta
}

/// Copy the interesting tags out of a metadata revision.
fn collect(rev: &MetadataRevision, out: &mut TrackMeta) {
    for tag in rev.tags() {
        let Value::String(raw) = &tag.value else {
            continue;
        };
        let value = raw.trim().to_string();
        if value.is_empty() {
            continue;
        }
        match tag.std_key {
            Some(StandardTagKey::TrackTitle) => {
                out.title.get_or_insert(value);
            }
            Some(StandardTagKey::Artist) => {
                out.artist.get_or_insert(value);
            }
            Some(StandardTagKey::Album) => {
                out.album.get_or_insert(value);
            }
            _ => {}
        }
    }
}

/// Background metadata scanner.
///
/// `request` queues paths, a worker thread probes them one by one and sends
/// the results back; `poll` (called once per UI frame) drains the inbox into
/// the cache. Paths that are already cached are never re-read.
pub struct MetaLoader {
    tx: Sender<Vec<PathBuf>>,
    rx: Receiver<(PathBuf, TrackMeta)>,
    cache: HashMap<PathBuf, TrackMeta>,
    pending: Vec<PathBuf>,
    worker: Option<JoinHandle<()>>,
}

impl MetaLoader {
    pub fn new() -> Self {
        let (req_tx, req_rx) = channel::<Vec<PathBuf>>();
        let (res_tx, res_rx) = channel::<(PathBuf, TrackMeta)>();
        let worker = std::thread::Builder::new()
            .name("meta-scan".to_owned())
            .spawn(move || {
                while let Ok(batch) = req_rx.recv() {
                    for path in batch {
                        let meta = probe(&path);
                        if res_tx.send((path, meta)).is_err() {
                            return; // the loader was dropped
                        }
                    }
                }
            })
            .ok();
        Self {
            tx: req_tx,
            rx: res_rx,
            cache: HashMap::new(),
            pending: Vec::new(),
            worker,
        }
    }

    /// Queue paths that are not cached yet.
    pub fn request(&mut self, paths: &[PathBuf]) {
        let fresh: Vec<PathBuf> = paths
            .iter()
            .filter(|p| !self.cache.contains_key(*p) && !self.pending.contains(p))
            .cloned()
            .collect();
        if fresh.is_empty() {
            return;
        }
        self.pending.extend(fresh.iter().cloned());
        let _ = self.tx.send(fresh);
    }

    /// Move finished probes into the cache. Call once per frame.
    pub fn poll(&mut self) {
        while let Ok((path, meta)) = self.rx.try_recv() {
            self.pending.retain(|p| *p != path);
            self.cache.insert(path, meta);
        }
    }

    /// Cached metadata of `path`, if it has been probed already.
    pub fn get(&self, path: &Path) -> Option<&TrackMeta> {
        self.cache.get(path)
    }

    /// True while `path` is still being probed.
    pub fn is_pending(&self, path: &Path) -> bool {
        self.pending.iter().any(|p| p == path)
    }

}

impl Default for MetaLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for MetaLoader {
    fn drop(&mut self) {
        // Closing the request channel stops the worker; join it so the thread
        // does not outlive the loader.
        drop(std::mem::replace(&mut self.tx, channel().0));
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

/// Format a duration as `m:ss` (or `h:mm:ss` for long files).
pub fn fmt_duration(d: Duration) -> String {
    let total = d.as_secs();
    if total >= 3600 {
        format!("{}:{:02}:{:02}", total / 3600, (total % 3600) / 60, total % 60)
    } else {
        format!("{}:{:02}", total / 60, total % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_of_a_missing_file_is_empty() {
        let meta = probe(Path::new("definitely-not-here.mp3"));
        assert!(meta.title.is_none());
        assert!(meta.duration.is_none());
    }

    #[test]
    fn display_title_falls_back_to_the_file_name() {
        let meta = TrackMeta::default();
        assert_eq!(
            meta.display_title(Path::new("/tmp/some song.mp3")),
            "some song"
        );
    }

    #[test]
    fn display_line_prefixes_the_artist() {
        let mut meta = TrackMeta::default();
        meta.title = Some("Song".into());
        meta.artist = Some("Band".into());
        assert_eq!(meta.display_line(Path::new("x.mp3")), "Band — Song");
    }

    #[test]
    fn duration_formats_minutes_and_seconds() {
        assert_eq!(fmt_duration(Duration::from_secs(75)), "1:15");
        assert_eq!(fmt_duration(Duration::from_secs(3725)), "1:02:05");
    }
}
