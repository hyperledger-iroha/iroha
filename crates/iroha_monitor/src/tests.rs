//! Operator workflow regressions. Inspect the rendered cells as well as state.
use super::*;
use crate::fetch::{MetricsSnapshot, NoticeKind, PeerNotice, PeerSnapshot, StatusPayload};
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::{backend::TestBackend, buffer::Buffer};

fn live(peers: usize) -> AppState {
    AppState::new(
        (0..peers)
            .map(|i| format!("http://127.0.0.1:{}", 8080 + i))
            .collect(),
        Duration::from_millis(800),
        ascii::AsciiConfig::default(),
        false,
    )
}

fn sample(blocks: u64, observed_at_ms: u64) -> PeerSnapshot {
    PeerSnapshot {
        status: Some(StatusPayload {
            blocks,
            observed_at_ms,
            txs_approved: 321,
            txs_rejected: 1,
            commit_time_ms: 87,
            ..Default::default()
        }),
        metrics: MetricsSnapshot {
            gas_used: Some(117),
            fee_units: Some(42),
            fee_scale: Some(3),
        },
        latency: Some(Duration::from_millis(5)),
        ..Default::default()
    }
}

fn key(app: &mut AppState, code: KeyCode) {
    assert!(matches!(
        app.handle_key(code, KeyModifiers::NONE),
        FrameAction::Draw
    ));
}

fn screen(app: &AppState, width: u16, height: u16) -> (String, Buffer) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| render_ui(frame, app)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let text = buffer
        .content()
        .chunks(usize::from(width))
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    (text, buffer)
}

#[test]
fn cli_separates_live_demo_and_opt_in_intro() {
    let args = Args::try_parse_from([
        "monitor",
        "--attach",
        "localhost:8080",
        "--committee-size",
        "4",
    ])
    .unwrap();
    assert!(!args.intro && !args.spawn_lite);
    assert_eq!(args.committee_size, Some(4));
    for flags in [
        vec!["--spawn-lite", "--attach", "localhost"],
        vec!["--attach", "localhost", "--peers", "3"],
        vec!["--attach", "localhost", "--committee-size", "2"],
        vec!["--demo-snapshot", "overview", "--attach", "localhost"],
        vec!["--midi-player", "player"],
        vec![
            "--attach",
            "localhost",
            "--operator-private-key-file",
            "key",
        ],
        vec![
            "--attach",
            "localhost",
            "--network-id",
            "bad-hash",
            "--operator-private-key-file",
            "key",
        ],
    ] {
        assert!(
            Args::try_parse_from(std::iter::once("monitor").chain(flags.iter().copied())).is_err(),
            "{flags:?}"
        );
    }
    assert!(
        Args::try_parse_from(["monitor", "--intro", "--no-audio"])
            .unwrap()
            .intro
    );
    assert!(
        Args::try_parse_from(["monitor", "--spawn-lite", "--demo-snapshot", "overview"]).is_ok()
    );
    assert_eq!(
        normalize_endpoint("torii.local:8080/").unwrap(),
        "http://torii.local:8080"
    );
    for url in [
        "ssh://bad",
        "",
        "https://x/torii?param=1",
        "https://user@host",
    ] {
        assert!(normalize_endpoint(url).is_err(), "{url}");
    }
}

#[test]
fn interactive_music_defaults_on_independently_of_the_intro() {
    for args in [
        vec!["monitor"],
        vec!["monitor", "--bgm"],
        vec!["monitor", "--spawn-lite"],
        vec!["monitor", "--attach", "localhost:8080"],
    ] {
        let options = Args::parse_from(args).theme_options();
        assert!(options.audio && !options.animate && options.midi_player.is_none());
    }
    assert!(
        !Args::parse_from(["monitor", "--no-audio"])
            .theme_options()
            .audio
    );
    let intro = Args::parse_from(["monitor", "--intro", "--no-audio"]).theme_options();
    assert!(intro.animate && !intro.audio);
    assert!(Args::try_parse_from(["monitor", "--bgm", "--no-audio"]).is_err());
    assert!(
        Args::try_parse_from([
            "monitor",
            "--bgm",
            "--spawn-lite",
            "--demo-snapshot",
            "overview"
        ])
        .is_err()
    );
}

