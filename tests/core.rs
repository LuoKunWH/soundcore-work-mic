use soundcore_work_mic::cable::{is_standard_cable_input, is_standard_cable_output};
use soundcore_work_mic::mic::{Endpoint, Mics};
use soundcore_work_mic::protocol::{encode, historical_request, realtime_request};
use soundcore_work_mic::tray_instance::{second_launch, START, UNREACHABLE};
use soundcore_work_mic::tray_model::interpret;

#[test]
fn protocol_rejects_recording_control() {
    assert!(encode(0x18, 0x82, &[1]).is_err());
    assert_eq!(realtime_request(7).unwrap()[17], 1);
    assert_eq!(historical_request(7).unwrap()[17], 0);
}

#[test]
fn cable_names_stay_strict() {
    assert!(is_standard_cable_input("CABLE Input (VB-Audio Virtual Cable)"));
    assert!(!is_standard_cable_input("CABLE In 16ch"));
    assert!(is_standard_cable_output("CABLE Output"));
}

#[test]
fn default_recording_name_is_display_only() {
    let mics = Mics {
        default_id: "array".into(),
        endpoints: vec![
            Endpoint {
                id: "cable".into(),
                name: "CABLE Output (VB-Audio Virtual Cable)".into(),
            },
            Endpoint {
                id: "array".into(),
                name: "麦克风阵列".into(),
            },
        ],
    };
    assert_eq!(mics.default_name(), "麦克风阵列");
    assert_eq!(mics.current(), "system");
    assert_eq!(mics.system("array").map(|item| item.id.as_str()), Some("array"));
    assert!(soundcore_work_mic::tray_model::auto_clean_from_click(150, 200));
    assert!(!soundcore_work_mic::tray_model::auto_clean_from_click(220, 200));
}

#[test]
fn link_loss_returns_idle_wording() {
    let notice = interpret("连接断了，桥接已停止。豆里的录音还在。");
    assert_eq!(notice.title, "连接断了");
    assert!(notice.sticky);
}

#[test]
fn second_launch_does_not_start_another_bridge() {
    assert_eq!(
        second_launch(true, || false, || false, || {}, |_| {}),
        START
    );
    assert_eq!(
        second_launch(false, || true, || false, || {}, |_| {}),
        UNREACHABLE
    );
}

#[test]
fn offline_self_test_passes() {
    soundcore_work_mic::selftest::run().unwrap();
}

#[test]
fn preview_hint_is_the_full_sentence() {
    let hint = soundcore_work_mic::tray_model::preview_hint();
    assert!(hint.contains("从当前扬声器或耳机播放"));
    assert!(hint.ends_with("不存成文件。"));
}

#[test]
fn cleanup_selection_and_delete_follow_v034() {
    use soundcore_work_mic::recordings_select::*;
    use soundcore_work_mic::tray_model::RecordingRow;
    let rows = vec![
        RecordingRow {
            file_id: 3,
            when: "今天 10:00".into(),
            length: "0:12".into(),
            duration_ms: 12_000,
            mic: true,
            open: false,
        },
        RecordingRow {
            file_id: 2,
            when: "今天 09:00".into(),
            length: "0:20".into(),
            duration_ms: 20_000,
            mic: false,
            open: false,
        },
        RecordingRow {
            file_id: 1,
            when: "今天 08:00".into(),
            length: "录音中".into(),
            duration_ms: 0,
            mic: false,
            open: true,
        },
    ];
    assert!(can_manage(false, false, false));
    assert!(!can_manage(true, false, false));
    assert!(!can_manage(false, false, true));
    let mut checked = std::collections::HashSet::new();
    toggle_checked(&mut checked, &rows[2]);
    assert!(checked.is_empty());
    toggle_checked(&mut checked, &rows[0]);
    assert_eq!(delete_selected_ids(&rows, &checked), vec![3]);
    checked = select_all(&rows, &checked);
    assert_eq!(checked.len(), 2);
    assert!(!checked.contains(&1));
    checked = select_mic(&rows);
    assert_eq!(checked.len(), 1);
    assert!(checked.contains(&3));
    assert_eq!(delete_all_ids(&rows), vec![3, 2]);
    let prompt = soundcore_work_mic::tray_model::delete_prompt(&rows[..2], false);
    assert!(prompt.contains("确定删除吗？"));
}

