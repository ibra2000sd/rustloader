//! Segment-based parallel downloading
#![allow(
    dead_code,
    unused_imports,
    unused_variables,
    unused_mut,
    unused_assignments
)]

use crate::downloader::progress::{DownloadProgress, STALL_ABORT_TIMEOUT};
use anyhow::Result;
use futures::stream::{self, StreamExt};
use reqwest::Client;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::fs::{File, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::time::sleep;
use tracing::{debug, error, info, warn};

/// Hard safety ceiling on the wall-clock time a single segment may spend
/// failing without real progress (see [`failing_for`]). Without this, a host
/// that serves a trickle of bytes and then drops the connection forever
/// (repeating on every retry) would let a progress-resets-the-budget retry
/// loop run indefinitely. This bounds it.
const MAX_SEGMENT_RETRY_WALL_CLOCK: Duration = Duration::from_secs(300);

/// Failed attempts that together added this much start the ceiling's clock
/// again.
const RETRY_CLOCK_RESET_BYTES: u64 = 1024 * 1024;

/// How long a segment's attempts have been failing without real progress,
/// for [`MAX_SEGMENT_RETRY_WALL_CLOCK`]. The clock starts at the first
/// failure, not with the segment, so a reset late in a long transfer is
/// retried like an early one; and it starts again once
/// [`RETRY_CLOCK_RESET_BYTES`] more are written, so a connection that keeps
/// dropping but keeps delivering finishes.
fn failing_for(clock: &mut Option<(Instant, u64)>, now: Instant, written: u64) -> Duration {
    match *clock {
        Some((since, at)) if written.saturating_sub(at) < RETRY_CLOCK_RESET_BYTES => {
            now.duration_since(since)
        }
        _ => {
            *clock = Some((now, written));
            Duration::ZERO
        }
    }
}

/// A local file error that stays until the user does something: a full disk
/// or quota, missing permission, a read-only volume, a file that is gone.
/// Others (too many open files, a network volume's hiccup) are retried like
/// a dropped connection.
fn lasting(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    matches!(
        error.kind(),
        StorageFull | QuotaExceeded | PermissionDenied | ReadOnlyFilesystem | NotFound
    )
}

/// The longest server-requested wait honoured before a retry (AUD-03). A
/// longer `Retry-After` fails the segment instead of retrying early.
pub(crate) const MAX_THROTTLE_WAIT: Duration = Duration::from_secs(60);

/// The server is limiting requests (`429 Too Many Requests` or `503 Service
/// Unavailable`), perhaps saying when to come back. The bytes already written
/// are fine, so the part file is kept.
#[derive(Debug)]
pub struct Throttled {
    status: reqwest::StatusCode,
    retry_after: Option<Duration>,
}

impl std::fmt::Display for Throttled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {}: the server is limiting requests", self.status)
    }
}

impl std::error::Error for Throttled {}

impl Throttled {
    /// How long to wait before retry number `attempt`: what the server asked,
    /// but at least `base`; when it didn't say, `base` doubled per attempt.
    /// Never more than `cap`; `None` when the server asks for longer.
    pub(crate) fn wait(&self, attempt: usize, base: Duration, cap: Duration) -> Option<Duration> {
        match self.retry_after {
            Some(wait) if wait > cap => None,
            Some(wait) => Some(wait.max(base)),
            None => Some(base.saturating_mul(1u32 << attempt.min(5)).min(cap)),
        }
    }
}

/// `Throttled` for a `429 Too Many Requests` or `503 Service Unavailable`.
pub(crate) fn throttled(response: &reqwest::Response) -> Option<Throttled> {
    let status = response.status();
    (status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || status == reqwest::StatusCode::SERVICE_UNAVAILABLE)
        .then(|| Throttled {
            status,
            retry_after: retry_after(response.headers()),
        })
}

/// `delay` plus up to a quarter more, so connections that failed together
/// don't all retry at the same instant.
pub(crate) fn jittered(delay: Duration) -> Duration {
    use std::hash::BuildHasher;
    // shortcut: RandomState is a keyed hasher, not an RNG; it is random
    // enough to spread retries. Use a real RNG if anything needs more.
    let random = std::collections::hash_map::RandomState::new().hash_one(Instant::now());
    delay + (delay / 4).mul_f64((random % 1024) as f64 / 1024.0)
}

/// `Retry-After` as a wait (RFC 9110 section 10.2.3): delay-seconds or an
/// HTTP-date, which chrono's RFC 2822 parser reads ("GMT" is +0000).
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let at = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        (at.with_timezone(&chrono::Utc) - chrono::Utc::now())
            .to_std()
            .unwrap_or(Duration::ZERO),
    )
}

/// Where a segment's bytes go (PERF-2): its own range of one download file,
/// which is already as long as the whole download, starting at the
/// segment's `start`.
#[derive(Debug, Clone)]
pub struct SegmentTarget {
    pub file: PathBuf,
    /// Bytes of this segment already in `file`. Raised only after they are
    /// written, so a resume never trusts bytes that never arrived.
    pub written: Arc<AtomicU64>,
    /// The whole download's length, as probed: a reply describing a file of
    /// another length is not this download's.
    pub total: u64,
}

impl SegmentTarget {
    fn written(&self) -> u64 {
        self.written.load(Ordering::SeqCst)
    }
}

/// Bytes gathered before one write to the download file: few system calls,
/// and at most this much per segment in memory.
const WRITE_BATCH: usize = 256 * 1024;

/// Write all of `buf` at `offset` of `file`, off the async threads, and hand
/// the buffer back for reuse.
async fn write_at(file: &Arc<std::fs::File>, buf: Vec<u8>, offset: u64) -> Result<Vec<u8>> {
    let file = Arc::clone(file);
    tokio::task::spawn_blocking(move || {
        #[cfg(unix)]
        std::os::unix::fs::FileExt::write_all_at(&*file, &buf, offset)?;
        #[cfg(windows)]
        {
            let mut done = 0;
            while done < buf.len() {
                let n = std::os::windows::fs::FileExt::seek_write(
                    &*file,
                    &buf[done..],
                    offset + done as u64,
                )?;
                if n == 0 {
                    return Err(std::io::Error::from(std::io::ErrorKind::WriteZero));
                }
                done += n;
            }
        }
        Ok::<_, std::io::Error>(buf)
    })
    .await?
    .map_err(Into::into)
}

/// A `206`'s `Content-Range` (RFC 9110 section 14.4): the first and last
/// byte it carries and the file's length, `None` for `*`. `None` when the
/// value isn't a byte range a `206` can carry.
fn parse_content_range(value: &str) -> Option<(u64, u64, Option<u64>)> {
    let (unit, rest) = value.trim().split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range, complete) = rest.split_once('/')?;
    let (first, last) = range.split_once('-')?;
    // Digits only: `parse` alone would take "+5".
    let number = |text: &str| {
        let text = text.trim();
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u64>().ok())
            .flatten()
    };
    let (first, last) = (number(first)?, number(last)?);
    let complete = match complete.trim() {
        "*" => None,
        length => Some(number(length)?),
    };
    (first <= last && complete.is_none_or(|length| last < length))
        .then_some((first, last, complete))
}

/// What a reply to `Range: bytes=<start>-<end>` means for the bytes at
/// `start` of a file `total` bytes long.
#[derive(Debug, PartialEq)]
enum RangeReply {
    /// Its body belongs at `start`.
    Usable,
    /// The whole file from byte 0, where a later byte was asked for.
    Ignored,
    /// The server now has a file of another length.
    Changed,
    /// Anything else: why its body must not be written.
    Refused(String),
}

