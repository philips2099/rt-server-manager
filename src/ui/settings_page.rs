//! 设置页：可切换的配置开关与配置备份中心。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HDC,
};

use crate::backup::BackupEntry;
use crate::core::config::AppConfig;
use crate::ui::layout::{CARD_RADIUS, Layout};
use crate::ui::pages;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    ToggleTray,
    ToggleAutoBackup,
    ToggleAutoStart,
    ToggleAutoMonitor,
    ManualBackup,
    RestoreBackup,
    DeleteBackup,
    OpenBackupDir,
    RefreshBackups,
    OpenHomepage,
}

/// 版本信息行点击后打开的仓库地址。
pub const HOMEPAGE_URL: &str = "https://github.com/philips2099/rt-server-manager";

const TOGGLES: [(SettingsAction, &str); 4] = [
    (SettingsAction::ToggleTray, "关闭窗口时隐藏到托盘"),
    (SettingsAction::ToggleAutoBackup, "修改前自动备份"),
    (SettingsAction::ToggleAutoStart, "开机启动 RT"),
    (SettingsAction::ToggleAutoMonitor, "自动检测服务状态"),
];

const BUTTONS: [(SettingsAction, &str, i32); 5] = [
    (SettingsAction::ManualBackup, "手动备份", 94),
    (SettingsAction::RestoreBackup, "恢复选中", 86),
    (SettingsAction::DeleteBackup, "删除选中", 86),
    (SettingsAction::OpenBackupDir, "打开备份目录", 100),
    (SettingsAction::RefreshBackups, "刷新列表", 86),
];

pub struct SettingsToggle {
    pub action: SettingsAction,
    pub label: &'static str,
    pub value_text: String,
    pub rect: RECT,
}

pub struct SettingsButton {
    pub action: SettingsAction,
    pub label: &'static str,
    pub rect: RECT,
    pub enabled: bool,
    pub primary: bool,
}

pub struct SettingsView {
    pub config_rect: RECT,
    pub toggles: Vec<SettingsToggle>,
    /// 只读配置行（不含开关，最后一行是版本信息）。
    pub rows: Vec<(String, String)>,
    pub rows_rect: RECT,
    /// 版本信息行的点击区域，点击后打开作者仓库。
    pub homepage_rect: RECT,
    /// 右侧「操作系统信息」卡片，与配置卡片同高同宽。
    pub os_rect: RECT,
    pub os_rows_rect: RECT,
    pub backup_rect: RECT,
    pub buttons: Vec<SettingsButton>,
    pub info_rect: RECT,
    pub backup_header_rect: RECT,
    pub backup_rows: Vec<(usize, RECT)>,
}

pub struct SettingsPageData<'a> {
    pub config: &'a AppConfig,
    pub default_nginx: String,
    pub theme_label: String,
    /// 操作系统信息，由平台层读取后传入。
    pub os_rows: &'a [(String, String)],
    pub backups: &'a [BackupEntry],
    pub selected: usize,
    pub scroll: usize,
    pub backup_dir: &'a str,
    pub message: &'a str,
}

