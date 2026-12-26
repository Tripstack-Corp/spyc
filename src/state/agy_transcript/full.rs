//! `transcript_full.jsonl`, where the text that agy cuts short in
//! `transcript.jsonl` is whole, found by its record's `step_index`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::path::Path;

use super::{is_rendered_record, open_regular_file, record_time, tool_call_label};
use crate::state::MAX_HYDRATION_BYTES;

/// Maximum trailing bytes of `transcript_full.jsonl` scanned backward when hydrating truncated steps.
pub(super) const MAX_FULL_SCAN_BYTES: u64 = 64 * 1024 * 1024;
/// Chunk size for the reverse `transcript_full.jsonl` scanner.
const BACKWARD_CHUNK_BYTES: usize = 64 * 1024;
/// Leading bytes kept of a line too large to hydrate: enough for
/// `extract_leading_step` to read its `"step_index"`.
const OVERSIZE_HEAD_BYTES: usize = 128;
/// How far below the smallest needed step the backward scan reads before it
/// stops. Agy can write a step after a higher one (a planner response after the
/// tool step it started); in real transcripts the inversion spans one or two steps.
pub(super) const STEP_ORDER_SLACK: u64 = 8;

/// Lightweight projection of one hydrated record from `transcript_full.jsonl` so
/// multi-megabyte tool-call arguments are dropped as soon as the step is parsed.
pub(super) struct HydratedRecord {
    pub(super) content: Option<String>,
    /// For `^a t`; within the same hydration budget as the rest.
    pub(super) thinking: Option<String>,
    pub(super) tool_labels: Option<Vec<String>>,
    pub(super) media: Option<Vec<serde_json::Value>>,
    pub(super) timestamp: Option<String>,
}

impl HydratedRecord {
    fn from_value(val: &serde_json::Value, show_tool_calls: bool) -> Self {
        Self {
            content: val["content"].as_str().map(str::to_owned),
            thinking: val["thinking"].as_str().map(str::to_owned),
            tool_labels: show_tool_calls
                .then(|| {
                    val["tool_calls"]
                        .as_array()
                        .map(|calls| calls.iter().map(tool_call_label).collect())
                })
                .flatten(),
            media: val["media"].as_array().cloned(),
            timestamp: record_time(val).map(str::to_owned),
        }
    }
}

#[cfg(test)]
std::thread_local! {
    pub(super) static FULL_LOAD_COUNTS: std::cell::Cell<(usize, usize, usize)> = const { std::cell::Cell::new((0, 0, 0)) };
}

/// Extract the leading `"step_index": N` field from an Agy JSONL record without
/// parsing the full JSON object. Agy records emit `"step_index"` as the first
/// field of each line, so only the opening key is checked and a multi-megabyte
/// payload is never parsed unless its step is needed.
fn extract_leading_step(line: &str) -> Option<u64> {
    let after_brace = line.trim_start().strip_prefix('{')?.trim_start();
    let after_key = after_brace.strip_prefix("\"step_index\"")?.trim_start();
    let after_colon = after_key.strip_prefix(':')?.trim_start();
    let digits_len = after_colon.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    after_colon[..digits_len].parse::<u64>().ok()
}

/// The records of the steps `needed` in the last `scan_window` bytes of the full
/// file beside `compact_path`.
pub(super) fn load_full_records(
    compact_path: &Path,
    needed: &HashSet<u64>,
    show_tool_calls: bool,
    scan_window: u64,
) -> HashMap<u64, HydratedRecord> {
    #[cfg(test)]
    FULL_LOAD_COUNTS.with(|c| c.set((0, 0, 0)));
    if needed.is_empty() {
        return HashMap::new();
    }
    FullRecords::beside(compact_path)
        .map_or_default(|mut full| full.load(needed, 0, show_tool_calls, scan_window, &|| true))
}

/// The full file, read from its end as a view goes back through the
/// conversation: each [`Self::load`] goes on where the last one left off.
pub(super) struct FullRecords {
    file: File,
    /// Its length when it was opened.
    len: u64,
    /// Where the lines that a load may still want end.
    end: u64,
}

