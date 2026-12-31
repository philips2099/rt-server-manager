//! 网站登记的校验与构造：域名格式、重复域名、根目录、唯一 id。

use std::path::Path;

use crate::sites::model::Site;

/// 校验并构造一个新网站登记，默认未启用，启用时再生成配置。
pub fn build(
    existing: &[Site],
    name: &str,
    domain: &str,
    root: &str,
    http_port: u16,
    php_version_id: Option<&str>,
    lan_enabled: bool,
    timestamp: &str,
) -> Result<Site, String> {
    let name = name.trim();
    let domain = domain.trim();
    let root = root.trim();

    if name.is_empty() {
        return Err("网站名称不能为空".to_string());
    }
    validate_domain(domain)?;
    if existing
        .iter()
        .any(|site| site.domain.eq_ignore_ascii_case(domain))
    {
        return Err(format!("域名 {domain} 已被其他网站使用"));
    }
    if !Path::new(root).is_dir() {
        return Err(format!("网站根目录不存在或不可访问：{root}"));
    }

    Ok(Site {
        id: unique_id(domain, existing),
        name: name.to_string(),
        domain: domain.to_string(),
        root: root.to_string(),
        php_version_id: normalize_php(php_version_id),
        enabled: false,
        http_port,
        index_files: vec![
            "index.php".to_string(),
            "index.html".to_string(),
            "index.htm".to_string(),
        ],
        access_log: String::new(),
        error_log: String::new(),
        config_file: String::new(),
        lan_enabled,
        created_at: timestamp.to_string(),
        updated_at: timestamp.to_string(),
        https_enabled: false,
        certificate_path: None,
        private_key_path: None,
    })
}

/// 校验编辑后的字段，返回需要写回的新值。
pub fn validate_edit(
    existing: &[Site],
    id: &str,
    name: &str,
    domain: &str,
    root: &str,
    http_port: u16,
    php_version_id: Option<&str>,
    lan_enabled: bool,
) -> Result<(String, String, String, u16, Option<String>, bool), String> {
    let name = name.trim();
    let domain = domain.trim();
    let root = root.trim();

    if name.is_empty() {
        return Err("网站名称不能为空".to_string());
    }
    validate_domain(domain)?;
    if existing
        .iter()
        .any(|site| site.id != id && site.domain.eq_ignore_ascii_case(domain))
    {
        return Err(format!("域名 {domain} 已被其他网站使用"));
    }
    if !Path::new(root).is_dir() {
        return Err(format!("网站根目录不存在或不可访问：{root}"));
    }
    validate_port(http_port)?;

    Ok((
        name.to_string(),
        domain.to_string(),
        root.to_string(),
        http_port,
        normalize_php(php_version_id),
        lan_enabled,
    ))
}

/// 校验网站监听端口。
pub fn validate_port(http_port: u16) -> Result<(), String> {
    if http_port == 0 {
        return Err("监听端口必须在 1 到 65535 之间".to_string());
    }
    Ok(())
}

/// 解析表单里的端口文本。
pub fn parse_port(value: &str) -> Result<u16, String> {
    let port = value
        .trim()
        .parse::<u16>()
        .map_err(|_| format!("监听端口必须是 1 到 65535 之间的数字：{value}"))?;
    validate_port(port)?;
    Ok(port)
}

pub fn validate_domain(domain: &str) -> Result<(), String> {
    if domain.is_empty() {
        return Err("域名不能为空".to_string());
    }
    if domain.contains(' ') || domain.contains('/') || domain.contains(':') {
        return Err("域名不能包含空格、斜杠或冒号，请只填写主机名，例如 site-a.test".to_string());
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.starts_with('-') {
        return Err("域名格式不正确".to_string());
    }
    let valid = domain
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '*');
    if !valid {
        return Err("域名只能包含字母、数字、点、连字符".to_string());
    }
    Ok(())
}

fn normalize_php(php_version_id: Option<&str>) -> Option<String> {
    php_version_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string())
}

/// 由域名生成稳定的站点 id，例如 site-a.test → site-a-test；重复时追加序号。
pub fn unique_id(domain: &str, existing: &[Site]) -> String {
    let mut base = String::from("site-");
    for ch in domain.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            base.push(ch);
        } else if !base.ends_with('-') {
            base.push('-');
        }
    }
    let base = base.trim_end_matches('-').to_string();
    let base = if base == "site" {
        "site-default".to_string()
    } else {
        base
    };

    if !existing
        .iter()
        .any(|site| site.id.eq_ignore_ascii_case(&base))
    {
        return base;
    }
    let mut counter = 2;
    loop {
        let candidate = format!("{base}-{counter}");
        if !existing
            .iter()
            .any(|site| site.id.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
        counter += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(id: &str, domain: &str) -> Site {
        Site {
            id: id.to_string(),
            name: "A".to_string(),
            domain: domain.to_string(),
            root: std::env::temp_dir().display().to_string(),
            php_version_id: None,
            enabled: false,
            http_port: 80,
            index_files: Vec::new(),
            access_log: String::new(),
            error_log: String::new(),
            config_file: String::new(),
            lan_enabled: false,
            created_at: String::new(),
            updated_at: String::new(),
            https_enabled: false,
            certificate_path: None,
            private_key_path: None,
        }
    }

    #[test]
    fn builds_site_with_defaults() {
        let root = std::env::temp_dir().display().to_string();
        let site = build(
            &[],
            "网站 A",
            " site-a.test ",
            &root,
            8088,
            Some("php-83"),
            false,
            "now",
        )
        .expect("应创建成功");
        assert_eq!(site.id, "site-site-a-test");
        assert_eq!(site.domain, "site-a.test");
        assert!(!site.enabled);
        assert_eq!(site.php_version_id.as_deref(), Some("php-83"));
        assert_eq!(site.index_files.len(), 3);
        assert!(!site.lan_enabled);
    }

    #[test]
    fn duplicate_domain_is_rejected_case_insensitively() {
        let root = std::env::temp_dir().display().to_string();
        let existing = vec![site("site-a", "site-a.test")];
        let result = build(&existing, "B", "SITE-A.TEST", &root, 80, None, false, "now");
        assert!(result.is_err());
    }

    #[test]
    fn invalid_domain_is_rejected() {
        let root = std::env::temp_dir().display().to_string();
        assert!(build(&[], "A", "http://a.test", &root, 80, None, false, "now").is_err());
        assert!(build(&[], "A", "a b.test", &root, 80, None, false, "now").is_err());
        assert!(build(&[], "A", "", &root, 80, None, false, "now").is_err());
    }

    #[test]
    fn missing_root_is_rejected() {
        let result = build(
            &[],
            "A",
            "a.test",
            "Z:\\rt-missing-root",
            80,
            None,
            false,
            "now",
        );
        assert!(result.is_err());
    }

    #[test]
    fn id_is_derived_from_domain_and_deduped() {
        assert_eq!(unique_id("site-a.test", &[]), "site-site-a-test");
        let existing = vec![site("site-site-a-test", "a.test")];
        assert_eq!(unique_id("site-a.test", &existing), "site-site-a-test-2");
    }

    #[test]
    fn blank_php_binding_becomes_none() {
        let root = std::env::temp_dir().display().to_string();
        let site = build(&[], "A", "a.test", &root, 80, Some("   "), false, "now").expect("应成功");
        assert!(site.php_version_id.is_none());
    }
}