/// Checked for every reply before a byte of it is written: bytes placed at
/// the wrong offset would end up in a finished file that looks whole.
fn range_reply(
    status: reqwest::StatusCode,
    content_range: Option<&reqwest::header::HeaderValue>,
    content_length: Option<u64>,
    start: u64,
    end: u64,
    total: u64,
) -> RangeReply {
    if status == reqwest::StatusCode::OK {
        // The whole file from byte 0. Used only where that is what was asked
        // for and the reply says it is that long: another version, or an
        // error page sent as `200`, would otherwise become the file's start.
        return match (start, content_length) {
            (0, Some(length)) if end + 1 == total && length == total => RangeReply::Usable,
            (0, _) => RangeReply::Refused(format!(
                "the server sent a whole reply ({} bytes), not bytes 0-{end} of {total}",
                content_length.map_or("unknown".to_string(), |length| length.to_string())
            )),
            _ => RangeReply::Ignored,
        };
    }
    if status != reqwest::StatusCode::PARTIAL_CONTENT {
        return RangeReply::Refused(format!("HTTP error: {status}"));
    }
    let Some(value) = content_range else {
        // A `206` must say which bytes it carries (RFC 9110 section 15.3.7),
        // and this server did when it was probed.
        return RangeReply::Refused("the reply doesn't say which bytes it carries".to_string());
    };
    match value.to_str().ok().and_then(parse_content_range) {
        None => RangeReply::Refused("the reply's Content-Range can't be read".to_string()),
        Some((_, _, Some(length))) if length != total => RangeReply::Changed,
        Some((first, _, _)) if first != start => RangeReply::Refused(format!(
            "the reply starts at byte {first}, not the {start} asked for"
        )),
        Some((_, last, _)) if last > end => RangeReply::Refused(format!(
            "the reply runs to byte {last}, past the {end} asked for"
        )),
        Some(_) => RangeReply::Usable,
    }
}

/// Segment information
#[derive(Debug, Clone)]
pub struct Segment {
    pub id: usize,
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub path: PathBuf,
}

/// Download a single segment
///
/// `if_range` is the validator the probe saw (a strong `ETag` or the
/// `Last-Modified` date). It is sent as `If-Range`, so a file replaced on the
/// server mid-download answers `200` instead of a range of the new bytes, and
/// the segment stops with [`RemoteChanged`] instead of splicing two versions.
#[allow(clippy::too_many_arguments)] // one per-segment setting each, all from the engine
pub async fn download_segment(
    client: &Client,
    url: &str,
    segment: &Segment,
    target: &SegmentTarget,
    progress_tx: mpsc::Sender<SegmentProgress>,
    retry_attempts: usize,
    retry_delay: Duration,
    if_range: Option<&str>,
) -> Result<()> {
    let mut attempts = 0usize;
    let mut failing: Option<(Instant, u64)> = None;
    let mut last_bytes = target.written();

    loop {
        match download_segment_attempt(client, url, segment, target, &progress_tx, if_range).await {
            Ok(()) => return Ok(()),
            // Retrying fetches the same new version again.
            Err(e) if e.is::<RemoteChanged>() => return Err(e),
            // The download file can't be opened or written, for a reason
            // fetching the bytes again doesn't change.
            Err(e) if e.downcast_ref().is_some_and(lasting) => return Err(e),
            Err(e) => {
                let bytes_now = target.written();
                let made_progress = bytes_now > last_bytes;
                last_bytes = bytes_now;

                let failing_for = failing_for(&mut failing, Instant::now(), bytes_now);
                if failing_for >= MAX_SEGMENT_RETRY_WALL_CLOCK {
                    error!(
                        "Segment {} exceeded the {}s retry wall-clock ceiling ({} bytes written): {}",
                        segment.id,
                        MAX_SEGMENT_RETRY_WALL_CLOCK.as_secs(),
                        bytes_now,
                        e
                    );
                    return Err(e);
                }

                if made_progress {
                    // The failed attempt still made forward progress (e.g. a
                    // throttled connection that was dropped mid-transfer) —
                    // don't burn it against the retry budget. Still bounded
                    // overall by MAX_SEGMENT_RETRY_WALL_CLOCK above, so a host
                    // that trickles bytes and drops forever cannot loop
                    // indefinitely.
                    attempts = 0;
                } else if attempts >= retry_attempts {
                    error!(
                        "Segment {} download failed after {} attempts with no forward progress: {}",
                        segment.id,
                        attempts + 1,
                        e
                    );
                    return Err(e);
                } else {
                    attempts += 1;
                }

                // Throttling waits as long as the server asks, or backs off
                // exponentially when it doesn't say.
                let delay = match e.downcast_ref::<Throttled>() {
                    Some(throttled) => {
                        match throttled.wait(attempts, retry_delay, MAX_THROTTLE_WAIT) {
                            Some(wait) => wait,
                            None => {
                                let context = format!(
                                    "HTTP {}: the server asked to wait {} s before retrying",
                                    throttled.status,
                                    throttled.retry_after.unwrap_or_default().as_secs()
                                );
                                return Err(e.context(context));
                            }
                        }
                    }
                    None => retry_delay,
                };
                // Never sleep past the segment's overall ceiling.
                let delay =
                    jittered(delay).min(MAX_SEGMENT_RETRY_WALL_CLOCK.saturating_sub(failing_for));

                warn!(
                    "Segment {} download failed (attempt {}, {} bytes written so far, progress={}), retrying in {:?}: {}",
                    segment.id,
                    attempts,
                    bytes_now,
                    made_progress,
                    delay,
                    e
                );
                sleep(delay).await;
            }
        }
    }
}

/// The file on the server is no longer the one this download started on.
#[derive(Debug)]
pub struct RemoteChanged;

impl std::fmt::Display for RemoteChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "the file on the server changed while it was downloading; start the download again",
        )
    }
}

impl std::error::Error for RemoteChanged {}

/// Whether a reply carries the validator the range was made for: `None` when
/// it carries none of that kind.
fn same_version(response: &reqwest::Response, validator: &str) -> Option<bool> {
    let header = if validator.starts_with('"') {
        reqwest::header::ETAG
    } else {
        reqwest::header::LAST_MODIFIED
    };
    response
        .headers()
        .get(header)
        .and_then(|v| v.to_str().ok())
        .map(|v| v == validator)
}

