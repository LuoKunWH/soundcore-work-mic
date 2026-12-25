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
