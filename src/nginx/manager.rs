//! 由检测结果生成 Nginx 版本登记记录，并分配不冲突的 HTTP 端口。

use crate::nginx::detector::NginxDetection;
use crate::nginx::model::NginxVersion;

pub const DEFAULT_HTTP_PORT: u16 = 80;
const FALLBACK_PORT_START: u16 = 8080;
const FALLBACK_PORT_END: u16 = 8180;

/// 生成可保存的版本记录；检测不合格或目录重复登记时返回可读的错误。
pub fn build_record(
    detection: &NginxDetection,
    existing: &[NginxVersion],
) -> Result<NginxVersion, String> {
    if let Some(blocker) = &detection.blocker {
        return Err(blocker.clone());
    }

    let version = detection
        .version
        .clone()
        .ok_or_else(|| "未能识别 Nginx 版本号".to_string())?;
    let nginx_exe = detection
        .nginx_exe
        .clone()
        .ok_or_else(|| "目录中没有 nginx.exe".to_string())?;
    let config_file = detection
        .config_file
        .clone()
        .ok_or_else(|| "目录中没有 conf/nginx.conf".to_string())?;

    let root = detection.root.display().to_string();
    if existing
        .iter()
        .any(|item| item.root.eq_ignore_ascii_case(&root))
    {
        return Err(format!("该目录已登记过：{root}"));
    }

    let id = unique_id(&version, existing);
    let port = pick_port(existing);

    Ok(NginxVersion {
        id,
        name: format!("Nginx {version}"),
        version,
        root: root.clone(),
        nginx_exe: nginx_exe.display().to_string(),
        config_file: config_file.display().to_string(),
        logs_dir: detection
            .logs_dir
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| format!("{root}/logs")),
        temp_dir: detection
            .temp_dir
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| format!("{root}/temp")),
        http_port: port,
        enabled: true,
    })
}

/// 版本号去点作为 id，只保留主次版本，例如 1.26.3 → nginx-126；重复时追加序号。
pub fn unique_id(version: &str, existing: &[NginxVersion]) -> String {
    let mut numbers = version.split('.').filter(|part| !part.is_empty());
    let major = numbers.next().unwrap_or("1");
    let minor = numbers.next().unwrap_or("0");
    let base = format!("nginx-{major}{minor}");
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

/// 默认使用 80；已被其他登记版本占用时在 8080～8180 内查找空闲编号。
pub fn pick_port(existing: &[NginxVersion]) -> u16 {
    let used: Vec<u16> = existing.iter().map(|item| item.http_port).collect();
    if !used.contains(&DEFAULT_HTTP_PORT) {
        return DEFAULT_HTTP_PORT;
    }
    (FALLBACK_PORT_START..=FALLBACK_PORT_END)
        .find(|port| !used.contains(port))
        .unwrap_or(FALLBACK_PORT_START)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn version(id: &str, version: &str, port: u16, root: &str) -> NginxVersion {
        NginxVersion {
            id: id.to_string(),
            name: format!("Nginx {version}"),
            version: version.to_string(),
            root: root.to_string(),
            nginx_exe: format!("{root}/nginx.exe"),
            config_file: format!("{root}/conf/nginx.conf"),
            logs_dir: format!("{root}/logs"),
            temp_dir: format!("{root}/temp"),
            http_port: port,
            enabled: true,
        }
    }

    fn detection(version: Option<&str>, root: &str) -> NginxDetection {
        NginxDetection {
            root: PathBuf::from(root),
            nginx_exe: Some(PathBuf::from(format!("{root}/nginx.exe"))),
            config_file: Some(PathBuf::from(format!("{root}/conf/nginx.conf"))),
            logs_dir: Some(PathBuf::from(format!("{root}/logs"))),
            temp_dir: Some(PathBuf::from(format!("{root}/temp"))),
            version: version.map(|value| value.to_string()),
            architecture: Some("x64".to_string()),
            writable: Some(true),
            notes: Vec::new(),
            blocker: None,
        }
    }

    #[test]
    fn first_registration_uses_port_80() {
        assert_eq!(pick_port(&[]), 80);
    }

    #[test]
    fn second_registration_falls_back_to_8080() {
        let existing = vec![version("nginx-126", "1.26.3", 80, "D:/nginx/a")];
        assert_eq!(pick_port(&existing), 8080);
    }

    #[test]
    fn duplicate_directory_is_rejected() {
        let existing = vec![version("nginx-126", "1.26.3", 80, "D:/nginx/a")];
        let result = build_record(&detection(Some("1.26.3"), "D:/NGINX/A"), &existing);
        assert!(result.is_err());
    }

    #[test]
    fn record_uses_detected_values() {
        let record = build_record(&detection(Some("1.26.3"), "D:/nginx/126"), &[]).expect("应成功");
        assert_eq!(record.id, "nginx-126");
        assert_eq!(record.name, "Nginx 1.26.3");
        assert_eq!(record.http_port, 80);
        assert_eq!(record.config_file, "D:/nginx/126/conf/nginx.conf");
    }

    #[test]
    fn blocked_detection_cannot_build_record() {
        let mut detected = detection(Some("1.26.3"), "D:/nginx/126");
        detected.blocker = Some("目录中没有 nginx.exe".to_string());
        assert!(build_record(&detected, &[]).is_err());
    }

    #[test]
    fn duplicate_id_gets_suffix() {
        let existing = vec![version("nginx-126", "1.26.3", 80, "D:/nginx/a")];
        assert_eq!(unique_id("1.26.4", &existing), "nginx-126-2");
    }
}
