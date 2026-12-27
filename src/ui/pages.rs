//! 右侧工作区页面绘制。第一阶段只展示真实已知信息与后续阶段说明。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, HDC,
};

use crate::app::state::{EnvProgress, TOAST_FADE, ToastKind};
use crate::backup::BackupEntry;
use crate::core::config::AppConfig;
use crate::diagnostics::CheckItem;
use crate::logs::center::{LevelFilter, LogSource};
use crate::nginx::model::NginxVersion;
use crate::nginx::runtime::NginxInstance;
use crate::php::fastcgi::FastCgiInstance;
use crate::php::model::PhpVersion;
use crate::sites::model::Site;
use crate::ui::dashboard_page::{self, DashboardAction};
use crate::ui::diagnosis_page::{self, DiagnosisAction};
use crate::ui::layout::{CARD_RADIUS, CONTENT_PADDING, Layout};
use crate::ui::logs_page::{self, LogsAction};
use crate::ui::navigation::NavPage;
use crate::ui::nginx_page::{self, NginxAction};
use crate::ui::php_page::{self, PhpAction};
use crate::ui::settings_page::{self, SettingsAction};
use crate::ui::sites_page::{self, SiteAction};
use crate::ui::soft_page;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

pub struct PageContext<'a> {
    pub page: NavPage,
    pub config: &'a AppConfig,
    pub dpi: u32,
    pub fonts: FontSet,
    pub php_versions: &'a [PhpVersion],
    pub fastcgi: &'a [FastCgiInstance],
    pub selected_php: Option<&'a str>,
    pub nginx_versions: &'a [NginxVersion],
    pub nginx: Option<&'a NginxInstance>,
    pub selected_nginx: Option<&'a str>,
    pub sites: &'a [Site],
    pub selected_site: Option<&'a str>,
    pub status_message: &'a str,
    /// 一键启动 / 停止 / 重启的实时进度。
    pub env_progress: Option<&'a EnvProgress>,
    pub php_load_error: Option<&'a str>,
    pub nginx_load_error: Option<&'a str>,
    pub sites_load_error: Option<&'a str>,
    pub busy: bool,
    pub hover_action: Option<PhpAction>,
    pub hover_row: Option<usize>,
    pub hover_nginx_action: Option<NginxAction>,
    pub hover_nginx_row: Option<usize>,
    pub hover_site_action: Option<SiteAction>,
    pub hover_site_row: Option<usize>,
    pub hover_dashboard_action: Option<DashboardAction>,
    pub log_sources: &'a [LogSource],
    pub log_selected: Option<&'a str>,
    pub log_source_scroll: usize,
    pub log_paused: bool,
    pub log_keyword: &'a str,
    pub log_level: LevelFilter,
    pub log_path: &'a str,
    pub log_size: &'a str,
    pub log_error: Option<&'a str>,
    pub log_dropped: bool,
    pub log_lines: &'a [String],
    pub log_scroll: usize,
    pub recent_logs: &'a [String],
    pub monitor_samples: &'a [crate::platform::system_stats::MonitorSample],
    pub hover_log_action: Option<LogsAction>,
    pub diag_items: &'a [CheckItem],
    pub diag_selected: usize,
    pub diag_running: bool,
    pub diag_scroll: usize,
    pub diag_summary: &'a str,
    pub diag_has_report: bool,
    pub diag_generated_at: &'a str,
    pub hover_diagnosis_action: Option<DiagnosisAction>,
    pub settings_backups: &'a [BackupEntry],
    pub settings_selected: usize,
    pub settings_scroll: usize,
    pub settings_backup_dir: &'a str,
    pub hover_settings_action: Option<SettingsAction>,
    /// 软件管理页只读视图。
    pub soft: &'a crate::soft::SoftSnapshot<'a>,
    pub hover_soft_row: Option<usize>,
}

/// 内容区标题与分隔线以下的可用区域，绘制与命中测试共用。
pub fn content_body(layout: &Layout, dpi: u32) -> RECT {
    let content = layout.content;
    let padding = scale(CONTENT_PADDING, dpi);
    RECT {
        left: content.left + padding,
        top: content.top + padding + scale(80, dpi),
        right: content.right - padding,
        bottom: content.bottom - padding,
    }
}

