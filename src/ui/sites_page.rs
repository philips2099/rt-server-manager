//! 网站管理页面：站点列表、操作按钮、启用状态与访问地址。
//!
//! 绘制与命中测试共用同一个 `SitesView`。

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER,
    HDC,
};

use crate::php::model::PhpVersion;
use crate::sites::model::Site;
use crate::ui::layout::{CARD_RADIUS, Layout};
use crate::ui::pages;
use crate::ui::theme::Theme;
use crate::ui::{FontSet, controls, scale};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteAction {
    AddSite,
    Enable,
    Disable,
    Edit,
    OpenRoot,
    OpenConfig,
    OpenSite,
    Delete,
    Refresh,
}

const BUTTON_DEFS: [(SiteAction, &str, i32); 9] = [
    (SiteAction::AddSite, "添加网站", 94),
    (SiteAction::Enable, "启用", 58),
    (SiteAction::Disable, "停用", 58),
    (SiteAction::Edit, "编辑", 58),
    (SiteAction::OpenRoot, "打开网站根目录", 114),
    (SiteAction::OpenConfig, "打开站点配置", 100),
    (SiteAction::OpenSite, "打开网站", 78),
    (SiteAction::Delete, "删除网站", 78),
    (SiteAction::Refresh, "刷新", 58),
];

pub struct SiteButton {
    pub action: SiteAction,
    pub label: &'static str,
    pub rect: RECT,
    pub enabled: bool,
}

pub struct SitesView {
    pub body: RECT,
    pub buttons: Vec<SiteButton>,
    pub rows: Vec<(usize, RECT)>,
    pub message_rect: RECT,
}

pub struct SitesPageData<'a> {
    pub sites: &'a [Site],
    pub php_versions: &'a [PhpVersion],
    pub selected: Option<&'a str>,
    pub nginx_running: bool,
    pub status_message: &'a str,
    pub load_error: Option<&'a str>,
    pub busy: bool,
}

pub fn build(layout: &Layout, dpi: u32, data: &SitesPageData<'_>) -> SitesView {
    let body = pages::content_body(layout, dpi);
    let button_height = scale(26, dpi);
    let gap = scale(6, dpi);
    // 已启用并开放局域网的站点行内会多显示一行地址，行高相应增加。
    let row_height = if data
        .sites
        .iter()
        .any(|site| site.lan_enabled && site.enabled)
    {
        scale(68, dpi)
    } else {
        scale(54, dpi)
    };

    let mut buttons = Vec::with_capacity(BUTTON_DEFS.len());
    let mut x = body.left;
    let mut y = body.top;
    for (action, label, width) in BUTTON_DEFS {
        let width = scale(width, dpi);
        if x + width > body.right && x > body.left {
            x = body.left;
            y += button_height + gap;
        }
        buttons.push(SiteButton {
            action,
            label,
            rect: RECT {
                left: x,
                top: y,
                right: x + width,
                bottom: y + button_height,
            },
            enabled: is_enabled(action, data),
        });
        x += width + gap;
    }

    let message_top = y + button_height + scale(10, dpi);
    let message_rect = RECT {
        left: body.left,
        top: message_top,
        right: body.right,
        bottom: message_top + scale(20, dpi),
    };

    let mut rows = Vec::new();
    let mut row_top = message_rect.bottom + scale(8, dpi);
    for index in 0..data.sites.len() {
        if row_top + row_height > body.bottom {
            break;
        }
        rows.push((
            index,
            RECT {
                left: body.left,
                top: row_top,
                right: body.right,
                bottom: row_top + row_height,
            },
        ));
        row_top += row_height + gap;
    }

    SitesView {
        body,
        buttons,
        rows,
        message_rect,
    }
}