pub fn build(layout: &Layout, dpi: u32, data: &SettingsPageData<'_>) -> SettingsView {
    let body = pages::content_body(layout, dpi);
    let row_height = scale(28, dpi);
    let padding = scale(16, dpi);
    let header = scale(48, dpi);
    let card_gap = scale(16, dpi);

    let config = data.config;
    let rows: Vec<(String, String)> = vec![
        (
            "日志自动刷新间隔".to_string(),
            format!("{} 毫秒", config.log_refresh_interval),
        ),
        ("软件主题".to_string(), data.theme_label.clone()),
        ("默认 Nginx 版本".to_string(), data.default_nginx.clone()),
        (
            "版本信息".to_string(),
            format!("{} · By philips2099 ↗", env!("CARGO_PKG_VERSION")),
        ),
    ];

    let config_height = header + row_height * (TOGGLES.len() + rows.len()) as i32 + scale(20, dpi);
    // 「当前配置」只占左半，右半放同尺寸的操作系统信息卡片。
    let card_width = ((body.right - body.left) - card_gap) / 2;
    let config_rect = RECT {
        left: body.left,
        top: body.top,
        right: body.left + card_width,
        bottom: body.top + config_height,
    };
    let os_rect = RECT {
        left: config_rect.right + card_gap,
        top: config_rect.top,
        right: body.right,
        bottom: config_rect.bottom,
    };

    let mut toggles = Vec::with_capacity(TOGGLES.len());
    let mut y = config_rect.top + header;
    for (action, label) in TOGGLES {
        let value_text = on_off(match action {
            SettingsAction::ToggleTray => config.minimize_to_tray,
            SettingsAction::ToggleAutoBackup => config.auto_backup,
            SettingsAction::ToggleAutoStart => config.auto_start,
            _ => config.auto_monitor,
        });
        toggles.push(SettingsToggle {
            action,
            label,
            value_text,
            rect: RECT {
                left: config_rect.left + padding,
                top: y,
                right: config_rect.right - padding,
                bottom: y + row_height,
            },
        });
        y += row_height;
    }
    let rows_rect = RECT {
        left: config_rect.left,
        top: y,
        right: config_rect.right,
        bottom: config_rect.bottom,
    };
    // 版本信息是最后一行：整行可点击，点击后在默认浏览器打开作者仓库。
    let homepage_rect = RECT {
        left: rows_rect.left + scale(18, dpi),
        top: rows_rect.top + row_height * (rows.len() as i32 - 1),
        right: rows_rect.right - scale(18, dpi),
        bottom: rows_rect.top + row_height * rows.len() as i32,
    };
    let os_rows_rect = RECT {
        left: os_rect.left + padding,
        top: os_rect.top + header,
        right: os_rect.right - padding,
        bottom: os_rect.bottom - scale(12, dpi),
    };

    let backup_top = config_rect.bottom + scale(16, dpi);
    let backup_rect = RECT {
        left: body.left,
        top: backup_top,
        right: body.right,
        bottom: body.bottom,
    };

    let button_top = backup_rect.top + scale(44, dpi);
    let button_height = scale(26, dpi);
    let gap = scale(6, dpi);
    let has_manual = data
        .backups
        .get(data.selected)
        .map(|entry| entry.path.is_dir())
        .unwrap_or(false);
    let has_selection = data.selected < data.backups.len();
    let mut buttons = Vec::with_capacity(BUTTONS.len());
    let mut x = backup_rect.left + padding;
    for (action, label, width) in BUTTONS {
        let width = scale(width, dpi);
        buttons.push(SettingsButton {
            action,
            label,
            rect: RECT {
                left: x,
                top: button_top,
                right: x + width,
                bottom: button_top + button_height,
            },
            enabled: match action {
                SettingsAction::ManualBackup | SettingsAction::OpenBackupDir => true,
                SettingsAction::RefreshBackups => true,
                SettingsAction::RestoreBackup => has_manual,
                SettingsAction::DeleteBackup => has_selection,
                _ => false,
            },
            primary: action == SettingsAction::ManualBackup,
        });
        x += width + gap;
    }

    let info_top = button_top + button_height + scale(8, dpi);
    let info_rect = RECT {
        left: backup_rect.left + padding,
        top: info_top,
        right: backup_rect.right - padding,
        bottom: info_top + scale(18, dpi),
    };

    let list_header_rect = RECT {
        left: info_rect.left,
        top: info_rect.bottom + scale(4, dpi),
        right: info_rect.right,
        bottom: info_rect.bottom + scale(4, dpi) + scale(20, dpi),
    };

    let row_h = scale(26, dpi);
    let mut backup_rows = Vec::new();
    let mut top = list_header_rect.bottom;
    for index in data.scroll..data.backups.len() {
        if top + row_h > backup_rect.bottom - scale(8, dpi) {
            break;
        }
        backup_rows.push((
            index,
            RECT {
                left: info_rect.left,
                top,
                right: info_rect.right,
                bottom: top + row_h,
            },
        ));
        top += row_h;
    }

    SettingsView {
        config_rect,
        toggles,
        rows,
        rows_rect,
        homepage_rect,
        os_rect,
        os_rows_rect,
        backup_rect,
        buttons,
        info_rect,
        backup_header_rect: list_header_rect,
        backup_rows,
    }
}

pub fn hit_action(view: &SettingsView, x: i32, y: i32) -> Option<SettingsAction> {
    if x >= view.homepage_rect.left
        && x < view.homepage_rect.right
        && y >= view.homepage_rect.top
        && y < view.homepage_rect.bottom
    {
        return Some(SettingsAction::OpenHomepage);
    }
    for toggle in &view.toggles {
        if x >= toggle.rect.left
            && x < toggle.rect.right
            && y >= toggle.rect.top
            && y < toggle.rect.bottom
        {
            return Some(toggle.action);
        }
    }
    view.buttons
        .iter()
        .find(|button| {
            button.enabled
                && x >= button.rect.left
                && x < button.rect.right
                && y >= button.rect.top
                && y < button.rect.bottom
        })
        .map(|button| button.action)
}

