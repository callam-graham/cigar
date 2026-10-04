use super::*;

fn job(text: &str, query: &str) -> LineJob {
    LineJob {
        request: LineRequest {
            generation: 0,
            session: 0,
            source: Source {
                buffer_id: 1,
                revision: 0,
            },
            pane: 0,
            origin: None,
            query: query.to_string(),
        },
        text: Rope::from_str(text),
        source_epoch: 0,
    }
}

// Independent reference for the original full-sort matching semantics.
fn reference_score(label: &str, input: &str) -> Option<usize> {
    let needle = input
        .chars()
        .flat_map(char::to_lowercase)
        .collect::<Vec<_>>();
    let hay = label
        .chars()
        .flat_map(char::to_lowercase)
        .collect::<Vec<_>>();
    if needle.is_empty() {
        return Some(0);
    }
    let mut next = 0;
    let mut score = 0;
    let mut previous = None;
    for (index, ch) in hay.into_iter().enumerate() {
        if ch == needle[next] {
            score += previous.map_or(index, |prev| index.saturating_sub(prev).saturating_sub(1));
            previous = Some(index);
            next += 1;
            if next == needle.len() {
                return Some(score);
            }
        }
    }
    None
}

#[test]
fn streaming_fuzzy_queries_and_top_k_preserve_full_sort_ranking() {
    let text = (0..750)
        .map(|line| {
            format!(
                "{}item {line}: {}\r\n",
                " ".repeat(line % 8),
                ["Alpha", "a---l---p", "İstanbul", "Σigma", "plain"][line % 5]
            )
        })
        .collect::<String>();
    let tokens = Cancellation::default();
    let index = LineIndex::build(&job(&text, ""), &tokens).unwrap();
    for query in [
        "",
        "alp",
        "ALPHA",
        "line",
        "li",
        "731",
        "İs",
        "Σi",
        "not a match",
    ] {
        let mut reference = index
            .rows
            .iter()
            .filter_map(|row| {
                let label = reference_score(&row.label, query);
                let annotation = reference_score("line", query);
                let score = match (label, annotation) {
                    (Some(a), Some(b)) => a.min(b),
                    (Some(a), None) | (None, Some(a)) => a,
                    _ => return None,
                };
                Some((score, row.label.clone(), row.line))
            })
            .collect::<Vec<_>>();
        if !query.is_empty() {
            reference.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        }
        reference.truncate(MAX_CANDIDATES);
        let ranked = index.rank(&job(&text, query), &tokens);
        let prepared = FuzzyQuery::new(query);
        assert_eq!(ranked.len(), reference.len(), "{query:?}");
        for (candidate, (_, label, line)) in ranked.iter().zip(reference) {
            assert_eq!(candidate.label, label, "{query:?}");
            assert!(matches!(candidate.action, CandidateAction::GotoLine(row) if row == line));
            let normalized = candidate
                .label
                .chars()
                .flat_map(char::to_lowercase)
                .collect::<String>();
            assert_eq!(
                prepared.score(&candidate.label),
                reference_score(&candidate.label, query)
            );
            assert_eq!(
                prepared.score_normalized(&normalized),
                reference_score(&candidate.label, query)
            );
        }
    }
}

#[test]
fn line_index_bounds_previews_and_uses_rope_rows_and_terminators() {
    let text = format!(
        "\t\n\u{2003}\r\n{}\r\n{}body\rfinal\u{2028}",
        "界".repeat(100_000),
        " ".repeat(2_000)
    );
    let index = LineIndex::build(&job(&text, ""), &Cancellation::default()).unwrap();
    assert_eq!(index.rows.len(), 3);
    assert_eq!(index.rows[0].line, 2);
    assert_eq!(
        index.rows[0].label,
        format!("    3: {}", "界".repeat(PREVIEW_CHARS))
    );
    assert_eq!(index.rows[1].line, 3);
    assert_eq!(
        index.rows[1].label,
        format!("    4: {}", " ".repeat(PREVIEW_CHARS))
    );
    assert_eq!(index.rows[2].label, "    5: final");
    assert!(
        index
            .rows
            .iter()
            .all(|row| row.label.chars().count() <= PREVIEW_CHARS + 7)
    );
}

#[test]
fn query_cancellation_keeps_a_reusable_index_and_revisions_replace_it() {
    let tokens = Cancellation::default();
    let mut cache = IndexCache::default();
    let first = job("alpha\nbeta\n", "alpha");
    tokens.query.store(1, Ordering::Release);
    assert!(cache.search(&first, &tokens).is_empty());
    assert_eq!(
        cache.builds, 1,
        "typing does not abort unchanged-source indexing"
    );
    let mut next = job("alpha\nbeta\n", "beta");
    next.request.generation = 1;
    assert_eq!(cache.search(&next, &tokens)[0].label, "    2: beta");
    assert_eq!(cache.builds, 1);
    next.request.source.revision = 1;
    next.text = Rope::from_str("new beta");
    assert_eq!(cache.search(&next, &tokens)[0].label, "    1: new beta");
    assert_eq!(cache.builds, 2);
    assert_eq!(cache.entries.len(), 1);
    for id in [2, 3] {
        next.request.source.buffer_id = id;
        cache.search(&next, &tokens);
    }
    assert_eq!(cache.entries.len(), INDEX_CACHE_SIZE);
    tokens.source.store(1, Ordering::Release);
    assert!(cache.search(&next, &tokens).is_empty());
    assert_eq!(
        cache.builds, 4,
        "stale snapshots do not build another index"
    );
}