#[test]
fn music_key_and_status_are_shared_by_every_page_but_search_owns_text() {
    let mut app = live(1);
    for page in Page::ALL {
        app.page = page;
        assert!(matches!(
            app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE),
            FrameAction::ToggleMusic
        ));
        for (status, hint) in [
            (MusicStatus::Off, "m music off"),
            (MusicStatus::On, "m music on"),
            (MusicStatus::Unavailable, "m retry music"),
        ] {
            app.music = status;
            for width in [35, 48, 80, 120] {
                let (text, _) = screen(&app, width, 16);
                assert!(text.lines().last().unwrap().contains(hint), "{text}");
            }
        }
    }
    assert!(matches!(
        app.handle_key(KeyCode::Char('m'), KeyModifiers::CONTROL),
        FrameAction::Draw
    ));
    key(&mut app, KeyCode::Char('/'));
    key(&mut app, KeyCode::Char('m'));
    assert_eq!(app.search_query, "m");
    assert!(screen(&app, 48, 16).0.contains("search /m_"));
    key(&mut app, KeyCode::Enter);
    assert!(screen(&app, 48, 16).0.contains("m retry music"));
}

#[test]
fn headless_limits_and_terminal_selection() {
    for input in [false, true] {
        for output in [false, true] {
            assert_eq!(interactive_terminal(input, output), input && output);
        }
    }
    let mut args = Args::parse_from(["monitor"]);
    assert_eq!(headless_limit_from_args(&args), Some(240));
    args.headless_max_frames = Some(0);
    assert_eq!(headless_limit_from_args(&args), None);
    let mut cap = Some(2);
    assert!(consume_headless_frame(&mut cap));
    assert!(!consume_headless_frame(&mut cap));
    assert!(should_fallback_to_headless(&io::Error::from_raw_os_error(
        25
    )));
}

#[test]
fn signed_reads_report_empty_lane_lists_and_compare_fresh_rounds() {
    let mut app = live(4);
    app.committee_size = Some(4);
    for index in 0..4 {
        let mut snapshot = sample(2, 10);
        snapshot.details = consensus::demo(index + 1, 4, snapshot.status.as_ref().unwrap());
        snapshot.details.lanes = Some(Vec::new());
        snapshot.details.responded = true;
        snapshot.details.signed = true;
        app.update_peer(PeerUpdate { index, snapshot });
    }
    let line = format_headless_line(&app);
    assert!(
        line.contains("Round 3 view 0 · 4 signers observed / 3 needed"),
        "{line}"
    );
    assert_eq!(
        line.matches("committed 2 applied 2 round 3 view 0 Sumeragi lanes 0")
            .count(),
        4
    );
    app.page = Page::DataSpaces;
    assert!(
        screen(&app, 80, 20)
            .0
            .contains("No Sumeragi lane records reported")
    );

    let mut partial = app.peers[0].latest.clone().unwrap();
    partial.details.global = None;
    partial.details.global_error = Some("403 Forbidden".into());
    app.update_peer(PeerUpdate {
        index: 0,
        snapshot: partial,
    });
    let line = format_headless_line(&app);
    assert!(line.contains("3 signers observed / 3 needed"), "{line}");
    assert!(line.contains("round unavailable (403 Forbidden) Sumeragi lanes 0"));
    assert_eq!(app.peers[0].health, PeerHealth::Degraded);

    let mut other = app.peers[1].latest.clone().unwrap();
    other.details.global.as_mut().unwrap().instance = "other".into();
    app.update_peer(PeerUpdate {
        index: 1,
        snapshot: other,
    });
    assert!(!format_headless_line(&app).contains("signers observed"));
}