/// Single attempt to download a segment
async fn download_segment_attempt(
    client: &Client,
    url: &str,
    segment: &Segment,
    target: &SegmentTarget,
    progress_tx: &mpsc::Sender<SegmentProgress>,
    if_range: Option<&str>,
) -> Result<()> {
    let total_size = segment.end - segment.start + 1;

    // Resume from bytes a previous attempt (this run or a saved one) already
    // wrote, instead of re-downloading from `start`. A count larger than the
    // segment can't be real (the sidecar is untrusted), so start over.
    let mut existing_bytes = target.written();
    if existing_bytes > total_size {
        target.written.store(0, Ordering::SeqCst);
        existing_bytes = 0;
    }

    if existing_bytes == total_size {
        // A prior attempt already wrote the full segment before failing
        // (e.g. on the final flush) — nothing left to fetch.
        info!(
            "Segment {} already complete from a prior attempt ({} bytes)",
            segment.id, existing_bytes
        );
        let _ = progress_tx
            .send(SegmentProgress {
                segment_id: segment.id,
                downloaded_bytes: existing_bytes,
                total_bytes: total_size,
                speed: 0.0,
            })
            .await;
        return Ok(());
    }

    let range_start = segment.start + existing_bytes;

    debug!(
        "Downloading segment {} (bytes {}-{}, {} bytes already written)",
        segment.id, range_start, segment.end, existing_bytes
    );

    // Create range header for the remaining span of this segment. Both ends
    // are inclusive, so a single remaining byte is `bytes=X-X` — a bare
    // `bytes=X` is not a valid range spec (RFC 9110 requires the dash) and a
    // lenient server reads it as "X to end of file", which appends the rest of
    // the file onto this part.
    let range = format!("bytes={}-{}", range_start, segment.end);

    // Send request with range header. The connect is bounded by the client's
    // connect timeout; the wait for response headers is bounded here so a
    // peer that accepts the connection but never answers can't hang the
    // segment forever (I-1's bound-the-wait rule; the client deliberately has
    // no total request timeout — see `STALL_ABORT_TIMEOUT`).
    let mut request = client.get(url).header("Range", range);
    if let Some(validator) = if_range {
        request = request.header("If-Range", validator);
    }
    let response = tokio::time::timeout(STALL_ABORT_TIMEOUT, request.send())
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "segment {}: no response headers within {}s; aborting attempt",
                segment.id,
                STALL_ABORT_TIMEOUT.as_secs()
            )
        })??;

    // Checked before the resume checks below, which would discard the bytes
    // already written for a non-206 answer.
    if let Some(throttled) = throttled(&response) {
        return Err(throttled.into());
    }

    if let Some(validator) = if_range {
        // A `200` is the whole current file (a server that honours `If-Range`
        // answers a changed file that way), so it must be this version. A
        // `206` from a server that ignores `If-Range` may be a range of a new
        // version: it is one when it names another validator.
        let other_version = match response.status() {
            reqwest::StatusCode::OK => same_version(&response, validator) != Some(true),
            reqwest::StatusCode::PARTIAL_CONTENT => {
                same_version(&response, validator) == Some(false)
            }
            _ => false,
        };
        if other_version {
            // Nothing of the old version may be completed with the new one.
            target.written.store(0, Ordering::SeqCst);
            return Err(RemoteChanged.into());
        }
    }

    // Nothing of a reply is written unless it is the range asked for. The
    // bytes already here stay for the retry, except after `Ignored`.
    match range_reply(
        response.status(),
        response.headers().get(reqwest::header::CONTENT_RANGE),
        response.content_length(),
        range_start,
        segment.end,
        target.total,
    ) {
        RangeReply::Usable => {}
        RangeReply::Ignored => {
            // A server/CDN/proxy that ignores Range sends the whole file
            // from byte 0; appended here it would make a corrupt file with
            // no error. Start the segment over: a segment that begins the
            // file can then use such a reply, any other fails.
            target.written.store(0, Ordering::SeqCst);
            return Err(anyhow::anyhow!(
                "Range not honored (status {}, expected 206 Partial Content at byte {}); segment restarted",
                response.status(),
                range_start
            ));
        }
        RangeReply::Changed => {
            target.written.store(0, Ordering::SeqCst);
            return Err(RemoteChanged.into());
        }
        RangeReply::Refused(why) => {
            return Err(anyhow::anyhow!("segment {}: {why}", segment.id));
        }
    }

    // Continue right after the bytes already written; anything past them in
    // this segment's range is overwritten.
    let file = Arc::new(
        OpenOptions::new()
            .write(true)
            .open(&target.file)
            .await?
            .into_std()
            .await,
    );
    let mut downloaded = existing_bytes;
    let mut pending: Vec<u8> = Vec::with_capacity(WRITE_BATCH);

    // Track download speed
    let start_time = Instant::now();
    let mut last_update_time = start_time;
    let mut last_downloaded = 0u64;

    // Stream response to file
    let mut stream = response.bytes_stream();

    // Ends with the stream; an error that breaks it off is returned only
    // after the bytes already received are written, so a retry resumes
    // after them instead of fetching them again (#28/#29).
    let streamed: Result<()> = loop {
        // Bound each wait for the next body chunk: a transfer that keeps
        // delivering bytes (however slowly) never trips this, while a
        // dead/idle connection aborts this attempt within the window.
        let next_chunk = match tokio::time::timeout(STALL_ABORT_TIMEOUT, stream.next()).await {
            Ok(next) => next,
            Err(_) => {
                break Err(anyhow::anyhow!(
                    "segment {} stalled: no bytes received for {}s; aborting attempt",
                    segment.id,
                    STALL_ABORT_TIMEOUT.as_secs()
                ))
            }
        };
        let chunk = match next_chunk {
            None => break Ok(()),
            Some(Err(e)) => break Err(e.into()),
            Some(Ok(chunk)) => chunk,
        };
        // The file is shared: bytes past this segment would overwrite the next.
        if downloaded + chunk.len() as u64 > total_size {
            break Err(anyhow::anyhow!(
                "segment {}: the server sent more than the {} bytes asked for; aborting attempt",
                segment.id,
                total_size
            ));
        }
        pending.extend_from_slice(&chunk);
        downloaded += chunk.len() as u64;
        if pending.len() >= WRITE_BATCH {
            let offset = segment.start + target.written();
            let len = pending.len() as u64;
            pending = write_at(&file, pending, offset).await?;
            pending.clear();
            target.written.fetch_add(len, Ordering::SeqCst);
        }

        // Update progress every second
        let now = Instant::now();
        if now.duration_since(last_update_time) >= Duration::from_secs(1) {
            let elapsed = now.duration_since(start_time).as_secs_f64();
            let speed = if elapsed > 0.0 {
                downloaded as f64 / elapsed
            } else {
                0.0
            };

            // Send progress update
            if let Err(e) = progress_tx
                .send(SegmentProgress {
                    segment_id: segment.id,
                    downloaded_bytes: downloaded,
                    total_bytes: total_size,
                    speed,
                })
                .await
            {
                warn!(
                    "Failed to send progress update for segment {}: {}",
                    segment.id, e
                );
            }

            last_update_time = now;
            last_downloaded = downloaded;
        }
    };

    if !pending.is_empty() {
        let offset = segment.start + target.written();
        let len = pending.len() as u64;
        write_at(&file, pending, offset).await?;
        target.written.fetch_add(len, Ordering::SeqCst);
    }
    streamed?;

    // A clean stream EOF is not proof the segment is whole: a server that
    // honors the range start but caps its length (206 with a shorter
    // Content-Range/Content-Length) ends the stream normally, and returning
    // Ok here would let the engine mark the segment complete and merge a
    // short part — shifting every following byte in the output file with no
    // error anywhere. The bytes already written stay on disk, so the retry
    // resumes from them.
    if downloaded != total_size {
        return Err(anyhow::anyhow!(
            "segment {} ended at {} of {} bytes; aborting attempt",
            segment.id,
            downloaded,
            total_size
        ));
    }

    // Final progress update
    let elapsed = start_time.elapsed().as_secs_f64();
    let speed = if elapsed > 0.0 {
        downloaded as f64 / elapsed
    } else {
        0.0
    };

    if let Err(e) = progress_tx
        .send(SegmentProgress {
            segment_id: segment.id,
            downloaded_bytes: downloaded,
            total_bytes: total_size,
            speed,
        })
        .await
    {
        warn!(
            "Failed to send final progress update for segment {}: {}",
            segment.id, e
        );
    }

    info!(
        "Segment {} downloaded successfully ({} bytes)",
        segment.id, downloaded
    );

    Ok(())
}

/// Progress information for a segment
#[derive(Debug, Clone)]
pub struct SegmentProgress {
    pub segment_id: usize,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed: f64, // bytes per second
}

/// Calculate optimal segments for a file.
///
/// Segment temp files are placed next to `output_path` (which lives in a
/// writable directory) as `<output>.partN`, rather than relative
/// `segment_N.tmp` paths. Relative paths were written into the process CWD,
/// which fails when the CWD is read-only (e.g. a macOS app launched from Finder,
/// where CWD is `/`) and collides between concurrent downloads.
pub fn calculate_segments(file_size: u64, max_segments: usize, output_path: &Path) -> Vec<Segment> {
    if file_size == 0 {
        return Vec::new();
    }

    // Determine number of segments based on file size
    let mb = 1024 * 1024;
    let segment_count = if file_size < 10 * mb as u64 {
        1
    } else if file_size < 50 * mb as u64 {
        std::cmp::min(4, max_segments.max(1))
    } else if file_size < 500 * mb as u64 {
        std::cmp::min(16, max_segments.max(1))
    } else {
        std::cmp::max(1, max_segments)
    };

    let segment_size = file_size / segment_count as u64;
    let mut segments = Vec::with_capacity(segment_count);

    for i in 0..segment_count {
        let start = i as u64 * segment_size;
        let end = if i == segment_count - 1 {
            file_size - 1
        } else {
            (i + 1) as u64 * segment_size - 1
        };

        let size = end - start + 1;

        // Place the segment file next to the output (writable, unique per
        // output, so concurrent downloads of different files don't collide).
        let mut seg_name = output_path.file_name().unwrap_or_default().to_os_string();
        seg_name.push(format!(".part{}", i));
        let path = match output_path.parent() {
            Some(parent) => parent.join(&seg_name),
            None => PathBuf::from(&seg_name),
        };

        segments.push(Segment {
            id: i,
            start,
            end,
            size,
            path,
        });
    }

    segments
}

