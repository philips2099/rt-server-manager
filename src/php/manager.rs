//! 由检测结果生成版本登记记录，并分配不冲突的默认端口。

use crate::php::detector::PhpDetection;
use crate::php::model::PhpVersion;

pub const DEFAULT_PORT_RANGE_START: u16 = 9000;
pub const DEFAULT_PORT_RANGE_END: u16 = 9099;

/// 生成可保存的版本记录；检测不合格或目录重复登记时返回可读的错误。
pub fn build_record(
    detection: &PhpDetection,
    existing: &[PhpVersion],
) -> Result<PhpVersion, String> {
    if let Some(blocker) = &detection.blocker {
        return Err(blocker.clone());
    }

    let version = detection
        .version
        .clone()
        .ok_or_else(|| "未能识别 PHP 版本号".to_string())?;
    let php_cgi_exe = detection
        .php_cgi_exe
        .clone()
        .ok_or_else(|| "目录中没有 php-cgi.exe".to_string())?;

    let root = detection.root.display().to_string();
    if existing
        .iter()
        .any(|item| item.root.eq_ignore_ascii_case(&root))
    {
        return Err(format!("该目录已登记过：{root}"));
    }

    let id = unique_id(&version, existing);
    let port = pick_port(&version, existing);

    Ok(PhpVersion {
        id,
        name: format!("PHP {version}"),
        version: version.clone(),
        root,
        php_exe: detection
            .php_exe
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        php_cgi_exe: php_cgi_exe.display().to_string(),
        php_ini: detection
            .php_ini
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        architecture: detection
            .architecture
            .clone()
            .unwrap_or_else(|| "未知".to_string()),
        thread_safe: detection.thread_safe,
        fastcgi_host: "127.0.0.1".to_string(),
        fastcgi_port: port,
        enabled: true,
    })
}

/// 版本号去点作为 id，例如 8.3.6 → php-836；重复时追加序号。
pub fn unique_id(version: &str, existing: &[PhpVersion]) -> String {
    let base = format!("php-{}", version.replace('.', ""));
    if !existing
        .iter()
        .any(|item| item.id.eq_ignore_ascii_case(&base))
    {
        return base;
    }
    let mut counter = 2;
    loop {
        let candidate = format!("{base}-{counter}");
        if !existing
            .iter()
            .any(|item| item.id.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
        counter += 1;
    }
}

/// 按规格书建议优先使用 9000 / 9001 / 9002，被占用时在区间内顺延。
pub fn pick_port(version: &str, existing: &[PhpVersion]) -> u16 {
    let used: Vec<u16> = existing.iter().map(|item| item.fastcgi_port).collect();
    let preferred = match version
        .split('.')
        .nth(1)
        .and_then(|minor| minor.parse::<u16>().ok())
    {
        Some(2) => DEFAULT_PORT_RANGE_START,
        Some(3) => DEFAULT_PORT_RANGE_START + 1,
        Some(4) => DEFAULT_PORT_RANGE_START + 2,
        _ => DEFAULT_PORT_RANGE_START,
    };
    if !used.contains(&preferred) {
        return preferred;
    }
    // 优先在推荐端口之后顺延，再回到区间起始位置查找空缺。
    (preferred..=DEFAULT_PORT_RANGE_END)
        .chain(DEFAULT_PORT_RANGE_START..preferred)
        .find(|port| !used.contains(port))
        .unwrap_or(DEFAULT_PORT_RANGE_END)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn version(id: &str, version: &str, port: u16, root: &str) -> PhpVersion {
        PhpVersion {
            id: id.to_string(),
            name: format!("PHP {version}"),
            version: version.to_string(),
            root: root.to_string(),
            php_exe: String::new(),
            php_cgi_exe: String::new(),
            php_ini: String::new(),
            architecture: "x64".to_string(),
            thread_safe: None,
            fastcgi_host: "127.0.0.1".to_string(),
            fastcgi_port: port,
            enabled: true,
        }
    }

    fn detection(version: Option<&str>, root: &str) -> PhpDetection {
        PhpDetection {
            root: PathBuf::from(root),
            php_exe: Some(PathBuf::from(format!("{root}/php.exe"))),
            php_cgi_exe: Some(PathBuf::from(format!("{root}/php-cgi.exe"))),
            php_ini: Some(PathBuf::from(format!("{root}/php.ini"))),
            ext_dir: Some(PathBuf::from(format!("{root}/ext"))),
            version: version.map(|value| value.to_string()),
            architecture: Some("x64".to_string()),
            thread_safe: Some(false),
            notes: Vec::new(),
            blocker: None,
        }
    }

    #[test]
    fn preferred_ports_follow_version_minor() {
        assert_eq!(pick_port("8.2.20", &[]), 9000);
        assert_eq!(pick_port("8.3.6", &[]), 9001);
        assert_eq!(pick_port("8.4.1", &[]), 9002);
        assert_eq!(pick_port("8.1.0", &[]), 9000);
    }

    #[test]
    fn port_falls_back_when_preferred_is_used() {
        let existing = vec![version("php-830", "8.3.0", 9001, "D:/php/83")];
        assert_eq!(pick_port("8.3.6", &existing), 9002);
    }

    #[test]
    fn duplicate_directory_is_rejected() {
        let existing = vec![version("php-830", "8.3.0", 9001, "D:/php/83")];
        let result = build_record(&detection(Some("8.3.0"), "D:/PHP/83"), &existing);
        assert!(result.is_err());
    }

    #[test]
    fn record_uses_detected_values() {
        let record = build_record(&detection(Some("8.3.6"), "D:/php/836"), &[]).expect("应成功");
        assert_eq!(record.id, "php-836");
        assert_eq!(record.name, "PHP 8.3.6");
        assert_eq!(record.fastcgi_port, 9001);
        assert_eq!(record.fastcgi_host, "127.0.0.1");
        assert!(record.enabled);
    }

    #[test]
    fn blocked_detection_cannot_build_record() {
        let mut detected = detection(Some("8.3.6"), "D:/php/836");
        detected.blocker = Some("目录中没有 php-cgi.exe".to_string());
        assert!(build_record(&detected, &[]).is_err());
    }

    #[test]
    fn duplicate_id_gets_suffix() {
        let existing = vec![version("php-836", "8.3.6", 9001, "D:/php/a")];
        assert_eq!(unique_id("8.3.6", &existing), "php-836-2");
    }
}