#[test]
fn lane_activation_uses_global_application_and_retains_observers() {
    let mut app = live(1);
    app.page = Page::DataSpaces;
    let mut snapshot = sample(62, 1);
    snapshot.status.as_mut().unwrap().dataspace_catalog.push(
        iroha_torii_shared::status::NexusDataspaceCatalogStatus {
            lane_alias: "default".into(),
            ..Default::default()
        },
    );
    snapshot.details.lanes = Some(vec![consensus::Lane {
        lane: 2,
        active_from: 62,
        merged_at: 62,
        committee_size: 4,
        ..Default::default()
    }]);
    let start = app.started;
    let mut observe = |snapshot: &PeerSnapshot, elapsed| {
        let mut snapshot = snapshot.clone();
        snapshot.status.as_mut().unwrap().observed_at_ms += elapsed;
        app.record(
            PeerUpdate { index: 0, snapshot },
            start + Duration::from_millis(elapsed),
        );
        (
            app.peers[0].health,
            format_headless_line(&app),
            screen(&app, 110, 28).0,
        )
    };
    let (health, line, page) = observe(&snapshot, 0);
    assert_eq!(health, PeerHealth::Healthy);
    assert!(page.contains("Activation unknown") && line.contains("Activation unknown"));
    snapshot.details.global = Some(consensus::Round {
        committed_height: 62,
        applied_height: 61,
        ..Default::default()
    });
    let (health, line, page) = observe(&snapshot, 800);
    assert_eq!(health, PeerHealth::Healthy);
    assert!(line.contains("data space 0 lane 2 Pending activation from global 62"));
    assert!(page.contains("Active from global 62"));
    assert!(page.contains("Last merge at global —"));
    assert!(!line.contains("merged 0 at global"));
    snapshot.details.global.as_mut().unwrap().applied_height = 62;
    let (health, line, page) = observe(&snapshot, 1600);
    assert_eq!(health, PeerHealth::Healthy);
    assert!(line.contains("Waiting for instance") && !line.contains("WARN"));
    assert!(page.contains("0 local instances") && page.contains("Lane 0  default  Global route"));
    let mut interrupted = snapshot.clone();
    interrupted.details.global = None;
    interrupted.details.global_error = Some("request deadline elapsed".into());
    assert!(observe(&interrupted, 2400).1.contains("Activation unknown"));
    snapshot.details.global.as_mut().unwrap().applied_height = 63;
    assert_eq!(observe(&snapshot, 6599).0, PeerHealth::Healthy);
    let (health, line, page) = observe(&snapshot, 6600);
    assert_eq!(health, PeerHealth::Degraded);
    assert!(page.contains("Lane 2  No local instance"));
    assert!(line.contains("Lane 2 No local instance · inspect Data spaces"));
    snapshot.details.lanes.as_mut().unwrap()[0].instance = Some(consensus::Round {
        height: 1,
        abstaining: true,
        ..Default::default()
    });
    let (health, line, page) = observe(&snapshot, 7400);
    assert_eq!(health, PeerHealth::Healthy);
    assert!(page.contains("1 local instance"));
    assert!(page.contains("Role Observer"));
    assert!(line.contains("lane 2 Running") && line.contains("certified 0 applied 0 merged 0"));
    // A later disappearance at an already active height is a real issue.
    snapshot.details.lanes.as_mut().unwrap()[0].instance = None;
    assert_eq!(observe(&snapshot, 8200).0, PeerHealth::Degraded);
}