/// The download file for a test segment. These segments all start at 0, so
/// the part file the test prepared doubles as the download file, and its
/// length is what is already written.
#[cfg(test)]
fn target_of(segment: &Segment) -> SegmentTarget {
    assert_eq!(segment.start, 0, "test segments start at the file's start");
    let have = std::fs::metadata(&segment.path).map_or(0, |m| m.len());
    if have == 0 {
        std::fs::File::create(&segment.path).expect("create the download file");
    }
    SegmentTarget {
        file: segment.path.clone(),
        written: Arc::new(AtomicU64::new(have)),
        total: segment.end + 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_calculate_segments_small_file() {
        let segments = calculate_segments(1_000, 16, Path::new("/tmp/out.mp4"));
        assert!(segments.len() <= 16);
        if let Some(last) = segments.last() {
            assert_eq!(last.end, 999);
        }
    }

    #[test]
    fn test_calculate_segments_large_file() {
        let segments = calculate_segments(100_000_000, 16, Path::new("/tmp/out.mp4"));
        assert_eq!(segments.len(), 16);
    }

    #[test]
    fn test_segment_paths_derive_from_output() {
        // Segment temp files live next to the output (absolute, writable),
        // not as relative `segment_N.tmp` in the CWD. Assert via parent/file_name
        // (platform-agnostic — avoids path-separator and is_absolute differences).
        let out = Path::new("/tmp/dl/movie.mp4");
        let segments = calculate_segments(100_000_000, 16, out);
        assert_eq!(segments[0].path.parent(), out.parent());
        assert_eq!(
            segments[0].path.file_name().unwrap(),
            std::ffi::OsStr::new("movie.mp4.part0")
        );
    }

    #[test]
    fn test_segment_ranges_no_overlap() {
        let segments = calculate_segments(10_000, 4, Path::new("/tmp/out.mp4"));
        for window in segments.windows(2) {
            let first = &window[0];
            let second = &window[1];
            assert!(
                first.end < second.start,
                "segments overlap or touch incorrectly"
            );
        }
        // Ensure full coverage
        if let (Some(first), Some(last)) = (segments.first(), segments.last()) {
            assert_eq!(first.start, 0);
            assert!(last.end >= 9_999);
        }
    }
}

/// Regression tests for segment-retry resume (F-DL-002): a segment that gets
/// dropped mid-transfer must resume from its already-written bytes on retry,
/// not truncate and restart from `start`.
///
/// These use a small hand-rolled HTTP/1.1 server over `tokio::net::TcpListener`
/// rather than a mock-server crate: no new dev-dependency is needed (`tokio`
/// is already a direct dependency), and it gives precise control over
/// closing the connection mid-body to simulate a throttled/dropped
/// connection — something response-template-based mock servers don't model.
#[cfg(test)]
mod resume_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    /// Serves ranged GET requests for `body`. The FIRST request received
    /// sends only `drop_after` bytes of the requested range and then closes
    /// the connection before `Content-Length` is satisfied (simulating a
    /// throttled/dropped connection); every subsequent request is served in
    /// full.
    async fn spawn_flaky_range_server(
        body: Vec<u8>,
        drop_after: usize,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let body = Arc::new(body);
        let request_count = Arc::new(AtomicUsize::new(0));

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                let body = Arc::clone(&body);
                let request_count = Arc::clone(&request_count);

                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let mut req = Vec::new();
                    loop {
                        let n = match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }

                    let req_str = String::from_utf8_lossy(&req);
                    let range_start = req_str
                        .lines()
                        .find(|l| l.to_ascii_lowercase().starts_with("range:"))
                        .and_then(|l| l.split('=').nth(1))
                        .and_then(|r| r.split('-').next())
                        .and_then(|s| s.trim().parse::<usize>().ok())
                        .unwrap_or(0)
                        .min(body.len());

                    let this_request = request_count.fetch_add(1, Ordering::SeqCst);
                    let remaining = &body[range_start..];
                    let total_len = remaining.len();
                    let send_len = if this_request == 0 {
                        drop_after.min(total_len)
                    } else {
                        total_len
                    };

                    let headers = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                        range_start,
                        body.len().saturating_sub(1),
                        body.len(),
                        total_len
                    );
                    if socket.write_all(headers.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = socket.write_all(&remaining[..send_len]).await;
                    let _ = socket.flush().await;
                    // On the first request, the socket is dropped here with
                    // `send_len < total_len` still outstanding against the
                    // declared Content-Length — the client sees this as a
                    // dropped/truncated connection.
                });
            }
        });

        (format!("http://{}", addr), handle)
    }

    /// Serves GET requests for `body`. The FIRST request behaves like
    /// `spawn_flaky_range_server`: it sends only `drop_after` bytes of the
    /// requested range and closes the connection before `Content-Length` is
    /// satisfied (simulating a throttled/dropped connection). Every
    /// subsequent request IGNORES any `Range` header entirely and replies
    /// `200 OK` with the full body from byte 0 — simulating a CDN/proxy that
    /// ignores `Range` and returns the whole resource, which is the scenario
    /// B-DL-001 guards against.
    async fn spawn_range_ignoring_server(
        body: Vec<u8>,
        drop_after: usize,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let body = Arc::new(body);
        let request_count = Arc::new(AtomicUsize::new(0));

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                let body = Arc::clone(&body);
                let request_count = Arc::clone(&request_count);

                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let mut req = Vec::new();
                    loop {
                        let n = match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }

                    let this_request = request_count.fetch_add(1, Ordering::SeqCst);

                    if this_request == 0 {
                        let total_len = body.len();
                        let send_len = drop_after.min(total_len);
                        let headers = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            total_len.saturating_sub(1),
                            total_len,
                            total_len
                        );
                        if socket.write_all(headers.as_bytes()).await.is_err() {
                            return;
                        }
                        let _ = socket.write_all(&body[..send_len]).await;
                        let _ = socket.flush().await;
                    } else {
                        // Range header (if any) is ignored: reply 200 with
                        // the full body, starting at byte 0.
                        let headers = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        if socket.write_all(headers.as_bytes()).await.is_err() {
                            return;
                        }
                        let _ = socket.write_all(&body).await;
                        let _ = socket.flush().await;
                    }
                });
            }
        });

        (format!("http://{}", addr), handle)
    }

    #[tokio::test]
    async fn test_download_segment_resumes_after_mid_stream_drop() {
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 256) as u8).collect();
        let drop_after = 50_000usize;
        let (base_url, _server) = spawn_flaky_range_server(body.clone(), drop_after).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("out.mp4.part0");
        let segment = Segment {
            id: 0,
            start: 0,
            end: (body.len() - 1) as u64,
            size: body.len() as u64,
            path: path.clone(),
        };

        let client = Client::new();
        let (tx, mut rx) = mpsc::channel(100);
        let rx_task = tokio::spawn(async move {
            let mut last = None;
            while let Some(p) = rx.recv().await {
                last = Some(p);
            }
            last
        });

        let result = download_segment(
            &client,
            &base_url,
            &segment,
            &target_of(&segment),
            tx,
            3,
            Duration::from_millis(10),
            None,
        )
        .await;

        assert!(
            result.is_ok(),
            "expected the throttled-then-resumed segment to succeed: {:?}",
            result
        );

        let final_bytes = tokio::fs::read(&path).await.expect("read part file");
        assert_eq!(
            final_bytes.len(),
            body.len(),
            "part file must be byte-complete (no gap/overlap at the resume boundary)"
        );
        assert_eq!(
            final_bytes, body,
            "part file must be byte-identical to a clean, undropped download"
        );

        let last_progress = rx_task
            .await
            .expect("progress task")
            .expect("at least one progress update");
        assert_eq!(
            last_progress.downloaded_bytes,
            body.len() as u64,
            "progress must reach 100% of the segment, not regress or double-count on resume"
        );
    }

    #[tokio::test]
    async fn test_download_segment_happy_path_no_drop() {
        // drop_after >= body.len() means the first request is already served
        // in full — proves the resume path doesn't change first-attempt
        // (fresh-file, full-span) behaviour.
        let body: Vec<u8> = (0..20_000u32).map(|i| (i % 256) as u8).collect();
        let (base_url, _server) = spawn_flaky_range_server(body.clone(), body.len()).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("out.mp4.part0");
        let segment = Segment {
            id: 0,
            start: 0,
            end: (body.len() - 1) as u64,
            size: body.len() as u64,
            path: path.clone(),
        };

        let client = Client::new();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = download_segment(
            &client,
            &base_url,
            &segment,
            &target_of(&segment),
            tx,
            3,
            Duration::from_millis(10),
            None,
        )
        .await;
        assert!(result.is_ok());

        let final_bytes = tokio::fs::read(&path).await.expect("read part file");
        assert_eq!(
            final_bytes, body,
            "happy-path (no drop) output must be unchanged"
        );
    }

    #[tokio::test]
    async fn test_download_segment_fails_when_never_makes_progress() {
        // A listener that accepts and immediately closes every connection:
        // no bytes are ever written, so every attempt makes zero forward
        // progress. The retry budget must still exhaust and the segment must
        // fail — this is the genuine-unrecoverable path the engine's `break`
        // (which aborts the whole download) still relies on.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("out.mp4.part0");
        let segment = Segment {
            id: 0,
            start: 0,
            end: 999,
            size: 1000,
            path,
        };

        let client = Client::new();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = download_segment(
            &client,
            &format!("http://{}", addr),
            &segment,
            &target_of(&segment),
            tx,
            2,
            Duration::from_millis(5),
            None,
        )
        .await;

        assert!(
            result.is_err(),
            "a segment that never makes any forward progress must still fail after exhausting retries"
        );
        handle.abort();
    }

    /// Regression test for B-DL-001: PR #28's resume path appended any 2xx
    /// response onto the existing part file, including a `200 OK` from a
    /// server/proxy that ignored the `Range` header. That silently produced
    /// an oversized, corrupt part file with no error raised. The fix
    /// requires `206 Partial Content` to resume-append; a non-206 response
    /// on resume must truncate the stale partial and restart the segment
    /// fresh instead.
    #[tokio::test]
    async fn test_resume_restarts_when_server_ignores_range() {
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 256) as u8).collect();
        let drop_after = 50_000usize;
        let (base_url, _server) = spawn_range_ignoring_server(body.clone(), drop_after).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("out.mp4.part0");
        let segment = Segment {
            id: 0,
            start: 0,
            end: (body.len() - 1) as u64,
            size: body.len() as u64,
            path: path.clone(),
        };

        let client = Client::new();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = download_segment(
            &client,
            &base_url,
            &segment,
            &target_of(&segment),
            tx,
            3,
            Duration::from_millis(10),
            None,
        )
        .await;

        assert!(
            result.is_ok(),
            "expected the segment to recover by restarting fresh after the range-ignored resume: {:?}",
            result
        );

        let final_bytes = tokio::fs::read(&path).await.expect("read part file");
        assert_eq!(
            final_bytes.len(),
            body.len(),
            "part file must be exactly the segment size, not oversized from an appended full-body response"
        );
        assert_eq!(
            final_bytes, body,
            "part file must be byte-identical to the source body, not corrupt"
        );
    }

    /// Sends `206` headers for whatever range is asked, then never sends a
    /// single body byte — a dead connection that keeps the socket open.
    async fn spawn_stalling_range_server(
        total_len: usize,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 8192];
                    let mut req = Vec::new();
                    loop {
                        let n = match socket.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }

                    let headers = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                        total_len.saturating_sub(1),
                        total_len,
                        total_len
                    );
                    let _ = socket.write_all(headers.as_bytes()).await;
                    let _ = socket.flush().await;
                    // Keep the connection open but never send a body byte.
                    std::future::pending::<()>().await;
                });
            }
        });

        (format!("http://{}", addr), handle)
    }

    /// Stall-abort regression (master-audit finding 1's segmented half): with
    /// the blanket total client timeout gone, a segment whose connection goes
    /// dead must still be aborted within the `STALL_ABORT_TIMEOUT` window —
    /// the wait for bytes is bounded (I-1 spirit), it does not hang forever.
    /// Deliberately takes ~STALL_ABORT_TIMEOUT of wall clock — the bound
    /// itself is the property under test.
    #[tokio::test]
    async fn test_stalled_segment_read_aborts_within_bound() {
        let (base_url, _server) = spawn_stalling_range_server(64 * 1024).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let part_path = tmp.path().join("out.mp4.part0");
        let segment = Segment {
            id: 0,
            start: 0,
            end: 64 * 1024 - 1,
            size: 64 * 1024,
            path: part_path,
        };

        let client = Client::new();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let started = Instant::now();
        // retry_attempts = 0: a stalled attempt with zero forward progress
        // must fail out on the first abort instead of retrying (forward
        // progress would reset the budget, but no bytes ever arrive here).
        let result = download_segment(
            &client,
            &base_url,
            &segment,
            &target_of(&segment),
            tx,
            0,
            Duration::from_millis(5),
            None,
        )
        .await;
        let elapsed = started.elapsed();

        assert!(result.is_err(), "a stalled segment must fail, not hang");
        let msg = format!("{:#}", result.expect_err("checked is_err above"));
        assert!(
            msg.contains("stalled"),
            "error should say the segment stalled: {msg}"
        );
        assert!(
            elapsed < STALL_ABORT_TIMEOUT + Duration::from_secs(30),
            "stall abort must fire within a bounded window, took {:?}",
            elapsed
        );
    }

    /// Honors the range START but always stops `shortfall` bytes before the
    /// end of the file, with a matching `Content-Length` and a clean stream
    /// close — the "206 that is short but entirely self-consistent" case,
    /// which produces no transport error at all.
    async fn spawn_short_range_server(
        body: Vec<u8>,
        shortfall: usize,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let body = Arc::new(body);

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                let body = Arc::clone(&body);

                tokio::spawn(async move {
                    let Some(req) = read_request(&mut socket).await else {
                        return;
                    };
                    let start = requested_range_start(&req);

                    let last = body.len().saturating_sub(1 + shortfall);
                    let slice: &[u8] = if start > last {
                        &[]
                    } else {
                        &body[start..=last]
                    };

                    let headers = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        start,
                        start + slice.len().saturating_sub(1),
                        body.len(),
                        slice.len()
                    );
                    if socket.write_all(headers.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = socket.write_all(slice).await;
                    let _ = socket.flush().await;
                });
            }
        });

        (format!("http://{}", addr), handle)
    }

    /// Serves the requested range in full and records every `Range` header it
    /// received, so a test can assert on the exact range spec sent.
    async fn spawn_range_recording_server(
        body: Vec<u8>,
        seen: Arc<std::sync::Mutex<Vec<String>>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let body = Arc::new(body);

        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(x) => x,
                    Err(_) => break,
                };
                let body = Arc::clone(&body);
                let seen = Arc::clone(&seen);

                tokio::spawn(async move {
                    let Some(req) = read_request(&mut socket).await else {
                        return;
                    };
                    if let Some(spec) = req
                        .split("range:")
                        .nth(1)
                        .and_then(|rest| rest.lines().next())
                    {
                        seen.lock()
                            .expect("seen lock")
                            .push(spec.trim().to_string());
                    }

                    let start = requested_range_start(&req);
                    let slice: &[u8] = body.get(start..).unwrap_or(&[]);
                    let headers = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        start,
                        start + slice.len().saturating_sub(1),
                        body.len(),
                        slice.len()
                    );
                    if socket.write_all(headers.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = socket.write_all(slice).await;
                    let _ = socket.flush().await;
                });
            }
        });

        (format!("http://{}", addr), handle)
    }

    async fn read_request(socket: &mut tokio::net::TcpStream) -> Option<String> {
        let mut buf = [0u8; 8192];
        let mut req = Vec::new();
        loop {
            let n = match socket.read(&mut buf).await {
                Ok(0) | Err(_) => return None,
                Ok(n) => n,
            };
            req.extend_from_slice(&buf[..n]);
            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        Some(String::from_utf8_lossy(&req).to_ascii_lowercase())
    }

    fn requested_range_start(request: &str) -> usize {
        request
            .split("range: bytes=")
            .nth(1)
            .and_then(|rest| rest.split('-').next())
            .and_then(|start| start.trim().parse().ok())
            .unwrap_or(0)
    }

    /// The regression: a self-consistent short `206` ended the stream cleanly,
    /// so the attempt returned `Ok` and the engine merged a short part —
    /// shifting every following byte of the output with no error raised.
    #[tokio::test]
    async fn test_short_range_response_is_not_reported_complete() {
        let body: Vec<u8> = (0..40_000u32).map(|i| (i % 256) as u8).collect();
        let shortfall = 1_000usize;
        let (base_url, _server) = spawn_short_range_server(body.clone(), shortfall).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("out.mp4.part0");
        let segment = Segment {
            id: 0,
            start: 0,
            end: (body.len() - 1) as u64,
            size: body.len() as u64,
            path: path.clone(),
        };

        let client = Client::new();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = download_segment(
            &client,
            &base_url,
            &segment,
            &target_of(&segment),
            tx,
            2,
            Duration::from_millis(10),
            None,
        )
        .await;

        // The load-bearing assertion: success must mean a whole segment.
        if result.is_ok() {
            let written = tokio::fs::metadata(&path).await.expect("part file").len();
            assert_eq!(
                written, segment.size,
                "download_segment reported success with a short part file — \
                 the merge would silently shift every following byte"
            );
        }
        assert!(
            result.is_err(),
            "a server that never serves the last {shortfall} bytes must fail the segment"
        );
    }

    /// A single remaining byte must be requested as `bytes=X-X`. A bare
    /// `bytes=X` is not a valid range spec, and a lenient server reads it as
    /// open-ended and appends the rest of the file onto the part.
    #[tokio::test]
    async fn test_single_remaining_byte_uses_a_closed_range() {
        let body: Vec<u8> = (0..5_000u32).map(|i| (i % 256) as u8).collect();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (base_url, _server) =
            spawn_range_recording_server(body.clone(), Arc::clone(&seen)).await;

        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("out.mp4.part0");
        // Everything but the final byte is already on disk.
        tokio::fs::write(&path, &body[..body.len() - 1])
            .await
            .expect("seed part file");

        let segment = Segment {
            id: 0,
            start: 0,
            end: (body.len() - 1) as u64,
            size: body.len() as u64,
            path: path.clone(),
        };

        let client = Client::new();
        let (tx, mut rx) = mpsc::channel(100);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        download_segment_attempt(
            &client,
            &base_url,
            &segment,
            &target_of(&segment),
            &tx,
            None,
        )
        .await
        .expect("the last byte must be fetchable");

        let last_byte = (body.len() - 1) as u64;
        let specs = seen.lock().expect("seen lock").clone();
        assert_eq!(
            specs,
            vec![format!("bytes={last_byte}-{last_byte}")],
            "a one-byte remainder must be a closed range"
        );

        let written = tokio::fs::read(&path).await.expect("read part file");
        assert_eq!(written, body, "part file must match the source exactly");
    }
}

