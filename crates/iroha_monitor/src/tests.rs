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
    assert!(
        normalize_endpoints(&["torii.local".into(), "http://TORII.local:80/".into()])
            .unwrap_err()
            .to_string()
            .contains("duplicate")
    );
    assert_eq!(
        normalize_endpoints(&["torii.local/a".into(), "torii.local/b".into()])
            .unwrap()
            .len(),
        2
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
    assert!(!format_headless_line(&app).contains(" observed /"));
}

fn signed_sample(index: usize, height: u64, ms: u64) -> PeerUpdate {
    let mut snapshot = sample(height, ms);
    snapshot.details = consensus::demo(index + 1, 4, snapshot.status.as_ref().unwrap());
    snapshot.details.signed = true;
    snapshot.details.responded = true;
    PeerUpdate { index, snapshot }
}

fn signed_outage(index: usize) -> PeerUpdate {
    let mut snapshot = PeerSnapshot::default();
    snapshot.details.signed = true;
    snapshot.details.global_error = Some("connection failed".into());
    snapshot.details.lanes_error = Some("connection failed".into());
    snapshot.notices.push(PeerNotice {
        kind: NoticeKind::StatusFetchFailed,
        level: NoticeLevel::Critical,
        message: "connection failed".into(),
    });
    PeerUpdate { index, snapshot }
}

#[test]
fn signed_peer_outage_excludes_stale_lanes_and_recovers_at_the_new_tip() {
    let mut app = live(4);
    app.committee_size = Some(4);
    app.focus = Some(3);
    let start = app.started;
    for index in 0..4 {
        app.record(signed_sample(index, 5, 1000), start);
    }
    app.record(signed_outage(3), start + Duration::from_secs(1));
    for index in 0..3 {
        app.record(
            signed_sample(index, 7, 9000),
            start + Duration::from_secs(8),
        );
    }
    let line = format_headless_line(&app);
    assert!(line.contains("Fresh 3/4   At tip 3/4   Attention 1"));
    assert!(line.contains("3 signers observed / 3 needed"));
    assert!(line.contains("DOWN height — lag —"));
    assert!(line.contains("no status for 7s last height 5"));
    assert_eq!(line.matches("Sumeragi lanes 1").count(), 3);
    assert!(!line.contains("merged 2 at global 4"));
    app.page = Page::DataSpaces;
    let page = screen(&app, 96, 20).0;
    assert!(
        page.contains("Last height 5") && page.contains("No status for 7s"),
        "{page}"
    );
    assert!(page.contains("Lane certificates unavailable"));
    assert!(!page.contains("No data space routes") && !page.contains("Lane 1"));

    app.record(signed_sample(3, 7, 10000), start + Duration::from_secs(9));
    let line = format_headless_line(&app);
    assert!(line.contains("Fresh 4/4   At tip 4/4   Attention 0"));
    assert!(line.contains("4 signers observed / 3 needed"));
    assert_eq!(line.matches("Sumeragi lanes 1").count(), 4);
    assert!(!line.contains("last height"));
    assert!(app.peers[3].assessment.tps.is_none());
    app.record(signed_sample(3, 7, 11000), start + Duration::from_secs(10));
    assert_eq!(app.peers[3].assessment.tps, Some(0.0));
    assert_eq!(
        app.events
            .iter()
            .filter(|event| event.message.contains("telemetry restored after 8s"))
            .count(),
        1
    );
}