#[test]
fn lane_progress_distinguishes_local_tip_and_merge_carrier() {
    let mut app = live(1);
    app.page = Page::DataSpaces;
    let mut snapshot = sample(90, 1);
    snapshot.details.lanes = Some(vec![consensus::Lane {
        lane: 1,
        dataspace: 5,
        active_from: 42,
        merged: 7,
        merged_at: 73,
        closing: Some(88),
        rescued: u64::MAX,
        committee_size: 4,
        instance: Some(consensus::Round {
            committed_height: 9,
            applied_height: 8,
            height: 10,
            view: 3,
            signer: Some("validator".into()),
            ..Default::default()
        }),
        ..Default::default()
    }]);
    app.update_peer(PeerUpdate {
        index: 0,
        snapshot: snapshot.clone(),
    });
    let line = format_headless_line(&app);
    assert!(line.contains("data space 5 lane 1 Closing"));
    assert!(line.contains("round 10 view 3 certified 9 applied 8 merged 7 at global 73"));
    let page = screen(&app, 120, 28).0;
    for item in [
        "Lane 1  Closing",
        "Active from global 42",
        "Last merge at global 73",
        "Closing at global 88",
        "Rescued 18446744073709551615",
        "Role Validator",
    ] {
        assert!(page.contains(item), "{item} missing in {page}");
    }
    let lane = &mut snapshot.details.lanes.as_mut().unwrap()[0];
    lane.merged = u64::MAX;
    lane.instance.as_mut().unwrap().halted = Some("Driver anomaly".into());
    app.update_peer(PeerUpdate { index: 0, snapshot });
    assert_eq!(app.peers[0].health, PeerHealth::Degraded);
    assert!(format_headless_line(&app).contains("merged 18446744073709551615 at global 73"));
    assert!(screen(&app, 80, 28).0.contains("Halted · Driver anomaly"));
}

#[test]
fn headless_signer_comparison_is_independent_of_peer_order() {
    for awaiting in [0, 3] {
        let mut app = live(4);
        app.committee_size = Some(4);
        for index in 0..4 {
            let mut snapshot = sample(2, 10);
            snapshot.details = consensus::demo(index + 1, 4, snapshot.status.as_ref().unwrap());
            if index == awaiting {
                let round = snapshot.details.global.as_mut().unwrap();
                round.leader = None;
                round.awaiting = true;
            }
            app.update_peer(PeerUpdate { index, snapshot });
        }
        assert!(format_headless_line(&app).contains("3 signers observed / 3 needed"));
        let mut conflict = app.peers[1].latest.clone().unwrap();
        conflict.details.global.as_mut().unwrap().leader = Some("other".into());
        app.update_peer(PeerUpdate {
            index: 1,
            snapshot: conflict,
        });
        let line = format_headless_line(&app);
        assert!(line.contains("conflicting leaders"));
        assert!(!line.contains("signers observed"));
    }
}

#[test]
fn operator_errors_preserve_public_status_and_flag_only_requested_access() {
    let mut app = live(1);
    let mut snapshot = sample(2, 10);
    snapshot.details.responded = true;
    snapshot.details.global_error = Some("401 Unauthorized".into());
    snapshot.details.lanes_error = Some("401 Unauthorized".into());
    app.update_peer(PeerUpdate {
        index: 0,
        snapshot: snapshot.clone(),
    });
    let line = format_headless_line(&app);
    assert!(line.contains("round and lanes unavailable (401 Unauthorized)"));
    assert!(!line.contains("Sumeragi lanes 0"));
    assert_eq!(app.peers[0].health, PeerHealth::Healthy);

    snapshot.details.signed = true;
    snapshot.details.global_error = None;
    snapshot.details.global = Some(consensus::Round::default());
    app.update_peer(PeerUpdate {
        index: 0,
        snapshot: snapshot.clone(),
    });
    let line = format_headless_line(&app);
    assert!(line.contains("Attention 1"), "{line}");
    assert!(line.contains("WARN height 2"));
    assert!(line.contains("lanes unavailable (401 Unauthorized)"));
    assert!(line.contains("Signed read failed"));
    snapshot.details.lanes_error = None;
    snapshot.details.lanes = Some(Vec::new());
    app.update_peer(PeerUpdate { index: 0, snapshot });
    assert_eq!(app.peers[0].health, PeerHealth::Healthy);
    assert!(format_headless_line(&app).contains("Sumeragi lanes 0"));
}

#[test]
fn replicated_observations_do_not_multiply_ledger_counters() {
    let mut app = live(4);
    for index in 0..4 {
        app.update_peer(PeerUpdate {
            index,
            snapshot: sample(100, 10),
        });
    }
    let output = format_headless_line(&app);
    for term in [
        "LIVE",
        "Tip 100",
        "Fresh 4/4",
        "At tip 4/4",
        "Attention 0",
        "tx 321/1",
        "gas 117 fees 0.042 p95-ms 87",
        "telemetry online",
    ] {
        assert!(output.contains(term), "{term} in {output}");
    }
    assert!(!output.contains("Tip 400"));
    app.update_peer(PeerUpdate {
        index: 0,
        snapshot: PeerSnapshot::default(),
    });
    assert_eq!(app.tip(), Some(100));
    assert!(format_headless_line(&app).contains("Fresh 3/4"));
}

