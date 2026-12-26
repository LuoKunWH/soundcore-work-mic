//! Tray wording and state mapping. No Windows dependency and no Bluetooth address.

use crate::preview::PreviewSnapshot;
use crate::protocol::Recording;
use std::time::{SystemTime, UNIX_EPOCH};

pub const TITLE: &str = "录音豆麦克风";
pub const STEPS: [&str; 3] = ["连接", "按录音键", "传声"];
pub const EARLIEST_START: u32 = 1_577_836_800;

pub fn tone_rgb(tone: &str) -> u32 {
    match tone {
        "connect" => 0xF59F0A,
        "wait" => 0x3B82F6,
        "run" => 0x1FAA59,
        "error" => 0xE5484D,
        _ => 0x7B8494,
    }
}

#[derive(Debug, Clone)]
pub struct StateView {
    pub tone: &'static str,
    pub headline: &'static str,
    pub hint: &'static str,
    pub step: i32,
    pub button: &'static str,
    pub button_primary: bool,
    pub button_enabled: bool,
}

pub fn state_view(state: &str) -> StateView {
    match state {
        "starting" => StateView {
            tone: "connect",
            headline: "正在连接…",
            hint: "正在寻找并连接录音豆，通常只要几秒。",
            step: 1,
            button: "取消",
            button_primary: false,
            button_enabled: true,
        },
        "waiting" => StateView {
            tone: "wait",
            headline: "请按录音键",
            hint: "按一下豆上的录音键，灯变色后就可以说话。",
            step: 2,
            button: "停止桥接",
            button_primary: false,
            button_enabled: true,
        },
        "running" => StateView {
            tone: "run",
            headline: "正在传声",
            hint: "麦克风已自动切到「录音豆」，对着它说话就行。",
            step: 3,
            button: "停止桥接",
            button_primary: false,
            button_enabled: true,
        },
        "stopping" => StateView {
            tone: "connect",
            headline: "正在停止…",
            hint: "正在断开，请稍等。",
            step: 0,
            button: "正在停止…",
            button_primary: false,
            button_enabled: false,
        },
        _ => StateView {
            tone: "idle",
            headline: "未连接",
            hint: "先断开手机上的连接，把录音豆放在电脑旁边。",
            step: 0,
            button: "开始桥接",
            button_primary: true,
            button_enabled: true,
        },
    }
}

pub fn tooltip(state: &str) -> String {
    format!("{TITLE} · {}", state_view(state).headline)
}

pub fn format_elapsed(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes:02}:{secs:02}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub tone: String,
    pub title: String,
    pub body: String,
    pub state: Option<String>,
    pub toast: bool,
    pub sticky: bool,
}

impl Notice {
    fn new(tone: &str, title: &str, body: &str) -> Self {
        Self {
            tone: tone.into(),
            title: title.into(),
            body: body.into(),
            state: None,
            toast: false,
            sticky: false,
        }
    }
}

pub fn started() -> Notice {
    let mut notice = Notice::new(
        "idle",
        &format!("{TITLE}已就绪"),
        "它在任务栏右下角，点一下图标就能开始。",
    );
    notice.toast = true;
    notice
}

pub fn busy() -> Notice {
    let mut notice = Notice::new("connect", "已经在桥接了", "要停下来，请点图标后选「停止桥接」。");
    notice.toast = true;
    notice
}

pub fn not_running() -> Notice {
    let mut notice = Notice::new("idle", "现在没有在桥接", "");
    notice.toast = true;
    notice
}

pub const CRASHED: &str = "桥接出错，已停止。";

fn reason(message: &str) -> String {
    let start = message.find('（');
    let Some(start) = start else {
        return String::new();
    };
    let rest = &message[start + '（'.len_utf8()..];
    let Some(end) = rest.find('）') else {
        return String::new();
    };
    rest[..end].trim().to_string()
}

fn error(title: &str, body: &str) -> Notice {
    let mut notice = Notice::new("error", title, body);
    notice.toast = true;
    notice.sticky = true;
    notice
}

