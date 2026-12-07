use anyhow::{Context, Result};
use serde_json::{json, Value};
pub fn schema(component: &str) -> Value {
    serde_json::from_str::<Value>(include_str!("settings-fields.json")).unwrap()[component].clone()
}
pub fn validate(field: &Value, value: &Value) -> Result<String> {
    let key = field["key"].as_str().context("字段不存在")?;
    let text = if field["type"] == "boolean" {
        if value.as_bool().context("开关值格式错误")? {
            "1".into()
        } else {
            "0".into()
        }
    } else {
        value
            .as_str()
            .map(str::to_string)
            .or_else(|| value.as_i64().map(|v| v.to_string()))
            .context("字段值格式错误")?
    };
    anyhow::ensure!(
        text.len() < 4096 && !text.contains(['\n', '\r', '\0', ';', '{', '}', '"', '\\']),
        "{} 包含无效字符",
        field["label"]
    );
    if field["type"] == "number" {
        let n = text.parse::<i64>().context("请输入非负整数")?;
        anyhow::ensure!(n >= 0 && n <= 2147483647, "数字超出范围");
    }
    if field["type"] == "size" {
        let n = text.trim_end_matches(['k', 'K', 'm', 'M', 'g', 'G']);
        anyhow::ensure!(
            n.parse::<u64>().is_ok() && text.len() - n.len() <= 1,
            "容量格式错误"
        );
    }
    if field["type"] == "select" {
        anyhow::ensure!(
            field["options"]
                .as_array()
                .is_some_and(|opts| opts.iter().any(|o| o["value"] == text)),
            "{} 选项无效",
            field["label"]
        );
    }
    let choices: Option<&[&str]> = match key {
        "pm" => Some(&["static", "dynamic", "ondemand"]),
        "appendonly"
        | "stop-writes-on-bgsave-error"
        | "rdbcompression"
        | "rdbchecksum"
        | "no-appendfsync-on-rewrite"
        | "aof-load-truncated"
        | "catch_workers_output" => Some(&["yes", "no"]),
        "appendfsync" => Some(&["always", "everysec", "no"]),
        "loglevel" => Some(&["debug", "verbose", "notice", "warning"]),
        "maxmemory-policy" => Some(&[
            "noeviction",
            "allkeys-lru",
            "allkeys-lfu",
            "volatile-lru",
            "volatile-lfu",
            "allkeys-random",
            "volatile-random",
            "volatile-ttl",
        ]),
        _ => None,
    };
    if let Some(c) = choices {
        anyhow::ensure!(c.contains(&text.as_str()), "{} 选项无效", field["label"]);
    }
    if [
        "gzip",
        "gzip_vary",
        "sendfile",
        "tcp_nopush",
        "tcp_nodelay",
        "proxy_buffering",
        "server_tokens",
    ]
    .contains(&key)
    {
        anyhow::ensure!(["on", "off"].contains(&text.as_str()), "请输入 on 或 off");
    }
    if key == "innodb_flush_log_at_trx_commit" {
        anyhow::ensure!(
            ["0", "1", "2"].contains(&text.as_str()),
            "刷盘策略只支持 0、1、2"
        );
    }
    Ok(text)
}
pub fn public_schema(component: &str) -> Value {
    let mut s = schema(component);
    if s.is_null() {
        s = json!([]);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_values_and_chinese_catalog() {
        for component in ["php", "php-fpm", "nginx", "mysql", "redis"] {
            let fields = schema(component);
            assert!(fields.as_array().unwrap().len() > 5);
            for f in fields.as_array().unwrap() {
                assert!(f["label"].as_str().unwrap().chars().any(|c| !c.is_ascii()));
            }
        }
        let fields = schema("redis");
        let f = fields
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "appendfsync")
            .unwrap();
        assert!(validate(f, &json!("invalid")).is_err());
        assert_eq!(validate(f, &json!("everysec")).unwrap(), "everysec");
    }
}
