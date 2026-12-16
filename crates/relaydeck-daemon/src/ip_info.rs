use std::time::Duration;

use relaydeck_protocol::{ApiError, ApiResult, AppConfig, RuntimeIpInfo};
use serde_json::Value;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const DEFAULT_URLS: &[&str] = &[
    "https://ipwho.is/",
    "https://ipapi.co/json/",
    "https://ipinfo.io/json",
];

pub(crate) fn direct_enabled() -> bool {
    std::env::var("RELAYDECK_IP_INFO_DIRECT")
        .ok()
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        })
}

fn configured_urls() -> Vec<String> {
    let urls = std::env::var("RELAYDECK_IP_INFO_URLS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    if urls.is_empty() {
        DEFAULT_URLS.iter().map(|url| (*url).to_string()).collect()
    } else {
        urls
    }
}

fn build_client(config: &AppConfig, direct: bool) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(REQUEST_TIMEOUT);
    let builder = if direct {
        builder
    } else {
        let proxy_url = format!("http://127.0.0.1:{}", config.network.mixed_port);
        let proxy = reqwest::Proxy::all(&proxy_url)
            .map_err(|error| format!("invalid IP info proxy {proxy_url}: {error}"))?;
        builder.proxy(proxy)
    };
    builder
        .build()
        .map_err(|error| format!("cannot create IP info client: {error}"))
}

pub(crate) async fn lookup(config: &AppConfig, direct: bool) -> ApiResult<RuntimeIpInfo> {
    let client = build_client(config, direct).map_err(ApiError::unavailable)?;
    fetch_ip_info(&client, &configured_urls())
        .await
        .map_err(ApiError::unavailable)
}

async fn fetch_ip_info(client: &reqwest::Client, urls: &[String]) -> Result<RuntimeIpInfo, String> {
    let mut errors = Vec::new();
    for url in urls {
        let response = match client.get(url).send().await {
            Ok(response) => response,
            Err(error) => {
                errors.push(format!("{url}: {error}"));
                continue;
            }
        };
        let status = response.status();
        if !status.is_success() {
            errors.push(format!("{url}: HTTP {status}"));
            continue;
        }
        let body = match response.text().await {
            Ok(body) => body,
            Err(error) => {
                errors.push(format!("{url}: {error}"));
                continue;
            }
        };
        match parse_ip_info(&body) {
            Some(info) => return Ok(info),
            None => errors.push(format!("{url}: invalid IP info response")),
        }
    }
    Err(format!(
        "all IP info services failed: {}",
        errors.join("; ")
    ))
}