pub fn interpret(message: &str) -> Notice {
    let text = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.contains("正在传输声音") {
        let mut notice = Notice::new(
            "run",
            "正在传声",
            "麦克风已自动切到「录音豆」，对着它说话就行。",
        );
        notice.state = Some("running".into());
        notice.toast = true;
        return notice;
    }
    if text.starts_with("录音已暂停") {
        let mut notice = Notice::new(
            "wait",
            "录音已暂停",
            "连接还在。再按一下豆上的录音键，就会接着传声。",
        );
        notice.state = Some("waiting".into());
        notice.toast = true;
        return notice;
    }
    if text.contains("请按下录音豆") || text.contains("已连上") {
        let mut notice = Notice::new(
            "wait",
            "已连上，请按录音键",
            "按一下豆上的录音键，灯变色后就可以说话。",
        );
        notice.state = Some("waiting".into());
        notice.toast = true;
        return notice;
    }
    if ["正在扫描", "正在连接", "正在打开", "虚拟声卡已打开"]
        .iter()
        .any(|token| text.contains(token))
    {
        let mut notice = Notice::new("connect", "", "");
        notice.state = Some("starting".into());
        return notice;
    }
    if text.contains("正在开始桥接") || text.contains("正在停止桥接") {
        return Notice::new("connect", "", "");
    }
    if text.starts_with("已取消") {
        return Notice::new("idle", "", "");
    }
    if text.starts_with("连接断了") {
        let mut notice = Notice::new("idle", "连接断了", "桥接已停止。豆里的录音还在。");
        notice.toast = true;
        notice.sticky = true;
        return notice;
    }
    if text.starts_with("桥接已停止。") {
        let mut notice = Notice::new(
            "idle",
            "已停止桥接",
            "再按一下豆上的键，把豆上的录音也停掉。",
        );
        notice.toast = true;
        notice.sticky = true;
        return notice;
    }
    if text.starts_with("桥接已结束") {
        let why = reason(&text);
        let lead = if why.is_empty() {
            String::new()
        } else {
            format!("{why}。")
        };
        let mut notice = Notice::new(
            "idle",
            "桥接已结束",
            &format!("{lead}再按一下豆上的键，把豆上的录音也停掉。"),
        );
        notice.toast = true;
        notice.sticky = true;
        return notice;
    }
    if text.starts_with("桥接已停止") {
        let why = reason(&text);
        let lead = if why.is_empty() {
            String::new()
        } else {
            format!("{why}。")
        };
        return error(
            "桥接中断了",
            &format!("{lead}再按一下豆上的键，把豆上的录音也停掉。"),
        );
    }
    if text.contains("没有找到录音豆") {
        return error("没找到录音豆", "靠近电脑，断开手机上的连接，再试一次。");
    }
    if text.contains("没有等到录音开始") {
        return error("没等到录音开始", "豆若已在录音，先按一下停掉，再按一次。");
    }
    if text.contains("没有收到声音") {
        return error("没有收到声音", "确认豆上已经开始录音，再试一次。");
    }
    if text.contains("连接或传输失败") {
        return error("连接失败", "没连上或传输中断，请再点一次「开始桥接」。");
    }
    if text.contains("设备特征不匹配") {
        return error("设备不匹配", "已断开，没有发送任何录音控制。");
    }
    if text.contains("解码器不可用") {
        return error("解码器不可用", "没有打开蓝牙。请重新运行一次安装脚本。");
    }
    if text.contains("SD_ENABLE_ASIO") {
        return error(
            "请先删掉 SD_ENABLE_ASIO",
            "检测到这个环境变量，没有打开声卡。删掉后重新启动。",
        );
    }
    if text.contains("找到多个标准 CABLE Input") {
        return error("有多个 CABLE Input", "没有自动挑选。请只保留官方标准版 VB-CABLE。");
    }
    if text.contains("没有找到标准 VB-CABLE") {
        return error("还没装好 VB-CABLE", "请安装官方标准版 VB-CABLE，装完重启电脑。");
    }
    if text.contains("CABLE Input") || text.contains("播放设备") {
        return error("虚拟声卡打不开", &text);
    }
    if text.starts_with("桥接出错") {
        return error("桥接出错", "已停止。详细信息记在 tray.log 里。");
    }
    if ["失败", "无法", "没有找到", "没有等到", "没有收到"]
        .iter()
        .any(|token| text.contains(token))
    {
        return error("桥接已停止", &text);
    }
    let mut notice = Notice::new("idle", "提示", &text);
    notice.toast = !text.is_empty();
    notice
}

#[derive(Debug, Clone)]
pub struct RecordingRow {
    pub file_id: u32,
    pub when: String,
    pub length: String,
    pub duration_ms: u32,
    pub mic: bool,
    pub open: bool,
}

