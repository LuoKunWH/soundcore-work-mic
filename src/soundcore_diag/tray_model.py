"""What the tray shows for each bridge state and status message.

This module has no Windows dependency. The bridge reports progress as plain
sentences; everything the user reads in the tray panel, the tooltip and the
notification card is derived from them here, so the wording lives in one
place. Nothing in this module ever carries a Bluetooth address.
"""

from __future__ import annotations

import time
from dataclasses import dataclass

TITLE = "录音豆麦克风"

# Tone colours as 0xRRGGBB. The tray icons are drawn from the same values.
TONES = {
    "idle": 0x7B8494,
    "connect": 0xF59F0A,
    "wait": 0x3B82F6,
    "run": 0x1FAA59,
    "error": 0xE5484D,
}

# The badge is the bean seen from the front, in a unit square: a round body,
# and the clip sticking out above it in a darker shade of the same tone.
# BEAN_BODY is (cx, cy, radius); BEAN_CLIP is (cx, top, width, height, corner).
BEAN_BODY = (0.50, 0.585, 0.415)
BEAN_CLIP = (0.50, 0.0, 0.36, 0.40, 0.10)
CLIP_SHADE = 0.72


def shade(rgb: int, factor: float) -> int:
    r, g, b = (rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF
    return (int(r * factor) << 16) | (int(g * factor) << 8) | int(b * factor)


# Glyphs drawn in white on the bean body, in a unit square that is mapped
# onto the body's bounding box.
# ("bar", cx, cy, width, height) is a capsule; ("dot", cx, cy, radius) a circle.
GLYPHS = {
    "idle": (("bar", 0.50, 0.50, 0.44, 0.12),),
    "connect": (("dot", 0.29, 0.50, 0.075), ("dot", 0.50, 0.50, 0.075), ("dot", 0.71, 0.50, 0.075)),
    "wait": (("dot", 0.50, 0.50, 0.20),),
    "run": (
        ("bar", 0.29, 0.50, 0.13, 0.28),
        ("bar", 0.50, 0.50, 0.13, 0.52),
        ("bar", 0.71, 0.50, 0.13, 0.36),
    ),
    "error": (("bar", 0.50, 0.42, 0.13, 0.34), ("dot", 0.50, 0.73, 0.075)),
}

STEPS = ("连接", "按录音键", "传声")


@dataclass(frozen=True)
class StateView:
    tone: str
    headline: str
    hint: str
    step: int
    button: str
    button_primary: bool
    button_enabled: bool = True


STATE_VIEWS = {
    "idle": StateView(
        "idle", "未连接", "先断开手机上的连接，把录音豆放在电脑旁边。", 0, "开始桥接", True
    ),
    "starting": StateView(
        "connect", "正在连接…", "正在寻找并连接录音豆，通常只要几秒。", 1, "取消", False
    ),
    "waiting": StateView(
        "wait", "请按录音键", "按一下豆上的录音键，灯变色后就可以说话。", 2, "停止桥接", False
    ),
    "running": StateView(
        "run", "正在传声", "麦克风已自动切到「录音豆」，对着它说话就行。", 3, "停止桥接", False
    ),
    "stopping": StateView("connect", "正在停止…", "正在断开，请稍等。", 0, "正在停止…", False, False),
}


def state_view(state: str) -> StateView:
    return STATE_VIEWS.get(state, STATE_VIEWS["idle"])


def tooltip(state: str) -> str:
    return f"{TITLE} · {state_view(state).headline}"


def format_elapsed(seconds: float) -> str:
    total = max(0, int(seconds))
    hours, rest = divmod(total, 3600)
    minutes, secs = divmod(rest, 60)
    if hours:
        return f"{hours}:{minutes:02d}:{secs:02d}"
    return f"{minutes:02d}:{secs:02d}"


@dataclass(frozen=True)
class Notice:
    """One status message, ready to show.

    state  -- bridge state this message implies, or None.
    tone   -- colour and glyph of the badge.
    toast  -- show a notification card (when the panel is not open).
    sticky -- keep it in the panel after the bridge has gone back to idle.
    """

    tone: str
    title: str
    body: str = ""
    state: str | None = None
    toast: bool = False
    sticky: bool = False


STARTED = Notice("idle", f"{TITLE}已就绪", "它在任务栏右下角，点一下图标就能开始。", toast=True)
BUSY = Notice("connect", "已经在桥接了", "要停下来，请点图标后选「停止桥接」。", toast=True)
NOT_RUNNING = Notice("idle", "现在没有在桥接", toast=True)
CRASHED = "桥接出错，已停止。"


def _reason(message: str) -> str:
    start = message.find("（")
    end = message.find("）", start + 1)
    if start < 0 or end < 0:
        return ""
    return message[start + 1 : end].strip()


def _error(title: str, body: str = "") -> Notice:
    return Notice("error", title, body, toast=True, sticky=True)


def interpret(message: str) -> Notice:
    """Map one bridge status sentence to what the tray shows."""
    text = " ".join(message.split())

    # Progress. Only the two steps the user has to act on get a card; the
    # rest is carried by the icon, the tooltip and the panel.
    if "正在传输声音" in text:
        return Notice(
            "run", "正在传声", "麦克风已自动切到「录音豆」，对着它说话就行。", state="running", toast=True
        )
    if text.startswith("录音已暂停"):
        return Notice(
            "wait",
            "录音已暂停",
            "连接还在。再按一下豆上的录音键，就会接着传声。",
            state="waiting",
            toast=True,
        )
    if "请按下录音豆" in text or "已连上" in text:
        return Notice(
            "wait",
            "已连上，请按录音键",
            "按一下豆上的录音键，灯变色后就可以说话。",
            state="waiting",
            toast=True,
        )
    if any(token in text for token in ("正在扫描", "正在连接", "正在打开", "虚拟声卡已打开")):
        return Notice("connect", "", state="starting")
    if "正在开始桥接" in text or "正在停止桥接" in text:
        return Notice("connect", "")
    if text.startswith("已取消"):
        return Notice("idle", "")

    # The bridge ended.
    if text.startswith("连接断了"):
        return Notice(
            "idle",
            "连接断了",
            "桥接已停止。豆里的录音还在。",
            toast=True,
            sticky=True,
        )
    if text.startswith("桥接已停止。"):
        return Notice(
            "idle", "已停止桥接", "再按一下豆上的键，把豆上的录音也停掉。", toast=True, sticky=True
        )
    if text.startswith("桥接已结束"):
        reason = _reason(text)
        lead = f"{reason}。" if reason else ""
        return Notice(
            "idle", "桥接已结束", f"{lead}再按一下豆上的键，把豆上的录音也停掉。", toast=True, sticky=True
        )
    if text.startswith("桥接已停止"):
        reason = _reason(text)
        lead = f"{reason}。" if reason else ""
        return _error("桥接中断了", f"{lead}再按一下豆上的键，把豆上的录音也停掉。")

    # Failures.
    if "没有找到录音豆" in text:
        return _error("没找到录音豆", "靠近电脑，断开手机上的连接，再试一次。")
    if "没有等到录音开始" in text:
        return _error("没等到录音开始", "豆若已在录音，先按一下停掉，再按一次。")
    if "没有收到声音" in text:
        return _error("没有收到声音", "确认豆上已经开始录音，再试一次。")
    if "连接或传输失败" in text:
        return _error("连接失败", "没连上或传输中断，请再点一次「开始桥接」。")
    if "设备特征不匹配" in text:
        return _error("设备不匹配", "已断开，没有发送任何录音控制。")
    if "解码器不可用" in text:
        return _error("解码器不可用", "没有打开蓝牙。请重新运行一次安装脚本。")
    if "SD_ENABLE_ASIO" in text:
        return _error("请先删掉 SD_ENABLE_ASIO", "检测到这个环境变量，没有打开声卡。删掉后重新启动。")
    if "找到多个标准 CABLE Input" in text:
        return _error("有多个 CABLE Input", "没有自动挑选。请只保留官方标准版 VB-CABLE。")
    if "没有找到标准 VB-CABLE" in text:
        return _error("还没装好 VB-CABLE", "请安装官方标准版 VB-CABLE，装完重启电脑。")
    if "CABLE Input" in text or "播放设备" in text:
        return _error("虚拟声卡打不开", text)
    if text.startswith("桥接出错"):
        return _error("桥接出错", "已停止。详细信息记在 tray.log 里。")

    if any(token in text for token in ("失败", "无法", "没有找到", "没有等到", "没有收到")):
        return _error("桥接已停止", text)
    return Notice("idle", "提示", text, toast=bool(text))


# The cleanup window. File ids are the recorder's clock at the start of the
# recording, in unix seconds; anything before 2020 is not taken as a time.
EARLIEST_START = 1_577_836_800
SHORT_MS = 60_000


@dataclass(frozen=True)
class RecordingRow:
    file_id: int
    when: str
    length: str
    duration_ms: int
    mic: bool
    open: bool


def format_length(ms: int) -> str:
    total = max(0, int(ms) // 1000)
    hours, rest = divmod(total, 3600)
    minutes, secs = divmod(rest, 60)
    if hours:
        return f"{hours}:{minutes:02d}:{secs:02d}"
    return f"{minutes}:{secs:02d}"


def format_start(file_id: int, now: float | None = None) -> str:
    if file_id < EARLIEST_START:
        return "时间未知"
    stamp = time.localtime(file_id)
    today = time.localtime(time.time() if now is None else now)
    if stamp.tm_year == today.tm_year and stamp.tm_yday == today.tm_yday:
        return time.strftime("今天 %H:%M", stamp)
    if stamp.tm_year == today.tm_year:
        return time.strftime("%m-%d %H:%M", stamp)
    return time.strftime("%Y-%m-%d %H:%M", stamp)


def recording_rows(recordings, open_id: int, mic_ids, now: float | None = None) -> list[RecordingRow]:
    """Newest first. The open file is listed (it may not be in the device's
    list yet) but cannot be selected."""
    mic = set(mic_ids)
    durations = {item.file_id: item.duration_ms for item in recordings}
    if open_id and open_id not in durations:
        durations[open_id] = 0
    rows = []
    for file_id in sorted(durations, reverse=True):
        ms = durations[file_id]
        is_open = file_id == open_id
        rows.append(
            RecordingRow(
                file_id,
                format_start(file_id, now),
                "录音中" if is_open else format_length(ms),
                ms,
                file_id in mic,
                is_open,
            )
        )
    return rows


def total_label(rows) -> str:
    rows = [row for row in rows if not row.open]
    if not rows:
        return "豆里没有录音"
    minutes = sum(row.duration_ms for row in rows) // 60_000
    hours, minutes = divmod(minutes, 60)
    if hours:
        span = f"{hours} 小时 {minutes} 分钟"
    elif minutes:
        span = f"{minutes} 分钟"
    else:
        span = "不到 1 分钟"
    return f"{len(rows)} 条，共 {span}"


def delete_prompt(rows, everything: bool) -> str:
    what = "豆里全部录音" if everything else "所选录音"
    mic = sum(1 for row in rows if row.mic)
    lines = [f"将从录音豆删除{what}：{total_label(rows)}。"]
    if mic < len(rows):
        lines.append(f"其中 {len(rows) - mic} 条不是当麦克风时录的，可能是还没上传的正式录音。")
    lines.append("删除后不能恢复，飞书里也就收不到这些录音了。确定删除吗？")
    return "\n\n".join(lines)


def delete_outcome(asked: int, deleted: int, left: int) -> str:
    if deleted == asked:
        return f"已删除 {deleted} 条，豆里还剩 {left} 条。"
    if deleted:
        return f"删除了 {deleted} 条，另有 {asked - deleted} 条没删掉，豆里还剩 {left} 条。"
    return f"没有删掉。可能是这台豆的固件不支持删除，豆里还剩 {left} 条。"


def recording_hit(x: int, row_left: int, row_right: int, checkbox_right: int, play_box) -> str:
    """Where a click lands in one recording row: checkbox, play, body, or outside.

    The checkbox still selects for deletion. The rest of the row, and the
    play button, start a preview.
    """
    if x < row_left or x >= row_right:
        return "outside"
    if play_box is not None and play_box[0] <= x < play_box[1]:
        return "play"
    if x < checkbox_right:
        return "checkbox"
    return "body"


def preview_hint() -> str:
    return (
        "点一行或右边的「播放」试听。蓝牙比较慢，一小时录音大约要十几分钟，短的会快很多。"
        "从当前扬声器或耳机播放，不存成文件。"
    )


def preview_pace() -> str:
    return "蓝牙比较慢，一小时大约要十几分钟。短的会快很多。"


def preview_status(snap) -> str:
    """One line of transfer and playback progress. No file id."""
    if snap.phase == "connect":
        return snap.detail or "正在连接录音豆…"
    read = "已读完" if snap.transfer >= 1 else f"已读取 {int(round(snap.transfer * 100))}%"
    clock = format_length(snap.played_ms)
    if snap.duration_ms:
        clock += " / " + format_length(snap.duration_ms)
    if snap.paused or snap.phase == "paused":
        return f"已暂停 · {read} · 播放 {clock}"
    if snap.transfer < 1:
        return f"正在从豆里读取 · {read} · 播放 {clock}"
    return f"正在播放 · {clock}"


def preview_result_text(reason: str) -> str:
    texts = {
        "done": "播放结束。声音没有留在电脑上，豆里的录音还在。",
        "short": "只收到一部分，已播放收到的声音。豆里的录音还在。",
        "cancelled": "已取消预览。豆里的录音还在。",
        "refused": "录音豆拒绝了这次读取。这台固件上还没验证过历史读取。豆里的录音还在。",
        "file_mismatch": "读到的文件和点的不是同一条，已停止。豆里的录音还在。",
        "crypto_failure": "解密失败，已停止。豆里的录音还在。",
        "decode_failure": "解码失败，已停止。豆里的录音还在。",
        "protocol_error": "报文不符合约定，已停止。豆里的录音还在。",
        "timeout": "录音豆没有回应，已停止。豆里的录音还在。",
        "disconnected": "连接断了，已停止。豆里的录音还在。",
        "link_error": "传输中断，已停止。豆里的录音还在。",
        "playback_error": "播放失败，已停止。没有改默认设备。豆里的录音还在。",
        "open_file": "这条正在录音或暂停，不能预览。豆里的录音还在。",
        "missing": "豆里已经没有这条录音。",
        "no_audio": "这条录音没有声音。豆里的录音还在。",
        "overflow": "传输跟不上，已停止。豆里的录音还在。",
    }
    return texts.get(reason, "预览停了。豆里的录音还在。")


def preview_outcome_text(reason: str, detail: str = "") -> str:
    """The sentence left in the window after preview ends."""
    stock = preview_result_text(reason)
    if reason in ("done", "short", "cancelled", "missing") or not detail.strip():
        return stock
    text = detail.strip()
    if "还在" not in text and "没有这条" not in text:
        if not text.endswith("。"):
            text += "。"
        text += "豆里的录音还在。"
    return text