#[test]
fn a_capability_notice_does_not_replace_headless_recovery() {
    let mut app = live(1);
    let start = app.started;
    let unavailable = PeerSnapshot {
        notices: vec![PeerNotice {
            kind: NoticeKind::StatusUnavailable,
            level: NoticeLevel::Warning,
            message: "503 Service Unavailable".into(),
        }],
        ..Default::default()
    };
    app.record(
        PeerUpdate {
            index: 0,
            snapshot: unavailable,
        },
        start,
    );
    assert_eq!(app.peers[0].health, PeerHealth::Unavailable);
    let mut restored = sample(3, 6);
    restored.notices.push(PeerNotice {
        kind: NoticeKind::SmHelpersAdvertised,
        level: NoticeLevel::Info,
        message: "peer advertises SM helpers".into(),
    });
    for seconds in [1, 2] {
        app.record(
            PeerUpdate {
                index: 0,
                snapshot: restored.clone(),
            },
            start + Duration::from_secs(seconds),
        );
        assert!(format_headless_line(&app).contains("telemetry restored after 1s"));
    }
}

#[test]
fn incident_details_and_recovery_survive_filtering_and_failed_samples() {
    let mut app = live(2);
    let start = app.started;
    for index in 0..2 {
        app.record(
            PeerUpdate {
                index,
                snapshot: sample(250, 1),
            },
            start,
        );
    }
    for ch in "/8081".chars() {
        key(&mut app, KeyCode::Char(ch));
    }
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.focus, Some(1));
    let fail = PeerSnapshot {
        notices: vec![PeerNotice {
            kind: NoticeKind::StatusFetchFailed,
            level: NoticeLevel::Critical,
            message: "status deadline elapsed".into(),
        }],
        ..Default::default()
    };
    for second in [1, 3, 4] {
        app.record(
            PeerUpdate {
                index: 1,
                snapshot: fail.clone(),
            },
            start + Duration::from_secs(second),
        );
    }
    assert_eq!(app.focus, Some(1));
    assert_eq!(app.peers[1].health, PeerHealth::Offline);
    assert_eq!(
        app.events
            .iter()
            .filter(|e| e.message.contains("deadline"))
            .count(),
        1
    );
    let (text, _) = screen(&app, 80, 24);
    assert!(
        text.contains("No status for 3s") && text.contains("Last height 250"),
        "{text}"
    );
    app.record(
        PeerUpdate {
            index: 1,
            snapshot: sample(250, 6),
        },
        start + Duration::from_secs(5),
    );
    // The other peer also crosses its stale threshold at this instant.
    assert_eq!(
        app.events
            .iter()
            .filter(|event| event.utc == app.start_utc + 5
                && event.severity == EventSeverity::Recovery
                && event.message == "127.0.0.1:8081: telemetry restored after 4s")
            .count(),
        1
    );
    assert_eq!(app.peers[0].health, PeerHealth::Stale);
    assert_eq!(app.peers[1].health, PeerHealth::Healthy);
    key(&mut app, KeyCode::Char('f'));
    assert!(app.selected_peer().is_none());
    key(&mut app, KeyCode::Char('x'));
    assert_eq!(app.focus, Some(0));
    assert_eq!(app.visible_peer_indices(), vec![0]);
    assert_eq!(peer::timestamp(86_401), "00:00:01");
}