pub fn format_length(ms: u32) -> String {
    let total = ms / 1000;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

#[cfg(windows)]
fn local_ymd_hm(unix_sec: i64) -> Option<(i32, u32, u32, u32, u32)> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // Windows FILETIME epoch is 1601-01-01 (11_644_473_600 seconds before 1970-01-01), in 100ns ticks.
    let ticks = (unix_sec.checked_add(11_644_473_600)?).checked_mul(10_000_000)?;
    if ticks < 0 {
        return None;
    }
    let ft = FILETIME {
        dwLowDateTime: (ticks as u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: ((ticks as u64) >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some((
        local.wYear as i32,
        local.wMonth as u32,
        local.wDay as u32,
        local.wHour as u32,
        local.wMinute as u32,
    ))
}

#[cfg(not(windows))]
fn local_ymd_hm(unix_sec: i64) -> Option<(i32, u32, u32, u32, u32)> {
    // Civil date from Unix days (Howard Hinnant algorithm, UTC fallback on non-Windows).
    let days = unix_sec.div_euclid(86_400);
    let secs = unix_sec.rem_euclid(86_400) as u32;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    Some((year, m as u32, d as u32, secs / 3600, (secs % 3600) / 60))
}

pub fn format_start(file_id: u32, now: Option<i64>) -> String {
    if file_id < EARLIEST_START {
        return "时间未知".into();
    }
    let Some((sy, sm, sd, sh, smin)) = local_ymd_hm(file_id as i64) else {
        return "时间未知".into();
    };
    let now_sec = now.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    });
    let Some((ty, tm, td, _, _)) = local_ymd_hm(now_sec) else {
        return format!("{sy:04}-{sm:02}-{sd:02} {sh:02}:{smin:02}");
    };
    if sy == ty && sm == tm && sd == td {
        format!("今天 {sh:02}:{smin:02}")
    } else if sy == ty {
        format!("{sm:02}-{sd:02} {sh:02}:{smin:02}")
    } else {
        format!("{sy:04}-{sm:02}-{sd:02} {sh:02}:{smin:02}")
    }
}

pub fn recording_rows(
    recordings: &[Recording],
    open_id: u32,
    mic_ids: &[u32],
    now: Option<i64>,
) -> Vec<RecordingRow> {
    let mut durations = std::collections::BTreeMap::new();
    for item in recordings {
        durations.insert(item.file_id, item.duration_ms);
    }
    if open_id != 0 && !durations.contains_key(&open_id) {
        durations.insert(open_id, 0);
    }
    let mic: std::collections::HashSet<u32> = mic_ids.iter().copied().collect();
    let mut ids: Vec<u32> = durations.keys().copied().collect();
    ids.sort_by(|a, b| b.cmp(a));
    ids.into_iter()
        .map(|file_id| {
            let ms = durations[&file_id];
            let is_open = file_id == open_id;
            RecordingRow {
                file_id,
                when: format_start(file_id, now),
                length: if is_open {
                    "录音中".into()
                } else {
                    format_length(ms)
                },
                duration_ms: ms,
                mic: mic.contains(&file_id),
                open: is_open,
            }
        })
        .collect()
}

pub fn auto_clean_from_click(x: i32, split: i32) -> bool {
    x < split
}

pub fn recordings_summary(bridging: bool, busy: bool, listed: bool, status: &str, rows: &[RecordingRow]) -> String {
    if bridging {
        return "正在桥接。先在面板里点「停止桥接」，再来整理或试听。".into();
    }
    if busy || !listed {
        if status.is_empty() {
            return "正在读取…".into();
        }
        return status.to_string();
    }
    total_label(rows)
}

pub fn total_label(rows: &[RecordingRow]) -> String {
    let rows: Vec<_> = rows.iter().filter(|row| !row.open).collect();
    if rows.is_empty() {
        return "豆里没有录音".into();
    }
    let minutes = rows.iter().map(|row| row.duration_ms).sum::<u32>() / 60_000;
    let hours = minutes / 60;
    let minutes = minutes % 60;
    let span = if hours > 0 {
        format!("{hours} 小时 {minutes} 分钟")
    } else if minutes > 0 {
        format!("{minutes} 分钟")
    } else {
        "不到 1 分钟".into()
    };
    format!("{} 条，共 {span}", rows.len())
}

pub fn delete_prompt(rows: &[RecordingRow], everything: bool) -> String {
    let what = if everything {
        "豆里全部录音"
    } else {
        "所选录音"
    };
    let mic = rows.iter().filter(|row| row.mic).count();
    let mut lines = vec![format!("将从录音豆删除{what}：{}。", total_label(rows))];
    if mic < rows.len() {
        lines.push(format!(
            "其中 {} 条不是当麦克风时录的，可能是还没上传的正式录音。",
            rows.len() - mic
        ));
    }
    lines.push("删除后不能恢复，飞书里也就收不到这些录音了。确定删除吗？".into());
    lines.join("\n\n")
}

pub fn delete_outcome(asked: usize, deleted: usize, left: usize) -> String {
    if deleted == asked {
        format!("已删除 {deleted} 条，豆里还剩 {left} 条。")
    } else if deleted > 0 {
        format!(
            "删除了 {deleted} 条，另有 {} 条没删掉，豆里还剩 {left} 条。",
            asked - deleted
        )
    } else {
        format!("没有删掉。可能是这台豆的固件不支持删除，豆里还剩 {left} 条。")
    }
}

pub fn recording_hit(
    x: i32,
    row_left: i32,
    row_right: i32,
    checkbox_right: i32,
    play_box: Option<(i32, i32)>,
) -> &'static str {
    if x < row_left || x >= row_right {
        return "outside";
    }
    if let Some((left, right)) = play_box {
        if left <= x && x < right {
            return "play";
        }
    }
    if x < checkbox_right {
        "checkbox"
    } else {
        "body"
    }
}

