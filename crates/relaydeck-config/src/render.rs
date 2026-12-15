use std::collections::{BTreeMap, HashSet};

use relaydeck_protocol::{AppConfig, DnsConfig, GeoConfig, Profile, Rule};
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
    let mut config = parse_mapping("profile", &inputs.base_yaml)?;

    apply_rules(&mut config, &inputs.app);
    apply_control_plane(&mut config, &inputs.app);
    apply_tun(&mut config, &inputs.app)?;
    apply_dns(&mut config, &inputs.app)?;
    apply_geo(&mut config, &inputs.app)?;

    if !inputs.merge_yaml.trim().is_empty() {
        let merge = parse_mapping("merge profile", &inputs.merge_yaml)?;
        config = merge_mapping(config, merge);
    }

    if !inputs.script.trim().is_empty() {
        config = run_script(config, &inputs.script, &inputs.profile.name, &mut warnings)?;
    }

    // CVR applies Merge/Script after TUN/DNS defaults and then re-enforces the
    // daemon-owned fields, so scripts can edit rules/proxies but never the
    // control plane.
    apply_control_plane(&mut config, &inputs.app);
    apply_tun(&mut config, &inputs.app)?;
    apply_dns(&mut config, &inputs.app)?;
    apply_geo(&mut config, &inputs.app)?;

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
    let override_rules = enabled_rule_values(&app.rules.rules);
    let prepend = enabled_rule_values(&app.rules.prepend);
    let append = enabled_rule_values(&app.rules.append);
    let delete = app
        .rules
        .delete
        .iter()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .collect::<HashSet<_>>();
    if override_rules.is_empty() && prepend.is_empty() && append.is_empty() && delete.is_empty() {
        return;
    }

    let mut rules = if !override_rules.is_empty() {
        override_rules
    } else {
        match config.remove(Value::String("rules".into())) {
            Some(Value::Sequence(items)) => items,
            _ => Vec::new(),
        }
    };
    if !delete.is_empty() {
        rules.retain(|item| match item {
            Value::String(rule) => !delete.contains(rule.as_str()),
            _ => true,
        });
    }
    let mut next = Vec::with_capacity(prepend.len() + rules.len() + append.len());
    next.extend(prepend);
    next.extend(rules);
    next.extend(append);
    config.insert(Value::String("rules".into()), Value::Sequence(next));
}

fn enabled_rule_values(rules: &[Rule]) -> Vec<Value> {
    rules
        .iter()
        .filter(|rule| rule.enabled && !rule.value.trim().is_empty())
        .map(|rule| Value::String(rule.value.clone()))
        .collect()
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
    let mtu = if source.mtu == 0 { 1500 } else { source.mtu };
    insert(&mut tun, "mtu", Value::from(mtu));
    config.insert(Value::String("tun".into()), Value::Mapping(tun));
    Ok(())
}

