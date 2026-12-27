//! php.ini 常用配置的读取与写回：只替换目标键所在行，保留其余内容与注释。

use std::path::Path;

use crate::core::backup;
use crate::core::config as core_config;
use crate::core::error::{AppError, AppResult};

pub const BACKUP_TAG: &str = "php_ini";

/// 第一版支持的图形化配置项（键名, 界面说明）。
pub const EDITABLE_SETTINGS: [(&str, &str); 10] = [
    ("memory_limit", "内存限制"),
    ("upload_max_filesize", "上传文件大小"),
    ("post_max_size", "POST 数据大小"),
    ("max_execution_time", "最大执行时间（秒）"),
    ("max_input_time", "最大输入时间（秒）"),
    ("date.timezone", "时区"),
    ("display_errors", "是否显示错误"),
    ("log_errors", "是否记录错误"),
    ("error_log", "错误日志位置"),
    ("extension_dir", "扩展目录"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IniDocument {
    lines: Vec<String>,
}

struct ParsedLine {
    key: String,
    value: String,
    comment: String,
}

impl IniDocument {
    pub fn parse(text: &str) -> Self {
        let text = text.trim_start_matches('\u{feff}');
        Self {
            lines: text.lines().map(|line| line.to_string()).collect(),
        }
    }

    pub fn value(&self, key: &str) -> Option<String> {
        self.lines.iter().find_map(|line| {
            parse_line(line)
                .filter(|parsed| parsed.key.eq_ignore_ascii_case(key))
                .map(|parsed| parsed.value)
        })
    }

    /// 修改配置值。已有行只替换值并保留缩进与行内注释；不存在时追加到文件末尾。
    pub fn set_value(&mut self, key: &str, value: &str) {
        let trimmed = value.trim();
        for line in self.lines.iter_mut() {
            let Some(parsed) = parse_line(line) else {
                continue;
            };
            if !parsed.key.eq_ignore_ascii_case(key) {
                continue;
            }
            let indent: String = line.chars().take_while(|ch| ch.is_whitespace()).collect();
            let rebuilt = if parsed.comment.is_empty() {
                format!("{indent}{} = {trimmed}", parsed.key)
            } else {
                format!("{indent}{} = {trimmed} {}", parsed.key, parsed.comment)
            };
            *line = rebuilt;
            return;
        }
        self.lines.push(format!("{key} = {trimmed}"));
    }

    /// 启用扩展：已启用时返回 false；仅有注释行时取消注释；都没有时追加一行。
    pub fn enable_extension(&mut self, name: &str) -> bool {
        let wanted = name.to_ascii_lowercase();
        if self.lines.iter().any(|line| {
            parse_line(line)
                .filter(|parsed| parsed.key.eq_ignore_ascii_case("extension"))
                .map(|parsed| extension_name(&parsed.value) == wanted)
                .unwrap_or(false)
        }) {
            return false;
        }
        for line in self.lines.iter_mut() {
            let trimmed = line.trim_start();
            if !trimmed.starts_with(';') {
                continue;
            }
            let body = trimmed.trim_start_matches(';').trim_start();
            let Some(parsed) = parse_line(body) else {
                continue;
            };
            if parsed.key.eq_ignore_ascii_case("extension")
                && extension_name(&parsed.value) == wanted
            {
                let indent: String = line.chars().take_while(|ch| ch.is_whitespace()).collect();
                *line = format!("{indent}extension={name}");
                return true;
            }
        }
        self.lines.push(format!("extension={name}"));
        true
    }

    pub fn render(&self) -> String {
        if self.lines.is_empty() {
            return String::new();
        }
        let mut text = self.lines.join("\r\n");
        text.push_str("\r\n");
        text
    }

    /// 返回图形化界面需要的 (键名, 说明, 当前值) 列表，缺失值显示为空。
    pub fn editable_values(&self) -> Vec<(&'static str, &'static str, String)> {
        EDITABLE_SETTINGS
            .iter()
            .map(|(key, label)| (*key, *label, self.value(key).unwrap_or_default()))
            .collect()
    }
}

pub fn load(path: &Path) -> AppResult<IniDocument> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| AppError::io(format!("无法读取 php.ini {}", path.display()), error))?;
    Ok(IniDocument::parse(&text))
}

/// 内容未变化时不写盘、不备份；变化时先备份原 php.ini，再原子替换。
pub fn save(path: &Path, backup_dir: &Path, document: &IniDocument) -> AppResult<()> {
    let text = document.render();
    if !core_config::text_changed(path, &text) {
        return Ok(());
    }
    backup::backup_file(path, backup_dir, BACKUP_TAG)?;
    core_config::write_text_atomic(path, &text)
}