pub fn preview_hint() -> &'static str {
    "点一行或右边的「播放」试听。蓝牙比较慢，一小时录音大约要十几分钟，短的会快很多。从当前扬声器或耳机播放，不存成文件。"
}

pub fn preview_pace() -> &'static str {
    "蓝牙比较慢，一小时大约要十几分钟。短的会快很多。"
}

pub fn preview_status(snap: &PreviewSnapshot) -> String {
    if snap.phase == "connect" {
        return if snap.detail.is_empty() {
            "正在连接录音豆…".into()
        } else {
            snap.detail.clone()
        };
    }
    let read = if snap.transfer >= 1.0 {
        "已读完".into()
    } else {
        format!("已读取 {}%", (snap.transfer * 100.0).round() as i32)
    };
    let mut clock = format_length(snap.played_ms);
    if snap.duration_ms > 0 {
        clock.push_str(" / ");
        clock.push_str(&format_length(snap.duration_ms));
    }
    if snap.paused || snap.phase == "paused" {
        format!("已暂停 · {read} · 播放 {clock}")
    } else if snap.transfer < 1.0 {
        format!("正在从豆里读取 · {read} · 播放 {clock}")
    } else {
        format!("正在播放 · {clock}")
    }
}

pub fn preview_result_text(reason: &str) -> &'static str {
    match reason {
        "done" => "播放结束。声音没有留在电脑上，豆里的录音还在。",
        "short" => "只收到一部分，已播放收到的声音。豆里的录音还在。",
        "cancelled" => "已取消预览。豆里的录音还在。",
        "refused" => "录音豆拒绝了这次读取。这台固件上还没验证过历史读取。豆里的录音还在。",
        "file_mismatch" => "读到的文件和点的不是同一条，已停止。豆里的录音还在。",
        "crypto_failure" => "解密失败，已停止。豆里的录音还在。",
        "decode_failure" => "解码失败，已停止。豆里的录音还在。",
        "protocol_error" => "报文不符合约定，已停止。豆里的录音还在。",
        "timeout" => "录音豆没有回应，已停止。豆里的录音还在。",
        "disconnected" => "连接断了，已停止。豆里的录音还在。",
        "link_error" => "传输中断，已停止。豆里的录音还在。",
        "playback_error" => "播放失败，已停止。没有改默认设备。豆里的录音还在。",
        "open_file" => "这条正在录音或暂停，不能预览。豆里的录音还在。",
        "missing" => "豆里已经没有这条录音。",
        "no_audio" => "这条录音没有声音。豆里的录音还在。",
        "overflow" => "传输跟不上，已停止。豆里的录音还在。",
        _ => "预览停了。豆里的录音还在。",
    }
}

pub fn preview_outcome_text(reason: &str, detail: &str) -> String {
    let stock = preview_result_text(reason);
    if matches!(reason, "done" | "short" | "cancelled" | "missing") || detail.trim().is_empty() {
        return stock.to_string();
    }
    let mut text = detail.trim().to_string();
    if !text.contains("还在") && !text.contains("没有这条") {
        if !text.ends_with('。') {
            text.push('。');
        }
        text.push_str("豆里的录音还在。");
    }
    text
}
