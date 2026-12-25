//! API configuration parsed from environment variables. See `docs/env.md`.

use std::path::PathBuf;

use milestones_core::{Environment, LogLevel};
use milestones_database::{DbConfig, Env, EnvError, EnvParser};
use milestones_middleware::{WebOrigin, origin};

use crate::config::ProviderSettings;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppConfig {
    pub environment: Environment,
    pub host: String,
    pub port: u16,
    pub log_level: LogLevel,
    pub cors_allowed_origins: Vec<String>,
    pub provider: Option<ProviderSettings>,
    pub audit_retention_days: u16,
    pub attachment_storage_root: Option<PathBuf>,
    pub attachment_max_bytes: u64,
    pub attachment_owner_max_bytes: Option<u64>,
    pub sealed_owner_max_bytes: u64,
    pub web_origin: Option<WebOrigin>,
    pub auto_migrate: bool,
    pub taskies_links_enabled: bool,
    pub taskies_reference_writes_enabled: bool,
    pub taskies_task_creates_enabled: bool,
    pub taskies_task_deletions_enabled: bool,
    pub db: DbConfig,
}

impl AppConfig {
    pub fn parse(env: &Env) -> Result<Self, EnvError> {
        let mut parser = EnvParser::new(env);
        let environment = parser.parse::<Environment>("ENVIRONMENT");
        let host = parser
            .optional("HOST")
            .unwrap_or_else(|| "127.0.0.1".to_owned());
        let port = parser.parse_or::<u16>("PORT", 3000);
        let auto_migrate = parser.parse_or("AUTO_MIGRATE", true);
        let taskies_links_enabled = parser.parse_or("TASKIES_LINKS_ENABLED", false);
        let taskies_reference_writes_enabled =
            parser.parse_or("TASKIES_REFERENCE_WRITES_ENABLED", false);
        let taskies_task_creates_enabled = parser.parse_or("TASKIES_TASK_CREATES_ENABLED", false);
        let taskies_task_deletions_enabled =
            parser.parse_or("TASKIES_TASK_DELETIONS_ENABLED", false);
        if !taskies_links_enabled && taskies_reference_writes_enabled {
            parser.reject("TASKIES_REFERENCE_WRITES_ENABLED");
        }
        if !taskies_links_enabled || !taskies_reference_writes_enabled {
            if taskies_task_creates_enabled {
                parser.reject("TASKIES_TASK_CREATES_ENABLED");
            }
            if taskies_task_deletions_enabled {
                parser.reject("TASKIES_TASK_DELETIONS_ENABLED");
            }
        }
        let log_level = parser.parse_or("LOG_LEVEL", LogLevel::Info);
        let cors_allowed_origins =
            parser
                .optional("CORS_ALLOWED_ORIGINS")
                .map_or_else(Vec::new, |value| {
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|entry| !entry.is_empty())
                        .map(origin)
                        .collect::<Option<_>>()
                        .unwrap_or_else(|| {
                            parser.reject("CORS_ALLOWED_ORIGINS");
                            Vec::new()
                        })
                });

        let provider = parser
            .optional("AI_PROVIDER_CONFIG_FILE")
            .and_then(|value| {
                ProviderSettings::load(std::path::Path::new(&value))
                    .map_err(|field| parser.reject(field))
                    .ok()
            });
        let audit_retention_days = parser.parse_or("AUDIT_RETENTION_DAYS", 90u16);
        if !(1..=3650).contains(&audit_retention_days) {
            parser.reject("AUDIT_RETENTION_DAYS");
        }
        let attachment_storage_root = parser
            .optional("ATTACHMENT_STORAGE_ROOT")
            .map(PathBuf::from);
        let attachment_max_bytes = parser.parse_or("ATTACHMENT_MAX_BYTES", 25 * 1024 * 1024u64);
        if attachment_storage_root
            .as_ref()
            .is_some_and(|root| !root.is_absolute())
        {
            parser.reject("ATTACHMENT_STORAGE_ROOT");
        }
        // byteSize is a JSON number shared with TypeScript.
        const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
        if !(1..=MAX_SAFE_INTEGER).contains(&attachment_max_bytes) {
            parser.reject("ATTACHMENT_MAX_BYTES");
        }
        let attachment_owner_max_bytes = parser.optional_parse::<u64>("ATTACHMENT_OWNER_MAX_BYTES");
        if attachment_owner_max_bytes.is_some_and(|limit| !(1..=MAX_SAFE_INTEGER).contains(&limit))
        {
            parser.reject("ATTACHMENT_OWNER_MAX_BYTES");
        }
        let sealed_owner_max_bytes =
            parser.parse_or("SEALED_OWNER_MAX_BYTES", 128 * 1024 * 1024u64);
        if !(1..=MAX_SAFE_INTEGER).contains(&sealed_owner_max_bytes) {
            parser.reject("SEALED_OWNER_MAX_BYTES");
        }
        let web_origin = parser.optional_parse("WEB_ORIGIN");
        if port == 0 {
            parser.reject("PORT");
        }
        parser.finish("api.config.env.invalid")?;

