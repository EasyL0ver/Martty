use super::*;

#[test]
fn tool_call_is_a_render_boundary_before_a_fast_result_can_fold_it() {
    let event = AppEvent::Rpc {
        method: "session/update".into(),
        params: serde_json::json!({
            "sessionId": "root",
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "call-1",
                "title": "Subagent: inspect repo",
                "status": "in_progress",
                "rawInput": {"prompt": "inspect repo"}
            }
        }),
    };

    assert!(event_requires_immediate_frame(&event));
}

#[test]
fn parallel_tool_results_and_unrelated_updates_remain_batchable() {
    let result = AppEvent::Rpc {
        method: "session/update".into(),
        params: serde_json::json!({
            "sessionId": "root",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-1",
                "status": "completed"
            }
        }),
    };
    let text = AppEvent::Rpc {
        method: "session/update".into(),
        params: serde_json::json!({
            "sessionId": "root",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "done"}
            }
        }),
    };

    assert!(!event_requires_immediate_frame(&result));
    assert!(!event_requires_immediate_frame(&text));
}

#[test]
fn decoded_and_legacy_tool_calls_use_the_same_frame_boundary() {
    let decoded = AppEvent::Ui(crate::events::UiEvent::ToolCall {
        session: "root".into(),
        call_id: "call-1".into(),
        name: "bash".into(),
        arguments: "{}".into(),
    });
    let legacy = AppEvent::Rpc {
        method: "session.event".into(),
        params: serde_json::json!({
            "sessionId": "root",
            "event": {"type": "tool/call", "data": {"callId": "call-2"}}
        }),
    };

    assert!(event_requires_immediate_frame(&decoded));
    assert!(event_requires_immediate_frame(&legacy));
}

#[test]
fn continuous_streaming_has_a_frame_limit_and_flushes_the_last_update() {
    let start = Instant::now();
    let mut frames = FramePacer::new(start);
    let mut painted = 0;
    // An update every millisecond must not turn into 1000 frames/second.
    for millis in 0..1000 {
        let now = start + Duration::from_millis(millis);
        if frames.ready(now, true) {
            painted += 1;
            frames.painted(now);
        }
    }
    assert_eq!(painted, 31);

    let end = start + Duration::from_millis(1000);
    let wait = frames.wait(end, true);
    assert!(wait > Duration::ZERO && wait <= FRAME_INTERVAL);
    assert!(frames.ready(end + wait, true), "flush even if no more messages arrive");
    frames.painted(end + wait);
    assert_eq!(frames.wait(end + Duration::from_secs(1), false), IDLE_WAIT);
    assert!(!frames.ready(end + Duration::from_secs(1), false));
}

#[test]
fn fast_tool_result_waits_until_the_request_gets_an_immediate_frame() {
    let now = Instant::now();
    let mut frames = FramePacer::new(now);
    frames.painted(now);
    let (tx, rx) = mpsc::channel();
    let text = AppEvent::Ui(events::UiEvent::TextDelta {
        session: "root".into(), text: "working".into(),
    });
    tx.send(AppEvent::Ui(events::UiEvent::ToolCall {
        session: "root".into(), call_id: "fast".into(), name: "bash".into(), arguments: "{}".into(),
    })).unwrap();
    tx.send(AppEvent::Ui(events::UiEvent::ToolResult {
        session: "root".into(), call_id: "fast".into(), is_error: false, text: "done".into(), error: None,
    })).unwrap();

    let (batch, immediate) = collect_event_batch(text, &rx);
    assert_eq!(batch.len(), 2);
    assert!(matches!(batch.last(), Some(AppEvent::Ui(events::UiEvent::ToolCall { .. }))));
    assert!(!frames.ready(now, true));
    frames.immediate = immediate;
    assert!(frames.ready(now, true), "request bypasses streaming throttle");
    frames.painted(now);

    let (result, immediate) = collect_event_batch(rx.try_recv().unwrap(), &rx);
    assert!(matches!(result.as_slice(), [AppEvent::Ui(events::UiEvent::ToolResult { .. })]));
    assert!(!immediate);
    assert!(!frames.ready(now, true), "ordinary updates resume pacing after the request");
}

#[test]
fn input_interrupts_a_receive_burst_and_bypasses_the_frame_interval() {
    let now = Instant::now();
    let mut frames = FramePacer::new(now);
    frames.painted(now);
    let (tx, rx) = mpsc::channel();
    let input = AppEvent::Term(crossterm::event::Event::Key(
        crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('x'), crossterm::event::KeyModifiers::NONE,
        ),
    ));
    tx.send(AppEvent::Ui(events::UiEvent::TextDelta {
        session: "root".into(), text: "later".into(),
    })).unwrap();

    let (batch, immediate) = collect_event_batch(input, &rx);
    assert_eq!(batch.len(), 1);
    frames.immediate = immediate;
    assert!(frames.ready(now, true));
    assert_eq!(frames.wait(now, true), Duration::ZERO);
    assert!(rx.try_recv().is_ok(), "transport after input waits for its frame");
}