#[test]
fn malformed_status_and_optional_metric_restrictions_have_distinct_states() {
    let mut app = live(1);
    let mut snapshot = sample(10, 1);
    snapshot.metrics = MetricsSnapshot::default();
    snapshot.notices.push(PeerNotice {
        kind: NoticeKind::MetricsUnavailable,
        level: NoticeLevel::Info,
        message: "metrics disabled by profile".into(),
    });
    app.update_peer(PeerUpdate { index: 0, snapshot });
    assert_eq!(app.peers[0].health, PeerHealth::Healthy);
    assert!(format_headless_line(&app).contains("gas —"));
    let mut failed = sample(10, 2);
    failed.notices.push(PeerNotice {
        kind: NoticeKind::MetricsFetchFailed,
        level: NoticeLevel::Warning,
        message: "scrape failed".into(),
    });
    app.update_peer(PeerUpdate {
        index: 0,
        snapshot: failed,
    });
    assert_eq!(app.peers[0].health, PeerHealth::Metrics);
    assert_eq!(app.peers[0].note(), "scrape failed");
    for (kind, health) in [
        (NoticeKind::StatusParseFailed, PeerHealth::Invalid),
        (NoticeKind::StatusPayloadTooLarge, PeerHealth::Invalid),
        (NoticeKind::StatusUnavailable, PeerHealth::Unavailable),
    ] {
        let snapshot = PeerSnapshot {
            notices: vec![PeerNotice {
                kind,
                level: NoticeLevel::Warning,
                message: "invalid observation".into(),
            }],
            ..Default::default()
        };
        app.update_peer(PeerUpdate { index: 0, snapshot });
        assert_eq!(app.peers[0].health, health);
        assert_eq!(app.tip(), None);
    }
}

#[test]
fn exact_lag_distinct_ports_and_selected_row_contrast() {
    let mut app = live(2);
    for (index, height) in [10_001, 10_499].into_iter().enumerate() {
        app.update_peer(PeerUpdate {
            index,
            snapshot: sample(height, 1),
        });
    }
    for width in [80, 120] {
        let (text, buffer) = screen(&app, width, 24);
        for term in [
            "10001",
            "10499",
            "498",
            "BEHIND",
            ":8080",
            ":8081",
            "Fees 0.042",
            "Alerts & Activity",
            "↑↓ peer",
        ] {
            assert!(text.contains(term), "missing {term} in {text}");
        }
        let row = text.lines().position(|s| s.contains('›')).unwrap();
        let line = text.lines().nth(row).unwrap();
        let gas = line
            .chars()
            .collect::<Vec<_>>()
            .windows(3)
            .position(|s| s == ['1', '1', '7'])
            .unwrap();
        let cell = &buffer.content()[row * usize::from(width) + gas];
        assert_eq!(cell.bg, MONITOR_THEME.selected_bg);
        assert_ne!(cell.fg, cell.bg);
    }
    assert_eq!(app.visible_peer_indices(), [0, 1]);
    key(&mut app, KeyCode::Char('s'));
    assert_eq!(app.visible_peer_indices(), [1, 0]);
    key(&mut app, KeyCode::Down);
    assert_eq!(app.focus, Some(1));
    key(&mut app, KeyCode::Up);
    assert_eq!(app.focus, Some(0));
}

#[test]
fn fee_scale_and_chart_tail_preserve_missing_data() {
    let mut metrics = MetricsSnapshot::default();
    assert_eq!(fee_amount(&metrics), "—");
    metrics.fee_units = Some(42);
    for (scale, expected) in [
        (None, "42 units"),
        (Some(3), "0.042"),
        (Some(1), "4.2"),
        (Some(0), "42"),
        (Some(99), "42e-99"),
    ] {
        metrics.fee_scale = scale;
        assert_eq!(fee_amount(&metrics), expected);
    }
    let mut app = live(1);
    app.show_gas_trend = true;
    for n in 0..200 {
        let mut snapshot = sample(n, n + 1);
        snapshot.metrics.gas_used = match n {
            0 => Some(1000),
            198 => None,
            199 => Some(500),
            _ => Some(1),
        };
        app.update_peer(PeerUpdate { index: 0, snapshot });
    }
    assert_eq!(app.peers[0].gas.len(), 180);
    let (text, _) = screen(&app, 80, 32);
    assert!(text.contains("now 500  min 1  max 500"), "{text}");
    assert!(text.lines().any(|line| line.ends_with("·█│")), "{text}");
}

