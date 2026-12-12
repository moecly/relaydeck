use std::collections::BTreeMap;

use relaydeck_protocol::{AppConfig, Profile};
use rhai::{Dynamic, Engine, Map, Scope};
use serde_yaml_ng::{Mapping, Value};

use crate::{ConfigError, Result};

/// Inputs for one deterministic configuration render.
#[derive(Debug, Clone)]
pub struct RenderInputs {
    pub app: AppConfig,
    pub profile: Profile,
    pub base_yaml: String,
    pub merge_yaml: String,
    pub script: String,
}

#[derive(Debug, Clone)]
pub struct RenderedConfig {
    pub yaml: String,
    pub warnings: Vec<String>,
}

pub fn render_mihomo_config(inputs: &RenderInputs) -> Result<RenderedConfig> {
    let mut warnings = Vec::new();
    let base = parse_mapping("profile", &inputs.base_yaml)?;
    let mut config = base;

    if !inputs.merge_yaml.trim().is_empty() {
        let merge = parse_mapping("merge profile", &inputs.merge_yaml)?;
        config = merge_mapping(config, merge);
    }

    if !inputs.script.trim().is_empty() {
        config = run_script(config, &inputs.script, &inputs.profile.name, &mut warnings)?;
    }

    apply_rules(&mut config, &inputs.app);
    apply_control_plane(&mut config, &inputs.app);
    apply_tun(&mut config, &inputs.app)?;

    if config.get("proxies").is_none() {
        warnings.push("profile has no proxies; the generated config will not route traffic".into());
    }

    let yaml = serde_yaml_ng::to_string(&Value::Mapping(config))?;
    Ok(RenderedConfig { yaml, warnings })
}

fn parse_mapping(label: &str, content: &str) -> Result<Mapping> {
    let value: Value = serde_yaml_ng::from_str(content)
        .map_err(|error| ConfigError::Invalid(format!("{label}: {error}")))?;
    match value {
        Value::Mapping(mapping) => Ok(mapping),
        Value::Null => Ok(Mapping::new()),
        _ => Err(ConfigError::Invalid(format!(
            "{label} must contain a YAML mapping at the top level"
        ))),
    }
}

fn merge_mapping(mut base: Mapping, overlay: Mapping) -> Mapping {
    for (key, overlay_value) in overlay {
        let next = match (base.remove(&key), overlay_value) {
            (Some(Value::Mapping(base_map)), Value::Mapping(overlay_map)) => {
                Value::Mapping(merge_mapping(base_map, overlay_map))
            }
            (_, value) => value,
        };
        base.insert(key, next);
    }
    base
}

fn run_script(
    config: Mapping,
    script: &str,
    profile_name: &str,
    warnings: &mut Vec<String>,
) -> Result<Mapping> {
    let mut engine = Engine::new();
    engine.set_max_operations(100_000);
    engine.set_max_expr_depths(64, 32);
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let messages_for_print = messages.clone();
    engine.on_print(move |message| {
        if let Ok(mut messages) = messages_for_print.lock() {
            messages.push(message.to_string());
        }
    });
    engine.register_fn("log", |message: &str| {
        // Rhai's print callback is the supported output channel. This function
        // exists for scripts that prefer an explicit name.
        println!("[relaydeck-script] {message}");
    });
    engine.register_fn(
        "set_path",
        |config: &mut Map, path: &str, value: Dynamic| {
            set_path(config, path, yaml_from_dynamic(value));
        },
    );
    engine.register_fn("remove_path", |config: &mut Map, path: &str| {
        remove_path(config, path);
    });
    engine.register_fn("merge_value", |config: &mut Map, value: Map| {
        let base = rhai_map_to_yaml(config);
        let overlay = rhai_map_to_yaml(&value);
        *config = yaml_map_to_rhai(merge_mapping(base, overlay));
    });

    let mut scope = Scope::new();
    scope.push("config", dynamic_from_yaml(&Value::Mapping(config)));
    scope.push_constant("profile_name", profile_name.to_string());
    let _ = engine
        .eval_with_scope::<Dynamic>(&mut scope, script)
        .map_err(|error| ConfigError::Script(format!("script execution failed: {error}")))?;
    let updated = scope
        .get_value::<Dynamic>("config")
        .ok_or_else(|| ConfigError::Script("script removed the config variable".into()))?;
    for message in messages.lock().map(|m| m.clone()).unwrap_or_default() {
        warnings.push(format!("script: {message}"));
    }
    match yaml_from_dynamic(updated) {
        Value::Mapping(mapping) => Ok(mapping),
        _ => Err(ConfigError::Script(
            "script must leave config as a mapping".into(),
        )),
    }
}