pub fn draw(hdc: HDC, layout: &Layout, theme: &Theme, context: &PageContext<'_>) {
    let content = layout.content;
    controls::fill_rect(hdc, &content, theme.content_bg);

    let padding = scale(CONTENT_PADDING, context.dpi);
    let title_height = scale(30, context.dpi);
    let subtitle_height = scale(22, context.dpi);

    let title_area = RECT {
        left: content.left + padding,
        top: content.top + padding,
        right: content.right - padding,
        bottom: content.top + padding + title_height,
    };
    controls::draw_text(
        hdc,
        context.page.title(),
        title_area,
        context.fonts.page_title(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    let subtitle_area = RECT {
        left: title_area.left,
        top: title_area.bottom,
        right: title_area.right,
        bottom: title_area.bottom + subtitle_height,
    };
    controls::draw_text(
        hdc,
        context.page.subtitle(),
        subtitle_area,
        context.fonts.small(),
        theme.text_secondary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );

    let separator_y = subtitle_area.bottom + scale(12, context.dpi);
    controls::hline(
        hdc,
        content.left + padding,
        content.right - padding,
        separator_y,
        theme.card_border,
        scale(1, context.dpi).max(1),
    );

    let body = content_body(layout, context.dpi);

    match context.page {
        NavPage::Dashboard => draw_dashboard(hdc, body, theme, context),
        NavPage::Sites => draw_sites(hdc, layout, theme, context),
        NavPage::Php => draw_php(hdc, layout, theme, context),
        NavPage::Nginx => draw_nginx(hdc, layout, theme, context),
        NavPage::Logs => draw_logs(hdc, layout, theme, context),
        NavPage::Diagnostics => draw_diagnosis(hdc, layout, theme, context),
        NavPage::Software => draw_software(hdc, layout, theme, context),
        NavPage::Settings => draw_settings(hdc, layout, theme, context),
    }
}

fn draw_php(hdc: HDC, layout: &Layout, theme: &Theme, context: &PageContext<'_>) {
    let data = php_page::PhpPageData {
        versions: context.php_versions,
        fastcgi: context.fastcgi,
        selected: context.selected_php,
        status_message: context.status_message,
        load_error: context.php_load_error,
        busy: context.busy,
    };
    let view = php_page::build(layout, context.dpi, &data);
    php_page::draw(
        hdc,
        &view,
        theme,
        &context.fonts,
        context.dpi,
        &data,
        context.hover_action,
        context.hover_row,
    );
}

fn default_nginx_name(context: &PageContext<'_>) -> String {
    context
        .config
        .default_nginx_version_id
        .as_deref()
        .and_then(|id| {
            context
                .nginx_versions
                .iter()
                .find(|version| version.id == id)
                .map(|version| version.name.clone())
        })
        .unwrap_or_else(|| "未配置".to_string())
}

fn draw_sites(hdc: HDC, layout: &Layout, theme: &Theme, context: &PageContext<'_>) {
    let data = sites_page::SitesPageData {
        sites: context.sites,
        php_versions: context.php_versions,
        selected: context.selected_site,
        nginx_running: context.nginx.is_some(),
        status_message: context.status_message,
        load_error: context.sites_load_error,
        busy: context.busy,
    };
    let view = sites_page::build(layout, context.dpi, &data);
    sites_page::draw(
        hdc,
        &view,
        theme,
        &context.fonts,
        context.dpi,
        &data,
        context.hover_site_action,
        context.hover_site_row,
    );
}

fn draw_nginx(hdc: HDC, layout: &Layout, theme: &Theme, context: &PageContext<'_>) {
    let data = nginx_page::NginxPageData {
        versions: context.nginx_versions,
        instance: context.nginx,
        selected: context.selected_nginx,
        default_nginx_id: context.config.default_nginx_version_id.as_deref(),
        status_message: context.status_message,
        load_error: context.nginx_load_error,
        busy: context.busy,
    };
    let view = nginx_page::build(layout, context.dpi, &data);
    nginx_page::draw(
        hdc,
        &view,
        theme,
        &context.fonts,
        context.dpi,
        &data,
        context.hover_nginx_action,
        context.hover_nginx_row,
    );
}

fn draw_logs(hdc: HDC, layout: &Layout, theme: &Theme, context: &PageContext<'_>) {
    let data = logs_page::LogsPageData {
        sources: context.log_sources,
        selected: context.log_selected,
        source_scroll: context.log_source_scroll,
        paused: context.log_paused,
        keyword: context.log_keyword,
        level: context.log_level,
        path_text: context.log_path.to_string(),
        size_text: context.log_size.to_string(),
        error: context.log_error,
        dropped: context.log_dropped,
        lines: context.log_lines,
        scroll: context.log_scroll,
    };
    let view = logs_page::build(layout, context.dpi, &data);
    logs_page::draw(
        hdc,
        &view,
        theme,
        &context.fonts,
        context.dpi,
        &data,
        context.hover_log_action,
    );
}

fn draw_diagnosis(hdc: HDC, layout: &Layout, theme: &Theme, context: &PageContext<'_>) {
    let data = diagnosis_page::DiagnosisPageData {
        items: context.diag_items,
        selected: context.diag_selected,
        running: context.diag_running,
        scroll: context.diag_scroll,
        summary: context.diag_summary,
        has_report: context.diag_has_report,
        generated_at: context.diag_generated_at,
    };
    let view = diagnosis_page::build(layout, context.dpi, &data);
    diagnosis_page::draw(
        hdc,
        &view,
        theme,
        &context.fonts,
        context.dpi,
        &data,
        context.hover_diagnosis_action,
    );
}

fn draw_dashboard(hdc: HDC, body: RECT, theme: &Theme, context: &PageContext<'_>) {
    let gap = scale(16, context.dpi);
    let card_width = ((body.right - body.left) - gap * 2) / 3;
    let card_height = scale(dashboard_page::CARDS_HEIGHT, context.dpi);

    let has_running = context.nginx.is_some() || !context.fastcgi.is_empty();
    let controls_view = dashboard_page::build(
        body,
        context.dpi,
        context.busy,
        has_running,
        context.env_progress,
    );
    dashboard_page::draw(
        hdc,
        &controls_view,
        theme,
        &context.fonts,
        context.dpi,
        context.status_message,
        context.busy,
        context.hover_dashboard_action,
    );

    let running = context.fastcgi.len();
    let nginx_status = match context.nginx {
        Some(instance) if instance.ready => format!("运行中 · PID {}", instance.identity.pid),
        Some(instance) => format!("启动中 · PID {}", instance.identity.pid),
        None => "未启动".to_string(),
    };
    let overall = match (context.nginx, running) {
        (Some(instance), _) if !instance.ready => "Nginx 启动中",
        (Some(_), count) if count > 0 => "PHP 与 Nginx 运行中",
        (Some(_), _) => "Nginx 运行中",
        (None, count) if count > 0 => "PHP 运行中",
        _ => "未启动",
    };
    let cards: [(&str, [(&str, String); 3]); 3] = [
        (
            "服务状态",
            [
                ("整体状态", overall.to_string()),
                ("PHP FastCGI", format!("{running} 个实例")),
                ("Nginx", nginx_status),
            ],
        ),
        (
            "版本配置",
            [
                ("PHP 启动版本", "由网站绑定决定".to_string()),
                ("默认 Nginx 版本", default_nginx_name(context)),
                (
                    "版本登记",
                    format!(
                        "PHP {} 个 · Nginx {} 个",
                        context.php_versions.len(),
                        context.nginx_versions.len()
                    ),
                ),
            ],
        ),
        (
            "站点统计",
            [
                ("网站总数", format!("{} 个", context.sites.len())),
                (
                    "已启用",
                    format!(
                        "{} 个",
                        context.sites.iter().filter(|site| site.enabled).count()
                    ),
                ),
                (
                    "绑定 PHP",
                    format!(
                        "{} 个",
                        context
                            .sites
                            .iter()
                            .filter(|site| site.php_version_id.is_some())
                            .count()
                    ),
                ),
            ],
        ),
    ];

    for (index, (title, rows)) in cards.iter().enumerate() {
        let left = body.left + index as i32 * (card_width + gap);
        let area = RECT {
            left,
            top: controls_view.cards_top,
            right: left + card_width,
            bottom: controls_view.cards_top + card_height,
        };
        let rows_area = draw_card(hdc, area, theme, context, title);
        draw_kv_rows(hdc, rows_area, theme, context, rows.as_slice());
    }

    // 三张卡片下方是 CPU / 内存 / 网络波形图，宽度与上方卡片一致。
    let stats_view = dashboard_page::build_stats(
        body,
        context.dpi,
        controls_view.cards_top,
        context.monitor_samples,
    );
    dashboard_page::draw_stats(hdc, &stats_view, theme, &context.fonts, context.dpi);

    let note_top = stats_view.log_top;
    let note_area = RECT {
        left: body.left,
        top: note_top,
        right: body.right,
        bottom: (note_top + scale(260, context.dpi)).min(body.bottom),
    };
    let text_area = draw_card(hdc, note_area, theme, context, "运行日志");
    if context.recent_logs.is_empty() {
        controls::draw_text(
            hdc,
            "暂无运行日志",
            text_area,
            context.fonts.body(),
            theme.text_secondary,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
        );
    } else {
        let line_height = scale(15, context.dpi);
        for (index, line) in context.recent_logs.iter().enumerate() {
            let top = text_area.top + index as i32 * line_height;
            if top + line_height > text_area.bottom {
                break;
            }
            let area = RECT {
                left: text_area.left,
                top,
                right: text_area.right,
                bottom: top + line_height,
            };
            controls::draw_text(
                hdc,
                line,
                area,
                context.fonts.small(),
                theme.text_secondary,
                DT_LEFT | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }
    }
}

fn draw_software(hdc: HDC, layout: &Layout, theme: &Theme, context: &PageContext<'_>) {
    let view = soft_page::build(layout, context.dpi, context.soft);
    soft_page::draw(
        hdc,
        &view,
        theme,
        &context.fonts,
        context.dpi,
        context.soft,
        context.hover_soft_row,
    );
}

fn draw_settings(hdc: HDC, layout: &Layout, theme: &Theme, context: &PageContext<'_>) {
    let os_rows = crate::platform::system_info::rows();
    let data = settings_page::SettingsPageData {
        config: context.config,
        default_nginx: default_nginx_name(context),
        theme_label: theme_label(&context.config.theme),
        os_rows: &os_rows,
        backups: context.settings_backups,
        selected: context.settings_selected,
        scroll: context.settings_scroll,
        backup_dir: context.settings_backup_dir,
        message: context.status_message,
    };
    let view = settings_page::build(layout, context.dpi, &data);
    settings_page::draw(
        hdc,
        &view,
        theme,
        &context.fonts,
        context.dpi,
        &data,
        context.hover_settings_action,
    );
}

fn draw_card(hdc: HDC, area: RECT, theme: &Theme, context: &PageContext<'_>, title: &str) -> RECT {
    let radius = scale(CARD_RADIUS, context.dpi);
    controls::fill_round_rect(hdc, &area, radius, theme.card_bg);
    controls::stroke_round_rect(hdc, &area, radius, theme.card_border, 1);

    let padding = scale(16, context.dpi);
    let title_area = RECT {
        left: area.left + padding,
        top: area.top + padding,
        right: area.right - padding,
        bottom: area.top + padding + scale(22, context.dpi),
    };
    controls::draw_text(
        hdc,
        title,
        title_area,
        context.fonts.card_title(),
        theme.text_primary,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    controls::hline(
        hdc,
        title_area.left,
        title_area.right,
        title_area.bottom + scale(2, context.dpi),
        theme.card_border,
        1,
    );

    RECT {
        left: title_area.left,
        top: title_area.bottom + scale(10, context.dpi),
        right: title_area.right,
        bottom: area.bottom - padding,
    }
}

fn draw_kv_rows(
    hdc: HDC,
    area: RECT,
    theme: &Theme,
    context: &PageContext<'_>,
    rows: &[(&str, String)],
) {
    let row_height = scale(28, context.dpi);
    for (index, (label, value)) in rows.iter().enumerate() {
        let top = area.top + index as i32 * row_height;
        if top + row_height > area.bottom {
            break;
        }
        let row = RECT {
            left: area.left,
            top,
            right: area.right,
            bottom: top + row_height,
        };
        controls::draw_text(
            hdc,
            label,
            row,
            context.fonts.body(),
            theme.text_secondary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        controls::draw_text(
            hdc,
            value,
            row,
            context.fonts.body(),
            theme.text_primary,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
}

/// 页面右下角的轻提示：普通成功结果不再打断操作。
pub fn draw_toast(
    hdc: HDC,
    layout: &Layout,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    toast: &crate::app::state::Toast,
) {
    let remaining = toast
        .expires
        .saturating_duration_since(std::time::Instant::now());
    if remaining.is_zero() {
        return;
    }
    // 淡入 160 ms、淡出 420 ms；GDI 无 alpha，用与页面底色的混合比例模拟。
    let fade_in = (toast.shown.elapsed().as_secs_f32() / 0.16).clamp(0.0, 1.0);
    let fade_out = if remaining < TOAST_FADE {
        remaining.as_secs_f32() / TOAST_FADE.as_secs_f32()
    } else {
        1.0
    };
    let ratio = fade_in.min(fade_out).clamp(0.0, 1.0);
    if ratio <= 0.0 {
        return;
    }

    let padding = scale(14, dpi);
    let height = scale(34, dpi);
    let dot = scale(8, dpi);
    let (text_width, _) = controls::text_size(hdc, &toast.message, fonts.small());
    let margin = scale(18, dpi);
    let max_width = (layout.content.right - layout.content.left) - margin * 2;
    let width = (text_width + padding * 2 + dot + scale(8, dpi)).min(max_width.max(0));
    if width <= padding || max_width <= 0 {
        return;
    }
    let right = layout.content.right - margin;
    let bottom = layout.status.top - margin;
    let area = controls::rect(right - width, bottom - height, right, bottom);

    let backdrop = theme.content_bg;
    let fill = crate::ui::theme::mix(backdrop, theme.card_bg, ratio);
    let border = crate::ui::theme::mix(backdrop, theme.card_border, ratio);
    let text_color = crate::ui::theme::mix(backdrop, theme.text_primary, ratio);
    let accent_base = match toast.kind {
        ToastKind::Error => theme.danger,
        ToastKind::Success => theme.success,
    };
    let accent = crate::ui::theme::mix(backdrop, accent_base, ratio);

    let radius = scale(8, dpi);
    controls::fill_round_rect(hdc, &area, radius, fill);
    controls::stroke_round_rect(hdc, &area, radius, border, 1);
    let dot_top = (area.top + area.bottom - dot) / 2;
    controls::fill_ellipse(
        hdc,
        &controls::rect(
            area.left + padding,
            dot_top,
            area.left + padding + dot,
            dot_top + dot,
        ),
        accent,
    );
    let text_area = RECT {
        left: area.left + padding + dot + scale(8, dpi),
        top: area.top,
        right: area.right - padding,
        bottom: area.bottom,
    };
    controls::draw_text(
        hdc,
        &toast.message,
        text_area,
        fonts.small(),
        text_color,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );
}

pub fn theme_label(theme: &str) -> String {
    match theme {
        "system" => "跟随系统（当前按浅色渲染）".to_string(),
        "light" => "浅色".to_string(),
        "dark" => "深色（尚未实现，暂按浅色渲染）".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_labels_are_localized() {
        assert_eq!(theme_label("light"), "浅色");
        assert!(theme_label("system").contains("跟随系统"));
    }
}