#[test]
fn layered_bitmap_is_premultiplied_and_list_can_scroll() {
    let mut pixels = vec![200, 100, 50, 128];
    soundcore_work_mic::layered::premultiply_bgra(&mut pixels);
    assert_eq!(pixels, vec![100, 50, 25, 128]);
    use soundcore_work_mic::recordings_select::{row_at, scroll_by, wheel_rows, VISIBLE_ROWS};
    assert_eq!(scroll_by(12, VISIBLE_ROWS, 0, wheel_rows(-120)), 3);
    assert_eq!(scroll_by(12, VISIBLE_ROWS, 3, wheel_rows(120)), 0);
    assert_eq!(scroll_by(12, VISIBLE_ROWS, 4, 9), 5);
    assert_eq!(row_at(88, 3), Some(3));
    assert_eq!(row_at(122, 3), Some(4));
    use soundcore_work_mic::recordings_select::key_scroll_rows;
    assert_eq!(key_scroll_rows(0x26, VISIBLE_ROWS), Some(-1));
    assert_eq!(key_scroll_rows(0x28, VISIBLE_ROWS), Some(1));
    assert_eq!(key_scroll_rows(0x21, VISIBLE_ROWS), Some(-7));
    assert_eq!(key_scroll_rows(0x22, VISIBLE_ROWS), Some(7));
    assert_eq!(scroll_by(12, VISIBLE_ROWS, 0, -1), 0);
    assert_eq!(scroll_by(12, VISIBLE_ROWS, 5, 7), 5);
    let snap = soundcore_work_mic::preview::PreviewSnapshot {
        file_id: 3,
        active: true,
        paused: false,
        phase: "transfer".into(),
        transfer: 0.4,
        played_ms: 12_000,
        duration_ms: 42_000,
        detail: String::new(),
    };
    let text = soundcore_work_mic::tray_model::preview_status(&snap);
    assert!(text.contains("正在从豆里读取"));
    assert!(text.contains("已读取 40%"));
    let mut paused = snap.clone();
    paused.paused = true;
    paused.phase = "paused".into();
    assert!(soundcore_work_mic::tray_model::preview_status(&paused).starts_with("已暂停"));
    let rows = vec![soundcore_work_mic::tray_model::RecordingRow {
        file_id: 3,
        when: "今天 10:00".into(),
        length: "0:12".into(),
        duration_ms: 12_000,
        mic: true,
        open: false,
    }];
    assert_eq!(
        soundcore_work_mic::tray_model::recordings_summary(false, false, true, "", &rows),
        "1 条，共 不到 1 分钟"
    );
    assert_eq!(
        soundcore_work_mic::tray_instance::show_panel(true),
        soundcore_work_mic::tray_instance::RAISE_PANEL
    );
    assert!(soundcore_work_mic::tray_instance::signal_answered(true, 1));
    assert!(!soundcore_work_mic::tray_instance::signal_answered(false, 1));
}

#[test]
fn device_name_wraps_at_readable_boundaries() {
    use soundcore_work_mic::text_wrap::wrap_text;
    let measure = |s: &str| -> f32 {
        s.chars()
            .map(|c| if c.is_ascii() { 7.0 } else { 13.0 })
            .sum()
    };

    // Exact reported Windows Intel Smart Sound device name: must not split "智音技术)" awkwardly.
    let intel = "麦克风阵列 (3- 适用于数字麦克风的英特尔® 智音技术)";
    let lines = wrap_text(intel, 268.0, measure);
    assert_eq!(
        lines,
        vec![
            "麦克风阵列",
            "(3- 适用于数字麦克风的英特尔® 智音技术)"
        ]
    );

    // Even at narrower widths, never break inside ASCII tokens or leave closing paren alone.
    let narrow = wrap_text(intel, 170.0, measure);
    assert_eq!(narrow[0], "麦克风阵列");
    assert!(narrow.iter().all(|l| !l.starts_with(')') && !l.starts_with('）')));
    assert!(narrow.iter().all(|l| !l.ends_with('(') && !l.ends_with('（')));
    let joined: String = narrow.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(" ");
    assert!(joined.contains("英特尔®"));
    assert!(joined.contains("智音技术)"));

    // Standard VB-CABLE name wraps cleanly before parenthesis when constrained.
    let cable = "CABLE Output (VB-Audio Virtual Cable)";
    let cable_lines = wrap_text(cable, 200.0, measure);
    assert_eq!(cable_lines, vec!["CABLE Output", "(VB-Audio Virtual Cable)"]);

    // Fits on one line when width is generous.
    assert_eq!(wrap_text(cable, 400.0, measure), vec![cable]);
}

#[test]
fn preview_hint_wraps_by_sentence_without_gluing_sentences() {
    use soundcore_work_mic::text_wrap::wrap_sentences;
    let hint = soundcore_work_mic::tray_model::preview_hint();
    let measure = |s: &str| -> f32 {
        s.chars()
            .map(|c| if c.is_ascii() { 6.0 } else { 10.0 })
            .sum()
    };

    // Normal recordings window width (~320 DIP): each sentence occupies its own line.
    let lines = wrap_sentences(hint, 320.0, measure);
    assert_eq!(
        lines,
        vec![
            "点一行或右边的「播放」试听。",
            "蓝牙比较慢，一小时录音大约要十几分钟，短的会快很多。",
            "从当前扬声器或耳机播放，不存成文件。",
        ]
    );

    // Narrower width: sentence 2 breaks at commas rather than gluing onto sentence 1.
    let narrow = wrap_sentences(hint, 200.0, measure);
    assert_eq!(narrow[0], "点一行或右边的「播放」试听。");
    assert!(narrow[1].starts_with("蓝牙比较慢，"));
    assert!(narrow[1].ends_with('，'));
    assert_eq!(narrow.last().map(String::as_str), Some("从当前扬声器或耳机播放，不存成文件。"));
}

#[test]
fn format_start_matches_v034_without_chrono() {
    use soundcore_work_mic::tray_model::format_start;
    assert_eq!(format_start(1000, Some(1_766_700_000)), "时间未知");
    let now = 1_766_714_400i64; // 2025-12-26
    let same_day = format_start((now - 3600) as u32, Some(now));
    assert!(same_day.starts_with("今天 "), "got {same_day}");
    let same_year = format_start((now - 86_400 * 5) as u32, Some(now));
    assert!(same_year.len() == 11 && same_year.contains('-'), "got {same_year}");
    let prev_year = format_start((now - 86_400 * 400) as u32, Some(now));
    assert!(prev_year.len() == 16 && prev_year.starts_with("2024-"), "got {prev_year}");
}