/// 扩展名归一化：去掉引号、目录前缀与 `.dll` 后缀，便于与清单比较。
fn extension_name(value: &str) -> String {
    let value = value.trim().trim_matches('"').trim_matches('\'');
    let name = value.rsplit(['\\', '/']).next().unwrap_or(value);
    let lower = name.to_ascii_lowercase();
    lower
        .strip_suffix(".dll")
        .unwrap_or(lower.as_str())
        .to_string()
}

fn parse_line(line: &str) -> Option<ParsedLine> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('[') {
        return None;
    }
    let equals = line.find('=')?;
    let key = line[..equals].trim();
    if key.is_empty() {
        return None;
    }
    let (value, comment) = split_inline_comment(&line[equals + 1..]);
    Some(ParsedLine {
        key: key.to_string(),
        value: value.trim().to_string(),
        comment,
    })
}

/// 分号在引号内不视为注释，例如 error_log = "C:/logs/a;b.log"。
fn split_inline_comment(text: &str) -> (String, String) {
    let mut quote: Option<char> = None;
    for (index, ch) in text.char_indices() {
        match ch {
            '"' | '\'' => match quote {
                Some(current) if current == ch => quote = None,
                Some(_) => {}
                None => quote = Some(ch),
            },
            ';' if quote.is_none() => {
                return (text[..index].to_string(), text[index..].to_string());
            }
            _ => {}
        }
    }
    (text.to_string(), String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SAMPLE: &str = "; 注释行应保留\nmemory_limit = 128M ; 原注释\n;display_errors = On\ndisplay_errors = Off\n";

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let mut dir = std::env::temp_dir();
        dir.push(format!("rt-sm-ini-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建测试临时目录失败");
        dir
    }

    #[test]
    fn value_lookup_ignores_comments() {
        let document = IniDocument::parse(SAMPLE);
        assert_eq!(document.value("memory_limit"), Some("128M".to_string()));
        assert_eq!(document.value("display_errors"), Some("Off".to_string()));
        assert_eq!(document.value("max_execution_time"), None);
    }

    #[test]
    fn set_value_keeps_inline_comment_and_indent() {
        let mut document = IniDocument::parse("  memory_limit = 128M ; 保持注释\n");
        document.set_value("memory_limit", "256M");
        assert_eq!(document.render(), "  memory_limit = 256M ; 保持注释\r\n");
    }

    #[test]
    fn set_value_appends_missing_key() {
        let mut document = IniDocument::parse("display_errors = On\n");
        document.set_value("date.timezone", "Asia/Shanghai");
        let rendered = document.render();
        assert!(rendered.contains("display_errors = On"));
        assert!(rendered.ends_with("date.timezone = Asia/Shanghai\r\n"));
    }

    #[test]
    fn quoted_value_keeps_semicolon() {
        let mut document = IniDocument::parse("error_log = \"C:/logs/a;b.log\"\n");
        assert_eq!(
            document.value("error_log"),
            Some("\"C:/logs/a;b.log\"".to_string())
        );
        document.set_value("error_log", "\"D:/logs/php.log\"");
        assert_eq!(document.render(), "error_log = \"D:/logs/php.log\"\r\n");
    }

    #[test]
    fn editable_values_cover_all_keys() {
        let document = IniDocument::parse(SAMPLE);
        let values = document.editable_values();
        assert_eq!(values.len(), EDITABLE_SETTINGS.len());
        assert!(
            values
                .iter()
                .any(|(key, _, value)| *key == "memory_limit" && value == "128M")
        );
    }

    #[test]
    fn save_creates_backup_of_original() {
        let dir = temp_test_dir("save");
        let path = dir.join("php.ini");
        std::fs::write(&path, "memory_limit = 128M\n").expect("写入失败");
        let backup_dir = dir.join("backup");

        let mut document = load(&path).expect("读取失败");
        document.set_value("memory_limit", "512M");
        save(&path, &backup_dir, &document).expect("保存失败");

        assert!(std::fs::read_to_string(&path).unwrap().contains("512M"));
        let backup = std::fs::read_dir(&backup_dir)
            .expect("读取备份目录失败")
            .filter_map(|entry| entry.ok())
            .next()
            .expect("应存在备份");
        let backup_text = std::fs::read_to_string(backup.path()).expect("读取备份失败");
        assert!(backup_text.contains("128M"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
