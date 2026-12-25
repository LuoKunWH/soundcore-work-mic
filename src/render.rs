//! Software renderer for the glass panel and recordings window.
//! Used for screenshots when a real Windows desktop is not available.

use crate::preview::PreviewSnapshot;
use crate::tray_model::{
    preview_hint, preview_status, recording_rows, state_view, total_label, Notice, RecordingRow,
    STEPS, TITLE,
};
use crate::version;
use fontdue::{Font, FontSettings};
use image::{Rgba, RgbaImage};
use std::path::Path;

const FONT_CANDIDATES: [&str; 5] = [
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    "/usr/share/fonts/truetype/wqy/wqy-microhei.ttf",
    "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    "C:\\Windows\\Fonts\\msyh.ttc",
    "C:\\Windows\\Fonts\\msyh.ttf",
];

struct Canvas {
    image: RgbaImage,
    font: Font,
    clip: Option<(i32, i32, i32, i32, i32)>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        let font = load_font();
        Self {
            image: RgbaImage::from_pixel(width, height, Rgba([18, 22, 34, 255])),
            font,
            clip: None,
        }
    }

    fn set_clip(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32) {
        self.clip = Some((x, y, w, h, radius));
    }

    fn blend(&mut self, x: i32, y: i32, color: [u8; 4]) {
        if x < 0 || y < 0 {
            return;
        }
        if let Some((cx, cy, cw, ch, radius)) = self.clip {
            if !inside_round(x, y, cx, cy, cw, ch, radius) {
                return;
            }
        }
        let (x, y) = (x as u32, y as u32);
        if x >= self.image.width() || y >= self.image.height() {
            return;
        }
        let dst = self.image.get_pixel_mut(x, y);
        let alpha = color[3] as f32 / 255.0;
        for channel in 0..3 {
            dst[channel] = ((color[channel] as f32) * alpha + (dst[channel] as f32) * (1.0 - alpha))
                .round() as u8;
        }
        dst[3] = 255;
    }

    fn fill_round(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32, color: [u8; 4]) {
        for py in y..y + h {
            for px in x..x + w {
                if inside_round(px, py, x, y, w, h, radius) {
                    self.blend(px, py, color);
                }
            }
        }
    }

    fn stroke_round(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32, color: [u8; 4]) {
        for py in y..y + h {
            for px in x..x + w {
                let inside = inside_round(px, py, x, y, w, h, radius);
                let inner = inside_round(px, py, x + 1, y + 1, w - 2, h - 2, (radius - 1).max(0));
                if inside && !inner {
                    self.blend(px, py, color);
                }
            }
        }
    }

    fn text(&mut self, text: &str, x: i32, y: i32, size: f32, color: [u8; 4]) {
        let mut cursor = x as f32;
        for ch in text.chars() {
            let (metrics, bitmap) = self.font.rasterize(ch, size);
            for row in 0..metrics.height {
                for col in 0..metrics.width {
                    let alpha = bitmap[row * metrics.width + col];
                    if alpha == 0 {
                        continue;
                    }
                    let px = cursor as i32 + metrics.xmin + col as i32;
                    let py = y + (size as i32) - metrics.height as i32 - metrics.ymin + row as i32;
                    self.blend(
                        px,
                        py,
                        [color[0], color[1], color[2], ((color[3] as u16 * alpha as u16) / 255) as u8],
                    );
                }
            }
            cursor += metrics.advance_width;
        }
    }

    fn text_width(&self, text: &str, size: f32) -> f32 {
        text.chars()
            .map(|ch| self.font.metrics(ch, size).advance_width)
            .sum()
    }

    fn wrap_lines(&self, text: &str, size: f32, max_width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        let mut current = String::new();
        for ch in text.chars() {
            let mut next = current.clone();
            next.push(ch);
            if !current.is_empty() && self.text_width(&next, size) > max_width {
                lines.push(current);
                current = ch.to_string();
            } else {
                current = next;
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
        lines
    }

    fn text_wrapped(
        &mut self,
        text: &str,
        x: i32,
        y: i32,
        size: f32,
        max_width: f32,
        line_height: i32,
        color: [u8; 4],
    ) -> i32 {
        let lines = self.wrap_lines(text, size, max_width);
        for (index, line) in lines.iter().enumerate() {
            self.text(line, x, y + index as i32 * line_height, size, color);
        }
        lines.len() as i32 * line_height
    }
}

fn inside_round(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, radius: i32) -> bool {
    if px < x || py < y || px >= x + w || py >= y + h {
        return false;
    }
    let radius = radius.max(0);
    let cx = if px < x + radius {
        x + radius
    } else if px >= x + w - radius {
        x + w - radius - 1
    } else {
        return true;
    };
    let cy = if py < y + radius {
        y + radius
    } else if py >= y + h - radius {
        y + h - radius - 1
    } else {
        return true;
    };
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy <= radius * radius
}

fn load_font() -> Font {
    for path in FONT_CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                return font;
            }
        }
    }
    panic!("no CJK font found for UI rendering")
}