#[test]
fn two_peer_outage_separates_running_lanes_from_observed_quorum() {
    let mut app = live(4);
    app.committee_size = Some(4);
    app.page = Page::DataSpaces;
    let start = app.started;
    let signed = |index, ms, pending| {
        let mut update = signed_sample(index, 7, ms);
        update.snapshot.status.as_mut().unwrap().queue_size = u64::from(pending);
        update
    };
    for index in 0..4 {
        app.record(signed(index, 0, false), start);
    }
    for index in 2..4 {
        app.record(signed_outage(index), start + Duration::from_secs(1));
    }
    for second in [2, 17] {
        for index in 0..2 {
            app.record(
                signed(index, second * 1000, true),
                start + Duration::from_secs(second),
            );
        }
    }
    let line = format_headless_line(&app);
    assert_eq!(line.matches("DOWN height").count(), 2);
    assert_eq!(line.matches("STALLED height").count(), 2);
    let short = "2 signers observed / 3 needed · below threshold";
    // Global and one lane on each live peer. No stale reports from either outage.
    assert_eq!(line.matches(short).count(), 3, "{line}");
    let page = screen(&app, 126, 24).0;
    assert!(
        page.contains("Lane 1  Running") && page.matches(short).count() == 2,
        "{page}"
    );
    assert!(screen(&app, 80, 24).0.contains("Below threshold"));
    app.committee_size = None;
    let line = format_headless_line(&app);
    let (global, peers) = line.split_once(" | ").unwrap();
    assert!(global.contains("threshold unknown"));
    assert_eq!(peers.matches(short).count(), 2);
    app.committee_size = Some(4);

    // The first returning peer has the current global round but a different
    // lane view. Its key counts only in the comparison across views.
    let mut returning = signed(2, 18000, false);
    returning.snapshot.details.lanes.as_mut().unwrap()[0]
        .instance
        .as_mut()
        .unwrap()
        .view += 1;
    app.record(returning, start + Duration::from_secs(18));
    let line = format_headless_line(&app);
    assert!(line.contains("3 signers observed / 3 needed"));
    assert!(line.contains("2 signers observed / 3 needed · rounds differ"));
    assert!(!line.contains("below threshold"));
    for index in 0..4 {
        app.record(signed(index, 19000, false), start + Duration::from_secs(19));
    }
    let line = format_headless_line(&app);
    assert!(line.contains("At tip 4/4   Attention 0"));
    assert_eq!(line.matches("4 signers observed / 3 needed").count(), 5);
    assert!(!line.contains("rounds differ"));
}

#[test]
fn paired_restart_counts_eligible_signers_even_when_views_differ() {
    let mut app = live(4);
    app.committee_size = Some(4);
    let start = app.started;
    for index in 0..4 {
        app.record(signed_sample(index, 7, 1), start);
    }
    for index in 0..4 {
        app.record(signed_outage(index), start + Duration::from_secs(1));
    }
    for index in 0..2 {
        let mut update = signed_sample(index, 7, 2000);
        let details = &mut update.snapshot.details;
        if index == 1 {
            details.global.as_mut().unwrap().view += 1;
            details.lanes.as_mut().unwrap()[0]
                .instance
                .as_mut()
                .unwrap()
                .view += 1;
        }
        app.record(update, start + Duration::from_secs(2));
    }
    let line = format_headless_line(&app);
    let split = "1 signer observed / 3 needed · below threshold · 2 eligible total";
    // One global comparison and one per live lane. Neither offline key counts.
    assert_eq!(line.matches(split).count(), 3, "{line}");
    assert_eq!(line.matches("DOWN height").count(), 2);
    app.page = Page::DataSpaces;
    let display = screen(&app, 126, 24).0;
    let tabs = display.lines().nth(1).unwrap();
    assert!(
        tabs.contains("[4] Data spaces") && tabs.contains(split),
        "{tabs}"
    );
    // The terminal shows the global comparison and only the selected peer's lane.
    assert_eq!(display.matches(split).count(), 2, "{display}");
    assert!(screen(&app, 80, 24).0.contains("Below threshold"));
    for index in 0..4 {
        app.record(
            signed_sample(index, 8, 3000),
            start + Duration::from_secs(3),
        );
    }
    let line = format_headless_line(&app);
    assert_eq!(line.matches("4 signers observed / 3 needed").count(), 5);
    assert!(!line.contains("below threshold"));
    assert!(!line.contains("eligible total"));
}

#[test]
fn full_outage_hides_current_quorum_and_restores_only_fresh_signers() {
    let mut app = live(4);
    app.committee_size = Some(4);
    let start = app.started;
    for index in 0..4 {
        app.record(signed_sample(index, 7, 1), start);
    }
    for index in (0..4).rev() {
        app.record(signed_outage(index), start + Duration::from_secs(1));
        assert_eq!(
            format_headless_line(&app).contains("All peers down"),
            index == 0
        );
    }
    let line = format_headless_line(&app);
    assert!(
        line.contains("Tip —   Fresh 0/4   At tip —   Attention 4"),
        "{line}"
    );
    assert!(line.contains("All peers down · quorum unknown · lane reads unavailable"));
    assert_eq!(line.matches("last height 7").count(), 4);
    assert_eq!(line.matches("DOWN height — lag —").count(), 4);
    for invalid in [" observed /", "Sumeragi lanes", "below threshold", "Round "] {
        assert!(!line.contains(invalid), "{line}");
    }
    for page in Page::ALL {
        app.page = page;
        for width in [35, 60, 80, 126] {
            let display = screen(&app, width, 12).0;
            let tabs = display.lines().nth(1).unwrap();
            assert!(
                tabs.contains("[4]") && tabs.contains("All peers down"),
                "{display}"
            );
        }
    }
    for index in 0..4 {
        app.record(
            signed_sample(index, 7, 9000),
            start + Duration::from_secs(9),
        );
        let line = format_headless_line(&app);
        assert!(!line.contains("All peers down"));
        assert!(line.contains(&format!("Fresh {}/4", index + 1)));
        assert_eq!(line.matches("Sumeragi lanes 1").count(), index + 1);
        assert_eq!(line.matches("last height 7").count(), 3 - index);
        assert_eq!(line.contains("below threshold"), index < 2);
        assert!(app.peers[index].assessment.tps.is_none());
    }

    // An expired sample also has no current tip, but is not a transport failure.
    app.now = start + Duration::from_secs(15);
    app.refresh_health();
    assert!(
        app.peers
            .iter()
            .all(|peer| peer.health == PeerHealth::Stale)
    );
    assert!(!format_headless_line(&app).contains("All peers down"));
}

