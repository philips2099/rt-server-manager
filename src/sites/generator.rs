//! 生成 RT 管理的 Nginx 虚拟主机配置。
//!
//! 站点配置统一放在 `<nginx 根目录>/conf/vhosts/<域名>.conf`：
//! - 启用时写入 `.conf`，停用时改名为 `.conf.bak`；
//! - 主配置只通过 `include vhosts/*.conf;` 挂载，http 块不直接处理业务。

use std::path::{Path, PathBuf};

use crate::sites::model::Site;

/// 主配置中挂载虚拟主机的 include 行。
pub const INCLUDE_LINE: &str = "include vhosts/*.conf;";
/// 旧版本使用的 include 行，迁移时移除。
pub const LEGACY_INCLUDE_LINE: &str = "include rt/sites/*.conf;";
/// 由 RT 生成的配置首行标记。
pub const GENERATED_MARKER: &str = "# 由 RT Server Manager 生成";

pub fn vhosts_dir(nginx_root: &Path) -> PathBuf {
    nginx_root.join("conf").join("vhosts")
}

/// 域名转为可用于文件名的字符串，去掉非法字符。
pub fn file_stem(domain: &str) -> String {
    let cleaned = domain
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();
    if cleaned.trim_matches('_').is_empty() {
        "site".to_string()
    } else {
        cleaned
    }
}

/// 启用状态的站点配置路径：`conf/vhosts/<域名>.conf`。
pub fn vhost_file(nginx_root: &Path, domain: &str) -> PathBuf {
    vhosts_dir(nginx_root).join(format!("{}.conf", file_stem(domain)))
}

/// 停用状态的站点配置路径：`conf/vhosts/<域名>.conf.bak`。
pub fn vhost_disabled_file(nginx_root: &Path, domain: &str) -> PathBuf {
    vhosts_dir(nginx_root).join(format!("{}.conf.bak", file_stem(domain)))
}

pub fn access_log_name(domain: &str) -> String {
    format!("logs/rt-{}-access.log", file_stem(domain))
}

pub fn error_log_name(domain: &str) -> String {
    format!("logs/rt-{}-error.log", file_stem(domain))
}

/// Windows 路径转 Nginx 使用的正斜杠格式；包含空格时加引号。
pub fn to_nginx_path(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/').to_string();
    if trimmed.contains(' ') {
        format!("\"{trimmed}\"")
    } else {
        trimmed
    }
}