#[cfg(test)]
mod throttle_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    /// `None` serves the range in full; `Some((head, cut))` is described below.
    type Reply = Option<(&'static str, Option<usize>)>;

    /// Answers request N with `script(N)`: `None` serves the requested range
    /// in full, `Some((head, cut))` sends `head` and then, if `cut` is set,
    /// that many body bytes before dropping the connection. Records the start
    /// of every requested range.
    async fn spawn_scripted_server(
        body: Vec<u8>,
        script: fn(usize) -> Reply,
    ) -> (String, Arc<Mutex<Vec<usize>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}/f", listener.local_addr().expect("addr"));
        let starts = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&starts);
        tokio::spawn(async move {
            let mut n = 0;
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(k) => req.extend_from_slice(&buf[..k]),
                    }
                }
                let start = String::from_utf8_lossy(&req)
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(str::to_owned)
                    })
                    .and_then(|r| r.split('-').next()?.parse::<usize>().ok())
                    .unwrap_or(0);
                seen.lock().unwrap().push(start);
                let rest = &body[start..];
                let ranged = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len() - 1,
                    body.len(),
                    rest.len()
                );
                match script(n) {
                    None => {
                        let _ = socket.write_all(ranged.as_bytes()).await;
                        let _ = socket.write_all(rest).await;
                    }
                    Some(("", Some(cut))) => {
                        let _ = socket.write_all(ranged.as_bytes()).await;
                        let _ = socket.write_all(&rest[..cut]).await;
                    }
                    Some((head, _)) => {
                        let _ = socket.write_all(head.as_bytes()).await;
                    }
                }
                let _ = socket.flush().await;
                n += 1;
            }
        });
        (url, starts)
    }

    fn whole_file(path: PathBuf, len: usize) -> Segment {
        Segment {
            id: 0,
            start: 0,
            end: len as u64 - 1,
            size: len as u64,
            path,
        }
    }

    async fn fetch(url: &str, segment: &Segment) -> Result<()> {
        let (tx, mut rx) = mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        download_segment(
            &Client::new(),
            url,
            segment,
            &target_of(segment),
            tx,
            3,
            Duration::from_millis(1),
            None,
        )
        .await
    }

    /// AUD-03: a 429 while resuming used to take the "Range not honored"
    /// branch and truncate the part; now the bytes are kept and the retry
    /// waits for `Retry-After`.
    #[tokio::test]
    async fn a_throttled_resume_keeps_its_bytes_and_waits_as_asked() {
        let body: Vec<u8> = (0..65_536u32).map(|i| (i % 251) as u8).collect();
        let (url, starts) = spawn_scripted_server(body.clone(), |n| match n {
            0 => Some(("", Some(10_000))),
            1 => Some((
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                None,
            )),
            _ => None,
        })
        .await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let segment = whole_file(tmp.path().join("f.part0"), body.len());

        let began = Instant::now();
        fetch(&url, &segment).await.expect("download");

        assert!(
            began.elapsed() >= Duration::from_secs(1),
            "Retry-After honoured"
        );
        assert_eq!(
            *starts.lock().unwrap(),
            vec![0, 10_000, 10_000],
            "resumed, not restarted"
        );
        assert_eq!(std::fs::read(&segment.path).expect("part"), body);
    }

    #[tokio::test]
    async fn a_wait_longer_than_the_cap_fails_instead_of_retrying_early() {
        let body = vec![7u8; 4096];
        let (url, starts) = spawn_scripted_server(body.clone(), |_| {
            Some((
                "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 3600\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                None,
            ))
        })
        .await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let segment = whole_file(tmp.path().join("f.part0"), body.len());

        let err = fetch(&url, &segment).await.expect_err("too long a wait");

        assert!(
            format!("{err:#}").contains("asked to wait 3600 s"),
            "{err:#}"
        );
        assert_eq!(starts.lock().unwrap().len(), 1, "no early retry");
    }

    #[test]
    fn retry_after_reads_seconds_and_http_dates() {
        let header = |v: &str| {
            let mut h = reqwest::header::HeaderMap::new();
            h.insert(reqwest::header::RETRY_AFTER, v.parse().unwrap());
            retry_after(&h)
        };
        assert_eq!(header("120"), Some(Duration::from_secs(120)));
        let soon = (chrono::Utc::now() + chrono::Duration::seconds(30))
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        let wait = header(&soon).expect("HTTP-date");
        assert!((25..=30).contains(&wait.as_secs()), "{wait:?} from {soon}");
        assert_eq!(
            header("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(Duration::ZERO)
        );
        assert_eq!(header("soon"), None);
        assert_eq!(retry_after(&reqwest::header::HeaderMap::new()), None);
    }
}

