//! Timings from selecting a conversation to its first drawn frame.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

/// One conversation switch in progress.
#[derive(Debug, Clone)]
pub struct Open {
    pub session: String,
    pub cached: bool,
    pub selected: Instant,
    /// The newest page's frame arrived (the last one, when tool-only pages were skipped).
    pub received: Option<Instant>,
    /// Rows decoded and Markdown parsed, off the UI thread.
    pub decoded: Option<Instant>,
    /// The thread was in the UI state.
    pub applied: Option<Instant>,
    pub pages: u32,
    pub rows: usize,
    pub frame_bytes: usize,
}

impl Open {
    pub fn new(session: &str, cached: bool) -> Self {
        Self {
            session: session.to_string(),
            cached,
            selected: Instant::now(),
            received: None,
            decoded: None,
            applied: None,
            pages: 0,
            rows: 0,
            frame_bytes: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Record {
    pub session: String,
    pub cached: bool,
    pub ok: bool,
    pub fetch_ms: f64,
    pub decode_ms: f64,
    pub apply_ms: f64,
    pub draw_ms: f64,
    pub pages: u32,
    pub rows: usize,
    pub frame_bytes: usize,
}

fn ms(from: Instant, to: Option<Instant>) -> f64 {
    to.map_or(f64::NAN, |t| t.duration_since(from).as_secs_f64() * 1000.0)
}

impl Record {
    pub fn finish(open: &Open, drawn: Option<Instant>) -> Self {
        Self {
            session: open.session.clone(),
            cached: open.cached,
            ok: drawn.is_some(),
            fetch_ms: ms(open.selected, open.received),
            decode_ms: ms(open.selected, open.decoded),
            apply_ms: ms(open.selected, open.applied),
            draw_ms: ms(open.selected, drawn),
            pages: open.pages,
            rows: open.rows,
            frame_bytes: open.frame_bytes,
        }
    }

    pub fn line(&self) -> String {
        format!(
            "open session={} cache={} ok={} fetch_ms={:.1} decode_ms={:.1} apply_ms={:.1} first_draw_ms={:.1} pages={} rows={} bytes={}",
            self.session,
            if self.cached { "hit" } else { "miss" },
            self.ok,
            self.fetch_ms,
            self.decode_ms,
            self.apply_ms,
            self.draw_ms,
            self.pages,
            self.rows,
            self.frame_bytes
        )
    }
}

/// Nearest-rank percentile of sorted values.
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted[rank.min(sorted.len()) - 1]
}

#[derive(Default)]
pub struct Recorder {
    path: Option<PathBuf>,
    pub records: Vec<Record>,
}

impl Recorder {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path, records: Vec::new() }
    }

    pub fn push(&mut self, record: Record) {
        eprintln!("{}", record.line());
        if let Some(path) = &self.path {
            let fresh = !path.exists();
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                if fresh {
                    let _ = writeln!(file, "session,cache,ok,fetch_ms,decode_ms,apply_ms,first_draw_ms,pages,rows,bytes");
                }
                let r = &record;
                let _ = writeln!(
                    file,
                    "{},{},{},{:.2},{:.2},{:.2},{:.2},{},{},{}",
                    r.session,
                    if r.cached { "hit" } else { "miss" },
                    r.ok,
                    r.fetch_ms,
                    r.decode_ms,
                    r.apply_ms,
                    r.draw_ms,
                    r.pages,
                    r.rows,
                    r.frame_bytes
                );
            }
        }
        self.records.push(record);
    }

    pub fn note(&self, line: &str) {
        eprintln!("{line}");
    }

    /// Median and p95 of the select-to-first-draw time per conversation and cache state.
    pub fn summary(&self) -> String {
        let mut groups: Vec<(String, bool)> = Vec::new();
        for r in &self.records {
            let key = (r.session.clone(), r.cached);
            if !groups.contains(&key) {
                groups.push(key);
            }
        }
        let mut out = String::new();
        for (session, cached) in groups {
            let group: Vec<&Record> = self.records.iter().filter(|r| r.session == session && r.cached == cached).collect();
            let mut times: Vec<f64> = group.iter().filter(|r| r.ok).map(|r| r.draw_ms).collect();
            times.sort_by(f64::total_cmp);
            let failures = group.len() - times.len();
            out.push_str(&format!(
                "summary session={session} cache={} n={} median_ms={:.1} p95_ms={:.1} max_ms={:.1} failures={failures}\n",
                if cached { "hit" } else { "miss" },
                group.len(),
                percentile(&times, 50.0),
                percentile(&times, 95.0),
                times.last().copied().unwrap_or(f64::NAN),
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_percentiles() {
        let v: Vec<f64> = (1..=20).map(f64::from).collect();
        assert_eq!(percentile(&v, 50.0), 10.0);
        assert_eq!(percentile(&v, 95.0), 19.0);
        assert_eq!(percentile(&v, 100.0), 20.0);
        assert_eq!(percentile(&[5.0], 95.0), 5.0);
        assert!(percentile(&[], 50.0).is_nan());
    }

    #[test]
    fn summary_separates_cache_hits_and_counts_failures() {
        let mut rec = Recorder::new(None);
        let mut open = Open::new("a", false);
        let t = open.selected;
        open.received = Some(t);
        rec.push(Record::finish(&open, Some(t)));
        rec.push(Record::finish(&open, None));
        let mut hit = Open::new("a", true);
        hit.applied = Some(hit.selected);
        rec.push(Record::finish(&hit, Some(hit.selected)));
        let s = rec.summary();
        assert!(s.contains("session=a cache=miss n=2"), "{s}");
        assert!(s.contains("failures=1"), "{s}");
        assert!(s.contains("session=a cache=hit n=1"), "{s}");
    }
}