#[test]
fn restored_lane_work_stays_visible_with_an_empty_transaction_queue() {
    let mut app = live(4);
    let start = app.started;
    for index in 0..4 {
        let mut update = signed_sample(index, 7, 1);
        let status = update.snapshot.status.as_mut().unwrap();
        status.queue_size = 3;
        status.queue_queued = 2;
        status.queue_inflight = 1;
        app.record(update, start);
    }
    assert_eq!(
        format_headless_line(&app)
            .matches("queued 2 in-flight 1")
            .count(),
        4
    );
    for index in 0..4 {
        app.record(signed_outage(index), start + Duration::from_secs(1));
    }
    let offline = format_headless_line(&app);
    assert_eq!(
        offline.matches("tx —/— queued — in-flight — TPS —").count(),
        4
    );
    assert!(!offline.contains("Sumeragi lanes"));

    // The lane store recovered a frame that the global ledger has yet to merge.
    for index in 0..4 {
        let mut update = signed_sample(index, 7, 9000);
        let round = update.snapshot.details.lanes.as_mut().unwrap()[0]
            .instance
            .as_mut()
            .unwrap();
        round.committed_height = 4;
        round.applied_height = 4;
        round.height = 5;
        app.record(update, start + Duration::from_secs(9));
        let peer = &app.peers[index];
        assert_eq!(peer.health, PeerHealth::Healthy);
        assert_eq!(peer.assessment.tps, None);
        assert_eq!(peer.assessment.queue_delta, None);
        assert_eq!(peer.note(), "unmerged");
    }
    app.page = Page::Consensus;
    assert!(screen(&app, 126, 32).0.contains("unmerged"));
    let restored = format_headless_line(&app);
    assert_eq!(restored.matches("applied 4 merged 3").count(), 4);
    assert_eq!(restored.matches("unmerged").count(), 4);

    app.now = start + Duration::from_secs(14);
    app.refresh_health();
    assert!(!format_headless_line(&app).contains("unmerged"));
    for index in 0..4 {
        app.record(
            signed_sample(index, 8, 15000),
            start + Duration::from_secs(15),
        );
        assert_eq!(app.peers[index].note(), "advancing");
    }
    for index in 0..4 {
        app.record(
            signed_sample(index, 8, 16000),
            start + Duration::from_secs(16),
        );
        assert_eq!(app.peers[index].note(), "idle");
    }
}

#[test]
fn fourth_peer_keeps_lane_gap_visible_while_catching_up_to_three_peers() {
    let mut app = live(4);
    app.focus = Some(3);
    let start = app.started;
    for index in 0..3 {
        app.record(signed_sample(index, 10, 1), start);
    }
    app.record(signed_outage(3), start);
    // The same stored lane tip survives two advances of the global chain.
    // The peer may reach the observed global tip before its next lane read.
    for (sec, height) in [(1, 7), (2, 8), (3, 10)] {
        let mut update = signed_sample(3, height, sec * 1000);
        let lane = &mut update.snapshot.details.lanes.as_mut().unwrap()[0];
        lane.merged = 3;
        lane.merged_at = 6;
        let round = lane.instance.as_mut().unwrap();
        round.committed_height = 5;
        round.applied_height = 5;
        round.height = 6;
        app.record(update, start + Duration::from_secs(sec));
        let line = format_headless_line(&app);
        let peer = line.split(" | ").nth(4).unwrap();
        assert!(peer.contains("unmerged"), "{peer}");
        assert_eq!(peer.contains("behind observed tip"), height < 10);
        if height == 10 {
            assert!(peer.contains("advancing"), "{peer}");
        }
    }
    app.page = Page::Consensus;
    let display = screen(&app, 126, 34).0;
    assert!(display.contains("advancing · unmerged"), "{display}");
    app.record(signed_sample(3, 10, 4000), start + Duration::from_secs(4));
    assert_eq!(app.peers[3].note(), "idle");
    assert!(!format_headless_line(&app).contains("unmerged"));
}

