use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tree_sitter::{Language, Parser};
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};
use unicode_width::UnicodeWidthChar;

use crate::editor::Buffer;
use crate::style::{Style, StyledLine, StyledSpan};
use crate::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticRegionKind {
    Function,
    Argument,
    Class,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HighlightCacheKey {
    buffer_id: usize,
    text_revision: u64,
    language_key: Option<&'static str>,
    theme_name: &'static str,
}

struct HighlightJob {
    key: HighlightCacheKey,
    source: ropey::Rope,
    theme: Theme,
}

struct HighlightResult {
    key: HighlightCacheKey,
    data: HighlightData,
}

struct HighlightData {
    lines: Vec<StyledLine>,
    // Sorted, nonoverlapping source byte ranges, indexed on the worker.
    spans: Vec<ByteStyleSpan>,
}

struct ByteStyleSpan {
    start: usize,
    end: usize,
    style: Style,
}

/// A style over an absolute Rope character range (end-exclusive).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxSpan {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

/// The job the worker is parsing right now, with the flag that aborts it.
type RunningJob = Arc<Mutex<Option<(HighlightCacheKey, Arc<AtomicUsize>)>>>;

/// One slot per visible pane, plus headroom for buffer switching.
const HIGHLIGHT_CACHE_ENTRIES: usize = 4;

/// Tree-sitter highlighting runs on a background thread: a full re-parse of a
/// large file takes hundreds of milliseconds and must never sit on the draw
/// path. `highlight_buffer_lines` therefore always returns immediately, showing
/// the buffer's real current text with whatever styling is already known, and
/// the styling catches up when the worker reports back.
pub struct SyntaxEngine {
    theme: Theme,
    /// Most-recently-used first. Holds more than one entry so a split showing two
    /// different buffers does not re-highlight both files on every frame.
    cache: Vec<(HighlightCacheKey, HighlightData)>,
    revision: u64,
    job_tx: Option<Sender<HighlightJob>>,
    result_rx: Receiver<HighlightResult>,
    running: RunningJob,
    shutdown: Arc<AtomicUsize>,
    worker: Option<std::thread::JoinHandle<()>>,
    /// Keys handed to the worker but not yet reported back, so a pending parse is
    /// not re-queued on every frame.
    in_flight: Vec<HighlightCacheKey>,
}

impl SyntaxEngine {
    pub fn new(theme: Theme) -> Self {
        let (job_tx, job_rx) = channel::<HighlightJob>();
        let (result_tx, result_rx) = channel::<HighlightResult>();
        let running: RunningJob = Arc::new(Mutex::new(None));
        let worker_running = Arc::clone(&running);
        let shutdown = Arc::new(AtomicUsize::new(0));
        let worker_shutdown = Arc::clone(&shutdown);
        let worker = std::thread::Builder::new()
            .name("cigar-highlight".to_string())
            .spawn(move || highlight_worker(job_rx, result_tx, worker_running, worker_shutdown))
            .expect("failed to spawn syntax highlighting thread");

        Self {
            theme,
            cache: Vec::new(),
            revision: 0,
            job_tx: Some(job_tx),
            result_rx,
            running,
            shutdown,
            worker: Some(worker),
            in_flight: Vec::new(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.cache.clear();
        self.in_flight.clear();
        self.revision = self.revision.wrapping_add(1);
    }

    /// Changes when accepted results or theme changes invalidate frontend styles.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn buffer_key(&self, buffer: &Buffer, extension: Option<&str>) -> HighlightCacheKey {
        HighlightCacheKey {
            buffer_id: buffer.id,
            text_revision: buffer.text_revision,
            language_key: language_key(extension),
            theme_name: self.theme.name,
        }
    }

    /// Queue a structurally shared snapshot; document serialization and parsing
    /// happen on the worker. This does not build any display text.
    pub fn request_buffer(&mut self, buffer: &Buffer, extension: Option<&str>) {
        if self.job_tx.is_none() {
            return;
        }
        let key = self.buffer_key(buffer, extension);
        if key.language_key.is_some() && !self.cache.iter().any(|(cached, _)| cached == &key) {
            self.request_highlight(buffer, &key);
        }
    }

    /// Read only styles intersecting a bounded source window. Binary search skips
    /// preceding spans, even on very long lines. Stale revisions return no styles;
    /// the caller always renders its authoritative Rope text.
    pub fn styles_for_range(
        &self,
        buffer: &Buffer,
        extension: Option<&str>,
        start: usize,
        count: usize,
    ) -> Vec<SyntaxSpan> {
        let key = self.buffer_key(buffer, extension);
        let Some((_, data)) = self.cache.iter().find(|(cached, _)| cached == &key) else {
            return Vec::new();
        };
        let start = start.min(buffer.text.len_chars());
        let end = start.saturating_add(count).min(buffer.text.len_chars());
        if start == end {
            return Vec::new();
        }
        let start_byte = buffer.text.char_to_byte(start);
        let end_byte = buffer.text.char_to_byte(end);
        let first = data.spans.partition_point(|span| span.end <= start_byte);
        data.spans[first..]
            .iter()
            .take_while(|span| span.start < end_byte)
            .map(|span| SyntaxSpan {
                start: buffer.text.byte_to_char(span.start.max(start_byte)),
                end: buffer.text.byte_to_char(span.end.min(end_byte)),
                style: span.style,
            })
            .collect()
    }

    /// Collects finished highlights from the worker. Returns whether anything
    /// landed, so the caller knows a redraw is worthwhile.
    pub fn poll_results(&mut self) -> bool {
        let mut changed = false;
        while let Ok(result) = self.result_rx.try_recv() {
            self.store_result(result);
            changed = true;
        }
        changed
    }

    /// Returns the requested window of lines for `buffer`, always reflecting the
    /// buffer's current text. Lines whose highlighting is up to date come back
    /// styled; lines that changed since the last completed parse come back
    /// provisionally styled until the worker catches up.
    pub fn highlight_buffer_lines(
        &mut self,
        buffer: &Buffer,
        extension: Option<&str>,
        start: usize,
        count: usize,
    ) -> Vec<StyledLine> {
        let language_key = language_key(extension);

        // Files we have no grammar for are never worth a round trip: rendering
        // the window directly keeps plain-text buffers O(viewport) per frame.
        let Some(language_key) = language_key else {
            return plain_window(buffer, start, count);
        };

        let key = HighlightCacheKey {
            buffer_id: buffer.id,
            text_revision: buffer.text_revision,
            language_key: Some(language_key),
            theme_name: self.theme.name,
        };

        if let Some(idx) = self.cache.iter().position(|(cached, _)| cached == &key) {
            if idx != 0 {
                let entry = self.cache.remove(idx);
                self.cache.insert(0, entry);
            }
            return self.cache[0]
                .1
                .lines
                .iter()
                .skip(start)
                .take(count)
                .cloned()
                .collect();
        }

        self.request_highlight(buffer, &key);
        self.stale_window(buffer, &key, start, count)
    }

    /// Blocks until every requested highlight has been reported back. Only for
    /// tests and benchmarks, which need deterministic styled output.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn wait_for_idle(&mut self) {
        while !self.in_flight.is_empty() {
            match self.result_rx.recv_timeout(Duration::from_secs(10)) {
                Ok(result) => self.store_result(result),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    /// Cancel parsing, reject future work, and join the worker. Safe to repeat.
    pub fn shutdown(&mut self) {
        if self.worker.is_none() {
            return;
        }
        self.shutdown.store(1, Ordering::Release);
        if let Ok(running) = self.running.lock()
            && let Some((_, cancel)) = running.as_ref()
        {
            cancel.store(1, Ordering::Release);
        }
        self.job_tx.take();
        self.in_flight.clear();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    #[cfg(test)]
    pub(crate) fn is_shutdown(&self) -> bool {
        self.worker.is_none()
    }

    fn store_result(&mut self, result: HighlightResult) {
        if !self.in_flight.contains(&result.key) || result.key.theme_name != self.theme.name {
            return;
        }
        self.in_flight.retain(|key| key != &result.key);
        self.cache
            .retain(|(cached, _)| cached.buffer_id != result.key.buffer_id);
        self.cache.insert(0, (result.key, result.data));
        self.cache.truncate(HIGHLIGHT_CACHE_ENTRIES);
        self.revision = self.revision.wrapping_add(1);
    }

    fn request_highlight(&mut self, buffer: &Buffer, key: &HighlightCacheKey) {
        if self.in_flight.contains(key) {
            return;
        }
        // A newer revision supersedes anything older for the same buffer: forget
        // those requests and abort the running parse if it is one of them.
        self.in_flight
            .retain(|pending| pending.buffer_id != key.buffer_id);
        if let Ok(running) = self.running.lock()
            && let Some((running_key, cancel)) = running.as_ref()
            && running_key.buffer_id == key.buffer_id
            && running_key != key
        {
            cancel.store(1, Ordering::Relaxed);
        }

        let job = HighlightJob {
            key: key.clone(),
            source: buffer.text.clone(),
            theme: self.theme,
        };
        if self.job_tx.as_ref().is_some_and(|tx| tx.send(job).is_ok()) {
            self.in_flight.push(key.clone());
        }
    }

    /// Renders the window from the buffer's current text, reusing styled lines
    /// from an older parse of the same buffer wherever the line is unchanged.
    /// Edited lines retain styles on matching prefixes/suffixes until the worker
    /// reports back; the rendered text is always current.
    fn stale_window(
        &self,
        buffer: &Buffer,
        key: &HighlightCacheKey,
        start: usize,
        count: usize,
    ) -> Vec<StyledLine> {
        let stale = self
            .cache
            .iter()
            .find(|(cached, _)| {
                cached.buffer_id == key.buffer_id
                    && cached.language_key == key.language_key
                    && cached.theme_name == key.theme_name
            })
            .map(|(_, data)| &data.lines);

        let Some(stale) = stale else {
            return plain_window(buffer, start, count);
        };

        let total = buffer.line_count();
        let end = start.saturating_add(count).min(total);
        (start..end)
            .map(|idx| {
                let current = expanded_line(buffer, idx);
                match stale.get(idx) {
                    Some(line) if line_matches(line, &current) => line.clone(),
                    Some(line) => provisional_line(line, &current),
                    None => StyledLine::from(current),
                }
            })
            .collect()
    }

    pub fn semantic_region(
        &self,
        buffer: &Buffer,
        extension: Option<&str>,
        cursor: usize,
        kind: SemanticRegionKind,
    ) -> Option<(usize, usize)> {
        Self::semantic_regions(&buffer.text, extension, &[cursor], kind)
            .into_iter()
            .next()
            .flatten()
    }

    /// Parse once for all cursors. App commands call this on their region worker.
    pub fn semantic_regions(
        text: &ropey::Rope,
        extension: Option<&str>,
        cursors: &[usize],
        kind: SemanticRegionKind,
    ) -> Vec<Option<(usize, usize)>> {
        let Some(language) = parser_language(extension) else {
            return vec![None; cursors.len()];
        };
        let mut parser = Parser::new();
        if parser.set_language(&language).is_err() {
            return vec![None; cursors.len()];
        }
        let source = text.to_string();
        let Some(tree) = parser.parse(&source, None) else {
            return vec![None; cursors.len()];
        };
        cursors
            .iter()
            .map(|cursor| {
                let cursor_byte = text.char_to_byte((*cursor).min(text.len_chars()));
                let mut node = tree
                    .root_node()
                    .descendant_for_byte_range(cursor_byte, cursor_byte)?;
                loop {
                    if matches_semantic_node(node.kind(), kind) {
                        let start = text.byte_to_char(node.start_byte());
                        let end = text.byte_to_char(node.end_byte());
                        if start < end {
                            return Some((start, end));
                        }
                    }
                    node = node.parent()?;
                }
            })
            .collect()
    }
}

struct HighlightConfigs {
    rust: Option<HighlightConfiguration>,
    markdown: Option<HighlightConfiguration>,
    python: Option<HighlightConfiguration>,
    javascript: Option<HighlightConfiguration>,
    html: Option<HighlightConfiguration>,
    xml: Option<HighlightConfiguration>,
    toml: Option<HighlightConfiguration>,
    yaml: Option<HighlightConfiguration>,
    json: Option<HighlightConfiguration>,
}

impl HighlightConfigs {
    fn new() -> Self {
        Self {
            rust: setup_rust_config(),
            markdown: setup_markdown_config(),
            python: setup_python_config(),
            javascript: setup_javascript_config(),
            html: setup_html_config(),
            xml: setup_xml_config(),
            toml: setup_toml_config(),
            yaml: setup_yaml_config(),
            json: setup_json_config(),
        }
    }

    fn get(&self, language_key: Option<&str>) -> Option<&HighlightConfiguration> {
        match language_key {
            Some("rust") => self.rust.as_ref(),
            Some("markdown") => self.markdown.as_ref(),
            Some("python") => self.python.as_ref(),
            Some("javascript") => self.javascript.as_ref(),
            Some("html") => self.html.as_ref(),
            Some("xml") => self.xml.as_ref(),
            Some("toml") => self.toml.as_ref(),
            Some("yaml") => self.yaml.as_ref(),
            Some("json") => self.json.as_ref(),
            _ => None,
        }
    }
}

fn highlight_worker(
    job_rx: Receiver<HighlightJob>,
    result_tx: Sender<HighlightResult>,
    running: RunningJob,
    shutdown: Arc<AtomicUsize>,
) {
    // Grammars and their queries are expensive to compile, so build them here
    // rather than on the main thread during startup.
    let configs = HighlightConfigs::new();
    let mut queue: VecDeque<HighlightJob> = VecDeque::new();

    loop {
        if shutdown.load(Ordering::Acquire) != 0 {
            return;
        }
        if queue.is_empty() {
            match job_rx.recv() {
                Ok(job) => queue.push_back(job),
                Err(_) => return,
            }
        }
        while let Ok(job) = job_rx.try_recv() {
            queue.push_back(job);
        }
        if shutdown.load(Ordering::Acquire) != 0 {
            return;
        }
        drop_superseded(&mut queue);

        let Some(job) = queue.pop_front() else {
            continue;
        };

        let cancel = Arc::new(AtomicUsize::new(0));
        if let Ok(mut slot) = running.lock() {
            *slot = Some((job.key.clone(), Arc::clone(&cancel)));
        }
        // Cover shutdown racing between the queue check and publishing the
        // current job's cancellation token.
        if shutdown.load(Ordering::Acquire) != 0 {
            cancel.store(1, Ordering::Release);
            if let Ok(mut slot) = running.lock() {
                *slot = None;
            }
            return;
        }
        let highlighted = highlight_source(
            &configs,
            &job.source.to_string(),
            job.key.language_key,
            &job.theme,
            &cancel,
        );
        if let Ok(mut slot) = running.lock() {
            *slot = None;
        }

        // A cancelled parse has been superseded; its result is not worth sending.
        if let Some(data) = highlighted
            && result_tx
                .send(HighlightResult { key: job.key, data })
                .is_err()
        {
            return;
        }
    }
}

impl Drop for SyntaxEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Keeps only the newest queued job per buffer; older revisions are dead work.
fn drop_superseded(queue: &mut VecDeque<HighlightJob>) {
    let mut kept: VecDeque<HighlightJob> = VecDeque::with_capacity(queue.len());
    let mut seen: Vec<usize> = Vec::new();
    for job in std::mem::take(queue).into_iter().rev() {
        if !seen.contains(&job.key.buffer_id) {
            seen.push(job.key.buffer_id);
            kept.push_front(job);
        }
    }
    *queue = kept;
}

/// Split unstyled source using the same line breaks as Rope and highlighted text.
fn plain_lines(source: &str) -> Vec<StyledLine> {
    let mut lines = vec![StyledLine::default()];
    push_segment(&mut lines, source, Style::default(), &mut false);
    lines
}

/// Returns `None` when the parse was cancelled because a newer revision arrived.
fn highlight_source(
    configs: &HighlightConfigs,
    source: &str,
    language_key: Option<&str>,
    theme: &Theme,
    cancel: &AtomicUsize,
) -> Option<HighlightData> {
    let plain = || HighlightData {
        lines: expand_tabs(plain_lines(source)),
        spans: Vec::new(),
    };
    let Some(config) = configs.get(language_key) else {
        return Some(plain());
    };

    let mut highlighter = Highlighter::new();
    let events = match highlighter.highlight(config, source.as_bytes(), Some(cancel), |_| None) {
        Ok(events) => events,
        Err(tree_sitter_highlight::Error::Cancelled) => return None,
        Err(_) => return Some(plain()),
    };

    let mut style_stack = vec![Style::default()];
    let mut lines: Vec<StyledLine> = vec![StyledLine::default()];
    let mut after_cr = false;
    let mut spans = Vec::new();

    for event in events {
        match event {
            Ok(HighlightEvent::HighlightStart(highlight)) => {
                let capture = capture_name(highlight.0);
                style_stack.push(capture_style(capture, theme));
            }
            Ok(HighlightEvent::HighlightEnd) => {
                if style_stack.len() > 1 {
                    style_stack.pop();
                }
            }
            Ok(HighlightEvent::Source { start, end }) => {
                let style = *style_stack.last().unwrap_or(&Style::default());
                push_segment(&mut lines, &source[start..end], style, &mut after_cr);
                if style != Style::default() && start < end {
                    spans.push(ByteStyleSpan { start, end, style });
                }
            }
            Err(tree_sitter_highlight::Error::Cancelled) => return None,
            Err(_) => return Some(plain()),
        }
    }

    Some(HighlightData {
        lines: expand_tabs(lines),
        spans,
    })
}

/// Unstyled render of a window of the buffer's current text.
fn plain_window(buffer: &Buffer, start: usize, count: usize) -> Vec<StyledLine> {
    let total = buffer.line_count();
    let end = start.saturating_add(count).min(total);
    (start..end)
        .map(|idx| StyledLine::from(expanded_line(buffer, idx)))
        .collect()
}

/// One line of the buffer as it will appear on screen, tabs already expanded and
/// the trailing newline removed.
fn expanded_line(buffer: &Buffer, line: usize) -> String {
    let raw = buffer.text.line(line);
    let mut out = String::with_capacity(raw.len_chars());
    let mut visual_col = 0usize;
    for ch in raw.chars() {
        match ch {
            ch if crate::editor::is_line_break(ch) => break,
            '\t' => {
                let width = (TAB_WIDTH - (visual_col % TAB_WIDTH)).max(1);
                out.extend(std::iter::repeat_n(' ', width));
                visual_col += width;
            }
            _ => {
                out.push(ch);
                visual_col += UnicodeWidthChar::width(ch).unwrap_or(0);
            }
        }
    }
    out
}

/// Whether an already-highlighted line still renders the given text, without
/// joining its spans into a temporary string.
fn line_matches(line: &StyledLine, text: &str) -> bool {
    let mut rest = text;
    for span in &line.spans {
        match rest.strip_prefix(span.text.as_str()) {
            Some(remaining) => rest = remaining,
            None => return false,
        }
    }
    rest.is_empty()
}

const TAB_WIDTH: usize = 4;

fn expand_tabs(lines: Vec<StyledLine>) -> Vec<StyledLine> {
    lines.into_iter().map(expand_tabs_in_line).collect()
}

fn expand_tabs_in_line(line: StyledLine) -> StyledLine {
    let mut visual_col = 0usize;
    let spans = line
        .spans
        .into_iter()
        .map(|span| {
            let mut expanded = String::new();
            for ch in span.text.chars() {
                if ch == '\t' {
                    let width = (TAB_WIDTH - (visual_col % TAB_WIDTH)).max(1);
                    expanded.extend(std::iter::repeat_n(' ', width));
                    visual_col += width;
                } else {
                    expanded.push(ch);
                    visual_col += UnicodeWidthChar::width(ch).unwrap_or(0);
                }
            }
            StyledSpan::styled(expanded, span.style)
        })
        .collect::<Vec<_>>();
    StyledLine { spans }
}

fn language_key(extension: Option<&str>) -> Option<&'static str> {
    let ext = extension?;
    if ext.eq_ignore_ascii_case("rs") || ext.eq_ignore_ascii_case("rust") {
        return Some("rust");
    }
    if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
        return Some("markdown");
    }
    if ext.eq_ignore_ascii_case("py") {
        return Some("python");
    }
    if ext.eq_ignore_ascii_case("js")
        || ext.eq_ignore_ascii_case("mjs")
        || ext.eq_ignore_ascii_case("cjs")
        || ext.eq_ignore_ascii_case("jsx")
    {
        return Some("javascript");
    }
    if ext.eq_ignore_ascii_case("html")
        || ext.eq_ignore_ascii_case("htm")
        || ext.eq_ignore_ascii_case("xhtml")
    {
        return Some("html");
    }
    if ext.eq_ignore_ascii_case("xml")
        || ext.eq_ignore_ascii_case("xsd")
        || ext.eq_ignore_ascii_case("svg")
    {
        return Some("xml");
    }
    if ext.eq_ignore_ascii_case("toml") {
        return Some("toml");
    }
    if ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml") {
        return Some("yaml");
    }
    if ext.eq_ignore_ascii_case("json") || ext.eq_ignore_ascii_case("jsonc") {
        return Some("json");
    }
    None
}

fn parser_language(extension: Option<&str>) -> Option<Language> {
    match language_key(extension)? {
        "rust" => Some(tree_sitter_rust::LANGUAGE.into()),
        "python" => Some(tree_sitter_python::LANGUAGE.into()),
        "javascript" => Some(tree_sitter_javascript::LANGUAGE.into()),
        "html" => Some(tree_sitter_html::LANGUAGE.into()),
        "xml" => Some(tree_sitter_xml::LANGUAGE_XML.into()),
        "toml" => Some(tree_sitter_toml_ng::LANGUAGE.into()),
        "yaml" => Some(tree_sitter_yaml::LANGUAGE.into()),
        "json" => Some(tree_sitter_json::LANGUAGE.into()),
        _ => None,
    }
}

fn matches_semantic_node(kind_name: &str, kind: SemanticRegionKind) -> bool {
    match kind {
        SemanticRegionKind::Function => {
            kind_name.contains("function")
                || kind_name.contains("method")
                || kind_name == "function_definition"
                || kind_name == "method_definition"
        }
        SemanticRegionKind::Argument => {
            kind_name.contains("argument")
                || kind_name == "arguments"
                || kind_name == "parameter"
                || kind_name == "parameters"
        }
        SemanticRegionKind::Class => {
            kind_name.contains("class") || kind_name == "struct_item" || kind_name == "impl_item"
        }
    }
}

fn setup_rust_config() -> Option<HighlightConfiguration> {
    let rust_lang = tree_sitter_rust::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        rust_lang,
        "rust",
        tree_sitter_rust::HIGHLIGHTS_QUERY,
        tree_sitter_rust::INJECTIONS_QUERY,
        "",
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

/// Reconcile only bounded visible lines, always displaying the current text.
fn provisional_line(previous: &StyledLine, current: &str) -> StyledLine {
    const LIMIT: usize = 8192;
    let mut old = Vec::new();
    for span in &previous.spans {
        for ch in span.text.chars() {
            if old.len() == LIMIT {
                return StyledLine::from(current);
            }
            old.push((ch, span.style));
        }
    }
    let new: Vec<_> = current.chars().take(LIMIT + 1).collect();
    if new.len() > LIMIT {
        return StyledLine::from(current);
    }
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a.0 == **b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a.0 == **b)
        .count();
    if prefix == 0 && suffix == 0 {
        return StyledLine::from(current);
    }
    let inserted_style = old
        .get(prefix)
        .or_else(|| prefix.checked_sub(1).and_then(|i| old.get(i)))
        .map(|(_, style)| *style)
        .unwrap_or_default();
    let mut spans: Vec<StyledSpan> = Vec::new();
    for (i, ch) in new.iter().enumerate() {
        let style = if i < prefix {
            old[i].1
        } else if i >= new.len() - suffix {
            old[old.len() - (new.len() - i)].1
        } else {
            inserted_style
        };
        if let Some(last) = spans.last_mut().filter(|span| span.style == style) {
            last.text.push(*ch);
        } else {
            spans.push(StyledSpan::styled(ch.to_string(), style));
        }
    }
    StyledLine { spans }
}

fn setup_markdown_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_md::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        lang,
        "markdown",
        tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
        tree_sitter_md::INJECTION_QUERY_BLOCK,
        "",
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_python_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_python::LANGUAGE.into();
    let mut config =
        HighlightConfiguration::new(lang, "python", tree_sitter_python::HIGHLIGHTS_QUERY, "", "")
            .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_javascript_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_javascript::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        lang,
        "javascript",
        tree_sitter_javascript::HIGHLIGHT_QUERY,
        tree_sitter_javascript::INJECTIONS_QUERY,
        tree_sitter_javascript::LOCALS_QUERY,
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_html_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_html::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        lang,
        "html",
        tree_sitter_html::HIGHLIGHTS_QUERY,
        tree_sitter_html::INJECTIONS_QUERY,
        "",
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_xml_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_xml::LANGUAGE_XML.into();
    let mut config =
        HighlightConfiguration::new(lang, "xml", tree_sitter_xml::XML_HIGHLIGHT_QUERY, "", "")
            .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_toml_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_toml_ng::LANGUAGE.into();
    let mut config =
        HighlightConfiguration::new(lang, "toml", tree_sitter_toml_ng::HIGHLIGHTS_QUERY, "", "")
            .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_yaml_config() -> Option<HighlightConfiguration> {
    let lang = tree_sitter_yaml::LANGUAGE.into();
    let mut config =
        HighlightConfiguration::new(lang, "yaml", tree_sitter_yaml::HIGHLIGHTS_QUERY, "", "")
            .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn setup_json_config() -> Option<HighlightConfiguration> {
    let json_lang = tree_sitter_json::LANGUAGE.into();
    let mut config = HighlightConfiguration::new(
        json_lang,
        "json",
        tree_sitter_json::HIGHLIGHTS_QUERY,
        "",
        "",
    )
    .ok()?;
    config.configure(HIGHLIGHT_NAMES);
    Some(config)
}

fn push_segment(lines: &mut Vec<StyledLine>, segment: &str, style: Style, after_cr: &mut bool) {
    let mut start = 0;
    for (idx, ch) in segment.char_indices() {
        if crate::editor::is_line_break(ch) {
            if start < idx {
                lines
                    .last_mut()
                    .expect("initial line")
                    .spans
                    .push(StyledSpan::styled(segment[start..idx].to_string(), style));
            }
            // Rope counts CRLF as one break, even across highlight events.
            if ch != '\n' || !*after_cr {
                lines.push(StyledLine::default());
            }
            start = idx + ch.len_utf8();
        }
        *after_cr = ch == '\r';
    }
    if start < segment.len() {
        lines
            .last_mut()
            .expect("initial line")
            .spans
            .push(StyledSpan::styled(segment[start..].to_string(), style));
    }
}

const HIGHLIGHT_NAMES: &[&str] = &[
    "attribute",
    "boolean",
    "comment",
    "comment.documentation",
    "constant",
    "constant.builtin",
    "constructor",
    "embedded",
    "error",
    "escape",
    "function",
    "function.builtin",
    "function.macro",
    "function.method",
    "keyword",
    "label",
    "markup",
    "markup.heading",
    "markup.link",
    "markup.raw",
    "number",
    "operator",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.special",
    "string",
    "string.escape",
    "string.special",
    "string.special.key",
    "string.special.symbol",
    "tag",
    "tag.error",
    "text.emphasis",
    "text.literal",
    "text.reference",
    "text.strong",
    "text.title",
    "text.uri",
    "type",
    "type.builtin",
    "variable",
    "variable.builtin",
    "variable.parameter",
];

fn capture_name(index: usize) -> &'static str {
    HIGHLIGHT_NAMES.get(index).copied().unwrap_or("")
}

fn capture_style(name: &str, theme: &Theme) -> Style {
    if name.starts_with("comment") {
        return Style::default().fg(theme.syntax.comment);
    }
    if name.starts_with("keyword") {
        return Style::default().fg(theme.syntax.keyword);
    }
    if name.starts_with("string") {
        return Style::default().fg(theme.syntax.string);
    }
    if name.starts_with("type") {
        return Style::default().fg(theme.syntax.ty);
    }
    if name.starts_with("function") {
        return Style::default().fg(theme.syntax.function);
    }
    if name.starts_with("constant") {
        return Style::default().fg(theme.syntax.constant);
    }
    if name.starts_with("number") || name.starts_with("boolean") {
        return Style::default().fg(theme.syntax.number);
    }
    if name.starts_with("variable") {
        return Style::default().fg(theme.syntax.variable);
    }
    if name.starts_with("tag") || name.starts_with("attribute") {
        return Style::default().fg(theme.syntax.tag);
    }
    if name.starts_with("markup") || name.starts_with("text.") {
        return Style::default().fg(theme.syntax.markup);
    }
    if name.starts_with("punctuation.special") {
        return Style::default().fg(theme.syntax.punctuation_special);
    }
    Style::default()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ropey::Rope;

    use super::*;
    use crate::editor::Buffer;
    use crate::theme::default_theme;

    #[test]
    fn highlighted_crlf_can_cross_source_event_boundaries() {
        let mut lines = vec![StyledLine::default()];
        let style = Style::default().fg(default_theme().syntax.comment);
        let mut after_cr = false;
        push_segment(&mut lines, "# comment", style, &mut after_cr);
        push_segment(&mut lines, "\r", Style::default(), &mut after_cr);
        push_segment(&mut lines, "\nnext\r\n", Style::default(), &mut after_cr);
        assert_eq!(lines.len(), 3);
        assert!(line_matches(&lines[0], "# comment"));
        assert_eq!(lines[0].spans[0].style, style);
        assert!(line_matches(&lines[1], "next"));
        assert!(line_matches(&lines[2], ""));
    }

    #[test]
    fn highlighted_mixed_line_endings_match_rope_rows() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(93, PathBuf::from("mixed.PY"));
        buffer.text =
            Rope::from_str("first = 1\r\nsecond = 2\rthird = 3\nfourth = 4\u{2028}last = 5");
        syntax.request_buffer(&buffer, Some("PY"));
        syntax.wait_for_idle();
        let lines = syntax.highlight_buffer_lines(&buffer, Some("PY"), 0, buffer.line_count());
        assert_eq!(lines.len(), buffer.line_count());
        for (idx, line) in lines.iter().enumerate() {
            assert!(
                line_matches(line, &expanded_line(&buffer, idx)),
                "row {idx}"
            );
            assert!(
                line.spans
                    .iter()
                    .all(|span| !span.text.chars().any(crate::editor::is_line_break))
            );
        }
    }

    #[test]
    fn python_crlf_highlighting_matches_plain_and_lf_lines() {
        let source = "import os\n\ndef greet(name):\n\treturn f'Hello {name}'\n";
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut lf = Buffer::empty_for_path(90, PathBuf::from("lf.py"));
        lf.text = Rope::from_str(source);
        let mut crlf = Buffer::empty_for_path(91, PathBuf::from("crlf.PY"));
        crlf.text = Rope::from_str(&source.replace('\n', "\r\n"));
        syntax.request_buffer(&lf, Some("py"));
        syntax.request_buffer(&crlf, Some("PY"));
        syntax.wait_for_idle();

        let lf_lines = syntax.highlight_buffer_lines(&lf, Some("py"), 0, 4);
        let crlf_lines = syntax.highlight_buffer_lines(&crlf, Some("PY"), 0, 4);
        assert_eq!(crlf_lines, lf_lines);
        for (idx, line) in crlf_lines.iter().enumerate() {
            assert!(line_matches(line, &expanded_line(&crlf, idx)));
        }
    }

    #[cfg(feature = "terminal-frontend")]
    #[test]
    fn python_crlf_rendering_does_not_emit_carriage_returns() {
        use ratatui::widgets::Paragraph;
        use ratatui::{Terminal, backend::CrosstermBackend, layout::Rect, text::Text};

        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(92, PathBuf::from("crlf.py"));
        buffer.text = Rope::from_str("import os\r\nvalue = 123\r\n");
        syntax.request_buffer(&buffer, Some("py"));
        syntax.wait_for_idle();
        let lines = syntax.highlight_buffer_lines(&buffer, Some("py"), 0, 2);
        let mut output = Vec::<u8>::new();
        let backend = CrosstermBackend::new(&mut output);
        let mut terminal = Terminal::with_options(
            backend,
            ratatui::TerminalOptions {
                viewport: ratatui::Viewport::Fixed(Rect::new(0, 0, 40, 2)),
            },
        )
        .expect("terminal");
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new(Text::from(
                        lines
                            .into_iter()
                            .map(ratatui::text::Line::from)
                            .collect::<Vec<_>>(),
                    )),
                    frame.area(),
                );
            })
            .expect("draw");
        drop(terminal);
        assert!(
            !output.contains(&b'\r'),
            "highlighted source must not inject cursor-moving carriage returns into terminal output"
        );
    }

    #[test]
    fn source_style_windows_preserve_unicode_and_tab_offsets() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(80, PathBuf::from("unicode.rs"));
        buffer.text = Rope::from_str("fn café() {\n\tlet s = \"🦀\";\n}\n");
        syntax.request_buffer(&buffer, Some("rs"));
        assert!(
            syntax
                .styles_for_range(&buffer, Some("rs"), 0, 2)
                .is_empty()
        );
        syntax.wait_for_idle();
        let keyword = syntax.styles_for_range(&buffer, Some("rs"), 1, 1);
        assert_eq!(
            keyword,
            vec![SyntaxSpan {
                start: 1,
                end: 2,
                style: Style::default().fg(default_theme().syntax.keyword)
            }]
        );
        let emoji = buffer.text.chars().position(|ch| ch == '🦀').unwrap();
        let spans = syntax.styles_for_range(&buffer, Some("rs"), emoji, 1);
        assert_eq!(
            spans,
            vec![SyntaxSpan {
                start: emoji,
                end: emoji + 1,
                style: Style::default().fg(default_theme().syntax.string)
            }]
        );
        let start = buffer.text.line_to_char(1) + 1;
        let spans = syntax.styles_for_range(&buffer, Some("rs"), start, 3);
        assert_eq!(spans[0].start, start, "tab remains one source character");
        assert!(
            syntax
                .styles_for_range(&buffer, Some("txt"), 0, 10)
                .is_empty()
        );
        buffer.insert_str("x");
        assert!(
            syntax
                .styles_for_range(&buffer, Some("rs"), 0, 20)
                .is_empty(),
            "old revision must not style new text"
        );
    }

    #[test]
    fn style_window_near_end_of_long_line_is_clipped() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(81, PathBuf::from("long.rs"));
        buffer.text = Rope::from_str(&format!("// {}", "é".repeat(200_000)));
        syntax.request_buffer(&buffer, Some("rs"));
        syntax.wait_for_idle();
        let spans = syntax.styles_for_range(&buffer, Some("rs"), 190_000, 12);
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end), (190_000, 190_012));
        assert_eq!(spans[0].style.fg, Some(default_theme().syntax.comment));
        assert!(
            syntax
                .styles_for_range(&buffer, Some("rs"), usize::MAX, 12)
                .is_empty()
        );
    }

    #[test]
    fn superseded_results_cannot_replace_current_styles() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(82, PathBuf::from("stale.rs"));
        syntax.request_buffer(&buffer, Some("rs"));
        let old = syntax.buffer_key(&buffer, Some("rs"));
        buffer.insert_str("fn current() {}");
        syntax.request_buffer(&buffer, Some("rs"));
        let current = syntax.buffer_key(&buffer, Some("rs"));
        syntax.store_result(HighlightResult {
            key: old,
            data: HighlightData {
                lines: vec![],
                spans: vec![],
            },
        });
        assert!(syntax.cache.is_empty());
        assert_eq!(syntax.in_flight, vec![current.clone()]);
        syntax.set_theme(crate::theme::THEMES[0]);
        syntax.store_result(HighlightResult {
            key: current,
            data: HighlightData {
                lines: vec![],
                spans: vec![],
            },
        });
        assert!(syntax.cache.is_empty());
    }

    #[test]
    fn shutdown_cancels_and_joins_the_worker_idempotently() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(83, PathBuf::from("shutdown.rs"));
        buffer.text = Rope::from_str(&format!("fn value() {{}}\n{}", "// work\n".repeat(100_000)));
        syntax.request_buffer(&buffer, Some("rs"));
        syntax.shutdown();
        assert!(syntax.is_shutdown());
        assert!(syntax.in_flight.is_empty());
        syntax.shutdown();
        syntax.request_buffer(&buffer, Some("rs"));
        assert!(syntax.in_flight.is_empty());
    }

    #[test]
    fn language_key_maps_expected_extensions() {
        assert_eq!(language_key(Some("rs")), Some("rust"));
        assert_eq!(language_key(Some("md")), Some("markdown"));
        assert_eq!(language_key(Some("py")), Some("python"));
        assert_eq!(language_key(Some("js")), Some("javascript"));
        assert_eq!(language_key(Some("html")), Some("html"));
        assert_eq!(language_key(Some("xml")), Some("xml"));
        assert_eq!(language_key(Some("toml")), Some("toml"));
        assert_eq!(language_key(Some("yaml")), Some("yaml"));
        assert_eq!(language_key(Some("yml")), Some("yaml"));
        assert_eq!(language_key(Some("jsonc")), Some("json"));
        assert_eq!(language_key(Some("txt")), None);
    }

    /// Highlighting is asynchronous, so the first call only queues the work.
    /// Waiting for the worker makes the styled result deterministic for tests.
    fn highlight_all(
        syntax: &mut SyntaxEngine,
        buffer: &Buffer,
        extension: Option<&str>,
    ) -> Vec<StyledLine> {
        syntax.highlight_buffer_lines(buffer, extension, 0, usize::MAX);
        syntax.wait_for_idle();
        syntax.highlight_buffer_lines(buffer, extension, 0, usize::MAX)
    }

    #[test]
    fn rust_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(42, PathBuf::from("sample.rs"));
        buffer.text = Rope::from_str("fn main() { let n = 42; }\n");
        let highlighted = highlight_all(&mut syntax, &buffer, Some("rs"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn html_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(43, PathBuf::from("sample.html"));
        buffer.text = Rope::from_str("<h1 class=\"title\">Hello</h1>\n");
        let highlighted = highlight_all(&mut syntax, &buffer, Some("html"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn javascript_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(44, PathBuf::from("sample.js"));
        buffer.text = Rope::from_str("function greet(name) { return `hi ${name}`; }\n");
        let highlighted = highlight_all(&mut syntax, &buffer, Some("js"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn xml_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(45, PathBuf::from("sample.xml"));
        buffer.text = Rope::from_str("<note><to>User</to></note>\n");
        let highlighted = highlight_all(&mut syntax, &buffer, Some("xml"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn markdown_highlight_produces_styled_spans() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(46, PathBuf::from("sample.md"));
        buffer.text = Rope::from_str("# Heading\n- item\n");
        let highlighted = highlight_all(&mut syntax, &buffer, Some("md"));
        assert!(has_non_default_style(&highlighted));
    }

    #[test]
    fn markdown_highlight_expands_tabs_before_rendering() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(47, PathBuf::from("sample.md"));
        buffer.text = Rope::from_str("\t- item\n");

        let highlighted = highlight_all(&mut syntax, &buffer, Some("md"));

        let rendered = highlighted[0]
            .spans
            .iter()
            .map(|span| span.text.as_str())
            .collect::<String>();
        assert_eq!(rendered, "    - item");
    }

    #[test]
    fn plain_text_fallback_expands_tabs_before_rendering() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(48, PathBuf::from("sample.txt"));
        buffer.text = Rope::from_str("a\tb\n");

        let highlighted = highlight_all(&mut syntax, &buffer, Some("txt"));

        let rendered = highlighted[0]
            .spans
            .iter()
            .map(|span| span.text.as_str())
            .collect::<String>();
        assert_eq!(rendered, "a   b");
    }

    fn rendered(lines: &[StyledLine]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.text.as_str())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn returns_current_text_before_the_worker_has_replied() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(60, PathBuf::from("sample.rs"));
        buffer.text = Rope::from_str("fn main() {}\nlet x = 1;\n");

        // First call can only queue the work, but must still show the real text.
        let lines = syntax.highlight_buffer_lines(&buffer, Some("rs"), 0, 2);
        assert_eq!(rendered(&lines), vec!["fn main() {}", "let x = 1;"]);
    }

    #[test]
    fn edited_line_keeps_current_text_while_the_rest_stays_styled() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(61, PathBuf::from("sample.rs"));
        buffer.text = Rope::from_str("fn main() {}\nfn other() {}\n");

        syntax.highlight_buffer_lines(&buffer, Some("rs"), 0, 2);
        syntax.wait_for_idle();
        let styled = syntax.highlight_buffer_lines(&buffer, Some("rs"), 0, 2);
        assert!(has_non_default_style(&styled));

        // Edit the second line only; the first is untouched.
        buffer.text = Rope::from_str("fn main() {}\nfn other() { q\n");
        buffer.text_revision += 1;
        let lines = syntax.highlight_buffer_lines(&buffer, Some("rs"), 0, 2);

        assert_eq!(
            rendered(&lines),
            vec!["fn main() {}", "fn other() { q"],
            "text must always be current, even before the reparse lands"
        );
        assert!(
            lines[0].spans.iter().any(|s| s.style != Style::default()),
            "the unchanged line keeps its highlighting"
        );
    }

    #[test]
    fn markdown_edits_keep_provisional_styles_and_exact_current_text() {
        let mut syntax = SyntaxEngine::new(default_theme());
        for (before, after) in [
            ("# Heading", "# Heading é"),
            ("Some **bold** text", "Some **bolder** text"),
            (
                "[label](https://example.com)",
                "[labels](https://example.com)",
            ),
            ("```rust\nlet x = 1;\n```", "```rust\nlet xy = 1;\n```"),
        ] {
            let mut buffer = Buffer::empty_for_path(90, PathBuf::from("preview.md"));
            buffer.text = Rope::from_str(before);
            syntax.highlight_buffer_lines(&buffer, Some("md"), 0, 10);
            syntax.wait_for_idle();
            let styled = syntax.highlight_buffer_lines(&buffer, Some("md"), 0, 10);
            buffer.text = Rope::from_str(after);
            buffer.text_revision += 1;
            let pending = syntax.highlight_buffer_lines(&buffer, Some("md"), 0, 10);
            assert_eq!(rendered(&pending).join("\n"), after);
            if has_non_default_style(&styled) {
                assert!(has_non_default_style(&pending), "{after}");
            }
            syntax.wait_for_idle();
            let final_lines = syntax.highlight_buffer_lines(&buffer, Some("md"), 0, 10);
            assert_eq!(rendered(&final_lines).join("\n"), after);
            // Use distinct buffer revisions between independent samples.
            syntax.cache.clear();
        }
    }

    #[test]
    fn provisional_styles_follow_unicode_insertions_and_deletions() {
        let red = Style::default().fg(crate::style::Color::Red);
        let blue = Style::default().fg(crate::style::Color::Blue);
        let old = StyledLine {
            spans: vec![
                StyledSpan::styled("ébold", red),
                StyledSpan::styled(" tail", blue),
            ],
        };
        let inserted = provisional_line(&old, "ébo🙂ld tail");
        assert_eq!(inserted.spans[0].text, "ébo🙂ld");
        assert_eq!(inserted.spans[0].style, red);
        assert_eq!(inserted.spans[1], StyledSpan::styled(" tail", blue));
        let deleted = provisional_line(&old, "ébd tail");
        assert_eq!(deleted.spans[0], StyledSpan::styled("ébd", red));
        assert_eq!(deleted.spans[1], StyledSpan::styled(" tail", blue));
        let long = "x".repeat(10_000);
        assert_eq!(provisional_line(&old, &long), StyledLine::raw(long));
    }

    #[test]
    fn windowed_request_returns_only_the_requested_lines() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(62, PathBuf::from("sample.rs"));
        buffer.text = Rope::from_str("let a = 0;\nlet b = 1;\nlet c = 2;\nlet d = 3;\n");

        syntax.highlight_buffer_lines(&buffer, Some("rs"), 0, 4);
        syntax.wait_for_idle();

        let lines = syntax.highlight_buffer_lines(&buffer, Some("rs"), 1, 2);
        assert_eq!(rendered(&lines), vec!["let b = 1;", "let c = 2;"]);
    }

    #[test]
    fn plain_text_needs_no_worker_round_trip() {
        let mut syntax = SyntaxEngine::new(default_theme());
        let mut buffer = Buffer::empty_for_path(63, PathBuf::from("notes.txt"));
        buffer.text = Rope::from_str("a\tb\nsecond\n");

        // No grammar, so the very first call is already final.
        let lines = syntax.highlight_buffer_lines(&buffer, Some("txt"), 0, 2);
        assert_eq!(rendered(&lines), vec!["a   b", "second"]);
        assert!(syntax.in_flight.is_empty());
    }

    #[test]
    fn line_matches_compares_against_joined_spans() {
        let line = StyledLine {
            spans: vec![
                StyledSpan::raw("let "),
                StyledSpan::raw("x"),
                StyledSpan::raw(" = 1;"),
            ],
        };
        assert!(line_matches(&line, "let x = 1;"));
        assert!(!line_matches(&line, "let x = 2;"));
        assert!(!line_matches(&line, "let x = 1"));
        assert!(!line_matches(&line, "let x = 1; "));
    }

    fn has_non_default_style(lines: &[StyledLine]) -> bool {
        lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .any(|span| span.style != Style::default())
    }
}