#[test]
fn compact_views_keys_and_windows_keep_the_focus() {
    let mut app = live(30);
    for index in 0..30 {
        app.update_peer(PeerUpdate {
            index,
            snapshot: sample(42, 1),
        });
    }
    app.focus = Some(18);
    let (text, _) = screen(&app, 80, 24);
    assert!(text.contains(":8098"), "{text}");
    for (n, page) in Page::ALL.into_iter().enumerate() {
        key(&mut app, KeyCode::Char(['1', '2', '3', '4'][n]));
        assert_eq!(app.page, page);
        for (w, h) in [(20, 4), (48, 16), (80, 24), (120, 48)] {
            let (text, _) = screen(&app, w, h);
            assert!(text.contains("LIVE"), "{text}");
        }
    }
    key(&mut app, KeyCode::Tab);
    assert_eq!(app.page, Page::Overview);
    for ch in "/no-such-endpoint".chars() {
        key(&mut app, KeyCode::Char(ch));
    }
    assert!(app.focus.is_none());
    key(&mut app, KeyCode::Esc);
    assert!(app.focus.is_some());
    assert!(matches!(
        app.handle_key(KeyCode::Char('q'), KeyModifiers::NONE),
        FrameAction::Quit
    ));
    assert!(matches!(
        app.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL),
        FrameAction::Quit
    ));
}

#[test]
fn alerts_are_bounded_and_scrolling_stops_on_the_last_page() {
    let mut app = live(40);
    for index in 0..40 {
        app.update_peer(PeerUpdate {
            index,
            snapshot: sample(1, 1),
        });
    }
    assert_eq!(app.events.len(), 32);
    assert!(app.events.front().unwrap().message.contains("8088"));
    screen(&app, 80, 24);
    for _ in 0..20 {
        key(&mut app, KeyCode::PageDown);
    }
    assert_eq!(app.scroll, app.scroll_limit.get());
    let (text, _) = screen(&app, 80, 24);
    assert!(text.contains("8088"), "{text}");
    key(&mut app, KeyCode::PageUp);
    assert!(app.scroll < app.scroll_limit.get());
    key(&mut app, KeyCode::Home);
    assert_eq!(app.scroll, 0);
}
#[tokio::test]
async fn interactive_frame_renders_a_response_before_the_next_poll() {
    use crossterm::event::{KeyCode, KeyModifiers};
    let refresh = Duration::from_secs(60);
    let endpoints = vec!["stub://peer/1/1".to_owned()];
    let mut fetcher = PeerFetcher::new(endpoints.clone(), refresh, None).unwrap();
    let mut app = AppState::new(endpoints, refresh, ascii::AsciiConfig::default(), true);
    let (tx, mut input) = mpsc::channel(2);
    let mut ticker = time::interval_at(time::Instant::now() + refresh, refresh);
    let action = time::timeout(
        Duration::from_secs(10),
        next_frame(&mut app, &mut fetcher, &mut input, &mut ticker),
    )
    .await
    .expect("the first response should trigger a redraw without an animation tick");
    assert!(matches!(action, FrameAction::Draw));
    assert_eq!(app.peers[0].latest_height(), 43);
    assert!(
        app.peers[0].gas.len() == 1,
        "each poll contributes one sample"
    );

    tx.try_send(InputEvent::Resize).unwrap();
    tx.try_send(InputEvent::Key(KeyCode::Char('q'), KeyModifiers::NONE))
        .unwrap();
    assert!(matches!(
        next_frame(&mut app, &mut fetcher, &mut input, &mut ticker).await,
        FrameAction::Resize
    ));
    assert!(matches!(
        next_frame(&mut app, &mut fetcher, &mut input, &mut ticker).await,
        FrameAction::Quit
    ));
}