fn apply_dns(config: &mut Mapping, app: &AppConfig) -> Result<()> {
    let source = &app.dns;
    validate_dns(source)?;
    if !source.enabled {
        if app.tun.enabled {
            apply_tun_dns_fallback(config, app);
        }
        ensure_proxy_server_nameserver(config, app);
        return Ok(());
    }

    let mut dns = Mapping::new();
    insert(&mut dns, "enable", Value::Bool(true));
    insert(&mut dns, "listen", Value::String(source.listen.clone()));
    insert(&mut dns, "ipv6", Value::Bool(source.ipv6));
    insert(
        &mut dns,
        "enhanced-mode",
        Value::String(source.enhanced_mode.clone()),
    );
    insert(&mut dns, "prefer-h3", Value::Bool(source.prefer_h3));
    if source.enhanced_mode == "fake-ip" {
        insert(
            &mut dns,
            "fake-ip-range",
            Value::String(source.fake_ip_range.clone()),
        );
        if !source.fake_ip_range6.trim().is_empty() {
            insert(
                &mut dns,
                "fake-ip-range6",
                Value::String(source.fake_ip_range6.clone()),
            );
        }
        insert(
            &mut dns,
            "fake-ip-filter-mode",
            Value::String(source.fake_ip_filter_mode.clone()),
        );
        if !source.fake_ip_filter.is_empty() {
            insert(
                &mut dns,
                "fake-ip-filter",
                string_sequence(&source.fake_ip_filter),
            );
        }
    }
    insert(
        &mut dns,
        "default-nameserver",
        string_sequence(&source.default_nameserver),
    );
    insert(&mut dns, "nameserver", string_sequence(&source.nameserver));
    if !source.fallback.is_empty() {
        insert(&mut dns, "fallback", string_sequence(&source.fallback));
    }
    let mut fallback_filter = Mapping::new();
    insert(
        &mut fallback_filter,
        "geoip",
        Value::Bool(source.fallback_filter.geoip),
    );
    if source.fallback_filter.geoip && !source.fallback_filter.geoip_code.is_empty() {
        insert(
            &mut fallback_filter,
            "geoip-code",
            Value::String(source.fallback_filter.geoip_code.clone()),
        );
    }
    if !source.fallback_filter.ipcidr.is_empty() {
        insert(
            &mut fallback_filter,
            "ipcidr",
            string_sequence(&source.fallback_filter.ipcidr),
        );
    }
    if !source.fallback_filter.domain.is_empty() {
        insert(
            &mut fallback_filter,
            "domain",
            string_sequence(&source.fallback_filter.domain),
        );
    }
    insert(&mut dns, "fallback-filter", Value::Mapping(fallback_filter));
    if !source.nameserver_policy.is_empty() {
        let mut policy = Mapping::new();
        for (domain, servers) in &source.nameserver_policy {
            insert(&mut policy, domain, string_sequence(servers));
        }
        insert(&mut dns, "nameserver-policy", Value::Mapping(policy));
    }
    insert(&mut dns, "use-hosts", Value::Bool(source.use_hosts));
    insert(
        &mut dns,
        "use-system-hosts",
        Value::Bool(source.use_system_hosts),
    );
    insert(&mut dns, "respect-rules", Value::Bool(source.respect_rules));
    if !source.proxy_server_nameserver.is_empty() {
        insert(
            &mut dns,
            "proxy-server-nameserver",
            string_sequence(&source.proxy_server_nameserver),
        );
    }
    if !source.direct_nameserver.is_empty() {
        insert(
            &mut dns,
            "direct-nameserver",
            string_sequence(&source.direct_nameserver),
        );
    }
    insert(
        &mut dns,
        "direct-nameserver-follow-policy",
        Value::Bool(source.direct_nameserver_follow_policy),
    );
    config.insert(Value::String("dns".into()), Value::Mapping(dns));
    Ok(())
}

fn apply_tun_dns_fallback(config: &mut Mapping, app: &AppConfig) {
    let mut dns = match config.remove(Value::String("dns".into())) {
        Some(Value::Mapping(existing)) => existing,
        _ => Mapping::new(),
    };
    let current_mode = dns
        .get(Value::String("enhanced-mode".into()))
        .and_then(Value::as_str)
        .unwrap_or("fake-ip");
    if current_mode != "fake-ip" {
        config.insert(Value::String("dns".into()), Value::Mapping(dns));
        return;
    }

    insert(&mut dns, "enable", Value::Bool(true));
    insert(&mut dns, "ipv6", Value::Bool(app.network.ipv6));
    if !dns.contains_key(Value::String("enhanced-mode".into())) {
        insert(&mut dns, "enhanced-mode", Value::String("fake-ip".into()));
    }
    if !dns.contains_key(Value::String("fake-ip-range".into())) {
        insert(
            &mut dns,
            "fake-ip-range",
            Value::String("198.18.0.1/16".into()),
        );
    }
    ensure_fake_ip_range6(&mut dns, app.network.ipv6);
    config.insert(Value::String("dns".into()), Value::Mapping(dns));
}