fn is_enabled(action: SiteAction, data: &SitesPageData<'_>) -> bool {
    let selected = data
        .selected
        .and_then(|id| data.sites.iter().find(|site| site.id == id));

    match action {
        SiteAction::AddSite => !data.busy,
        SiteAction::Enable => selected.map(|site| !site.enabled).unwrap_or(false) && !data.busy,
        SiteAction::Disable => selected.map(|site| site.enabled).unwrap_or(false) && !data.busy,
        SiteAction::Edit => selected.is_some() && !data.busy,
        SiteAction::OpenRoot => selected.is_some(),
        SiteAction::OpenConfig => selected
            .map(|site| site.enabled && !site.config_file.is_empty())
            .unwrap_or(false),
        SiteAction::OpenSite => {
            selected.map(|site| site.enabled).unwrap_or(false) && data.nginx_running
        }
        SiteAction::Delete => selected.map(|site| !site.enabled).unwrap_or(false) && !data.busy,
        SiteAction::Refresh => !data.busy,
    }
}

pub fn hit_action(view: &SitesView, x: i32, y: i32) -> Option<SiteAction> {
    view.buttons
        .iter()
        .find(|button| button.enabled && point_in(&button.rect, x, y))
        .map(|button| button.action)
}

pub fn hit_row(view: &SitesView, x: i32, y: i32) -> Option<usize> {
    view.rows
        .iter()
        .find(|(_, rect)| point_in(rect, x, y))
        .map(|(index, _)| *index)
}

fn point_in(rect: &RECT, x: i32, y: i32) -> bool {
    x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
}