#[test]
fn receive_batches_yield_with_backlog_and_preserve_every_event() {
    let (tx, rx) = mpsc::channel();
    for n in 0..600 {
        tx.send(AppEvent::Ui(events::UiEvent::TextDelta {
            session: "root".into(), text: n.to_string(),
        })).unwrap();
    }
    let (first, immediate) = collect_event_batch(rx.try_recv().unwrap(), &rx);
    assert!(!immediate);
    assert!(first.len() < 600, "the UI must regain control before draining the backlog");
    let mut texts = Vec::new();
    for event in first.into_iter().chain(rx.try_iter()) {
        let AppEvent::Ui(events::UiEvent::TextDelta { text, .. }) = event else { panic!("expected delta") };
        texts.push(text);
    }
    assert_eq!(texts, (0..600).map(|n| n.to_string()).collect::<Vec<_>>());
}

fn replay_app() -> (App, Controller) {
    let root = std::env::temp_dir().join(format!("dsh-replay-{}", std::process::id()));
    let cfg = RuntimeConfig {
        bin: "demo".into(),
        cordis: "demo".into(),
        workspace: root.to_string_lossy().into_owned(),
        session_root: root.to_string_lossy().into_owned(),
        provider: "deepseek-official".into(),
        model: "deepseek-flash".into(),
        max_tokens: None,
        base_url: None,
        api_key: None,
        additional_directories: Vec::new(),
    };
    let (tx, _rx) = mpsc::channel::<AppEvent>();
    let ctl = Controller::start(cfg.clone(), true, None, tx.clone());
    let app = App::new(None, cfg, "s1".into(), true, false, tx);
    (app, ctl)
}

fn replay_event(n: usize) -> AppEvent {
    let session = "s1".to_string();
    AppEvent::Ui(match n % 3 {
        0 => events::UiEvent::UserMessage { session, text: format!("question {n}") },
        1 => events::UiEvent::ToolCall {
            session, call_id: format!("call-{n}"), name: "bash".into(), arguments: "{}".into(),
        },
        _ => events::UiEvent::TextDelta { session, text: format!("answer {n}") },
    })
}

#[test]
fn session_load_replay_paints_once_when_the_answer_lands_at_the_bottom() {
    let (mut app, ctl) = replay_app();
    let start = Instant::now();
    let mut frames = FramePacer::new(start);
    frames.painted(start);
    app.needs_redraw = false;
    app.handle(AppEvent::Ctl(crate::bus::CtlEvent::HistoryReplay { active: true }), &ctl);
    // A wheel flick on the blank screen while the history streams in.
    app.scroll_up = 7;

    let (_tx, rx) = mpsc::channel::<AppEvent>();
    let mut painted = 0;
    for n in 0..300 {
        let now = start + Duration::from_millis(5 * n as u64);
        let (batch, immediate) = collect_event_batch(replay_event(n), &rx);
        for ev in batch {
            app.handle(ev, &ctl);
        }
        frames.immediate |= immediate && app.needs_redraw;
        if frames.ready(now, paint_pending(&app, now)) {
            painted += 1;
            frames.painted(now);
            app.needs_redraw = false;
        }
        assert_eq!(frames.wait(now, paint_pending(&app, now)), IDLE_WAIT, "no busy loop while held");
    }
    assert_eq!(painted, 0, "replayed updates, tool calls included, must not paint one by one");

    app.handle(AppEvent::Ctl(crate::bus::CtlEvent::HistoryReplay { active: false }), &ctl);
    let end = start + Duration::from_millis(1500);
    assert!(frames.ready(end, paint_pending(&app, end)), "the answer draws the whole history at once");
    assert_eq!(app.scroll_up, 0, "the view opens at the latest messages");
}

#[test]
fn live_updates_without_a_load_keep_streaming_frames() {
    let (mut app, ctl) = replay_app();
    let now = Instant::now();
    app.needs_redraw = false;
    app.scroll_up = 3;
    app.handle(replay_event(2), &ctl);
    assert!(paint_pending(&app, now));
    assert_eq!(app.scroll_up, 3, "live output keeps the user's scroll position");
}

#[test]
fn replay_hold_is_bounded_and_waits_for_every_load() {
    let (mut app, _ctl) = replay_app();
    let start = Instant::now();
    app.needs_redraw = true;
    app.note_history_replay(true, start);
    app.note_history_replay(true, start);
    assert!(!paint_pending(&app, start));
    app.note_history_replay(false, start);
    assert!(!paint_pending(&app, start), "a second load is still replaying");
    let late = start + crate::app::HISTORY_REPLAY_HOLD_MAX;
    assert!(paint_pending(&app, late), "a load that never answers stops holding the screen");
    app.note_history_replay(false, late);
    app.note_history_replay(false, late);
    assert!(paint_pending(&app, start), "extra answers do not underflow into a hold");
}