fn apply_rules(config: &mut Mapping, app: &AppConfig) {
    let rules: Vec<Value> = app
        .rules
        .rules
        .iter()
        .filter(|rule| rule.enabled && !rule.value.trim().is_empty())
        .map(|rule| Value::String(rule.value.clone()))
        .collect();
    if !rules.is_empty() {
        config.insert(Value::String("rules".into()), Value::Sequence(rules));
    }
}

fn apply_control_plane(config: &mut Mapping, app: &AppConfig) {
    let network = &app.network;
    insert(config, "mixed-port", Value::from(network.mixed_port));
    insert(config, "socks-port", Value::from(network.socks_port));
    insert(config, "port", Value::from(network.http_port));
    insert(config, "allow-lan", Value::Bool(network.allow_lan));
    insert(config, "mode", Value::String(network.mode.clone()));
    insert(
        config,
        "log-level",
        Value::String(network.log_level.clone()),
    );
    insert(config, "ipv6", Value::Bool(network.ipv6));
    insert(config, "unified-delay", Value::Bool(network.unified_delay));
    if network.external_controller {
        insert(
            config,
            "external-controller",
            Value::String(format!("{}:{}", app.core.api_host, app.core.api_port)),
        );
        if !app.core.api_secret.is_empty() {
            insert(config, "secret", Value::String(app.core.api_secret.clone()));
        } else {
            config.remove(Value::String("secret".into()));
        }
        if let Some(socket) = &app.core.unix_socket {
            insert(
                config,
                "external-controller-unix",
                Value::String(socket.clone()),
            );
        }
    }
}

fn apply_tun(config: &mut Mapping, app: &AppConfig) -> Result<()> {
    let mut tun = Mapping::new();
    let source = &app.tun;
    validate_route_exclude_address(&source.route_exclude_address)?;
    insert(&mut tun, "enable", Value::Bool(source.enabled));
    insert(&mut tun, "stack", Value::String(source.stack.clone()));
    insert(&mut tun, "device", Value::String(source.device.clone()));
    insert(&mut tun, "auto-route", Value::Bool(source.auto_route));
    insert(&mut tun, "strict-route", Value::Bool(source.strict_route));
    insert(&mut tun, "auto-redirect", Value::Bool(source.auto_redirect));
    insert(
        &mut tun,
        "auto-detect-interface",
        Value::Bool(source.auto_detect_interface),
    );
    if !source.route_exclude_address.is_empty() {
        insert(
            &mut tun,
            "route-exclude-address",
            Value::Sequence(
                source
                    .route_exclude_address
                    .iter()
                    .map(|value| Value::String(value.clone()))
                    .collect(),
            ),
        );
    }
    if source.dns_hijack {
        insert(
            &mut tun,
            "dns-hijack",
            Value::Sequence(vec![Value::String("any:53".to_string())]),
        );
    }
    if source.mtu > 0 {
        insert(&mut tun, "mtu", Value::from(source.mtu));
    }
    config.insert(Value::String("tun".into()), Value::Mapping(tun));
    Ok(())
}

fn validate_route_exclude_address(values: &[String]) -> Result<()> {
    use std::net::IpAddr;
    for value in values {
        let value = value.trim();
        let (address, prefix) = match value.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (value, None),
        };
        let address: IpAddr = address.parse().map_err(|_| {
            ConfigError::Invalid(format!(
                "route-exclude-address is not an IP address: {value}"
            ))
        })?;
        if let Some(prefix) = prefix {
            let prefix: u8 = prefix.parse().map_err(|_| {
                ConfigError::Invalid(format!(
                    "route-exclude-address has an invalid prefix: {value}"
                ))
            })?;
            let maximum = if address.is_ipv4() { 32 } else { 128 };
            if prefix > maximum {
                return Err(ConfigError::Invalid(format!(
                    "route-exclude-address prefix exceeds /{maximum}: {value}"
                )));
            }
        }
    }
    Ok(())
}

fn insert(mapping: &mut Mapping, key: &str, value: Value) {
    mapping.insert(Value::String(key.to_string()), value);
}