fn desktop(width: u32, height: u32) -> RgbaImage {
    let mut image = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let fx = x as f32 / width as f32;
            let fy = y as f32 / height as f32;
            let r = (28.0 + 70.0 * fx + 20.0 * (fy * 6.0).sin()) as u8;
            let g = (36.0 + 40.0 * fy + 30.0 * (fx * 5.0).cos()) as u8;
            let b = (70.0 + 90.0 * (1.0 - fy) + 25.0 * (fx * 4.0).sin()) as u8;
            image.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }
    image
}

fn blur(image: &RgbaImage, radius: i32) -> RgbaImage {
    let mut out = image.clone();
    let w = image.width() as i32;
    let h = image.height() as i32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0u32; 3];
            let mut count = 0u32;
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    let sx = (x + dx).clamp(0, w - 1) as u32;
                    let sy = (y + dy).clamp(0, h - 1) as u32;
                    let pixel = image.get_pixel(sx, sy);
                    acc[0] += pixel[0] as u32;
                    acc[1] += pixel[1] as u32;
                    acc[2] += pixel[2] as u32;
                    count += 1;
                }
            }
            out.put_pixel(
                x as u32,
                y as u32,
                Rgba([
                    (acc[0] / count) as u8,
                    (acc[1] / count) as u8,
                    (acc[2] / count) as u8,
                    255,
                ]),
            );
        }
    }
    out
}

fn glass_panel(base: &RgbaImage, x: i32, y: i32, w: i32, h: i32) -> RgbaImage {
    let blurred = blur(base, 8);
    let mut out = base.clone();
    for py in y..y + h {
        for px in x..x + w {
            if !inside_round(px, py, x, y, w, h, 16) {
                continue;
            }
            if px < 0 || py < 0 || px as u32 >= out.width() || py as u32 >= out.height() {
                continue;
            }
            let src = blurred.get_pixel(px as u32, py as u32);
            let tint = [18u8, 20, 28, 168];
            let alpha = tint[3] as f32 / 255.0;
            let mut mixed = [0u8; 4];
            for channel in 0..3 {
                mixed[channel] = ((tint[channel] as f32) * alpha
                    + (src[channel] as f32) * (1.0 - alpha))
                    .round() as u8;
            }
            mixed[3] = 255;
            out.put_pixel(px as u32, py as u32, Rgba(mixed));
        }
    }
    out
}