fn ensure_proxy_server_nameserver(config: &mut Mapping, app: &AppConfig) {
    let Some(Value::Mapping(dns)) = config.get_mut(Value::String("dns".into())) else {
        return;
    };
    if !dns
        .get(Value::String("enable".into()))
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return;
    }
    let has_explicit_proxy_nameserver = dns
        .get(Value::String("proxy-server-nameserver".into()))
        .and_then(Value::as_sequence)
        .is_some_and(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .any(|value| !value.trim().is_empty())
        });
    if has_explicit_proxy_nameserver {
        return;
    }

    let ipv6 = dns
        .get(Value::String("ipv6".into()))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let explicit = normalized_nameservers(&app.dns.proxy_server_nameserver, false, false);
    let candidates = non_empty(explicit)
        .or_else(|| {
            let values = dns
                .get(Value::String("default-nameserver".into()))
                .and_then(Value::as_sequence)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            non_empty(normalized_nameservers(&values, true, !ipv6))
        })
        .or_else(|| {
            non_empty(normalized_nameservers(
                &app.dns.default_nameserver,
                true,
                !ipv6,
            ))
        });
    let Some(candidates) = candidates else {
        return;
    };
    insert(dns, "proxy-server-nameserver", string_sequence(&candidates));
}

fn normalized_nameservers(values: &[String], skip_system: bool, skip_ipv6: bool) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut servers = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty()
            || (skip_system && is_system_nameserver(value))
            || (skip_ipv6 && is_ipv6_nameserver(value))
        {
            continue;
        }
        if seen.insert(value.to_string()) {
            servers.push(value.to_string());
        }
    }
    servers
}

fn non_empty(servers: Vec<String>) -> Option<Vec<String>> {
    (!servers.is_empty()).then_some(servers)
}

fn is_system_nameserver(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "system" | "system://" | "dhcp://system"
    )
}

fn is_ipv6_nameserver(value: &str) -> bool {
    let host = value.split_once("://").map_or(value, |(_, rest)| rest);
    let host = host.split(['/', '?', '#']).next().unwrap_or(host);
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']').map(|(host, _)| host))
        .unwrap_or(host);
    host.parse::<std::net::Ipv6Addr>().is_ok()
}

fn ensure_fake_ip_range6(dns: &mut Mapping, ipv6: bool) {
    let is_fake_ip = dns
        .get(Value::String("enhanced-mode".into()))
        .and_then(Value::as_str)
        .is_none_or(|mode| mode == "fake-ip");
    let range6_missing = dns
        .get(Value::String("fake-ip-range6".into()))
        .and_then(Value::as_str)
        .is_none_or(|value| value.trim().is_empty());
    if ipv6 && is_fake_ip && range6_missing {
        insert(
            dns,
            "fake-ip-range6",
            Value::String("fdfe:dcba:9876::1/64".into()),
        );
    }
}

fn apply_geo(config: &mut Mapping, app: &AppConfig) -> Result<()> {
    validate_geo(&app.geo)?;
    if !app.geo.enabled {
        return Ok(());
    }
    insert(config, "geodata-mode", Value::Bool(true));
    insert(
        config,
        "geodata-loader",
        Value::String("standard".to_string()),
    );
    insert(config, "geo-auto-update", Value::Bool(false));
    Ok(())
}