#[test]
fn obsolete_line_replies_cannot_update_a_new_picker_origin() {
    for change in [
        "query", "revision", "pane", "origin", "buffer", "closed", "cancel", "reopen",
    ] {
        let mut app = App::new().unwrap();
        app.editor.current_mut().replace_text("alpha\nbeta", false);
        app.open_goto_line_prompt();
        let request = app.consult_line.desired.clone().unwrap();
        app.consult_line.inflight = Some(request.generation);
        match change {
            "query" => app.minibuffer.input = "beta".into(),
            "revision" => app.editor.current_mut().replace_text("new text", false),
            "pane" => app.active_pane = 1,
            "origin" => app.preview_origin = None,
            "buffer" => {
                let index = app.editor.add_buffer(Buffer::scratch(99));
                app.switch_current_buffer(index, false);
            }
            "closed" => {
                app.remove_buffer_with_cleanup(request.source.buffer_id);
            }
            "cancel" => {
                app.finish_minibuffer_preview(false);
                app.focus = Focus::Editor;
            }
            "reopen" => app.open_goto_line_prompt(),
            _ => unreachable!(),
        }
        let cursor = app.editor.current().cursor;
        let candidates = app
            .minibuffer
            .candidates
            .iter()
            .map(|row| row.label.clone())
            .collect::<Vec<_>>();
        assert!(
            !app.apply_consult_line_result(
                request,
                vec![Candidate {
                    label: "obsolete".into(),
                    annotation: "line".into(),
                    action: CandidateAction::GotoLine(0),
                }]
            ),
            "{change}"
        );
        assert_eq!(app.editor.current().cursor, cursor, "{change}");
        assert_eq!(
            app.minibuffer
                .candidates
                .iter()
                .map(|row| row.label.clone())
                .collect::<Vec<_>>(),
            candidates,
            "{change}"
        );
    }
}

#[test]
fn queued_queries_coalesce_and_enter_waits_for_current_results() {
    let mut app = App::new().unwrap();
    app.editor
        .current_mut()
        .replace_text("alpha\nbeta\ngamma", false);
    app.open_goto_line_prompt();
    let old = app.consult_line.desired.clone().unwrap();
    app.consult_line.inflight = Some(old.generation);
    for query in ["beta", "gamma"] {
        app.minibuffer.input = query.into();
        app.refresh_minibuffer_state(MinibufferMode::GotoLine);
    }
    assert_eq!(
        app.consult_line.pending.as_ref().unwrap().request.query,
        "gamma"
    );
    assert!(app.minibuffer.candidates.is_empty());
    app.accept_minibuffer(MinibufferMode::GotoLine);
    assert_eq!(app.focus, Focus::Minibuffer(MinibufferMode::GotoLine));
    assert!(!app.apply_consult_line_result(old, Vec::new()));
    app.service_consult_line();
    assert_eq!(app.minibuffer.candidates[0].label, "    3: gamma");
    assert_eq!(app.consult_line.cache.builds, 1);
    app.accept_minibuffer(MinibufferMode::GotoLine);
    assert_eq!(app.focus, Focus::Editor);
    assert_eq!(app.editor.current().line_col().0, 2);
}

#[test]
fn real_worker_delivers_bounded_results_forgets_indexes_and_stops() {
    let cancellation = Arc::new(Cancellation::default());
    let (tx, rx) = mpsc::channel();
    let (wake_tx, _wake_rx) = mpsc::sync_channel(1);
    let mut worker = Worker::start(AppEventSender::with_wake(tx, wake_tx), cancellation.clone());
    worker
        .tx
        .send(WorkerCommand::Search(job("before needle", "needle")))
        .unwrap();
    let AppEvent::ConsultLineReady { candidates, .. } =
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    else {
        panic!("line results");
    };
    assert_eq!(candidates[0].label, "    1: before needle");
    worker.tx.send(WorkerCommand::Forget(1)).unwrap();
    worker
        .tx
        .send(WorkerCommand::Search(job("after needle", "needle")))
        .unwrap();
    let AppEvent::ConsultLineReady { candidates, .. } =
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    else {
        panic!("line results");
    };
    assert_eq!(candidates[0].label, "    1: after needle");
    cancellation.query.store(1, Ordering::Release);
    worker
        .tx
        .send(WorkerCommand::Search(job("ignored", "needle")))
        .unwrap();
    let AppEvent::ConsultLineReady { candidates, .. } =
        rx.recv_timeout(Duration::from_secs(5)).unwrap()
    else {
        panic!("line results");
    };
    assert!(candidates.is_empty());
    let thread = worker.thread.take().unwrap();
    drop(worker);
    thread.join().expect("worker stopped");
}