impl FullRecords {
    /// The one beside `compact_path`, if there is one to read.
    pub(super) fn beside(compact_path: &Path) -> Option<Self> {
        let file = open_regular_file(&compact_path.with_file_name("transcript_full.jsonl"))?;
        let len = file.metadata().ok()?.len();
        Some(Self {
            file,
            len,
            end: len,
        })
    }

    /// The records of the steps `needed`, up to [`MAX_HYDRATION_BYTES`] of
    /// them, looking only in the last `window` bytes of the file and only while
    /// `open`. `lowest` is the lowest step of the records they are for: the next
    /// load, for those above, wants no step more than [`STEP_ORDER_SLACK`] over
    /// it.
    pub(super) fn load(
        &mut self,
        needed: &HashSet<u64>,
        lowest: u64,
        show_tool_calls: bool,
        window: u64,
        open: &dyn Fn() -> bool,
    ) -> HashMap<u64, HydratedRecord> {
        #[cfg(test)]
        FULL_LOAD_COUNTS.with(|c| c.set((0, 0, 0)));
        let mut scan = Scan {
            remaining: needed.iter().copied().collect(),
            show_tool_calls,
            hydrated_bytes: 0,
            found: HashMap::new(),
            wanted_below: lowest.saturating_add(STEP_ORDER_SLACK),
            line_end: self.end,
            next_end: None,
        };
        if !scan.remaining.is_empty() {
            scan.read_back(&mut self.file, self.len.saturating_sub(window), open);
            self.end = scan.next_end.unwrap_or(scan.line_end);
        }
        scan.found
    }
}

/// Accumulates trailing chunks of a JSONL line while scanning backward from the
/// end of `transcript_full.jsonl`. A line over `MAX_HYDRATION_BYTES` can't
/// be hydrated, so it is marked `oversize` and only its first
/// `OVERSIZE_HEAD_BYTES` are kept, for `extract_leading_step`.
struct BackwardLineBuffer {
    parts: Vec<Vec<u8>>,
    total_len: usize,
    oversize: bool,
}

impl BackwardLineBuffer {
    const fn new() -> Self {
        Self {
            parts: Vec::new(),
            total_len: 0,
            oversize: false,
        }
    }

    const fn is_empty(&self) -> bool {
        self.total_len == 0 && !self.oversize
    }

    fn prepend(&mut self, slice: &[u8]) {
        if slice.is_empty() {
            return;
        }
        if self.oversize || self.total_len + slice.len() > MAX_HYDRATION_BYTES {
            // A chunk boundary can fall inside `{"step_index":NNN`, so the head is
            // `slice` followed by what was kept: `slice` alone can read as a lower step.
            let mut head = Vec::with_capacity(OVERSIZE_HEAD_BYTES);
            for part in std::iter::once(slice).chain(self.parts.iter().rev().map(Vec::as_slice)) {
                let room = OVERSIZE_HEAD_BYTES - head.len();
                head.extend_from_slice(&part[..part.len().min(room)]);
            }
            self.oversize = true;
            self.total_len = head.len();
            self.parts = vec![head];
        } else {
            self.parts.push(slice.to_vec());
            self.total_len += slice.len();
        }
    }

    fn take(&mut self) -> (Vec<u8>, bool) {
        let oversize = self.oversize;
        self.oversize = false;
        let total = std::mem::take(&mut self.total_len);
        if self.parts.len() <= 1 {
            return (self.parts.pop().unwrap_or_default(), oversize);
        }
        let mut out = Vec::with_capacity(total);
        for part in self.parts.drain(..).rev() {
            out.extend_from_slice(&part);
        }
        (out, oversize)
    }
}

/// One load's way up the full file, in 64 KiB chunks.
struct Scan {
    /// The steps not found yet.
    remaining: BTreeSet<u64>,
    show_tool_calls: bool,
    hydrated_bytes: usize,
    found: HashMap<u64, HydratedRecord>,
    /// The next load may want a step under this one.
    wanted_below: u64,
    /// Where the line to look at next ends.
    line_end: u64,
    /// Where the next load begins, once a line that it may want was passed.
    next_end: Option<u64>,
}

