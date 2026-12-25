//! Cleanup-window selection and delete rules from published v0.3.4.
//! Open recordings cannot be selected or deleted. Delete runs only while idle.

use crate::tray_model::RecordingRow;
use std::collections::HashSet;

pub fn can_manage(bridging: bool, busy: bool, previewing: bool) -> bool {
    !bridging && !busy && !previewing
}

pub fn selectable_ids(rows: &[RecordingRow]) -> HashSet<u32> {
    rows.iter()
        .filter(|row| !row.open)
        .map(|row| row.file_id)
        .collect()
}

pub fn toggle_checked(checked: &mut HashSet<u32>, row: &RecordingRow) {
    if row.open {
        return;
    }
    if !checked.insert(row.file_id) {
        checked.remove(&row.file_id);
    }
}

pub fn select_all(rows: &[RecordingRow], checked: &HashSet<u32>) -> HashSet<u32> {
    let ids = selectable_ids(rows);
    if !ids.is_empty() && ids.is_subset(checked) {
        HashSet::new()
    } else {
        ids
    }
}

pub fn select_mic(rows: &[RecordingRow]) -> HashSet<u32> {
    rows.iter()
        .filter(|row| row.mic && !row.open)
        .map(|row| row.file_id)
        .collect()
}

pub fn selected_rows<'a>(rows: &'a [RecordingRow], checked: &HashSet<u32>) -> Vec<&'a RecordingRow> {
    rows.iter()
        .filter(|row| !row.open && checked.contains(&row.file_id))
        .collect()
}

pub fn delete_selected_ids(rows: &[RecordingRow], checked: &HashSet<u32>) -> Vec<u32> {
    selected_rows(rows, checked)
        .into_iter()
        .map(|row| row.file_id)
        .collect()
}

pub fn delete_all_ids(rows: &[RecordingRow]) -> Vec<u32> {
    rows.iter()
        .filter(|row| !row.open)
        .map(|row| row.file_id)
        .collect()
}

pub fn retain_selectable(rows: &[RecordingRow], checked: &mut HashSet<u32>) {
    let ids = selectable_ids(rows);
    checked.retain(|id| ids.contains(id));
}

pub const VISIBLE_ROWS: usize = 7;
pub const ROW_TOP: i32 = 88;
pub const ROW_HEIGHT: i32 = 34;

pub fn clamp_scroll(count: usize, visible: usize, scroll: i32) -> usize {
    let top = count.saturating_sub(visible) as i32;
    scroll.clamp(0, top) as usize
}

pub fn scroll_by(count: usize, visible: usize, scroll: usize, rows: i32) -> usize {
    clamp_scroll(count, visible, scroll as i32 + rows)
}

pub fn wheel_rows(delta: i16) -> i32 {
    if delta > 0 {
        -3
    } else {
        3
    }
}

pub fn row_at(y: i32, scroll: usize) -> Option<usize> {
    if y < ROW_TOP {
        return None;
    }
    Some(scroll + ((y - ROW_TOP) / ROW_HEIGHT) as usize)
}