pub fn draw(
    hdc: HDC,
    view: &SitesView,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    data: &SitesPageData<'_>,
    hover_action: Option<SiteAction>,
    hover_row: Option<usize>,
) {
    for button in &view.buttons {
        let hovered = hover_action == Some(button.action) && button.enabled;
        draw_button(hdc, button, theme, fonts, dpi, hovered);
    }

    let message = if data.busy {
        "正在生成站点配置并重载 Nginx，请稍候…".to_string()
    } else if let Some(error) = data.load_error {
        format!("sites.json 读取失败：{error}")
    } else if data.status_message.is_empty() {
        if data.nginx_running {
            "提示：每个网站使用各自的监听端口；启用或停用后会先执行 nginx -t，再重载配置。"
                .to_string()
        } else {
            "提示：Nginx 未运行时可正常启用/停用，只改站点配置，启动 Nginx 后生效。".to_string()
        }
    } else {
        data.status_message.to_string()
    };
    controls::draw_text(
        hdc,
        &message,
        view.message_rect,
        fonts.small(),
        if data.load_error.is_some() && !data.busy {
            theme.danger
        } else {
            theme.text_secondary
        },
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
    );

    if data.sites.is_empty() {
        let area = RECT {
            left: view.body.left,
            top: view.message_rect.bottom + scale(16, dpi),
            right: view.body.right,
            bottom: view.message_rect.bottom + scale(104, dpi),
        };
        controls::fill_round_rect(hdc, &area, scale(CARD_RADIUS, dpi), theme.card_bg);
        controls::stroke_round_rect(hdc, &area, scale(CARD_RADIUS, dpi), theme.card_border, 1);
        controls::draw_text(
            hdc,
            "尚未添加网站。\n点击「添加网站」选择网站根目录，填写域名并可选绑定已登记的 PHP 版本；\
             启用后会生成独立的虚拟主机配置并重载 Nginx。",
            RECT {
                left: area.left + scale(16, dpi),
                top: area.top + scale(16, dpi),
                right: area.right - scale(16, dpi),
                bottom: area.bottom - scale(16, dpi),
            },
            fonts.body(),
            theme.text_secondary,
            DT_LEFT | DT_NOPREFIX,
        );
        return;
    }

    for (index, rect) in &view.rows {
        let Some(site) = data.sites.get(*index) else {
            continue;
        };
        let selected = data.selected == Some(site.id.as_str());
        let hovered = hover_row == Some(*index);
        let fill = if selected {
            theme.nav_item_active
        } else if hovered {
            theme.nav_item_hover
        } else {
            theme.card_bg
        };
        controls::fill_round_rect(hdc, rect, scale(CARD_RADIUS, dpi), fill);
        controls::stroke_round_rect(hdc, rect, scale(CARD_RADIUS, dpi), theme.card_border, 1);

        if selected {
            let bar_width = scale(3, dpi).max(2);
            let bar = RECT {
                left: rect.left,
                top: rect.top + scale(10, dpi),
                right: rect.left + bar_width,
                bottom: rect.bottom - scale(10, dpi),
            };
            controls::fill_round_rect(hdc, &bar, bar_width / 2, theme.accent);
        }

        let padding = scale(16, dpi);
        let info_right = rect.right - scale(200, dpi);
        let name_area = RECT {
            left: rect.left + padding,
            top: rect.top + scale(6, dpi),
            right: info_right,
            bottom: rect.top + scale(25, dpi),
        };
        controls::draw_text(
            hdc,
            &site.name,
            name_area,
            fonts.card_title(),
            theme.text_primary,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        let detail_area = RECT {
            left: rect.left + padding,
            top: rect.top + scale(25, dpi),
            right: info_right,
            bottom: rect.bottom - scale(6, dpi),
        };
        let php_label = match site.php_version_id.as_deref() {
            None => "纯静态".to_string(),
            Some(id) => data
                .php_versions
                .iter()
                .find(|version| version.id == id)
                .map(|version| version.name.clone())
                .unwrap_or_else(|| id.to_string()),
        };
        let detail = format!("{} · {} · {}", site.domain, php_label, site.root);
        controls::draw_text(
            hdc,
            &detail,
            detail_area,
            fonts.small(),
            theme.text_secondary,
            DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );

        // 开放局域网访问的站点额外显示一条局域网访问地址。
        if site.lan_enabled {
            let lan_text = match crate::platform::lan_ip() {
                Some(ip) => format!("局域网 http://{ip}:{}/", site.http_port),
                None => format!("局域网 http://<本机IP>:{}/", site.http_port),
            };
            if site.enabled {
                let lan_area = RECT {
                    left: rect.left + padding,
                    top: rect.top + scale(42, dpi),
                    right: info_right,
                    bottom: rect.bottom - scale(4, dpi),
                };
                controls::draw_text(
                    hdc,
                    &lan_text,
                    lan_area,
                    fonts.small(),
                    theme.accent,
                    DT_LEFT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
        }

        let (status_text, status_color) = if site.enabled {
            if data.nginx_running {
                ("已启用 · 服务中".to_string(), theme.success)
            } else {
                ("已启用 · Nginx 未运行".to_string(), theme.danger)
            }
        } else {
            ("未启用".to_string(), theme.text_muted)
        };
        let status_area = RECT {
            left: info_right,
            top: rect.top + scale(6, dpi),
            right: rect.right - padding,
            bottom: rect.top + scale(25, dpi),
        };
        controls::draw_text(
            hdc,
            &status_text,
            status_area,
            fonts.small(),
            status_color,
            DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );

        let url_area = RECT {
            left: info_right,
            top: rect.top + scale(25, dpi),
            right: rect.right - padding,
            bottom: rect.bottom - scale(6, dpi),
        };
        controls::draw_text(
            hdc,
            &site.url(),
            url_area,
            fonts.small(),
            theme.text_muted,
            DT_RIGHT | DT_TOP | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

fn draw_button(
    hdc: HDC,
    button: &SiteButton,
    theme: &Theme,
    fonts: &FontSet,
    dpi: u32,
    hovered: bool,
) {
    let primary = matches!(button.action, SiteAction::AddSite);
    let radius = scale(6, dpi);

    let (fill, border, text_color) = if !button.enabled {
        (theme.disabled_bg, theme.card_border, theme.text_muted)
    } else if primary {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::layout;

    fn site(id: &str, enabled: bool) -> Site {
        Site {
            id: id.to_string(),
            name: format!("站点 {id}"),
            domain: "a.test".to_string(),
            root: "D:/www/a".to_string(),
            php_version_id: None,
            enabled,
            http_port: 8088,
            index_files: Vec::new(),
            access_log: String::new(),
            error_log: String::new(),
            config_file: "D:/nginx/conf/rt/sites/a.conf".to_string(),
            lan_enabled: false,
            created_at: String::new(),
            updated_at: String::new(),
            https_enabled: false,
            certificate_path: None,
            private_key_path: None,
        }
    }

    #[test]
    fn enabled_site_can_still_be_edited() {
        let sites = vec![site("site-a", true)];
        let layout = layout::compute(1200, 800, 96);
        let data = SitesPageData {
            sites: &sites,
            php_versions: &[],
            selected: Some("site-a"),
            nginx_running: true,
            status_message: "",
            load_error: None,
            busy: false,
        };
        let view = build(&layout, 96, &data);
        let enabled = |action: SiteAction| {
            view.buttons
                .iter()
                .find(|button| button.action == action)
                .map(|button| button.enabled)
                .unwrap_or(false)
        };
        assert!(enabled(SiteAction::Edit));
        assert!(enabled(SiteAction::OpenConfig));
        assert!(!enabled(SiteAction::Enable));
    }

    #[test]
    fn enable_requires_disabled_site() {
        let sites = vec![site("site-a", false)];
        let layout = layout::compute(1200, 800, 96);
        let data = SitesPageData {
            sites: &sites,
            php_versions: &[],
            selected: Some("site-a"),
            nginx_running: false,
            status_message: "",
            load_error: None,
            busy: false,
        };
        let view = build(&layout, 96, &data);
        let enabled = |action: SiteAction| {
            view.buttons
                .iter()
                .find(|button| button.action == action)
                .map(|button| button.enabled)
                .unwrap_or(false)
        };
        assert!(
            enabled(SiteAction::Enable),
            "Nginx 未运行时也应允许启用（只生成配置，启动后生效）"
        );
        assert!(!enabled(SiteAction::Disable));
        assert!(enabled(SiteAction::Edit));
        assert!(enabled(SiteAction::OpenRoot));
        assert!(!enabled(SiteAction::OpenSite));

        let data = SitesPageData {
            nginx_running: true,
            ..data
        };
        let view = build(&layout, 96, &data);
        let enabled = |action: SiteAction| {
            view.buttons
                .iter()
                .find(|button| button.action == action)
                .map(|button| button.enabled)
                .unwrap_or(false)
        };
        assert!(enabled(SiteAction::Enable));
    }

    #[test]
    fn enabled_site_can_be_disabled_and_opened() {
        let sites = vec![site("site-a", true)];
        let layout = layout::compute(1200, 800, 96);
        let data = SitesPageData {
            sites: &sites,
            php_versions: &[],
            selected: Some("site-a"),
            nginx_running: true,
            status_message: "",
            load_error: None,
            busy: false,
        };
        let view = build(&layout, 96, &data);
        let enabled = |action: SiteAction| {
            view.buttons
                .iter()
                .find(|button| button.action == action)
                .map(|button| button.enabled)
                .unwrap_or(false)
        };
        assert!(!enabled(SiteAction::Enable));
        assert!(enabled(SiteAction::Disable));
        assert!(enabled(SiteAction::OpenConfig));
        assert!(enabled(SiteAction::OpenSite));
        assert!(!enabled(SiteAction::Delete));
    }

    #[test]
    fn empty_registry_has_no_rows() {
        let layout = layout::compute(1200, 800, 96);
        let data = SitesPageData {
            sites: &[],
            php_versions: &[],
            selected: None,
            nginx_running: false,
            status_message: "",
            load_error: None,
            busy: false,
        };
        let view = build(&layout, 96, &data);
        assert!(view.rows.is_empty());
    }
}