/// 具体站点全部由 `include vhosts/*.conf;` 提供，全局块与 http 块统一维护。
pub fn default_main_config() -> String {
    String::from(
        r#"# 由 RT Server Manager 生成的默认主配置，请勿手工修改。
# 全局块，放最前面
worker_processes 4;
worker_rlimit_nofile 100000;

events {
    worker_connections 40960;
}

http {
    include       mime.types;
    default_type  application/octet-stream;

    sendfile on;
    tcp_nopush on;
    tcp_nodelay on;

    keepalive_timeout 65;
    keepalive_requests 100;

    map $time_iso8601 $logdate {
        '~^(?<ymd>\d{4}-\d{2}-\d{2})' $ymd;
        default                       'date-not-found';
    }

    client_max_body_size  50m;
    client_body_buffer_size 128k;
    client_body_timeout 60s;
    client_header_buffer_size 64k;
    client_header_timeout 60s;

    large_client_header_buffers 4 64k;
    reset_timedout_connection on;
    send_timeout 60s;
    sendfile_max_chunk 512k;
    server_names_hash_bucket_size 256;

    error_page 400 /error/400.html;
    error_page 403 /error/403.html;
    error_page 404 /error/404.html;
    error_page 500 /error/500.html;
    error_page 501 /error/501.html;
    error_page 502 /error/502.html;
    error_page 503 /error/503.html;
    error_page 504 /error/504.html;
    error_page 505 /error/505.html;
    error_page 506 /error/506.html;
    error_page 507 /error/507.html;
    error_page 509 /error/509.html;
    error_page 510 /error/510.html;

    # 先基础配置完成，再引入虚拟主机
    include vhosts/*.conf;
}
"#,
    )
}

/// 生成单个站点的标准 server 配置。`php_port` 为空表示纯静态站点；
/// `fastcgi_params` 为 fastcgi_params 的 include 目标。
pub fn render(site: &Site, php_port: Option<u16>, fastcgi_params: &str) -> String {
    let index = if site.index_files.is_empty() {
        "index.html".to_string()
    } else {
        site.index_files.join(" ")
    };
    let access_log = if site.access_log.is_empty() {
        access_log_name(&site.domain)
    } else {
        site.access_log.clone()
    };
    let error_log = if site.error_log.is_empty() {
        error_log_name(&site.domain)
    } else {
        site.error_log.clone()
    };

    let mut text = String::new();
    text.push_str(GENERATED_MARKER);
    text.push_str("，请勿手工修改。\n");
    text.push_str(&format!("# 网站：{}（{}）\n", site.name, site.domain));
    text.push_str("server {\n");
    // 默认只绑定本机；勾选「允许局域网访问」时监听 0.0.0.0，由用户在防火墙中放行端口。
    let listen_addr = if site.lan_enabled {
        "0.0.0.0"
    } else {
        "127.0.0.1"
    };
    text.push_str(&format!("    listen {listen_addr}:{};\n", site.http_port));
    text.push_str(&format!("    server_name {};\n\n", site.domain));
    text.push_str(&format!("    root {};\n", to_nginx_path(&site.root)));
    text.push_str(&format!("    index {index};\n\n"));
    text.push_str(&format!("    access_log {access_log};\n"));
    text.push_str(&format!("    error_log {error_log};\n\n"));

    match php_port {
        Some(port) => {
            text.push_str("    location / {\n");
            text.push_str("        try_files $uri $uri/ /index.php?$query_string;\n");
            text.push_str("    }\n\n");
            text.push_str("    location ~ \\.php$ {\n");
            text.push_str(&format!("        include {fastcgi_params};\n\n"));
            text.push_str(
                "        fastcgi_param SCRIPT_FILENAME $document_root$fastcgi_script_name;\n",
            );
            text.push_str("        fastcgi_param DOCUMENT_ROOT $document_root;\n");
            text.push_str("        fastcgi_param HTTP_PROXY \"\";\n\n");
            text.push_str(&format!("        fastcgi_pass 127.0.0.1:{port};\n"));
            text.push_str("    }\n\n");
        }
        None => {
            text.push_str("    location / {\n");
            text.push_str("        try_files $uri $uri/ =404;\n");
            text.push_str("    }\n\n");
        }
    }

    text.push_str("    location ~ /\\. {\n");
    text.push_str("        deny all;\n");
    text.push_str("    }\n");
    text.push_str("}\n");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(php: Option<&str>) -> Site {
        Site {
            id: "site-a-test".to_string(),
            name: "网站 A".to_string(),
            domain: "site-a.test".to_string(),
            root: "D:\\RT\\www\\site a".to_string(),
            php_version_id: php.map(|id| id.to_string()),
            enabled: false,
            http_port: 8088,
            index_files: vec!["index.php".to_string(), "index.html".to_string()],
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
    fn default_main_config_mounts_vhosts_only() {
        let text = default_main_config();
        assert!(text.contains("include vhosts/*.conf;"));
        assert!(text.contains("worker_processes 4;"));
        assert!(text.contains("worker_connections 40960;"));
        assert!(text.contains("map $time_iso8601 $logdate"));
        assert!(text.contains("error_page 502 /error/502.html;"));
        assert!(!text.contains("rt/sites"));
        assert!(!text.contains("default_server"));
    }

    #[test]
    fn domain_becomes_safe_file_name() {
        assert_eq!(file_stem("site-a.test"), "site-a.test");
        assert_eq!(file_stem("my host:8080"), "my_host_8080");
        assert_eq!(file_stem("***"), "site");
        let root = Path::new("D:\\RT\\nginx");
        assert!(
            vhost_file(root, "a.test")
                .to_string_lossy()
                .ends_with("conf\\vhosts\\a.test.conf")
        );
        assert!(
            vhost_disabled_file(root, "a.test")
                .to_string_lossy()
                .ends_with("conf\\vhosts\\a.test.conf.bak")
        );
    }

    #[test]
    fn static_site_has_no_fastcgi() {
        let text = render(&site(None), None, "conf/fastcgi_params");
        assert!(!text.contains("fastcgi_pass"));
        assert!(text.contains("try_files $uri $uri/ =404;"));
        assert!(text.contains("listen 127.0.0.1:8088;"));
        assert!(text.contains("root \"D:/RT/www/site a\";"));
        assert!(text.contains("logs/rt-site-a.test-access.log"));
    }

    #[test]
    fn lan_site_listens_on_all_interfaces() {
        let mut site = site(Some("php-83"));
        site.lan_enabled = true;
        let text = render(&site, Some(9001), "conf/fastcgi_params");
        assert!(text.contains("listen 0.0.0.0:8088;"));
        assert!(!text.contains("listen 127.0.0.1:8088;"));
    }

    #[test]
    fn php_site_uses_bound_port() {
        let text = render(&site(Some("php-83")), Some(9001), "conf/fastcgi_params");
        assert!(text.contains("fastcgi_pass 127.0.0.1:9001;"));
        assert!(text.contains("include conf/fastcgi_params;"));
        assert!(text.contains("fastcgi_param SCRIPT_FILENAME $document_root$fastcgi_script_name;"));
        assert!(text.contains("try_files $uri $uri/ /index.php?$query_string;"));
        assert!(text.contains("index index.php index.html;"));
    }

    #[test]
    fn paths_and_logs_are_normalized() {
        assert_eq!(to_nginx_path("D:\\RT\\www"), "D:/RT/www");
        assert_eq!(to_nginx_path("D:/RT/www/"), "D:/RT/www");
        assert_eq!(access_log_name("site-a"), "logs/rt-site-a-access.log");
    }
}