#[test]
fn different_instances_disable_lag_and_observers_can_be_healthy() {
    let mut app = live(2);
    for index in 0..2 {
        let mut snapshot = sample(10 + index as u64, 100);
        snapshot.details.global = Some(consensus::Round {
            instance: format!("instance-{index}"),
            abstaining: true,
            ..Default::default()
        });
        app.update_peer(PeerUpdate { index, snapshot });
    }
    assert_eq!(app.tip(), None);
    assert!(
        app.peers
            .iter()
            .all(|p| p.assessment.lag.is_none() && p.health == PeerHealth::Healthy)
    );
    let (text, _) = screen(&app, 80, 24);
    assert!(
        text.contains("Mixed instances") && text.contains("Fresh 2/2"),
        "{text}"
    );
}
#[test]
fn large_numbers_never_turn_into_smaller_counts_in_the_table() {
    let mut app = live(1);
    let mut snapshot = sample(u64::MAX, 1);
    snapshot.metrics.gas_used = Some(123_456_789);
    app.update_peer(PeerUpdate { index: 0, snapshot });
    let (text, _) = screen(&app, 120, 24);
    let row = text.lines().find(|row| row.contains('›')).unwrap();
    assert!(row.contains(&u64::MAX.to_string()), "{row}");
    assert!(row.contains('…') && !row.contains("12345678"), "{row}");
    assert!(text.contains("Block gas 123456789"), "{text}");
}

#[test]
fn responding_services_are_reachable_even_when_status_fails() {
    let mut app = live(1);
    for (kind, responded, expected) in [
        (
            NoticeKind::MetricsTransportFailed,
            false,
            PeerHealth::Offline,
        ),
        (
            NoticeKind::MetricsTransportFailed,
            true,
            PeerHealth::Unavailable,
        ),
        (
            NoticeKind::MetricsUnavailable,
            false,
            PeerHealth::Unavailable,
        ),
        (
            NoticeKind::MetricsFetchFailed,
            false,
            PeerHealth::Unavailable,
        ),
    ] {
        let snapshot = PeerSnapshot {
            details: consensus::Details {
                responded,
                ..Default::default()
            },
            notices: vec![
                PeerNotice {
                    kind: NoticeKind::StatusFetchFailed,
                    level: NoticeLevel::Critical,
                    message: "status deadline".into(),
                },
                PeerNotice {
                    kind,
                    level: NoticeLevel::Warning,
                    message: "metrics".into(),
                },
            ],
            ..Default::default()
        };
        app.update_peer(PeerUpdate { index: 0, snapshot });
        assert_eq!(app.peers[0].health, expected);
    }
}

#[test]
fn spare_pipeline_rows_show_recent_history_only_for_fresh_observations() {
    let mut app = live(1);
    app.page = Page::Pipeline;
    for i in 1..=4 {
        let mut snapshot = sample(i, i * 1_000);
        let status = snapshot.status.as_mut().unwrap();
        status.queue_size = i;
        status.txs_approved += 3 * i;
        app.record(
            PeerUpdate { index: 0, snapshot },
            app.started + Duration::from_secs(i),
        );
    }
    let (text, _) = screen(&app, 100, 44);
    for term in [
        "Queue by sample  ·  now 4",
        "Approvals between samples  ·  now 3",
        "Commit ms by observed height  ·  now 87",
    ] {
        assert!(text.contains(term), "{text}");
    }
    let (compact, _) = screen(&app, 80, 24);
    assert!(!compact.contains("Queue by sample") && compact.contains("Approved/s"));
    app.now += Duration::from_secs(6);
    app.refresh_health();
    assert!(!screen(&app, 100, 44).0.contains("Queue by sample"));
}

#[test]
fn short_lag_is_quiet_and_sustained_lag_reports_elapsed_recovery() {
    let mut app = live(2);
    for (second, index, height) in [
        (0, 0, 10),
        (0, 1, 11),
        (1, 0, 11),
        (1, 1, 12),
        (3, 1, 12),
        (4, 0, 12),
    ] {
        app.record(
            PeerUpdate {
                index,
                snapshot: sample(height, second + 1),
            },
            app.started + Duration::from_secs(second),
        );
    }
    let lag = app
        .events
        .iter()
        .filter(|event| event.message.contains("BEHIND"))
        .collect::<Vec<_>>();
    assert_eq!(lag.len(), 2);
    assert!(lag[0].message.contains("1 block behind"));
    assert!(lag[1].message.contains("cleared after 3s"));
}