pub fn validate_dns(source: &DnsConfig) -> Result<()> {
    if !source.enabled {
        return Ok(());
    }
    if !matches!(source.enhanced_mode.as_str(), "fake-ip" | "redir-host") {
        return Err(ConfigError::Invalid(format!(
            "dns.enhanced_mode must be fake-ip or redir-host: {}",
            source.enhanced_mode
        )));
    }
    validate_listen(&source.listen)?;
    validate_cidr(&source.fake_ip_range, "dns.fake_ip_range")?;
    if source.enhanced_mode == "fake-ip" {
        if !matches!(
            source.fake_ip_filter_mode.as_str(),
            "blacklist" | "whitelist"
        ) {
            return Err(ConfigError::Invalid(format!(
                "dns.fake_ip_filter_mode must be blacklist or whitelist: {}",
                source.fake_ip_filter_mode
            )));
        }
        if source.fake_ip_range6.trim().is_empty() {
            if source.ipv6 {
                return Err(ConfigError::Invalid(
                    "dns.fake_ip_range6 must not be empty when ipv6 is enabled".into(),
                ));
            }
        } else {
            validate_cidr(&source.fake_ip_range6, "dns.fake_ip_range6")?;
        }
    } else if !source.fake_ip_range6.trim().is_empty() {
        validate_cidr(&source.fake_ip_range6, "dns.fake_ip_range6")?;
    }
    if source.nameserver.is_empty() {
        return Err(ConfigError::Invalid(
            "dns.nameserver must contain at least one server".into(),
        ));
    }
    if source.default_nameserver.is_empty() {
        return Err(ConfigError::Invalid(
            "dns.default_nameserver must contain at least one server".into(),
        ));
    }
    for value in &source.fallback_filter.ipcidr {
        validate_cidr(value, "dns.fallback_filter.ipcidr")?;
    }
    for (domain, servers) in &source.nameserver_policy {
        if domain.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "dns.nameserver_policy contains an empty domain".into(),
            ));
        }
        if servers.is_empty() {
            return Err(ConfigError::Invalid(format!(
                "dns.nameserver_policy for {domain} has no servers"
            )));
        }
    }
    Ok(())
}

pub fn validate_geo(geo: &GeoConfig) -> Result<()> {
    if !geo.enabled {
        return Ok(());
    }
    for (label, url) in [
        ("geo.geoip_url", &geo.geoip_url),
        ("geo.geosite_url", &geo.geosite_url),
        ("geo.mmdb_url", &geo.mmdb_url),
        ("geo.asn_url", &geo.asn_url),
    ] {
        let url = url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) || url.len() <= 8 {
            return Err(ConfigError::Invalid(format!(
                "{label} must be an http(s) URL"
            )));
        }
    }
    Ok(())
}

fn validate_listen(value: &str) -> Result<()> {
    let (_host, port) = value
        .rsplit_once(':')
        .ok_or_else(|| ConfigError::Invalid(format!("dns.listen must be host:port: {value}")))?;
    port.parse::<u16>()
        .map_err(|_| ConfigError::Invalid(format!("dns.listen has an invalid port: {value}")))?;
    Ok(())
}

fn validate_cidr(value: &str, label: &str) -> Result<()> {
    use std::net::IpAddr;
    let value = value.trim();
    let (address, prefix) = value
        .split_once('/')
        .ok_or_else(|| ConfigError::Invalid(format!("{label} is not a CIDR: {value}")))?;
    let address: IpAddr = address
        .parse()
        .map_err(|_| ConfigError::Invalid(format!("{label} is not an IP address: {value}")))?;
    let prefix: u8 = prefix
        .parse()
        .map_err(|_| ConfigError::Invalid(format!("{label} has an invalid prefix: {value}")))?;
    let maximum = if address.is_ipv4() { 32 } else { 128 };
    if prefix > maximum {
        return Err(ConfigError::Invalid(format!(
            "{label} prefix exceeds /{maximum}: {value}"
        )));
    }
    Ok(())
}

