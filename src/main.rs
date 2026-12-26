#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(feature = "offline-render")]
use soundcore_work_mic::render;
use soundcore_work_mic::version;
use std::env;
#[cfg(feature = "offline-render")]
use std::path::PathBuf;

fn main() {
    #[cfg(windows)]
    unsafe {
        // Prevent third-party IME/TSF DLLs (~8 MB) from injecting into this button-only app.
        let _ = windows::Win32::UI::Input::Ime::ImmDisableIME(u32::MAX);
    }
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|item| item == "--help" || item == "-h") {
        println!("录音豆麦克风");
        println!("  soundcore-work-mic              打开托盘");
        println!("  soundcore-work-mic --self-test  离线自检，不打开蓝牙");
        println!("  soundcore-work-mic --render-ui DIR  渲染控制面板和整理录音窗口");
        println!("  soundcore-work-mic --version");
        return;
    }
    if args.iter().any(|item| item == "--version") {
        println!("{}", version::label(true));
        return;
    }
    if args.first().map(String::as_str) == Some("--preview-ui") {
        #[cfg(windows)]
        {
            let mode = args.get(1).map(String::as_str).unwrap_or("both");
            let ms = args
                .get(2)
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0);
            std::process::exit(soundcore_work_mic::win::ui::run_preview_ui(mode, ms));
        }
        #[cfg(not(windows))]
        {
            eprintln!("真机玻璃窗口预览只能在 Windows 上运行。");
            std::process::exit(2);
        }
    }
    if args.first().map(String::as_str) == Some("--render-ui") {
        #[cfg(feature = "offline-render")]
        {
            let dir = args
                .get(1)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/opt/cursor/artifacts"));
            if let Err(err) = render::render_artifacts(&dir) {
                eprintln!("渲染失败: {err}");
                std::process::exit(1);
            }
            println!("已写入 {}", dir.display());
            return;
        }
        #[cfg(not(feature = "offline-render"))]
        {
            eprintln!("当前轻量构建未包含离线渲染器，请使用 --features offline-render 编译。");
            std::process::exit(2);
        }
    }
    if args.iter().any(|item| item == "--self-test") {
        match soundcore_work_mic::selftest::run() {
            Ok(()) => {
                println!("自检通过。没有扫描或连接蓝牙，也没有保存音频。");
            }
            Err(err) => {
                eprintln!("自检失败: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    #[cfg(windows)]
    {
        if let Some(cmd) = args.first().map(String::as_str) {
            match cmd {
                "--ui-panel" => {
                    let host = args.get(1).and_then(|s| s.parse::<isize>().ok()).unwrap_or(0);
                    let anchor = parse_rect_args(&args[2..]);
                    std::process::exit(soundcore_work_mic::win::ui::run_ui_panel(host, anchor));
                }
                "--ui-recordings" => {
                    let host = args.get(1).and_then(|s| s.parse::<isize>().ok()).unwrap_or(0);
                    std::process::exit(soundcore_work_mic::win::ui::run_ui_recordings(host));
                }
                "--ui-toast" => {
                    let host = args.get(1).and_then(|s| s.parse::<isize>().ok()).unwrap_or(0);
                    let anchor = parse_rect_args(&args[2..]);
                    std::process::exit(soundcore_work_mic::win::ui::run_ui_toast(host, anchor));
                }
                "--worker-bridge" => {
                    let host = args.get(1).and_then(|s| s.parse::<isize>().ok()).unwrap_or(0);
                    let ev = args.get(2).map(String::as_str).unwrap_or("");
                    std::process::exit(soundcore_work_mic::win::bridge_worker::run(host, ev));
                }
                _ => {}
            }
        }
        std::process::exit(soundcore_work_mic::win::host::run());
    }
    #[cfg(not(windows))]
    {
        eprintln!("这个托盘程序只能在 Windows 上运行。");
        std::process::exit(2);
    }
}

#[cfg(windows)]
fn parse_rect_args(args: &[String]) -> Option<windows::Win32::Foundation::RECT> {
    if args.len() < 4 {
        return None;
    }
    let l = args[0].parse::<i32>().ok()?;
    let t = args[1].parse::<i32>().ok()?;
    let r = args[2].parse::<i32>().ok()?;
    let b = args[3].parse::<i32>().ok()?;
    if l == 0 && t == 0 && r == 0 && b == 0 {
        return None;
    }
    Some(windows::Win32::Foundation::RECT {
        left: l,
        top: t,
        right: r,
        bottom: b,
    })
}