#[test]
fn lane_gap_does_not_hide_queue_stalls_or_survive_a_failed_lane_read() {
    let mut app = live(1);
    let start = app.started;
    let queued = |ms| {
        let mut update = signed_sample(0, 8, ms);
        let status = update.snapshot.status.as_mut().unwrap();
        status.queue_size = 1;
        status.queue_queued = 1;
        let lane = &mut update.snapshot.details.lanes.as_mut().unwrap()[0];
        lane.merged = 3;
        lane.merged_at = 6;
        update
    };
    app.record(queued(1), start);
    assert_eq!(app.peers[0].note(), "pending · unmerged");
    app.record(queued(15001), start + Duration::from_secs(15));
    let peer = &app.peers[0];
    assert_eq!(peer.health, PeerHealth::Stalled);
    assert_eq!(peer.assessment.compact_progress(), "stalled");
    assert_eq!(peer.assessment.progress_description(), "stalled · unmerged");
    assert!(peer.note().contains("unmerged"));

    let mut partial = queued(16001);
    partial.snapshot.details.lanes = None;
    partial.snapshot.details.lanes_error = Some("503 Service Unavailable".into());
    app.record(partial, start + Duration::from_secs(16));
    let peer = &app.peers[0];
    assert_eq!(peer.health, PeerHealth::Stalled);
    assert!(!peer.note().contains("unmerged"));
    assert!(peer.note().contains("Signed read failed"));
}

#[test]
fn returning_peer_keeps_unmerged_work_visible_alongside_diagnostics() {
    let mut app = live(4);
    app.focus = Some(3);
    let now = app.started;
    for index in 0..3 {
        app.record(signed_sample(index, 8, 1), now);
    }
    app.record(signed_outage(3), now);
    let mut returning = signed_sample(3, 7, 2);
    let lane = &mut returning.snapshot.details.lanes.as_mut().unwrap()[0];
    let round = lane.instance.as_mut().unwrap();
    round.applied_height = 4;
    round.committed_height = 4;
    round.height = 5;
    app.record(returning, now + Duration::from_secs(1));
    assert_eq!(app.peers[3].health, PeerHealth::Behind);
    let line = format_headless_line(&app);
    let peer = line.split(" | ").nth(4).unwrap();
    assert!(
        peer.contains("1 block behind") && peer.contains("unmerged"),
        "{peer}"
    );
    let display = screen(&app, 126, 34).0;
    assert!(display.contains("unmerged"), "{display}");

    app.record(signed_sample(3, 8, 3), now + Duration::from_secs(2));
    assert_eq!(app.peers[3].health, PeerHealth::Healthy);
    assert!(!app.peers[3].note().contains("unmerged"));

    let mut limited = signed_sample(3, 8, 4);
    let lane = &mut limited.snapshot.details.lanes.as_mut().unwrap()[0];
    let round = lane.instance.as_mut().unwrap();
    round.applied_height = 5;
    round.committed_height = 5;
    round.height = 6;
    limited.snapshot.notices.push(PeerNotice {
        kind: NoticeKind::MetricsUnavailable,
        level: NoticeLevel::Info,
        message: "metrics disabled".into(),
    });
    app.record(limited, now + Duration::from_secs(3));
    let note = app.peers[3].note();
    assert!(
        note.contains("metrics disabled") && note.contains("unmerged"),
        "{note}"
    );
    app.record(signed_outage(3), now + Duration::from_secs(4));
    assert!(!app.peers[3].note().contains("unmerged"));
}

#[test]
fn cold_start_requires_transport_failures_on_every_peer_to_report_an_outage() {
    let mut cold = live(4);
    for index in 0..3 {
        cold.update_peer(signed_outage(index));
    }
    assert!(!format_headless_line(&cold).contains("All peers down"));
    let mut reachable = signed_outage(3);
    reachable.snapshot.details.responded = true;
    cold.update_peer(reachable);
    assert!(!format_headless_line(&cold).contains("All peers down"));
    cold.update_peer(signed_outage(3));
    let line = format_headless_line(&cold);
    assert!(line.contains("All peers down") && !line.contains("last height"));
}