pub fn hit_row(view: &SettingsView, x: i32, y: i32) -> Option<usize> {
    view.backup_rows
        .iter()
        .find(|(_, rect)| x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom)
        .map(|(index, _)| *index)
}

pub fn draw(
    hdc: HDC,
    view: &SettingsView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &SettingsPageData<'_>,
    hover: Option<SettingsAction>,
) {
    draw_card(hdc, &view.config_rect, theme, dpi);
    let title_area = RECT {
        left: view.config_rect.left + scale(16, dpi),
        top: view.config_rect.top + scale(16, dpi),
        right: view.config_rect.right - scale(16, dpi),
        bottom: view.config_rect.top + scale(38, dpi),
    };
    controls::draw_text(
        hdc,
        "当前配置（config/app.json）",
        title_area,
        fonts.card_title(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    for toggle in &view.toggles {
        let hovered = hover == Some(toggle.action);
        if hovered {
            controls::fill_round_rect(hdc, &toggle.rect, scale(4, dpi), theme.nav_item_hover);
        }
        let label_area = RECT {
            left: toggle.rect.left + scale(6, dpi),
            top: toggle.rect.top,
            right: toggle.rect.right - scale(120, dpi),
            bottom: toggle.rect.bottom,
        };
        controls::draw_text(
            hdc,
            toggle.label,
            label_area,
            fonts.body(),
            theme.text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let value_area = RECT {
            left: toggle.rect.right - scale(116, dpi),
            top: toggle.rect.top,
            right: toggle.rect.right - scale(6, dpi),
            bottom: toggle.rect.bottom,
        };
        let enabled = toggle.value_text == "开启";
        controls::draw_text(
            hdc,
            &format!("{} ↗", toggle.value_text),
            value_area,
            fonts.body(),
            if enabled {
                theme.accent
            } else {
                theme.text_muted
            },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }

    let mut y = view.rows_rect.top;
    for (label, value) in &view.rows {
        let row = RECT {
            left: view.rows_rect.left + scale(22, dpi),
            top: y,
            right: view.rows_rect.right - scale(22, dpi),
            bottom: y + scale(28, dpi),
        };
        // 版本信息行可点击打开作者仓库，用强调色与悬停底色标识。
        let is_link = label == "版本信息";
        if is_link && hover == Some(SettingsAction::OpenHomepage) {
            let inset = RECT {
                left: row.left - scale(6, dpi),
                right: row.right + scale(6, dpi),
                ..row
            };
            controls::fill_round_rect(hdc, &inset, scale(4, dpi), theme.nav_item_hover);
        }
        controls::draw_text(
            hdc,
            label,
            row,
            fonts.body(),
            theme.text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        controls::draw_text(
            hdc,
            value,
            row,
            fonts.body(),
            if is_link {
                theme.accent
            } else {
                theme.text_primary
            },
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        y += scale(28, dpi);
    }

    draw_os_card(hdc, view, theme, fonts, dpi, data);
    draw_backup_area(hdc, view, theme, fonts, dpi, data, hover);
}

/// 右侧「操作系统信息」卡片：只展示，不可交互。
fn draw_os_card(
    hdc: HDC,
    view: &SettingsView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &SettingsPageData<'_>,
) {
    draw_card(hdc, &view.os_rect, theme, dpi);
    let title_area = RECT {
        left: view.os_rect.left + scale(16, dpi),
        top: view.os_rect.top + scale(16, dpi),
        right: view.os_rect.right - scale(16, dpi),
        bottom: view.os_rect.top + scale(38, dpi),
    };
    controls::draw_text(
        hdc,
        "操作系统信息",
        title_area,
        fonts.card_title(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    if data.os_rows.is_empty() {
        controls::draw_text(
            hdc,
            "正在读取系统信息…",
            view.os_rows_rect,
            fonts.small(),
            theme.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        return;
    }

    let row_height = scale(28, dpi);
    let label_width = scale(96, dpi);
    let mut y = view.os_rows_rect.top;
    for (label, value) in data.os_rows {
        if y + row_height > view.os_rows_rect.bottom {
            break;
        }
        let label_area = RECT {
            left: view.os_rows_rect.left + scale(6, dpi),
            top: y,
            right: view.os_rows_rect.left + scale(6, dpi) + label_width,
            bottom: y + row_height,
        };
        controls::draw_text(
            hdc,
            label,
            label_area,
            fonts.small(),
            theme.text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let value_area = RECT {
            left: label_area.right,
            top: y,
            right: view.os_rows_rect.right - scale(6, dpi),
            bottom: y + row_height,
        };
        controls::draw_text(
            hdc,
            value,
            value_area,
            fonts.small(),
            theme.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        y += row_height;
    }
}

fn draw_backup_area(
    hdc: HDC,
    view: &SettingsView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &SettingsPageData<'_>,
    hover: Option<SettingsAction>,
) {
    draw_card(hdc, &view.backup_rect, theme, dpi);
    let title_area = RECT {
        left: view.backup_rect.left + scale(16, dpi),
        top: view.backup_rect.top + scale(14, dpi),
        right: view.backup_rect.right - scale(16, dpi),
        bottom: view.backup_rect.top + scale(36, dpi),
    };
    controls::draw_text(
        hdc,
        "配置备份",
        title_area,
        fonts.card_title(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    for button in &view.buttons {
        draw_button(hdc, button, theme, fonts, dpi, hover == Some(button.action));
    }

    let info = if data.message.is_empty() {
        format!("备份目录：{}", data.backup_dir)
    } else {
        format!("{} · 备份目录：{}", data.message, data.backup_dir)
    };
    controls::draw_text(
        hdc,
        &info,
        view.info_rect,
        fonts.small(),
        theme.text_muted,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    let header = format!(
        "备份列表（{} 项）· 手动备份可恢复，自动备份用于单文件回滚",
        data.backups.len()
    );
    controls::draw_text(
        hdc,
        &header,
        view.backup_header_rect,
        fonts.small(),
        theme.text_secondary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    if data.backups.is_empty() {
        let area = RECT {
            left: view.backup_header_rect.left,
            top: view.backup_header_rect.bottom,
            right: view.backup_header_rect.right,
            bottom: view.backup_rect.bottom,
        };
        controls::draw_text(
            hdc,
            "暂无备份。点击「手动备份」创建第一份备份。",
            area,
            fonts.small(),
            theme.text_muted,
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
        );
        return;
    }

    for (index, rect) in &view.backup_rows {
        let Some(entry) = data.backups.get(*index) else {
            continue;
        };
        if *index == data.selected {
            let inset = RECT {
                top: rect.top + scale(1, dpi),
                bottom: rect.bottom - scale(1, dpi),
                ..*rect
            };
            controls::fill_round_rect(hdc, &inset, scale(4, dpi), theme.nav_item_hover);
        }
        let kind_area = RECT {
            right: rect.left + scale(84, dpi),
            ..*rect
        };
        controls::draw_text(
            hdc,
            entry.kind.label(),
            kind_area,
            fonts.small(),
            if entry.kind == crate::backup::BackupKind::Manual {
                theme.accent
            } else {
                theme.text_muted
            },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let time_area = RECT {
            left: rect.left + scale(90, dpi),
            right: rect.left + scale(250, dpi),
            ..*rect
        };
        controls::draw_text(
            hdc,
            &entry.created_at,
            time_area,
            fonts.small(),
            theme.text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let detail_area = RECT {
            left: rect.left + scale(256, dpi),
            right: rect.right,
            ..*rect
        };
        let detail = format!(
            "{} 个文件 · {}",
            entry.file_count,
            crate::logs::center::format_size(entry.size)
        );
        controls::draw_text(
            hdc,
            &detail,
            detail_area,
            fonts.small(),
            theme.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

fn draw_card(hdc: HDC, area: &RECT, theme: &Theme, dpi: u32) {
    let radius = scale(CARD_RADIUS, dpi);
    controls::fill_round_rect(hdc, area, radius, theme.card_bg);
    controls::stroke_round_rect(hdc, area, radius, theme.card_border, 1);
}

fn draw_button(
    hdc: HDC,
    button: &SettingsButton,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    hovered: bool,
) {
    let radius = scale(6, dpi);
    let (fill, border, text_color) = if !button.enabled {
        (theme.disabled_bg, theme.card_border, theme.text_muted)
    } else if button.primary {
        (
            if hovered {
                theme.accent_hover
            } else {
                theme.accent
            },
            theme.accent,
            theme.accent_text,
        )
    } else if hovered {
        (theme.nav_item_hover, theme.accent, theme.text_primary)
    } else {
        (theme.card_bg, theme.card_border, theme.text_primary)
    };
    controls::fill_round_rect(hdc, &button.rect, radius, fill);
    controls::stroke_round_rect(hdc, &button.rect, radius, border, 1);
    controls::draw_text(
        hdc,
        button.label,
        button.rect,
        fonts.body(),
        text_color,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

fn on_off(value: bool) -> String {
    if value { "开启" } else { "关闭" }.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{BackupEntry, BackupKind};
    use crate::ui::layout;
    use std::path::PathBuf;

    fn sample_os_rows() -> &'static [(String, String)] {
        static ROWS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
        ROWS.get_or_init(|| {
            vec![
                ("操作系统".to_string(), "Windows".to_string()),
                ("系统架构".to_string(), "x64".to_string()),
            ]
        })
    }

    fn data<'a>(config: &'a AppConfig, backups: &'a [BackupEntry]) -> SettingsPageData<'a> {
        SettingsPageData {
            config,
            default_nginx: "-".to_string(),
            theme_label: "跟随系统".to_string(),
            os_rows: sample_os_rows(),
            backups,
            selected: 0,
            scroll: 0,
            backup_dir: "D:/RT/config/backup",
            message: "",
        }
    }

    #[test]
    fn config_and_os_cards_share_size_and_version_row_is_last() {
        let layout = layout::compute(1180, 760, 96);
        let config = AppConfig::default();
        let backups: Vec<BackupEntry> = Vec::new();
        let view = build(&layout, 96, &data(&config, &backups));

        assert_eq!(view.config_rect.top, view.os_rect.top);
        assert_eq!(view.config_rect.bottom, view.os_rect.bottom);
        assert_eq!(
            view.config_rect.right - view.config_rect.left,
            view.os_rect.right - view.os_rect.left
        );
        assert!(view.os_rect.left > view.config_rect.right);
        assert_eq!(
            view.rows.last().map(|(label, _)| label.as_str()),
            Some("版本信息")
        );
        assert!(view.rows.last().unwrap().1.contains("philips2099"));
        assert_eq!(view.toggles.len(), 4);
    }

    #[test]
    fn version_row_opens_homepage() {
        let layout = layout::compute(1180, 760, 96);
        let config = AppConfig::default();
        let backups: Vec<BackupEntry> = Vec::new();
        let view = build(&layout, 96, &data(&config, &backups));
        let rect = view.homepage_rect;
        assert_eq!(
            hit_action(&view, rect.left + 2, rect.top + 2),
            Some(SettingsAction::OpenHomepage)
        );
        assert_eq!(view.toggles[1].label, "修改前自动备份");
        assert!(HOMEPAGE_URL.starts_with("https://github.com/philips2099/"));
    }

    #[test]
    fn toggles_are_hit_testable() {
        let layout = layout::compute(1180, 760, 96);
        let config = AppConfig::default();
        let backups: Vec<BackupEntry> = Vec::new();
        let view = build(&layout, 96, &data(&config, &backups));
        let toggle = &view.toggles[0];
        assert_eq!(
            hit_action(&view, toggle.rect.left + 2, toggle.rect.top + 2),
            Some(toggle.action)
        );
        assert!(
            view.buttons
                .iter()
                .any(|button| button.action == SettingsAction::ManualBackup)
        );
    }

    #[test]
    fn restore_requires_manual_backup_selection() {
        let layout = layout::compute(1180, 760, 96);
        let config = AppConfig::default();
        let backups = vec![BackupEntry {
            path: PathBuf::from("D:/RT/config/backup/app-20260101-000000-000-app.json"),
            kind: BackupKind::Auto,
            name: "app-20260101-000000-000-app.json".to_string(),
            created_at: "2026-01-01 00:00:00".to_string(),
            file_count: 1,
            size: 10,
        }];
        let view = build(&layout, 96, &data(&config, &backups));
        let restore = view
            .buttons
            .iter()
            .find(|button| button.action == SettingsAction::RestoreBackup)
            .unwrap();
        assert!(!restore.enabled);
        let delete = view
            .buttons
            .iter()
            .find(|button| button.action == SettingsAction::DeleteBackup)
            .unwrap();
        assert!(delete.enabled);
    }

    #[test]
    fn backup_rows_scroll_and_hit() {
        let layout = layout::compute(1180, 760, 96);
        let config = AppConfig::default();
        let backups: Vec<BackupEntry> = (0..10)
            .map(|index| BackupEntry {
                path: PathBuf::from(format!("D:/RT/config/backup/manual-{index}")),
                kind: BackupKind::Manual,
                name: format!("manual-{index}"),
                created_at: format!("2026-01-0{} 00:00:00", index + 1),
                file_count: 5,
                size: 100,
            })
            .collect();
        let mut page = data(&config, &backups);
        page.scroll = 2;
        let view = build(&layout, 96, &page);
        assert_eq!(view.backup_rows.first().map(|(index, _)| *index), Some(2));
        let (index, rect) = &view.backup_rows[0];
        assert_eq!(hit_row(&view, rect.left + 2, rect.top + 2), Some(*index));
    }
}