/// S-2: a ranged reply is checked before any of it is written. Each test
/// asks for the second quarter of a file and looks at exactly those bytes.
#[cfg(test)]
mod range_integrity_tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    const TOTAL: usize = 4000;
    const START: u64 = 1000;
    const END: u64 = 1999;

    fn body() -> Vec<u8> {
        (0..TOTAL as u32).map(|i| (i * 7 % 251) as u8).collect()
    }

    /// The honest reply to a request starting at `start`: the rest of the
    /// asked range, or only its first `cut` bytes before the connection drops.
    fn honest(start: u64, cut: Option<usize>) -> Vec<u8> {
        let rest = &body()[start as usize..=END as usize];
        let mut reply = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{END}/{TOTAL}\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            rest.len()
        )
        .into_bytes();
        reply.extend(&rest[..cut.unwrap_or(rest.len())]);
        reply
    }

    /// `head` (status line and headers) followed by `data`.
    fn reply(head: &str, data: &[u8]) -> Vec<u8> {
        let mut reply = format!(
            "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            data.len()
        )
        .into_bytes();
        reply.extend(data);
        reply
    }

    /// Answers request N with `script(N, range start)`; records the starts.
    async fn serve(script: fn(usize, u64) -> Vec<u8>) -> (String, Arc<Mutex<Vec<u64>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}/f", listener.local_addr().expect("addr"));
        let starts = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&starts);
        tokio::spawn(async move {
            let mut n = 0;
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(k) => req.extend_from_slice(&buf[..k]),
                    }
                }
                let start = String::from_utf8_lossy(&req)
                    .to_ascii_lowercase()
                    .split("range: bytes=")
                    .nth(1)
                    .and_then(|r| r.split('-').next()?.parse::<u64>().ok())
                    .unwrap_or(0);
                seen.lock().unwrap().push(start);
                let _ = socket.write_all(&script(n, start)).await;
                let _ = socket.flush().await;
                n += 1;
            }
        });
        (url, starts)
    }

    /// Download bytes `START..=END` into a zero-filled file of `TOTAL` bytes;
    /// the result, and what the file then holds in that range.
    async fn fetch(url: &str) -> (Result<()>, Vec<u8>, u64) {
        let (result, on_disk, written) = fetch_range(url, START, END, None).await;
        (
            result,
            on_disk[START as usize..=END as usize].to_vec(),
            written,
        )
    }

    /// The same for bytes `start..=end`, sending `if_range`; the whole file.
    async fn fetch_range(
        url: &str,
        start: u64,
        end: u64,
        if_range: Option<&str>,
    ) -> (Result<()>, Vec<u8>, u64) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("download");
        std::fs::write(&file, vec![0u8; TOTAL]).expect("download file");
        let segment = Segment {
            id: 1,
            start,
            end,
            size: end - start + 1,
            path: tmp.path().join("unused"),
        };
        let target = SegmentTarget {
            file: file.clone(),
            written: Arc::new(AtomicU64::new(0)),
            total: TOTAL as u64,
        };
        let (tx, mut rx) = mpsc::channel(64);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let result = download_segment(
            &Client::new(),
            url,
            &segment,
            &target,
            tx,
            2,
            Duration::from_millis(1),
            if_range,
        )
        .await;
        let on_disk = std::fs::read(&file).expect("download file");
        assert_eq!(on_disk.len(), TOTAL, "the file keeps its length");
        assert!(
            on_disk[..start as usize].iter().all(|b| *b == 0)
                && on_disk[end as usize + 1..].iter().all(|b| *b == 0),
            "bytes outside the segment were written"
        );
        (result, on_disk, target.written())
    }

    /// An honest `206` for `start..=end`, with `extra` header lines.
    fn ranged(start: u64, end: u64, extra: &str) -> Vec<u8> {
        reply(
            &format!("206 Partial Content\r\nContent-Range: bytes {start}-{end}/{TOTAL}{extra}"),
            &body()[start as usize..=end as usize],
        )
    }

    fn wanted() -> Vec<u8> {
        body()[START as usize..=END as usize].to_vec()
    }

    /// Every reply that isn't the range asked for leaves the file untouched
    /// and fails the segment, however often it is retried.
    #[tokio::test]
    async fn a_reply_that_is_not_the_range_asked_for_is_never_written() {
        type Reply = fn(usize, u64) -> Vec<u8>;
        let liars: [(&str, Reply); 8] = [
            ("no range named", |_, _| {
                reply("206 Partial Content", &body()[1000..2000])
            }),
            ("another range", |_, _| {
                reply(
                    "206 Partial Content\r\nContent-Range: bytes 0-999/4000",
                    &body()[..1000],
                )
            }),
            ("the whole file", |_, _| reply("200 OK", &body())),
            ("more than asked", |_, _| {
                reply(
                    "206 Partial Content\r\nContent-Range: bytes 1000-2999/4000",
                    &body()[1000..3000],
                )
            }),
            ("not a range", |_, _| {
                reply(
                    "206 Partial Content\r\nContent-Range: bytes garbage",
                    &body()[1000..2000],
                )
            }),
            ("an unsatisfied range", |_, _| {
                reply(
                    "206 Partial Content\r\nContent-Range: bytes */4000",
                    &body()[1000..2000],
                )
            }),
            ("a backwards range", |_, _| {
                reply(
                    "206 Partial Content\r\nContent-Range: bytes 1999-1000/4000",
                    &body()[1000..2000],
                )
            }),
            ("another unit", |_, _| {
                reply(
                    "206 Partial Content\r\nContent-Range: items 1000-1999/4000",
                    &body()[1000..2000],
                )
            }),
        ];
        for (what, script) in liars {
            let (url, starts) = serve(script).await;
            let (result, on_disk, written) = fetch(&url).await;
            assert!(result.is_err(), "{what}: accepted");
            assert!(on_disk.iter().all(|b| *b == 0), "{what}: written");
            assert_eq!(written, 0, "{what}: counted as written");
            assert_eq!(*starts.lock().unwrap(), vec![START; 3], "{what}: retries");
        }
    }

    /// The silent-corruption case: a whole-file reply cut short, then an
    /// honest server. The first reply's bytes used to be kept and resumed
    /// after, leaving the start of the file inside this segment.
    #[tokio::test]
    async fn a_cut_whole_file_reply_cannot_be_resumed_into_a_mixed_segment() {
        let (url, starts) = serve(|n, start| match n {
            0 => {
                let mut cut = reply("200 OK", &body());
                cut.truncate(cut.len() - 3500);
                cut
            }
            _ => honest(start, None),
        })
        .await;
        let (result, on_disk, written) = fetch(&url).await;
        result.expect("the honest reply completes the segment");
        assert_eq!(on_disk, wanted(), "exactly the bytes asked for");
        assert_eq!(written, END - START + 1);
        assert_eq!(*starts.lock().unwrap(), vec![START, START]);
    }

    /// A file of another length is another file: stop, and don't retry.
    #[tokio::test]
    async fn a_reply_describing_another_file_length_stops_the_download() {
        let (url, starts) = serve(|_, _| {
            reply(
                "206 Partial Content\r\nContent-Range: bytes 1000-1999/5000",
                &body()[1000..2000],
            )
        })
        .await;
        let (result, on_disk, _) = fetch(&url).await;
        let err = result.expect_err("another file");
        assert!(err.is::<RemoteChanged>(), "{err:#}");
        assert!(on_disk.iter().all(|b| *b == 0));
        assert_eq!(starts.lock().unwrap().len(), 1, "not retried");
    }

    /// A server error while resuming keeps what is already here (it used to
    /// start the segment over), and a short honest range is resumed.
    #[tokio::test]
    async fn a_server_error_while_resuming_keeps_the_bytes_already_written() {
        let (url, starts) = serve(|n, start| match n {
            0 => honest(start, Some(300)),
            1 => reply("500 Internal Server Error", b""),
            2 => reply(
                "206 Partial Content\r\nContent-Range: bytes 1300-1499/4000",
                &body()[1300..1500],
            ),
            _ => honest(start, None),
        })
        .await;
        let (result, on_disk, _) = fetch(&url).await;
        result.expect("download");
        assert_eq!(on_disk, wanted());
        assert_eq!(*starts.lock().unwrap(), vec![1000, 1300, 1300, 1500]);
    }

    /// A `200` is the whole file from byte 0. It may only become the file
    /// where the whole file was asked for and the reply is that long: an
    /// error page sent as `200`, or another version, must not start it.
    #[tokio::test]
    async fn a_whole_reply_is_used_only_as_the_whole_file() {
        const LAST: u64 = TOTAL as u64 - 1;

        // The file itself, in full, where all of it was asked for.
        let (url, _) = serve(|_, _| reply("200 OK", &body())).await;
        let (result, on_disk, _) = fetch_range(&url, 0, LAST, None).await;
        result.expect("the whole file is the range asked for");
        assert_eq!(on_disk, body());

        // A page instead of the file, then the file: nothing of the page.
        let (url, starts) = serve(|n, start| match n {
            0 => reply("200 OK\r\nContent-Type: text/html", b"<html>sign in</html>"),
            _ => ranged(start, LAST, ""),
        })
        .await;
        let (result, on_disk, _) = fetch_range(&url, 0, LAST, None).await;
        result.expect("the honest reply completes the download");
        assert_eq!(on_disk, body(), "the page became part of the file");
        assert_eq!(*starts.lock().unwrap(), vec![0, 0]);

        // The whole file where only its first part was asked for, and a
        // whole reply that doesn't say how long it is: neither is written.
        type Reply = fn(usize, u64) -> Vec<u8>;
        let refused: [(&str, u64, Reply); 2] = [
            ("more than the part", 999, |_, _| reply("200 OK", &body())),
            ("of unknown length", LAST, |_, _| {
                let mut chunked =
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
                        .to_vec();
                chunked.extend(format!("{TOTAL:x}\r\n").as_bytes());
                chunked.extend(body());
                chunked.extend(b"\r\n0\r\n\r\n");
                chunked
            }),
        ];
        for (what, end, script) in refused {
            let (url, starts) = serve(script).await;
            let (result, on_disk, written) = fetch_range(&url, 0, end, None).await;
            assert!(result.is_err(), "{what}: accepted");
            assert!(on_disk.iter().all(|b| *b == 0), "{what}: written");
            assert_eq!(written, 0, "{what}: counted as written");
            assert_eq!(*starts.lock().unwrap(), vec![0; 3], "{what}: retries");
        }
    }

    /// A server that ignores `If-Range` answers a replaced file with a range
    /// of the new one. The validator it names gives that away.
    #[tokio::test]
    async fn a_range_of_another_version_stops_the_download() {
        let (url, starts) = serve(|_, start| ranged(start, END, "\r\nETag: \"v2\"")).await;
        let (result, on_disk, written) = fetch_range(&url, START, END, Some("\"v1\"")).await;
        let error = result.expect_err("a range of another version was accepted");
        assert!(error.is::<RemoteChanged>(), "{error:#}");
        assert!(on_disk.iter().all(|b| *b == 0), "its bytes were written");
        assert_eq!(written, 0);
        assert_eq!(starts.lock().unwrap().len(), 1, "it was asked for again");

        // The same version, and a reply that names none, are used.
        for extra in ["\r\nETag: \"v1\"", ""] {
            let script: fn(usize, u64) -> Vec<u8> = if extra.is_empty() {
                |_, start| ranged(start, END, "")
            } else {
                |_, start| ranged(start, END, "\r\nETag: \"v1\"")
            };
            let (url, _) = serve(script).await;
            let (result, on_disk, _) = fetch_range(&url, START, END, Some("\"v1\"")).await;
            result.expect("the same version");
            assert_eq!(on_disk[START as usize..=END as usize], wanted()[..]);
        }
    }

    /// A download file that can't be opened is not a reason to ask the
    /// server again.
    #[tokio::test]
    async fn a_file_that_cannot_be_written_is_not_retried() {
        let (url, starts) = serve(|_, start| honest(start, None)).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let segment = Segment {
            id: 1,
            start: START,
            end: END,
            size: END - START + 1,
            path: tmp.path().join("unused"),
        };
        let target = SegmentTarget {
            file: tmp.path().join("gone").join("download"),
            written: Arc::new(AtomicU64::new(0)),
            total: TOTAL as u64,
        };
        let (tx, _rx) = mpsc::channel(64);
        let result = download_segment(
            &Client::new(),
            &url,
            &segment,
            &target,
            tx,
            2,
            Duration::from_millis(1),
            None,
        )
        .await;
        let error = result.expect_err("there is no file to write");
        assert!(error.is::<std::io::Error>(), "{error:#}");
        assert_eq!(starts.lock().unwrap().len(), 1);
    }

    /// A file error that may pass is retried like a dropped connection.
    /// (Opening a folder for writing is such an error on Unix only.)
    #[tokio::test]
    #[cfg(unix)]
    async fn a_file_error_that_may_pass_is_retried() {
        let (url, starts) = serve(|_, start| honest(start, None)).await;
        let tmp = tempfile::tempdir().expect("tempdir");
        let segment = Segment {
            id: 1,
            start: START,
            end: END,
            size: END - START + 1,
            path: tmp.path().join("unused"),
        };
        let target = SegmentTarget {
            file: tmp.path().to_path_buf(),
            written: Arc::new(AtomicU64::new(0)),
            total: TOTAL as u64,
        };
        let (tx, _rx) = mpsc::channel(64);
        let result = download_segment(
            &Client::new(),
            &url,
            &segment,
            &target,
            tx,
            2,
            Duration::from_millis(1),
            None,
        )
        .await;
        let error = result.expect_err("a folder is not a file");
        assert!(error.is::<std::io::Error>(), "{error:#}");
        assert_eq!(starts.lock().unwrap().len(), 3);
    }

    #[test]
    #[cfg(unix)]
    fn only_a_lasting_file_error_ends_a_segment_without_a_retry() {
        let os = std::io::Error::from_raw_os_error;
        for code in [libc::ENOSPC, libc::EDQUOT, libc::EACCES, libc::EROFS] {
            assert!(lasting(&os(code)), "{}", os(code));
        }
        for code in [libc::EMFILE, libc::EIO, libc::EINTR] {
            assert!(!lasting(&os(code)), "{}", os(code));
        }
    }

    /// One reset late in a long segment is retried like an early one, a
    /// connection that keeps delivering keeps its time, and a host that
    /// trickles and drops forever runs out of it.
    #[test]
    fn the_retry_clock_runs_only_while_nothing_real_arrives() {
        let seconds = Duration::from_secs;
        let start = Instant::now();
        let mut clock = None;
        // The first failure, however long the segment has run.
        assert_eq!(failing_for(&mut clock, start, 5_000), Duration::ZERO);
        // Less than the reset amount since: still the same stretch.
        let little = 5_000 + RETRY_CLOCK_RESET_BYTES - 1;
        assert_eq!(
            failing_for(&mut clock, start + seconds(200), little),
            seconds(200)
        );
        // Real progress since: a new stretch.
        let more = 5_000 + RETRY_CLOCK_RESET_BYTES;
        assert_eq!(
            failing_for(&mut clock, start + seconds(250), more),
            Duration::ZERO
        );
        let stuck = failing_for(
            &mut clock,
            start + seconds(250) + MAX_SEGMENT_RETRY_WALL_CLOCK,
            more + 10,
        );
        assert!(stuck >= MAX_SEGMENT_RETRY_WALL_CLOCK);
        // Bytes that were thrown away are not progress.
        assert!(failing_for(&mut clock, start + seconds(900), 0) >= MAX_SEGMENT_RETRY_WALL_CLOCK);
    }

    #[test]
    fn content_range_is_read_strictly() {
        assert_eq!(parse_content_range("bytes 0-0/1"), Some((0, 0, Some(1))));
        assert_eq!(parse_content_range(" Bytes 5-9/* "), Some((5, 9, None)));
        for bad in [
            "",
            "bytes",
            "bytes 5-9",
            "bytes 5-/10",
            "bytes -9/10",
            "bytes 9-5/10",
            "bytes 5-9/9",
            "bytes 5-9/x",
            "bytes +5-9/10",
            "bytes 5-9/10/11",
            "bytes */10",
            "bytes 5-9/18446744073709551616",
            "none 5-9/10",
        ] {
            assert_eq!(parse_content_range(bad), None, "{bad:?}");
        }
    }

    proptest::proptest! {
        /// Whatever a server sends, only a reply for exactly the range asked
        /// (or a shorter one from its start) of a file this long is usable.
        #[test]
        fn only_the_range_asked_for_is_usable(
            first in 0u64..3000, last in 0u64..3000, length in 0u64..3000,
            start in 0u64..3000, end in 0u64..3000, total in 1u64..3000,
            // Independent draws almost never agree, so make them agree often.
            same_first in proptest::bool::ANY, same_length in proptest::bool::ANY,
        ) {
            let first = if same_first { start } else { first };
            let length = if same_length { total } else { length };
            let value = reqwest::header::HeaderValue::from_str(&format!(
                "bytes {first}-{last}/{length}"
            ))
            .unwrap();
            let verdict = range_reply(
                reqwest::StatusCode::PARTIAL_CONTENT,
                Some(&value),
                None,
                start,
                end,
                total,
            );
            let exact = first <= last && last < length && length == total
                && first == start && last <= end;
            proptest::prop_assert_eq!(verdict == RangeReply::Usable, exact);
        }

        #[test]
        fn content_range_parsing_never_panics(value in "\\PC{0,40}") {
            let _ = parse_content_range(&value);
        }
    }
}