        Ok(Self {
            environment,
            host,
            port,
            log_level,
            cors_allowed_origins,
            provider,
            audit_retention_days,
            attachment_storage_root,
            attachment_max_bytes,
            attachment_owner_max_bytes,
            sealed_owner_max_bytes,
            web_origin,
            auto_migrate,
            taskies_links_enabled,
            taskies_reference_writes_enabled,
            taskies_task_creates_enabled,
            taskies_task_deletions_enabled,
            db: DbConfig::parse(env)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DB: [(&str, &str); 5] = [
        ("DB_HOST", "localhost"),
        ("DB_PORT", "5432"),
        ("DB_NAME", "milestones"),
        ("DB_USER", "postgres"),
        ("DB_PASSWORD", "postgres"),
    ];

    fn env(extra: &[(&str, &str)]) -> Env {
        DB.iter()
            .chain(extra)
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn applies_defaults() {
        let config = AppConfig::parse(&env(&[("ENVIRONMENT", "local")])).expect("valid");
        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 3000);
        assert!(config.auto_migrate);
        assert!(!config.taskies_links_enabled);
        assert!(!config.taskies_reference_writes_enabled);
        assert!(!config.taskies_task_creates_enabled);
        assert!(!config.taskies_task_deletions_enabled);
        assert_eq!(config.log_level, LogLevel::Info);
        assert!(config.cors_allowed_origins.is_empty());
        assert_eq!(config.audit_retention_days, 90);
        assert_eq!(config.attachment_storage_root, None);
        assert_eq!(config.attachment_max_bytes, 25 * 1024 * 1024);
        assert_eq!(config.attachment_owner_max_bytes, None);
        assert_eq!(config.sealed_owner_max_bytes, 128 * 1024 * 1024);
        assert_eq!(config.web_origin, None);
    }

    #[test]
    fn auto_migrate_requires_a_boolean() {
        let parse =
            |value| AppConfig::parse(&env(&[("ENVIRONMENT", "local"), ("AUTO_MIGRATE", value)]));
        assert!(!parse("false").expect("explicit opt-out").auto_migrate);
        assert!(parse("true").expect("explicit opt-in").auto_migrate);
        assert_eq!(
            parse("yes").expect_err("invalid setting").fields,
            ["AUTO_MIGRATE"]
        );
    }

    #[test]
    fn sealed_quota_requires_a_positive_safe_integer() {
        for value in ["0", "-1", "4.5", "9007199254740992"] {
            let error = AppConfig::parse(&env(&[
                ("ENVIRONMENT", "local"),
                ("SEALED_OWNER_MAX_BYTES", value),
            ]))
            .unwrap_err();
            assert_eq!(error.fields, ["SEALED_OWNER_MAX_BYTES"]);
        }
    }

    #[test]
    fn taskies_write_settings_require_links_and_reference_writes() {
        let settings = [
            ("ENVIRONMENT", "local"),
            ("TASKIES_LINKS_ENABLED", "true"),
            ("TASKIES_REFERENCE_WRITES_ENABLED", "true"),
            ("TASKIES_TASK_CREATES_ENABLED", "true"),
            ("TASKIES_TASK_DELETIONS_ENABLED", "true"),
        ];
        assert!(AppConfig::parse(&env(&settings)).is_ok());
        let mut invalid = settings;
        invalid[1].1 = "false";
        assert_eq!(
            AppConfig::parse(&env(&invalid)).unwrap_err().fields,
            settings[2..]
                .iter()
                .map(|(key, _)| *key)
                .collect::<Vec<_>>(),
        );
        invalid[1].1 = "true";
        invalid[2].1 = "false";
        assert_eq!(
            AppConfig::parse(&env(&invalid)).unwrap_err().fields,
            settings[3..]
                .iter()
                .map(|(key, _)| *key)
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn owner_quota_is_a_positive_safe_integer_when_configured() {
        let parse = |value: &str| {
            AppConfig::parse(&env(&[
                ("ENVIRONMENT", "local"),
                ("ATTACHMENT_OWNER_MAX_BYTES", value),
            ]))
        };
        for value in ["0", "-1", "4.5", "9007199254740992", "18446744073709551616"] {
            assert_eq!(
                parse(value).unwrap_err().fields,
                ["ATTACHMENT_OWNER_MAX_BYTES"]
            );
        }
        for value in ["1", "9007199254740991"] {
            assert_eq!(
                parse(value).unwrap().attachment_owner_max_bytes,
                Some(value.parse().unwrap())
            );
        }
    }

    #[test]
    fn requires_absolute_storage_and_a_positive_safe_file_limit() {
        let error = AppConfig::parse(&env(&[
            ("ENVIRONMENT", "local"),
            ("ATTACHMENT_STORAGE_ROOT", "./files"),
            ("ATTACHMENT_MAX_BYTES", "0"),
        ]))
        .expect_err("invalid upload settings");
        assert_eq!(
            error.fields,
            vec!["ATTACHMENT_STORAGE_ROOT", "ATTACHMENT_MAX_BYTES"]
        );
    }

    #[test]
    fn loads_only_valid_operator_provider_files() {
        let path =
            std::env::temp_dir().join(format!("milestones-ai-{}.json", uuid::Uuid::now_v7()));
        let read = || {
            AppConfig::parse(&env(&[
                ("ENVIRONMENT", "local"),
                ("AI_PROVIDER_CONFIG_FILE", path.to_str().unwrap()),
            ]))
        };
        assert!(
            AppConfig::parse(&env(&[("ENVIRONMENT", "local")]))
                .unwrap()
                .provider
                .is_none()
        );
        assert_eq!(
            read().unwrap_err().fields,
            ["AI_PROVIDER_CONFIG_FILE (readable JSON file up to 16 KiB)"]
        );

        std::fs::write(
            &path,
            r#"{"provider":"openai","model":"gpt-test","apiKey":"sample-test-credential"}"#,
        )
        .unwrap();
        let config = read().unwrap();
        assert_eq!(
            config.provider.as_ref().unwrap().destination,
            format!("{}/v1", crate::config::provider::OPENAI_ORIGIN)
        );
        assert!(!format!("{config:?}").contains("sample-test-credential"));

        std::fs::write(
            &path,
            r#"{"provider":"anthropic","model":"claude-sonnet-test","apiKey":"sample-test-credential"}"#,
        )
        .unwrap();
        let config = read().unwrap();
        assert!(!format!("{config:?}").contains("sample-test-credential"));
        let provider = config.provider.unwrap();
        assert_eq!(
            provider.destination,
            format!("{}/v1", crate::config::provider::ANTHROPIC_ORIGIN)
        );
        let key = provider.authorization.unwrap();
        assert!(key.is_sensitive());
        assert_eq!(key, "sample-test-credential");

        let private_ip = std::net::Ipv4Addr::new(10, 20, 30, 40);
        let private_base = format!("http://{private_ip}/v1");
        std::fs::write(
            &path,
            serde_json::json!({
                "provider":"openai-compatible","model":"local-model","endpoint":private_base
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(read().unwrap().provider.unwrap().destination, private_base);

        for (json, expected) in [
            (
                r#"{"provider":"anthropic","model":"claude-sonnet-test","apiKey":"sample-test-credential","endpoint":"https://example.com/v1"}"#,
                "AI_PROVIDER_CONFIG_FILE (omit endpoint for openai or anthropic)",
            ),
            (
                r#"{"provider":"anthropic","model":"claude-sonnet-test"}"#,
                "AI_PROVIDER_CONFIG_FILE (apiKey)",
            ),
            (
                r#"{"provider":"openai","model":"gpt-test"}"#,
                "AI_PROVIDER_CONFIG_FILE (apiKey)",
            ),
            (
                r#"{"provider":"openai-compatible","model":"gpt-test","endpoint":"http://127.0.0.1/v1","apiKey":"sample-test-credential"}"#,
                "AI_PROVIDER_CONFIG_FILE (use HTTPS with credentials or keyless HTTP on a literal private or loopback address)",
            ),
            (
                r#"{"provider":"openai-compatible","model":"local-model","endpoint":"http://inference.example.com/v1"}"#,
                "AI_PROVIDER_CONFIG_FILE (use HTTPS with credentials or keyless HTTP on a literal private or loopback address)",
            ),
            (
                r#"{"provider":"openai","model":"gpt-test","apiKey":100,"sample-test-credential":true}"#,
                "AI_PROVIDER_CONFIG_FILE (JSON fields: provider, model, endpoint, apiKey)",
            ),
        ] {
            std::fs::write(&path, json).unwrap();
            let error = read().unwrap_err();
            assert_eq!(error.fields, [expected]);
            assert!(!format!("{error}").contains("sample-test-credential"));
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn validates_audit_retention() {
        let parse = |value| {
            AppConfig::parse(&env(&[
                ("ENVIRONMENT", "local"),
                ("AUDIT_RETENTION_DAYS", value),
            ]))
        };
        for bad in ["0", "3651", "daily"] {
            assert_eq!(
                parse(bad).expect_err("invalid").fields,
                ["AUDIT_RETENTION_DAYS"]
            );
        }
        assert_eq!(parse("14").expect("two weeks").audit_retention_days, 14);
    }

    #[test]
    fn requires_exact_https_origin() {
        let parse =
            |value| AppConfig::parse(&env(&[("ENVIRONMENT", "local"), ("WEB_ORIGIN", value)]));
        assert!(
            parse("https://app.example.com:8443")
                .expect("valid")
                .web_origin
                .is_some()
        );
        for origin in [
            "null",
            "http://app.example.com",
            "https://*.example.com",
            "https://name.example.com@app.example.com",
            "https://app.example.com/path",
            "https://app.example.com?query",
            "https://app.example.com#hash",
            "https://app.example.com:65536",
            "https://app.example.com,https://other.example.com",
        ] {
            assert_eq!(parse(origin).expect_err("invalid").fields, ["WEB_ORIGIN"]);
        }
    }

    #[test]
    fn reports_invalid_values() {
        let error = AppConfig::parse(&env(&[
            ("ENVIRONMENT", "qa"),
            ("PORT", "http"),
            ("LOG_LEVEL", "loud"),
        ]))
        .expect_err("invalid");
        assert_eq!(error.fields, vec!["ENVIRONMENT", "PORT", "LOG_LEVEL"]);
    }

    #[test]
    fn parses_cors_origins_and_rejects_invalid_entries() {
        let config = AppConfig::parse(&env(&[
            ("ENVIRONMENT", "local"),
            (
                "CORS_ALLOWED_ORIGINS",
                "https://app.example.com, tauri://localhost, https://app.example.com:8443,",
            ),
        ]))
        .expect("valid");
        assert_eq!(
            config.cors_allowed_origins,
            [
                "https://app.example.com",
                "tauri://localhost",
                "https://app.example.com:8443"
            ]
            .map(str::to_owned)
        );
        let error = AppConfig::parse(&env(&[
            ("ENVIRONMENT", "local"),
            (
                "CORS_ALLOWED_ORIGINS",
                "app.example.com,https://app.example.com/path",
            ),
        ]))
        .expect_err("invalid CORS rule");
        assert_eq!(error.fields, ["CORS_ALLOWED_ORIGINS"]);
    }
}