pub fn render_panel(
    path: &Path,
    state: &str,
    default_mic: &str,
    notice: Option<&Notice>,
) -> Result<(), String> {
    let desktop = desktop(720, 520);
    let panel_w = 300;
    let panel_x = 400;
    let panel_y = 160;
    let view = state_view(state);
    let (tone, headline, hint) = if state == "idle" {
        if let Some(notice) = notice.filter(|item| item.sticky) {
            (notice.tone.as_str(), notice.title.as_str(), notice.body.as_str())
        } else {
            (view.tone, view.headline, view.hint)
        }
    } else {
        (view.tone, view.headline, view.hint)
    };
    let measure = Canvas {
        image: RgbaImage::new(1, 1),
        font: load_font(),
        clip: None,
    };
    let hint_lines = measure.wrap_lines(hint, 12.0, (panel_w - 32) as f32).len().max(1) as i32;
    let extra = (hint_lines - 1) * 16;
    let panel_h = 318 + extra;
    let mut image = glass_panel(&desktop, panel_x, panel_y, panel_w, panel_h);
    let mut canvas = Canvas {
        image: image.clone(),
        font: load_font(),
        clip: None,
    };
    canvas.image = image;
    canvas.set_clip(panel_x, panel_y, panel_w, panel_h, 16);
    canvas.stroke_round(panel_x, panel_y, panel_w, panel_h, 16, [255, 255, 255, 90]);
    let rgb = crate::tray_model::tone_rgb(tone);
    canvas.fill_round(
        panel_x + 16,
        panel_y + 16,
        28,
        28,
        14,
        [
            ((rgb >> 16) & 0xFF) as u8,
            ((rgb >> 8) & 0xFF) as u8,
            (rgb & 0xFF) as u8,
            255,
        ],
    );
    canvas.text(TITLE, panel_x + 54, panel_y + 18, 13.0, [210, 214, 224, 255]);
    canvas.text(
        &version::label(false),
        panel_x + 168,
        panel_y + 16,
        11.0,
        [150, 156, 170, 255],
    );
    canvas.text(headline, panel_x + 54, panel_y + 36, 16.0, [255, 255, 255, 255]);
    for index in 0..3 {
        let color = if (index as i32) < view.step {
            [
                ((rgb >> 16) & 0xFF) as u8,
                ((rgb >> 8) & 0xFF) as u8,
                (rgb & 0xFF) as u8,
                255,
            ]
        } else {
            [70, 74, 86, 255]
        };
        canvas.fill_round(panel_x + 16 + index * 84, panel_y + 60, 76, 4, 2, color);
        canvas.text(
            STEPS[index as usize],
            panel_x + 16 + index * 84,
            panel_y + 68,
            12.0,
            if (index as i32) < view.step {
                [255, 255, 255, 255]
            } else {
                [150, 156, 170, 255]
            },
        );
    }
    canvas.text_wrapped(
        hint,
        panel_x + 16,
        panel_y + 96,
        12.0,
        (panel_w - 32) as f32,
        16,
        [198, 202, 214, 255],
    );
    let button_color = if view.button_primary {
        [47, 107, 255, 230]
    } else {
        [56, 60, 74, 220]
    };
    canvas.fill_round(panel_x + 16, panel_y + 128 + extra, panel_w - 32, 32, 8, button_color);
    canvas.text(
        view.button,
        panel_x + 110,
        panel_y + 136 + extra,
        14.0,
        [255, 255, 255, 255],
    );
    canvas.text("麦克风", panel_x + 16, panel_y + 176 + extra, 13.0, [198, 202, 214, 255]);
    canvas.fill_round(panel_x + 116, panel_y + 170 + extra, 168, 28, 8, [50, 54, 68, 220]);
    canvas.text("录音豆", panel_x + 132, panel_y + 176 + extra, 12.0, [255, 255, 255, 255]);
    canvas.text(
        "系统麦克风",
        panel_x + 196,
        panel_y + 176 + extra,
        12.0,
        [198, 202, 214, 255],
    );
    canvas.text(
        "当前默认录音设备",
        panel_x + 16,
        panel_y + 208 + extra,
        12.0,
        [160, 166, 180, 255],
    );
    canvas.text_wrapped(
        default_mic,
        panel_x + 16,
        panel_y + 226 + extra,
        13.0,
        (panel_w - 32) as f32,
        16,
        [255, 255, 255, 255],
    );
    canvas.text(
        "停后删录音",
        panel_x + 16,
        panel_y + 252 + extra,
        13.0,
        [198, 202, 214, 255],
    );
    canvas.fill_round(panel_x + 116, panel_y + 246 + extra, 168, 28, 8, [50, 54, 68, 220]);
    canvas.text("开", panel_x + 148, panel_y + 252 + extra, 12.0, [255, 255, 255, 255]);
    canvas.text("关", panel_x + 224, panel_y + 252 + extra, 12.0, [198, 202, 214, 255]);
    canvas.text(
        "整理录音    声音设置    退出",
        panel_x + 38,
        panel_y + 286 + extra,
        12.0,
        [198, 202, 214, 255],
    );
    canvas
        .image
        .save(path)
        .map_err(|err| err.to_string())?;
    let _ = image;
    Ok(())
}