#[test]
fn solo_restart_marks_unmerged_work_in_the_mesh_and_pipeline() {
    let mut app = live(4);
    app.committee_size = Some(4);
    let start = app.started;
    for index in 0..4 {
        app.record(signed_outage(index), start);
    }
    let mut returning = signed_sample(3, 7, 1000);
    returning.snapshot.details.lanes.as_mut().unwrap()[0].merged = 2;
    app.record(returning, start + Duration::from_secs(1));
    assert_eq!(app.peers[3].health, PeerHealth::Healthy);
    // The mesh can fill the whole screen and a different peer can be selected.
    app.focus = Some(0);
    for width in [60, 80] {
        let mesh = screen(&app, width, 12).0;
        assert!(mesh.contains("unmerged on 1 peer"), "{mesh}");
        assert!(mesh.contains("Below threshold"));
    }
    app.toggle_issue_filter();
    assert!(!screen(&app, 80, 12).0.contains("unmerged"));
    app.toggle_issue_filter();
    app.focus = Some(3);
    app.page = Page::Pipeline;
    for (width, height) in [(60, 12), (126, 34)] {
        let pipeline = screen(&app, width, height).0;
        assert!(pipeline.contains("Lane work unmerged"), "{pipeline}");
        assert!(pipeline.contains("Queued 0") && pipeline.contains("In flight 0"));
    }
    app.record(signed_sample(3, 8, 2000), start + Duration::from_secs(2));
    for page in [Page::Pipeline, Page::Overview] {
        app.page = page;
        assert!(!screen(&app, 80, 12).0.contains("unmerged"));
    }
}

#[test]
fn solo_restart_identifies_only_fresh_lanes_awaiting_merge() {
    let mut app = live(1);
    app.page = Page::DataSpaces;
    let start = app.started;
    let mut update = signed_sample(0, 7, 1);
    let lanes = update.snapshot.details.lanes.as_mut().unwrap();
    let mut waiting = lanes[0].clone();
    waiting.lane = 2;
    waiting.incarnation[0] = 2;
    waiting.merged = 2;
    waiting.merged_at = 4;
    lanes.push(waiting);
    app.record(update, start);
    let display = screen(&app, 126, 34).0;
    assert!(display.contains("Lane 2  Running · unmerged"), "{display}");
    assert_eq!(display.matches("unmerged").count(), 1);
    app.now = start + Duration::from_secs(6);
    app.refresh_health();
    for page in [Page::DataSpaces, Page::Pipeline, Page::Overview] {
        app.page = page;
        assert!(!screen(&app, 126, 34).0.contains("unmerged"));
    }
}

#[test]
fn isolated_signer_remains_visible_on_every_page_during_recovery() {
    let mut app = live(4);
    for index in 0..4 {
        app.update_peer(signed_sample(index, 7, 0));
    }
    // Leave the final endpoint up. The selected peer is offline.
    for index in 0..3 {
        app.update_peer(signed_outage(index));
    }
    let line = format_headless_line(&app);
    assert!(
        line.contains("1 signer observed / threshold unknown"),
        "{line}"
    );
    let alone = "1 signer observed / 3 needed · below threshold";
    assert_eq!(line.matches(alone).count(), 1);
    assert!(screen(&app, 60, 12).0.contains("Fresh 1/4"));
    app.committee_size = Some(4);
    let line = format_headless_line(&app);
    assert!(line.contains("Fresh 1/4   At tip 1/4"));
    assert_eq!(line.matches("DOWN height").count(), 3);
    assert_eq!(line.matches(alone).count(), 2);
    for page in Page::ALL {
        app.page = page;
        for width in [35, 58, 60, 72, 79, 80] {
            let display = screen(&app, width, 12).0;
            assert!(
                display.lines().next().unwrap().contains("Fresh 1/4"),
                "{display}"
            );
            let tabs = display.lines().nth(1).unwrap();
            assert!(
                tabs.contains("[4]") && tabs.contains("Below threshold"),
                "{display}"
            );
        }
    }
    for index in 0..3 {
        app.update_peer(signed_sample(index, 7, 0));
        let line = format_headless_line(&app);
        assert_eq!(line.contains("below threshold"), index == 0, "{line}");
        assert_eq!(
            line.matches(&format!("{} signers observed / 3 needed", index + 2))
                .count(),
            index + 3
        );
    }
}