fn dynamic_from_yaml(value: &Value) -> Dynamic {
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(value) => Dynamic::from_bool(*value),
        Value::Number(value) => {
            if let Some(value) = value.as_i64() {
                Dynamic::from_int(value)
            } else if let Some(value) = value.as_u64() {
                Dynamic::from_int(value as i64)
            } else if let Some(value) = value.as_f64() {
                Dynamic::from_float(value)
            } else {
                Dynamic::UNIT
            }
        }
        Value::String(value) => Dynamic::from(value.clone()),
        Value::Sequence(values) => {
            let mut array = rhai::Array::new();
            for value in values {
                array.push(dynamic_from_yaml(value));
            }
            Dynamic::from_array(array)
        }
        Value::Mapping(mapping) => {
            let mut map = Map::new();
            for (key, value) in mapping {
                let key = match key {
                    Value::String(key) => key.clone(),
                    _ => format!("{key:?}"),
                };
                map.insert(key.into(), dynamic_from_yaml(value));
            }
            Dynamic::from_map(map)
        }
        Value::Tagged(tagged) => dynamic_from_yaml(&tagged.value),
    }
}

fn yaml_from_dynamic(value: Dynamic) -> Value {
    if value.is_unit() {
        return Value::Null;
    }
    if let Some(value) = value.clone().try_cast::<bool>() {
        return Value::Bool(value);
    }
    if let Some(value) = value.clone().try_cast::<i64>() {
        return Value::Number(value.into());
    }
    if let Some(value) = value.clone().try_cast::<f64>() {
        return Value::Number(value.into());
    }
    if let Some(value) = value.clone().try_cast::<String>() {
        return Value::String(value);
    }
    if let Some(array) = value.clone().try_cast::<rhai::Array>() {
        return Value::Sequence(array.into_iter().map(yaml_from_dynamic).collect());
    }
    if let Some(map) = value.try_cast::<Map>() {
        let mut mapping = Mapping::new();
        for (key, value) in map {
            mapping.insert(Value::String(key.to_string()), yaml_from_dynamic(value));
        }
        return Value::Mapping(mapping);
    }
    Value::Null
}

fn set_path(config: &mut Map, path: &str, value: Value) {
    let parts: Vec<&str> = path.split('.').filter(|part| !part.is_empty()).collect();
    set_path_parts(config, &parts, dynamic_from_yaml(&value));
}

fn remove_path(config: &mut Map, path: &str) {
    let parts: Vec<&str> = path.split('.').filter(|part| !part.is_empty()).collect();
    remove_path_parts(config, &parts);
}

fn set_path_parts(config: &mut Map, parts: &[&str], value: Dynamic) {
    let Some((first, rest)) = parts.split_first() else {
        return;
    };
    if rest.is_empty() {
        config.insert((*first).into(), value);
        return;
    }
    let entry = config
        .entry((*first).into())
        .or_insert_with(|| Dynamic::from_map(Map::new()));
    if !entry.is_map() {
        *entry = Dynamic::from_map(Map::new());
    }
    if let Ok(mut next) = entry.as_map_mut() {
        set_path_parts(&mut next, rest, value);
    }
}

fn remove_path_parts(config: &mut Map, parts: &[&str]) {
    let Some((first, rest)) = parts.split_first() else {
        return;
    };
    if rest.is_empty() {
        config.remove(*first);
        return;
    }
    if let Some(entry) = config.get_mut(*first)
        && let Ok(mut next) = entry.as_map_mut()
    {
        remove_path_parts(&mut next, rest);
    }
}

fn rhai_map_to_yaml(map: &Map) -> Mapping {
    let mut mapping = Mapping::new();
    for (key, value) in map {
        mapping.insert(
            Value::String(key.to_string()),
            yaml_from_dynamic(value.clone()),
        );
    }
    mapping
}

fn yaml_map_to_rhai(mapping: Mapping) -> Map {
    let mut map = Map::new();
    for (key, value) in mapping {
        let key = match key {
            Value::String(key) => key,
            _ => format!("{key:?}"),
        };
        map.insert(key.into(), dynamic_from_yaml(&value));
    }
    map
}

/// A small helper used by tests and diagnostics to make render inputs from
/// profile content without exposing the private conversion functions.
pub fn render_from_parts(
    app: &AppConfig,
    profile: &Profile,
    base_yaml: &str,
    merge_yaml: &str,
    script: &str,
) -> Result<RenderedConfig> {
    render_mihomo_config(&RenderInputs {
        app: app.clone(),
        profile: profile.clone(),
        base_yaml: base_yaml.to_string(),
        merge_yaml: merge_yaml.to_string(),
        script: script.to_string(),
    })
}