fn string_sequence(values: &[String]) -> Value {
    Value::Sequence(
        values
            .iter()
            .map(|value| Value::String(value.clone()))
            .collect(),
    )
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
        assert_eq!(value["rules"][0], Value::String("NEW".into()));
    }

    #[test]
    fn default_app_keeps_profile_rules() {
        let app = AppConfig::default();
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\nrules:\n  - DOMAIN-SUFFIX,google.com,PROXY\n  - MATCH,DIRECT\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(
            value["rules"][0],
            Value::String("DOMAIN-SUFFIX,google.com,PROXY".into())
        );
        assert_eq!(value["rules"][1], Value::String("MATCH,DIRECT".into()));
    }

    #[test]
    fn rule_extensions_prepend_append_and_delete_before_merge() {
        let mut app = AppConfig::default();
        app.rules.prepend = vec![Rule::new("DOMAIN-SUFFIX,prepend.example,PROXY")];
        app.rules.append = vec![Rule::new("MATCH,PROXY")];
        app.rules.delete = vec!["DOMAIN-SUFFIX,old.example,DIRECT".into()];
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\nrules:\n  - DOMAIN-SUFFIX,old.example,DIRECT\n  - DOMAIN-SUFFIX,kept.example,PROXY\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        let rules = value["rules"].as_sequence().expect("rules sequence");
        assert_eq!(
            rules,
            &vec![
                Value::String("DOMAIN-SUFFIX,prepend.example,PROXY".into()),
                Value::String("DOMAIN-SUFFIX,kept.example,PROXY".into()),
                Value::String("MATCH,PROXY".into()),
            ]
        );
    }

    #[test]
    fn explicit_rules_replace_profile_rules_before_extensions() {
        let mut app = AppConfig::default();
        app.rules.rules = vec![Rule::new("DOMAIN-SUFFIX,override.example,PROXY")];
        app.rules.append = vec![Rule::new("MATCH,PROXY")];
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\nrules:\n  - MATCH,DIRECT\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(
            value["rules"],
            Value::Sequence(vec![
                Value::String("DOMAIN-SUFFIX,override.example,PROXY".into()),
                Value::String("MATCH,PROXY".into()),
            ])
        );
    }

    #[test]
    fn disabled_rule_extensions_leave_profile_rules_untouched() {
        let mut app = AppConfig::default();
        let mut disabled = Rule::new("DOMAIN-SUFFIX,disabled.example,PROXY");
        disabled.enabled = false;
        app.rules.prepend = vec![disabled];
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\nrules:\n  - MATCH,DIRECT\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(
            value["rules"],
            Value::Sequence(vec![Value::String("MATCH,DIRECT".into())])
        );
    }

    #[test]
    fn merge_can_replace_rules_after_rule_extensions() {
        let mut app = AppConfig::default();
        app.rules.prepend = vec![Rule::new("DOMAIN-SUFFIX,prepend.example,PROXY")];
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\nrules:\n  - MATCH,DIRECT\n",
            "rules:\n  - MATCH,PROXY\n",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["rules"][0], Value::String("MATCH,PROXY".into()));
        assert_eq!(value["rules"].as_sequence().expect("rules").len(), 1);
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
        assert_eq!(value["tun"]["mtu"], Value::Number(1500.into()));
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

    #[test]
    fn tun_enables_fake_ip_dns_when_dns_management_is_disabled() {
        let mut app = AppConfig::default();
        app.tun.enabled = true;
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enable: false\n  nameserver: [9.9.9.9]\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        let dns = &value["dns"];
        assert_eq!(dns["enable"], Value::Bool(true));
        assert_eq!(dns["ipv6"], Value::Bool(true));
        assert_eq!(dns["enhanced-mode"], Value::String("fake-ip".into()));
        assert_eq!(dns["fake-ip-range"], Value::String("198.18.0.1/16".into()));
        assert_eq!(
            dns["fake-ip-range6"],
            Value::String("fdfe:dcba:9876::1/64".into())
        );
        assert_eq!(dns["nameserver"][0], Value::String("9.9.9.9".into()));
        assert_eq!(
            dns["proxy-server-nameserver"],
            Value::Sequence(vec![
                Value::String("223.6.6.6".into()),
                Value::String("8.8.8.8".into()),
                Value::String("2001:4860:4860::8888".into()),
            ])
        );
    }

    #[test]
    fn tun_dns_fallback_respects_redir_host_and_ipv6_switch() {
        let mut app = AppConfig::default();
        app.tun.enabled = true;
        let redir_host = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enhanced-mode: redir-host\n  nameserver: [9.9.9.9]\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&redir_host.yaml).expect("valid yaml");
        assert_eq!(
            value["dns"]["enhanced-mode"],
            Value::String("redir-host".into())
        );
        assert!(
            !value["dns"]
                .as_mapping()
                .expect("dns mapping")
                .contains_key("fake-ip-range")
        );

        app.network.ipv6 = false;
        let ipv4_only =
            render_from_parts(&app, &profile(), "proxies: []\n", "", "").expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&ipv4_only.yaml).expect("valid yaml");
        assert_eq!(value["dns"]["ipv6"], Value::Bool(false));
        assert!(
            !value["dns"]
                .as_mapping()
                .expect("dns mapping")
                .contains_key("fake-ip-range6")
        );
        assert_eq!(
            value["dns"]["proxy-server-nameserver"],
            Value::Sequence(vec![
                Value::String("223.6.6.6".into()),
                Value::String("8.8.8.8".into()),
            ])
        );
    }

    #[test]
    fn disabled_dns_and_geo_leave_profile_values_untouched() {
        let app = AppConfig::default();
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enable: false\n  default-nameserver: [223.5.5.5]\n  nameserver: [9.9.9.9]\ngeodata-mode: false\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["dns"]["enable"], Value::Bool(false));
        assert_eq!(
            value["dns"]["nameserver"][0],
            Value::String("9.9.9.9".into())
        );
        assert!(
            !value["dns"]
                .as_mapping()
                .expect("dns mapping")
                .contains_key("proxy-server-nameserver")
        );
        assert_eq!(value["geodata-mode"], Value::Bool(false));
    }

    #[test]
    fn enabled_profile_dns_gets_proxy_server_nameserver_from_profile_defaults() {
        let mut app = AppConfig::default();
        app.tun.enabled = true;
        app.network.ipv6 = false;
        app.dns.default_nameserver = vec!["8.8.8.8".into()];
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enable: true\n  ipv6: false\n  default-nameserver: [223.5.5.5, 119.29.29.29]\n  enhanced-mode: fake-ip\n  nameserver: [https://doh.pub/dns-query]\n  fallback: [https://doh.dns.sb/dns-query]\n  fallback-filter:\n    geoip: true\n    geoip-code: CN\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        let dns = &value["dns"];
        assert_eq!(dns["enable"], Value::Bool(true));
        assert_eq!(
            dns["fallback"][0],
            Value::String("https://doh.dns.sb/dns-query".into())
        );
        assert_eq!(
            dns["proxy-server-nameserver"],
            Value::Sequence(vec![
                Value::String("223.5.5.5".into()),
                Value::String("119.29.29.29".into()),
            ])
        );
    }

    #[test]
    fn enabled_profile_dns_uses_app_defaults_without_tun() {
        let app = AppConfig::default();
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enable: true\n  ipv6: false\n  nameserver: [https://doh.pub/dns-query]\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(
            value["dns"]["proxy-server-nameserver"],
            Value::Sequence(vec![
                Value::String("223.6.6.6".into()),
                Value::String("8.8.8.8".into()),
            ])
        );
    }

    #[test]
    fn explicit_proxy_server_nameserver_is_preserved() {
        let mut app = AppConfig::default();
        app.dns.proxy_server_nameserver = vec!["9.9.9.9".into()];

        let profile_explicit = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enable: true\n  default-nameserver: [223.5.5.5]\n  proxy-server-nameserver: [1.1.1.1]\n  nameserver: [https://doh.pub/dns-query]\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&profile_explicit.yaml).expect("valid yaml");
        assert_eq!(
            value["dns"]["proxy-server-nameserver"],
            Value::Sequence(vec![Value::String("1.1.1.1".into())])
        );

        let app_explicit = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enable: true\n  default-nameserver: [223.5.5.5]\n  nameserver: [https://doh.pub/dns-query]\n",
            "",
            "",
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&app_explicit.yaml).expect("valid yaml");
        assert_eq!(
            value["dns"]["proxy-server-nameserver"],
            Value::Sequence(vec![Value::String("9.9.9.9".into())])
        );
    }

    #[test]
    fn enabled_dns_overrides_profile_after_merge_and_script() {
        let mut app = AppConfig::default();
        app.dns.enabled = true;
        app.dns.nameserver = vec!["https://dns.example/query".into()];
        app.dns.fallback = vec!["tls://1.1.1.1:853".into()];
        app.dns.nameserver_policy.insert(
            "+.example.com".into(),
            vec!["https://policy.example/query".into()],
        );
        let rendered = render_from_parts(
            &app,
            &profile(),
            "proxies: []\ndns:\n  enable: false\n  nameserver: [9.9.9.9]\n",
            "dns:\n  nameserver: [8.8.8.8]\n",
            r#"set_path(config, "dns.nameserver", ["https://script.example/query"]);"#,
        )
        .expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["dns"]["enable"], Value::Bool(true));
        assert_eq!(
            value["dns"]["nameserver"][0],
            Value::String("https://dns.example/query".into())
        );
        assert_eq!(
            value["dns"]["fallback"][0],
            Value::String("tls://1.1.1.1:853".into())
        );
        assert_eq!(
            value["dns"]["nameserver-policy"]["+.example.com"][0],
            Value::String("https://policy.example/query".into())
        );
    }

    #[test]
    fn enabled_dns_renders_cvr_defaults() {
        let mut app = AppConfig::default();
        app.dns.enabled = true;
        let rendered =
            render_from_parts(&app, &profile(), "proxies: []\n", "", "").expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        let dns = &value["dns"];
        assert_eq!(dns["listen"], Value::String(":53".into()));
        assert_eq!(dns["ipv6"], Value::Bool(true));
        assert_eq!(dns["enhanced-mode"], Value::String("fake-ip".into()));
        assert_eq!(dns["fake-ip-range"], Value::String("198.18.0.1/16".into()));
        assert_eq!(
            dns["fake-ip-range6"],
            Value::String("fdfe:dcba:9876::1/64".into())
        );
        assert_eq!(
            dns["fake-ip-filter-mode"],
            Value::String("blacklist".into())
        );
        assert_eq!(dns["prefer-h3"], Value::Bool(false));
        assert_eq!(dns["use-hosts"], Value::Bool(false));
        assert_eq!(dns["use-system-hosts"], Value::Bool(false));
        assert_eq!(dns["respect-rules"], Value::Bool(false));
        assert_eq!(dns["direct-nameserver-follow-policy"], Value::Bool(false));
        assert_eq!(dns["default-nameserver"][0], Value::String("system".into()));
        assert_eq!(dns["nameserver"][0], Value::String("8.8.8.8".into()));
        assert_eq!(dns["fake-ip-filter"][0], Value::String("*.lan".into()));
        assert_eq!(
            dns["fallback-filter"]["ipcidr"][0],
            Value::String("240.0.0.0/4".into())
        );
        assert_eq!(
            dns["fallback-filter"]["domain"][0],
            Value::String("+.google.com".into())
        );
    }

    #[test]
    fn invalid_dns_values_are_rejected() {
        let mut app = AppConfig::default();
        app.dns.enabled = true;
        app.dns.enhanced_mode = "turbo".into();
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_err());
        app.dns.enhanced_mode = "fake-ip".into();
        app.dns.fake_ip_range = "not-a-cidr".into();
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_err());
        app.dns.fake_ip_range = "198.18.0.1/16".into();
        app.dns.fake_ip_range6 = "not-an-ipv6-cidr".into();
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_err());
        app.dns.fake_ip_range6 = "fdfe:dcba:9876::1/64".into();
        app.dns.fake_ip_filter_mode = "turbo".into();
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_err());
        app.dns.fake_ip_filter_mode = "blacklist".into();
        app.dns.listen = "127.0.0.1".into();
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_err());
        app.dns.listen = ":53".into();
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_ok());
        app.dns.nameserver.clear();
        assert!(render_from_parts(&app, &profile(), "proxies: []\n", "", "").is_err());
    }

    #[test]
    fn enabled_geo_writes_managed_geodata_fields() {
        let mut app = AppConfig::default();
        app.geo.enabled = true;
        let rendered =
            render_from_parts(&app, &profile(), "proxies: []\n", "", "").expect("render succeeds");
        let value: Value = serde_yaml_ng::from_str(&rendered.yaml).expect("valid yaml");
        assert_eq!(value["geodata-mode"], Value::Bool(true));
        assert_eq!(value["geodata-loader"], Value::String("standard".into()));
        assert_eq!(value["geo-auto-update"], Value::Bool(false));
    }
}