impl Scan {
    /// Look at the lines above `line_end` until every step is found, none can be
    /// any more, or `floor` is reached.
    fn read_back(&mut self, file: &mut File, floor: u64, open: &dyn Fn() -> bool) {
        let mut pos = self.line_end;
        let mut chunk_buf = vec![0u8; BACKWARD_CHUNK_BYTES];
        let mut line_buf = BackwardLineBuffer::new();
        while pos > floor && !self.remaining.is_empty() {
            let read_len = ((pos - floor) as usize).min(BACKWARD_CHUNK_BYTES);
            pos -= read_len as u64;
            if !open()
                || file.seek(SeekFrom::Start(pos)).is_err()
                || file.read_exact(&mut chunk_buf[..read_len]).is_err()
            {
                return;
            }
            #[cfg(test)]
            FULL_LOAD_COUNTS.with(|c| {
                let (lines, parsed, bytes) = c.get();
                c.set((lines, parsed, bytes + read_len));
            });
            let chunk = &chunk_buf[..read_len];
            let mut end = chunk.len();
            for i in (0..chunk.len()).rev() {
                if chunk[i] == b'\n' {
                    line_buf.prepend(&chunk[i + 1..end]);
                    end = i;
                    let (raw_line, oversize) = line_buf.take();
                    let look = self.inspect(&raw_line, oversize);
                    self.line_end = pos + i as u64;
                    if look.is_break() {
                        return;
                    }
                }
            }
            line_buf.prepend(&chunk[..end]);
        }
        if !line_buf.is_empty() && !self.remaining.is_empty() {
            let (raw_line, oversize) = line_buf.take();
            let _ = self.inspect(&raw_line, oversize);
            // One that `floor` cuts is whole for a load that goes further up.
            if pos == 0 {
                self.line_end = 0;
            }
        }
    }

    /// Take in the line that ends at `line_end` if its step is needed. Breaks
    /// when no line above it can matter.
    fn inspect(&mut self, raw: &[u8], oversize: bool) -> ControlFlow<()> {
        let trimmed_bytes = raw.trim_ascii();
        if trimmed_bytes.is_empty() {
            return ControlFlow::Continue(());
        }
        #[cfg(test)]
        FULL_LOAD_COUNTS.with(|c| {
            let (lines, parsed, bytes) = c.get();
            c.set((lines + 1, parsed, bytes));
        });
        let Some(&min_needed) = self.remaining.first() else {
            return ControlFlow::Break(());
        };
        let text = String::from_utf8_lossy(trimmed_bytes);
        let Some(candidate_step) = extract_leading_step(&text) else {
            return ControlFlow::Continue(());
        };
        if !self.remaining.contains(&candidate_step) {
            if candidate_step < self.wanted_below {
                self.next_end.get_or_insert(self.line_end);
            }
            return if candidate_step.saturating_add(STEP_ORDER_SLACK) < min_needed {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            };
        }
        if oversize || self.hydrated_bytes.saturating_add(text.len()) > MAX_HYDRATION_BYTES {
            self.remaining.remove(&candidate_step);
            return if self.remaining.is_empty() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            };
        }
        #[cfg(test)]
        FULL_LOAD_COUNTS.with(|c| {
            let (lines, parsed, bytes) = c.get();
            c.set((lines, parsed + 1, bytes));
        });
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
            return ControlFlow::Continue(());
        };
        if is_rendered_record(&val)
            && val["step_index"].as_u64() == Some(candidate_step)
            && self.remaining.remove(&candidate_step)
        {
            self.hydrated_bytes = self.hydrated_bytes.saturating_add(text.len());
            self.found.insert(
                candidate_step,
                HydratedRecord::from_value(&val, self.show_tool_calls),
            );
            if self.remaining.is_empty() || self.hydrated_bytes >= MAX_HYDRATION_BYTES {
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
}