pub fn render_recordings(path: &Path, rows: &[RecordingRow], preview: Option<&PreviewSnapshot>) -> Result<(), String> {
    let desktop = desktop(780, 640);
    let win_w = 380;
    let win_h = 520;
    let win_x = 200;
    let win_y = 50;
    let image = glass_panel(&desktop, win_x, win_y, win_w, win_h);
    let mut canvas = Canvas {
        image,
        font: load_font(),
        clip: None,
    };
    canvas.set_clip(win_x, win_y, win_w, win_h, 16);
    canvas.stroke_round(win_x, win_y, win_w, win_h, 16, [255, 255, 255, 90]);
    canvas.text("豆里的录音", win_x + 16, win_y + 16, 16.0, [255, 255, 255, 255]);
    canvas.fill_round(win_x + win_w - 80, win_y + 14, 64, 28, 8, [56, 60, 74, 220]);
    canvas.text("刷新", win_x + win_w - 64, win_y + 20, 13.0, [255, 255, 255, 255]);
    canvas.text_wrapped(
        &total_label(rows),
        win_x + 16,
        win_y + 50,
        12.0,
        (win_w - 32) as f32,
        16,
        [198, 202, 214, 255],
    );
    canvas.fill_round(win_x + 16, win_y + 78, win_w - 32, 280, 10, [28, 32, 44, 160]);
    for (index, row) in rows.iter().take(7).enumerate() {
        let y = win_y + 88 + index as i32 * 36;
        canvas.fill_round(win_x + 28, y + 8, 16, 16, 3, [47, 107, 255, 230]);
        canvas.text(&row.when, win_x + 54, y + 8, 13.0, [255, 255, 255, 255]);
        canvas.text(&row.length, win_x + 170, y + 8, 12.0, [198, 202, 214, 255]);
        if !row.open {
            canvas.fill_round(win_x + 250, y + 6, 40, 22, 6, [56, 60, 74, 220]);
            canvas.text("播放", win_x + 256, y + 10, 12.0, [255, 255, 255, 255]);
        }
        if row.mic {
            canvas.fill_round(win_x + 300, y + 6, 50, 20, 10, [31, 170, 89, 230]);
            canvas.text("麦克风", win_x + 306, y + 9, 11.0, [255, 255, 255, 255]);
        }
    }
    if let Some(preview) = preview {
        canvas.text_wrapped(
            &preview_status(preview),
            win_x + 16,
            win_y + 368,
            12.0,
            (win_w - 32) as f32,
            16,
            [255, 255, 255, 255],
        );
    } else {
        canvas.text_wrapped(
            preview_hint(),
            win_x + 16,
            win_y + 368,
            12.0,
            (win_w - 32) as f32,
            16,
            [160, 166, 180, 255],
        );
    }
    canvas.fill_round(win_x + 16, win_y + 430, 52, 28, 8, [56, 60, 74, 220]);
    canvas.text("全选", win_x + 26, win_y + 436, 12.0, [255, 255, 255, 255]);
    canvas.fill_round(win_x + 76, win_y + 430, 108, 28, 8, [56, 60, 74, 220]);
    canvas.text(
        "选麦克风录的",
        win_x + 86,
        win_y + 436,
        12.0,
        [255, 255, 255, 255],
    );
    canvas.fill_round(win_x + win_w - 120, win_y + 430, 104, 28, 8, [47, 107, 255, 230]);
    canvas.text(
        "删除所选",
        win_x + win_w - 104,
        win_y + 436,
        12.0,
        [255, 255, 255, 255],
    );
    canvas.fill_round(win_x + 16, win_y + 470, win_w - 32, 32, 8, [229, 72, 77, 230]);
    canvas.text(
        "一键清理全部录音",
        win_x + 110,
        win_y + 478,
        13.0,
        [255, 255, 255, 255],
    );
    canvas.image.save(path).map_err(|err| err.to_string())
}

pub fn sample_rows() -> Vec<RecordingRow> {
    recording_rows(
        &[
            crate::protocol::Recording {
                file_id: 1_735_084_800,
                duration_ms: 42_000,
            },
            crate::protocol::Recording {
                file_id: 1_735_171_200,
                duration_ms: 185_000,
            },
            crate::protocol::Recording {
                file_id: 1_735_257_600,
                duration_ms: 12_000,
            },
        ],
        0,
        &[1_735_171_200],
        Some(1_735_300_000),
    )
}

pub fn render_artifacts(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    render_panel(
        &dir.join("panel-glass.png"),
        "idle",
        "CABLE Output (VB-Audio Virtual Cable)",
        None,
    )?;
    render_panel(
        &dir.join("panel-glass-laptop-mic.png"),
        "waiting",
        "麦克风阵列 (Realtek Audio)",
        None,
    )?;
    render_recordings(&dir.join("recordings-glass.png"), &sample_rows(), None)?;
    Ok(())
}