fn parse_ip_info(body: &str) -> Option<RuntimeIpInfo> {
    let value: Value = serde_json::from_str(body).ok()?;
    if value.get("success").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let ip = text(&value, "ip")
        .or_else(|| text(&value, "query"))
        .filter(|value| !value.is_empty())?;
    let connection = value.get("connection");
    let asn_value = value.get("asn");
    let raw_country = text(&value, "country");
    let mut country_code = text(&value, "country_code")
        .or_else(|| text(&value, "countryCode"))
        .unwrap_or_default()
        .to_ascii_uppercase();
    if country_code.is_empty() && raw_country.as_deref().is_some_and(is_country_code) {
        country_code = raw_country.clone().unwrap_or_default().to_ascii_uppercase();
    }
    let country = text(&value, "country_name")
        .or_else(|| {
            raw_country
                .clone()
                .filter(|candidate| !is_country_code(candidate))
        })
        .unwrap_or_else(|| country_code.clone());
    let region = text(&value, "region")
        .or_else(|| text(&value, "region_name"))
        .unwrap_or_default();
    let city = text(&value, "city").unwrap_or_default();
    let timezone = value
        .get("timezone")
        .and_then(|timezone| {
            timezone.as_str().map(str::to_string).or_else(|| {
                timezone
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        })
        .unwrap_or_default();
    let (latitude, longitude) = parse_coordinates(&value);
    let raw_org = text(&value, "org")
        .or_else(|| text(&value, "organization"))
        .or_else(|| text(&value, "isp"))
        .or_else(|| connection.and_then(|item| text(item, "org")))
        .or_else(|| connection.and_then(|item| text(item, "isp")))
        .or_else(|| value.get("company").and_then(|item| text(item, "name")))
        .unwrap_or_default();
    let asn = parse_asn(&value, &raw_org).unwrap_or_default();
    let asn_organization = asn_value
        .and_then(|item| text(item, "org").or_else(|| text(item, "name")))
        .or_else(|| connection.and_then(|item| text(item, "org")))
        .or_else(|| value.get("company").and_then(|item| text(item, "name")))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| strip_asn_prefix(&raw_org));
    let organization = strip_asn_prefix(&raw_org);
    let organization = if organization.is_empty() {
        asn_organization.clone()
    } else {
        organization
    };

    Some(RuntimeIpInfo {
        ip,
        country_code,
        country,
        region,
        city,
        asn,
        organization,
        asn_organization,
        longitude,
        latitude,
        timezone,
    })
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|item| match item {
            Value::String(text) => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn is_country_code(value: &str) -> bool {
    value.len() == 2
        && value
            .chars()
            .all(|character| character.is_ascii_alphabetic())
}

fn parse_asn(value: &Value, organization: &str) -> Option<String> {
    if let Some(asn) = value.get("asn")
        && let Some(candidate) = text(asn, "asn")
            .or_else(|| text(asn, "number"))
            .or_else(|| asn.as_str().map(str::to_string))
            .or_else(|| asn.as_u64().map(|number| number.to_string()))
    {
        return normalize_asn(&candidate);
    }
    if let Some(candidate) = value
        .get("connection")
        .and_then(|connection| text(connection, "asn"))
    {
        return normalize_asn(&candidate);
    }
    normalize_asn(organization.split_whitespace().next()?)
}

fn normalize_asn(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let upper = raw.to_ascii_uppercase();
    if let Some(number) = upper.strip_prefix("AS") {
        return number
            .chars()
            .all(|character| character.is_ascii_digit())
            .then(|| format!("AS{number}"));
    }
    if raw.chars().all(|character| character.is_ascii_digit()) {
        return Some(format!("AS{raw}"));
    }
    None
}

fn strip_asn_prefix(organization: &str) -> String {
    let mut parts = organization.trim().splitn(2, char::is_whitespace);
    let first = parts.next().unwrap_or_default();
    let rest = parts.next().unwrap_or_default().trim();
    let is_asn = first
        .to_ascii_uppercase()
        .strip_prefix("AS")
        .is_some_and(|number| {
            !number.is_empty() && number.chars().all(|character| character.is_ascii_digit())
        });
    if is_asn && !rest.is_empty() {
        rest.to_string()
    } else {
        organization.trim().to_string()
    }
}

fn parse_coordinates(value: &Value) -> (Option<f64>, Option<f64>) {
    let latitude = value
        .get("latitude")
        .or_else(|| value.get("lat"))
        .and_then(Value::as_f64);
    let longitude = value
        .get("longitude")
        .or_else(|| value.get("lon"))
        .or_else(|| value.get("lng"))
        .and_then(Value::as_f64);
    if latitude.is_some() || longitude.is_some() {
        return (latitude, longitude);
    }
    let Some(location) = value.get("loc").and_then(Value::as_str) else {
        return (None, None);
    };
    let mut parts = location.split(',');
    let latitude = parts.next().and_then(|part| part.trim().parse().ok());
    let longitude = parts.next().and_then(|part| part.trim().parse().ok());
    (latitude, longitude)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipwho_payload() {
        let info = parse_ip_info(
            r#"{
              "ip": "203.0.113.5",
              "success": true,
              "country": "Japan",
              "country_code": "JP",
              "region": "Tokyo",
              "city": "Tokyo",
              "latitude": 35.68,
              "longitude": 139.69,
              "connection": {"asn": 2516, "org": "KDDI Corporation"},
              "timezone": {"id": "Asia/Tokyo"}
            }"#,
        )
        .expect("parse ipwho");
        assert_eq!(info.ip, "203.0.113.5");
        assert_eq!(info.country_code, "JP");
        assert_eq!(info.country, "Japan");
        assert_eq!(info.region, "Tokyo");
        assert_eq!(info.city, "Tokyo");
        assert_eq!(info.asn, "AS2516");
        assert_eq!(info.organization, "KDDI Corporation");
        assert_eq!(info.asn_organization, "KDDI Corporation");
        assert_eq!(info.timezone, "Asia/Tokyo");
        assert_eq!(info.latitude, Some(35.68));
        assert_eq!(info.longitude, Some(139.69));
    }

    #[test]
    fn parses_ipapi_payload() {
        let info = parse_ip_info(
            r#"{
              "ip": "198.51.100.7",
              "city": "Frankfurt",
              "region": "Hesse",
              "country_name": "Germany",
              "country_code": "DE",
              "latitude": 50.1,
              "longitude": 8.68,
              "timezone": "Europe/Berlin",
              "org": "AS3320 Deutsche Telekom AG",
              "asn": "AS3320"
            }"#,
        )
        .expect("parse ipapi");
        assert_eq!(info.ip, "198.51.100.7");
        assert_eq!(info.country_code, "DE");
        assert_eq!(info.country, "Germany");
        assert_eq!(info.asn, "AS3320");
        assert_eq!(info.organization, "Deutsche Telekom AG");
        assert_eq!(info.timezone, "Europe/Berlin");
    }

    #[test]
    fn parses_ipinfo_payload() {
        let info = parse_ip_info(
            r#"{
              "ip": "192.0.2.9",
              "city": "Singapore",
              "region": "Singapore",
              "country": "SG",
              "loc": "1.29,103.85",
              "org": "AS13335 Cloudflare, Inc.",
              "timezone": "Asia/Singapore"
            }"#,
        )
        .expect("parse ipinfo");
        assert_eq!(info.ip, "192.0.2.9");
        assert_eq!(info.country_code, "SG");
        assert_eq!(info.country, "SG");
        assert_eq!(info.asn, "AS13335");
        assert_eq!(info.organization, "Cloudflare, Inc.");
        assert_eq!(info.latitude, Some(1.29));
        assert_eq!(info.longitude, Some(103.85));
    }

    #[test]
    fn rejects_failed_payload() {
        assert!(parse_ip_info(r#"{"success": false, "message": "reserved range"}"#).is_none());
    }

    #[tokio::test]
    async fn fetch_ip_info_falls_back_to_next_service() {
        use axum::routing::get;
        use axum::{Json, Router};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fixture");
        let address = listener.local_addr().expect("fixture address");
        let app = Router::new()
            .route(
                "/bad",
                get(|| async { (axum::http::StatusCode::BAD_GATEWAY, "bad gateway") }),
            )
            .route(
                "/good",
                get(|| async {
                    Json(serde_json::json!({
                        "ip": "203.0.113.5",
                        "success": true,
                        "country": "Japan",
                        "country_code": "JP",
                        "connection": {"asn": 2516, "org": "KDDI Corporation"},
                        "timezone": {"id": "Asia/Tokyo"}
                    }))
                }),
            );
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve fixture");
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        let urls = vec![
            format!("http://{address}/bad"),
            format!("http://{address}/good"),
        ];
        let info = fetch_ip_info(&client, &urls).await.expect("fallback");
        assert_eq!(info.ip, "203.0.113.5");
        assert_eq!(info.asn, "AS2516");
    }
}