pub fn parse_rule_values(yaml: &str) -> Result<Vec<String>> {
    let value: Value = serde_yaml_ng::from_str(yaml)?;
    let Some(Value::Sequence(rules)) = value.get("rules") else {
        return Ok(Vec::new());
    };
    Ok(rules
        .iter()
        .filter_map(|rule| rule.as_str().map(ToString::to_string))
        .collect())
}

pub fn merge_yaml_values(base: &str, overlay: &str) -> Result<String> {
    let base = parse_mapping("base", base)?;
    let overlay = parse_mapping("overlay", overlay)?;
    Ok(serde_yaml_ng::to_string(&Value::Mapping(merge_mapping(
        base, overlay,
    )))?)
}

/// Keep the public type useful to callers that want to inspect a mapping
/// without depending on serde_yaml directly.
pub fn yaml_to_json(value: &Value) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(value)?)
}

pub fn json_to_yaml(value: &serde_json::Value) -> Result<Value> {
    Ok(serde_yaml_ng::to_value(value)?)
}

pub type YamlMap = BTreeMap<String, Value>;

#[cfg(test)]
mod tests {
    use super::*;
    use relaydeck_protocol::{AppConfig, Profile, Rule};

    fn profile() -> Profile {
        Profile::local("test", "test.yaml")
    }

    #[test]
    fn merge_is_recursive_and_sequences_replace() {
        let app = AppConfig::default();
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enable: false\n  nameserver: [1.1.1.1]\nrules:\n  - OLD\n",
            "dns:\n  enable: true\nrules:\n  - NEW\n",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["dns"]["enable"], Value::Bool(true));
        assert_eq!(value["rules"][0], Value::String("MATCH,DIRECT".into()));
    }

    #[test]
    fn script_can_set_nested_path() {
        let app = AppConfig::default();
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\n",
            "",
            r#"set_path(config, "dns.enable", true);"#,
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["dns"]["enable"], Value::Bool(true));
    }

    #[test]
    fn control_plane_fields_win_over_merge_and_script() {
        let mut app = AppConfig::default();
        app.network.mixed_port = 7899;
        app.rules.rules = vec![Rule::new("MATCH,PROXY")];
        let rendered = render_from_parts(
            &app,
            &profile(),
            "mixed-port: 1111\nmode: direct\n",
            "mixed-port: 2222\n",
            r#"set_path(config, "mixed-port", 3333);"#,
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["mixed-port"], Value::Number(7899.into()));
        assert_eq!(value["mode"], Value::String("rule".into()));
        assert_eq!(value["rules"][0], Value::String("MATCH,PROXY".into()));
    }

    #[test]
    fn malformed_profile_is_rejected() {
        let app = AppConfig::default();
        let error = render_from_parts(&app, &profile(), "not: [valid", "", "")
            .expect_err("malformed profile should fail");
        assert!(matches!(error, ConfigError::Invalid(_)));
    }

    #[test]
    fn tun_render_uses_mihomo_dns_hijack_sequence() {
        let mut app = AppConfig::default();
        app.tun.enabled = true;
        app.tun.device = "relaydeck0".to_string();
        app.tun.dns_hijack = true;
        let rendered =
            render_from_parts(&app, &profile(), "proxies: []\n", "", "").expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["tun"]["enable"], Value::Bool(true));
        assert_eq!(
            value["tun"]["dns-hijack"][0],
            Value::String("any:53".into())
        );
    }

    #[test]
    fn tun_render_includes_linux_daily_fields() {
        let mut app = AppConfig::default();
        app.tun.enabled = true;
        app.tun.auto_redirect = true;
        app.tun.auto_detect_interface = false;
        app.tun.route_exclude_address = vec!["192.168.0.0/16".into(), "2001:db8::/32".into()];
        let rendered =
            render_from_parts(&app, &profile(), "proxies: []\n", "", "").expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["tun"]["auto-redirect"], Value::Bool(true));
        assert_eq!(value["tun"]["auto-detect-interface"], Value::Bool(false));
        assert_eq!(
            value["tun"]["route-exclude-address"][0],
            Value::String("192.168.0.0/16".into())
        );
        assert_eq!(
            value["tun"]["route-exclude-address"][1],
            Value::String("2001:db8::/32".into())
        );
    }

    #[test]
    fn tun_render_rejects_invalid_route_exclude_address() {
        let mut app = AppConfig::default();
        app.tun.route_exclude_address = vec!["not-a-cidr".into()];
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_err());
        app.tun.route_exclude_address = vec!["10.0.0.0/33".into()];
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_err());
        app.tun.route_exclude_address = vec!["10.0.0.1".into()];
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_ok());
    }
}