#[test]
fn reconnect_waits_once_for_restored_lane_drivers_after_a_transport_outage() {
    let mut app = live(1);
    let start = app.started;
    let mut observe = |mut snapshot: PeerSnapshot, ms| {
        if let Some(status) = &mut snapshot.status {
            status.observed_at_ms = ms;
        }
        app.record(
            PeerUpdate { index: 0, snapshot },
            start + Duration::from_millis(ms),
        );
        (app.peers[0].health, format_headless_line(&app))
    };
    let mut running = sample(5, 0);
    running.details = consensus::demo(1, 4, running.status.as_ref().unwrap());
    running.details.signed = true;
    running.details.lanes.as_mut().unwrap()[0].active_from = 4;
    assert_eq!(observe(running.clone(), 0).0, PeerHealth::Healthy);
    let down = PeerSnapshot {
        notices: vec![PeerNotice {
            kind: NoticeKind::StatusFetchFailed,
            level: NoticeLevel::Critical,
            message: "connection failed".into(),
        }],
        ..Default::default()
    };
    assert_eq!(observe(down.clone(), 1000).0, PeerHealth::Offline);
    let mut partial = running.clone();
    partial.details.lanes = None;
    partial.details.lanes_error = Some("503 Service Unavailable".into());
    assert_eq!(observe(partial.clone(), 95000).0, PeerHealth::Degraded);
    let mut restored = running.clone();
    restored.details.lanes.as_mut().unwrap()[0].instance = None;
    restored.details.global.as_mut().unwrap().committed_height = 7;
    let (health, line) = observe(restored.clone(), 96000);
    assert_eq!(health, PeerHealth::Healthy);
    assert!(line.contains("Waiting for instance") && !line.contains("No local instance"));
    assert_eq!(observe(partial.clone(), 97000).0, PeerHealth::Degraded);
    restored.details.global.as_mut().unwrap().applied_height = 7;
    assert_eq!(observe(restored.clone(), 100999).0, PeerHealth::Healthy);
    let (health, line) = observe(restored.clone(), 101000);
    assert_eq!(health, PeerHealth::Degraded);
    assert!(line.contains("No local instance"));
    // A second real outage starts a new wait, independent of the old one.
    assert_eq!(observe(down, 105000).0, PeerHealth::Offline);
    assert_eq!(observe(restored.clone(), 120000).0, PeerHealth::Healthy);
    assert_eq!(observe(restored.clone(), 124999).0, PeerHealth::Healthy);
    assert_eq!(observe(restored.clone(), 125000).0, PeerHealth::Degraded);
    assert_eq!(observe(running, 126000).0, PeerHealth::Healthy);
    // A signed endpoint error without a transport outage grants no new window.
    observe(partial, 127000);
    assert_eq!(observe(restored, 128000).0, PeerHealth::Degraded);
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
        let (global, peers) = line.split_once(" | ").unwrap();
        assert!(!global.contains(" observed /"));
        assert!(peers.contains("4 signers observed / 3 needed"));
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
fn outage_and_recovery_use_the_utc_boundary_even_between_subsecond_polls() {
    let mut app = live(1);
    app.start_utc = Duration::from_millis(86_399_900);
    let start = app.started;
    app.record(signed_sample(0, 7, 1), start);
    assert!(format_headless_line(&app).contains("23:59:59 UTC"));
    write_headless_frame(&mut app, io::sink()).unwrap();

    app.record(signed_outage(0), start + Duration::from_millis(200));
    let outage = format_headless_line(&app);
    assert!(outage.contains("00:00:00 UTC") && outage.contains("All peers down"));
    assert_eq!(app.events.back().unwrap().utc, 86_400);

    app.record(
        signed_sample(0, 7, 1_300),
        start + Duration::from_millis(1_300),
    );
    let recovery = format_headless_line(&app);
    assert!(recovery.contains("00:00:01 UTC"));
    assert!(recovery.contains("00:00:01 OK 127.0.0.1:8080: telemetry restored after 1s"));
}

#[test]
fn a_dropped_connection_then_refused_polls_are_one_offline_incident() {
    let mut app = live(1);
    let start = app.started;
    app.record(signed_sample(0, 7, 1), start);
    let mut dropped = signed_outage(0);
    dropped.snapshot.notices[0].message = "error sending request".into();
    app.record(dropped, start + Duration::from_secs(1));
    let mut first = Vec::new();
    write_headless_frame(&mut app, &mut first).unwrap();
    assert!(
        String::from_utf8(first)
            .unwrap()
            .contains("CRIT 127.0.0.1:8080: error sending request")
    );

    app.record(signed_outage(0), start + Duration::from_secs(2));
    let line = format_headless_line(&app);
    assert!(line.contains("All peers down") && line.contains("connection failed"));
    assert!(app.events.is_empty(), "{line}");

    // A responding service with a status error is a distinct observation.
    let mut busy = signed_outage(0);
    busy.snapshot.notices[0] = PeerNotice {
        kind: NoticeKind::StatusUnavailable,
        level: NoticeLevel::Warning,
        message: "503 Service Unavailable".into(),
    };
    app.record(busy, start + Duration::from_secs(3));
    assert_eq!(app.peers[0].health, PeerHealth::Unavailable);
    assert!(app.events.back().unwrap().message.contains("503"));
    app.record(signed_sample(0, 7, 4_000), start + Duration::from_secs(4));
    assert!(
        app.events
            .back()
            .unwrap()
            .message
            .contains("restored after 3s")
    );
    app.record(signed_outage(0), start + Duration::from_secs(5));
    assert_eq!(app.events.back().unwrap().severity, EventSeverity::Critical);
}

#[test]
fn simultaneous_restarts_emit_all_pending_events_once_after_a_successful_write() {
    let mut app = live(4);
    let start = app.started;
    for index in 0..4 {
        app.record(signed_sample(index, 7, 1), start);
    }
    write_headless_frame(&mut app, io::sink()).unwrap();
    for index in 0..4 {
        app.record(signed_outage(index), start + Duration::from_secs(1));
    }
    write_headless_frame(&mut app, io::sink()).unwrap();
    let order = [2, 0, 3, 1];
    for index in order {
        app.record(
            signed_sample(index, 7, 9000),
            start + Duration::from_secs(9),
        );
    }
    // Rendering the terminal or failing to write a complete frame must leave
    // the four recovery notices available to the next successful write.
    screen(&app, 126, 34);
    assert!(write_headless_frame(&mut app, &mut [0_u8; 8][..]).is_err());
    let mut output = Vec::new();
    write_headless_frame(&mut app, &mut output).unwrap();
    write_headless_frame(&mut app, &mut output).unwrap();
    let text = String::from_utf8(output).unwrap();
    let mut frames = text.lines();
    let first = frames.next().unwrap();
    let events: Vec<_> = first.split(" | ").skip(5).collect();
    assert_eq!(events.len(), 4, "{text}");
    for (event, index) in events.iter().zip(order) {
        let peer = app.peers[index].display_name();
        assert!(
            event.ends_with(&format!("{peer}: telemetry restored after 8s")),
            "{event}"
        );
    }
    let quiet = frames.next().unwrap();
    assert!(quiet.contains("Fresh 4/4") && !quiet.contains("telemetry restored"));
    assert!(frames.next().is_none());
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
        let mut frame = Vec::new();
        write_headless_frame(&mut app, &mut frame).unwrap();
        let line = String::from_utf8(frame).unwrap();
        assert_eq!(
            line.contains("telemetry restored after 1s"),
            seconds == 1,
            "{line}"
        );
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
            .filter(|event| event.utc == app.start_utc.as_secs() + 5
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
    assert!(text.lines().any(|line| line.ends_with("·█║")), "{text}");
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

#[test]
fn signed_lane_failure_survives_a_brief_lag_during_paired_restart() {
    let mut app = live(4);
    let start = app.started;
    for index in 0..4 {
        app.record(signed_outage(index), start);
    }
    app.events.clear();
    let restart = start + Duration::from_secs(1);
    app.record(signed_sample(0, 8, 1000), restart);
    let mut partial = signed_sample(1, 7, 1000);
    partial.snapshot.details.lanes = None;
    partial.snapshot.details.lanes_error = Some("503 Service Unavailable".into());
    app.record(partial, restart);
    assert_eq!(app.peers[1].health, PeerHealth::Behind);
    let note = app.peers[1].note();
    assert!(
        note.contains("1 block behind") && note.contains("Signed read failed"),
        "{note}"
    );
    assert!(format_headless_line(&app).contains("lanes unavailable (503 Service Unavailable)"));

    // Both polls may reach Monitor before the next frame. Keep the incident
    // and its recovery even though the lag itself was shorter than two seconds.
    app.record(signed_sample(1, 8, 2000), restart + Duration::from_secs(1));
    assert_eq!(app.peers[1].health, PeerHealth::Healthy);
    assert!(!app.peers[1].note().contains("Signed read failed"));
    let mut output = Vec::new();
    write_headless_frame(&mut app, &mut output).unwrap();
    let line = String::from_utf8(output).unwrap();
    assert_eq!(line.matches("telemetry restored").count(), 2, "{line}");
    assert_eq!(
        line.matches("WARN 127.0.0.1:8081: Signed read failed")
            .count(),
        1,
        "{line}"
    );
    assert_eq!(
        line.matches("OK 127.0.0.1:8081: Signed reads restored after 1s")
            .count(),
        1,
        "{line}"
    );
    assert!(
        !line.contains("BEHIND") && !line.contains("WARN cleared"),
        "{line}"
    );
}

#[test]
fn signed_read_incident_is_independent_of_sustained_lag_and_outage() {
    let mut app = live(2);
    let start = app.started;
    app.record(signed_sample(0, 8, 1), start);
    for (second, height) in [(0, 7), (2, 7), (3, 8)] {
        let mut partial = signed_sample(1, height, second * 1000 + 1);
        partial.snapshot.details.global = None;
        partial.snapshot.details.global_error = Some("503 Service Unavailable".into());
        app.record(partial, start + Duration::from_secs(second));
    }
    assert_eq!(app.peers[1].health, PeerHealth::Degraded);
    assert!(app.peers[1].note().contains("Signed read failed"));
    let alerts = app
        .events
        .iter()
        .filter(|event| event.severity == EventSeverity::Warning)
        .map(|event| event.message.as_str())
        .collect::<Vec<_>>();
    assert_eq!(alerts.len(), 2, "{alerts:?}");
    assert!(alerts[0].contains("Signed read failed"));
    assert!(alerts[1].contains("BEHIND") && !alerts[1].contains("Signed read failed"));
    assert!(
        app.events
            .iter()
            .any(|event| event.message.contains("BEHIND cleared after 3s"))
    );

    // Neither a transport failure nor a stale observation is a successful read.
    app.events.clear();
    app.record(signed_outage(1), start + Duration::from_secs(4));
    assert_eq!(app.peers[1].health, PeerHealth::Offline);
    assert!(!app.peers[1].note().contains("Signed read"));
    app.record(signed_sample(1, 8, 5000), start + Duration::from_secs(5));
    app.now = start + Duration::from_secs(10);
    app.refresh_health();
    let mut stale = signed_sample(1, 8, 5000);
    stale.snapshot.details.lanes = None;
    stale.snapshot.details.lanes_error = Some("503 Service Unavailable".into());
    app.record(stale, start + Duration::from_secs(11));
    assert_eq!(app.peers[1].health, PeerHealth::Stale);
    assert!(!app.peers[1].note().contains("Signed read"));
    assert!(
        !app.events
            .iter()
            .any(|event| event.message.contains("Signed read"))
    );
}

#[test]
fn compact_tabs_keep_the_global_count_when_restarted_signers_align() {
    let mut app = live(4);
    app.committee_size = Some(4);
    for index in 0..4 {
        app.update_peer(signed_outage(index));
    }
    for index in 0..4 {
        app.update_peer(signed_sample(index, 7, 1000));
        if index < 2 {
            continue;
        }
        let count = format!("Global · {} signers observed / 3 needed", index + 1);
        for page in Page::ALL {
            app.page = page;
            let (display, _) = screen(&app, 80, 12);
            let tabs = display.lines().nth(1).unwrap();
            assert!(tabs.contains(&count), "{tabs}");
            assert!(tabs.contains(page.label()), "{tabs}");
            for key in ["[1]", "[2]", "[3]", "[4]"] {
                assert!(tabs.contains(key), "{tabs}");
            }
        }
    }
}

#[test]
fn three_returning_signers_on_different_views_keep_a_neutral_header() {
    let mut app = live(4);
    app.committee_size = Some(4);
    let start = app.started;
    for index in 0..4 {
        app.record(signed_outage(index), start);
    }
    for index in 0..3 {
        let mut update = signed_sample(index, 7, 1000);
        if index == 2 {
            update.snapshot.details.global.as_mut().unwrap().view += 1;
        }
        app.record(update, start + Duration::from_secs(1));
    }
    let full = "1 signer observed / 3 needed · rounds differ · 3 eligible total";
    assert!(format_headless_line(&app).contains(full));
    for page in Page::ALL {
        app.page = page;
        for (width, label) in [(35, "Rounds differ"), (80, "Rounds differ"), (108, full)] {
            let (display, buffer) = screen(&app, width, 12);
            let tabs = display.lines().nth(1).unwrap();
            assert!(tabs.contains("[4]") && tabs.contains(label), "{tabs}");
            let column = tabs.split_once(label).unwrap().0.chars().count();
            assert_eq!(
                buffer.content()[usize::from(width) + column].fg,
                MONITOR_THEME.muted
            );
        }
    }
    app.record(signed_sample(2, 7, 2000), start + Duration::from_secs(2));
    let display = screen(&app, 80, 12).0;
    assert!(!display.lines().nth(1).unwrap().contains("Rounds differ"));
    assert!(format_headless_line(&app).contains("3 signers observed / 3 needed"));
}
