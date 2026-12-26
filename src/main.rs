#![cfg_attr(windows, windows_subsystem = "windows")]

use soundcore_work_mic::render;
use soundcore_work_mic::version;
use std::env;
use std::path::PathBuf;

fn main() {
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
        std::process::exit(soundcore_work_mic::win::tray::run());
    }
    #[cfg(not(windows))]
    {
        eprintln!("这个托盘程序只能在 Windows 上运行。");
        std::process::exit(2);
    }
}
