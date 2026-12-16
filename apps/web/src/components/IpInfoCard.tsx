import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/client";
import type { RuntimeIpInfo } from "../api/types";
import { errorMessage } from "../format";
import { useI18n } from "../i18n";
import { Icon } from "./icons";
import {
  Button,
  Card,
  IconButton,
  Spinner,
  Toggle,
} from "./primitives";

const AUTO_REFRESH_SECONDS = 300;

function maskIp(ip: string) {
  if (!ip) return "—";
  return ip.includes(":") ? "••••:••••:••••:••••" : "•••.•••.•••.•••";
}

function formatCountdown(seconds: number) {
  const safe = Math.max(0, Math.floor(seconds));
  const minutes = Math.floor(safe / 60);
  return `${minutes}:${String(safe % 60).padStart(2, "0")}`;
}

export function IpInfoCard({ runtimeReady }: { runtimeReady: boolean }) {
  const { t } = useI18n();
  const [info, setInfo] = useState<RuntimeIpInfo | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showIp, setShowIp] = useState(false);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [nextRefreshAt, setNextRefreshAt] = useState<number | null>(null);
  const [remainingSeconds, setRemainingSeconds] = useState(AUTO_REFRESH_SECONDS);
  const requestIdRef = useRef(0);

  const load = useCallback(async () => {
    if (!runtimeReady) return;
    const requestId = requestIdRef.current + 1;
    requestIdRef.current = requestId;
    setLoading(true);
    setError(null);
    setNextRefreshAt(Date.now() + AUTO_REFRESH_SECONDS * 1000);
    setRemainingSeconds(AUTO_REFRESH_SECONDS);
    try {
      const result = await api.runtimeIpInfo();
      if (requestIdRef.current !== requestId) return;
      setInfo(result);
    } catch (nextError) {
      if (requestIdRef.current !== requestId) return;
      setError(errorMessage(nextError));
    } finally {
      if (requestIdRef.current === requestId) setLoading(false);
    }
  }, [runtimeReady]);

  useEffect(() => {
    if (!runtimeReady) {
      requestIdRef.current += 1;
      setInfo(null);
      setLoading(false);
      setError(null);
      setNextRefreshAt(null);
      setRemainingSeconds(AUTO_REFRESH_SECONDS);
      return;
    }
    void load();
  }, [load, runtimeReady]);

  useEffect(() => {
    return () => {
      requestIdRef.current += 1;
    };
  }, []);

  useEffect(() => {
    if (!runtimeReady || !autoRefresh) return;
    const tick = () => {
      if (nextRefreshAt === null) return;
      const remaining = Math.max(
        0,
        Math.ceil((nextRefreshAt - Date.now()) / 1000),
      );
      setRemainingSeconds(remaining);
      if (
        remaining <= 0 &&
        !loading &&
        document.visibilityState === "visible"
      ) {
        void load();
      }
    };
    tick();
    const timer = window.setInterval(tick, 1000);
    return () => window.clearInterval(timer);
  }, [autoRefresh, load, loading, nextRefreshAt, runtimeReady]);

  function toggleAutoRefresh(checked: boolean) {
    setAutoRefresh(checked);
    if (checked) {
      setNextRefreshAt(Date.now() + AUTO_REFRESH_SECONDS * 1000);
      setRemainingSeconds(AUTO_REFRESH_SECONDS);
    }
  }

  const countryCode = info?.country_code || "??";
  const country = info?.country || t("Unknown", "未知");
  const region = info
    ? [info.region, info.city].filter(Boolean).join(", ")
    : "";
  const location = info
    ? [info.city, info.region, info.country].filter(Boolean).join(", ") || "—"
    : "—";
  const organization =
    info?.organization || info?.asn_organization || "N/A";
  const asnOrganization =
    info?.asn_organization && info.asn_organization !== info.organization
      ? info.asn_organization
      : "";
  const coordinates =
    info?.latitude != null && info.longitude != null
      ? `${info.latitude.toFixed(2)}, ${info.longitude.toFixed(2)}`
      : "";

  return (
    <Card
      actions={
        <IconButton
          className="ip-info-refresh"
          disabled={!runtimeReady || loading}
          label={t("Refresh IP information", "刷新 IP 信息")}
          onClick={() => void load()}
          size="sm"
          tooltip={t("Refresh IP information", "刷新 IP 信息")}
        >
          <Icon name="refresh" size={15} />
        </IconButton>
      }
      className="home-ip-card"
      icon="globe"
      subtitle={t(
        "Exit IP observed through the active proxy.",
        "通过当前代理出口观察到的 IP 信息。",
      )}
      title="IP Information"
    >
      {!runtimeReady ? (
        <div className="ip-info-state" data-state="offline">
          <Icon name="globe" size={18} />
          <strong>{t("Core is offline", "内核未运行")}</strong>
          <span>
            {t(
              "Start the core to load the exit IP.",
              "启动内核后获取出口 IP。",
            )}
          </span>
        </div>
      ) : loading && !info ? (
        <div aria-busy="true" className="ip-info-state" data-state="loading">
          <Spinner
            inline
            label={t("Loading IP information…", "正在加载 IP 信息…")}
          />
        </div>
      ) : error && !info ? (
        <div className="ip-info-state is-error" data-state="error" role="alert">
          <strong>{t("IP information unavailable", "IP 信息不可用")}</strong>
          <span>{error}</span>
          <Button
            onClick={() => void load()}
            size="sm"
            variant="secondary"
          >
            {t("Retry", "重试")}
          </Button>
        </div>
      ) : info ? (
        <>
          <div className="ip-info-hero">
            <span
              aria-hidden="true"
              className="ip-info-country-code"
              data-country-code={info.country_code}
            >
              {countryCode}
            </span>
            <div className="ip-info-hero-copy">
              <strong className="ip-info-country">{country}</strong>
              <span className="ip-info-region">
                {region || t("Location unavailable", "位置未知")}
              </span>
            </div>
          </div>
          <dl className="ip-info-list">
            <div className="ip-info-row is-wide">
              <dt>IP</dt>
              <dd>
                <span
                  className="mono ip-info-ip"
                  data-visible={showIp}
                  title={showIp ? info.ip : t("IP hidden", "IP 已隐藏")}
                >
                  {showIp ? info.ip : maskIp(info.ip)}
                </span>
                <IconButton
                  className="ip-info-toggle-ip"
                  label={showIp ? t("Hide IP", "隐藏 IP") : t("Show IP", "显示 IP")}
                  onClick={() => setShowIp((current) => !current)}
                  size="sm"
                  tooltip={showIp ? t("Hide IP", "隐藏 IP") : t("Show IP", "显示 IP")}
                >
                  <Icon name={showIp ? "eye-off" : "eye"} size={14} />
                </IconButton>
              </dd>
            </div>
            <div className="ip-info-row">
              <dt>ASN</dt>
              <dd className="mono ip-info-asn">{info.asn || "N/A"}</dd>
            </div>
            <div className="ip-info-row">
              <dt>{t("Timezone", "时区")}</dt>
              <dd className="ip-info-timezone">{info.timezone || "N/A"}</dd>
            </div>
            <div className="ip-info-row is-wide">
              <dt>{t("ISP / ORG", "ISP / 组织")}</dt>
              <dd className="ip-info-org">{organization}</dd>
            </div>
            {asnOrganization && (
              <div className="ip-info-row is-wide">
                <dt>ASN org</dt>
                <dd className="ip-info-asn-org">{asnOrganization}</dd>
              </div>
            )}
            <div className="ip-info-row is-wide">
              <dt>{t("Location", "位置")}</dt>
              <dd className="ip-info-location">{location}</dd>
            </div>
            {coordinates && (
              <div className="ip-info-row is-wide">
                <dt>{t("Coordinates", "坐标")}</dt>
                <dd className="mono">{coordinates}</dd>
              </div>
            )}
          </dl>
          <div className="ip-info-foot">
            <Toggle
              checked={autoRefresh}
              compact
              label={t("Auto refresh", "自动刷新")}
              onChange={toggleAutoRefresh}
            />
            <span
              className="ip-info-countdown"
              data-auto-refresh={autoRefresh ? "on" : "off"}
            >
              {autoRefresh
                ? t("Next refresh {time}", "下次刷新 {time}", {
                    time: formatCountdown(remainingSeconds),
                  })
                : t("Auto refresh off", "自动刷新已关闭")}
            </span>
          </div>
          {loading && (
            <span className="ip-info-status" role="status">
              {t("Refreshing…", "刷新中…")}
            </span>
          )}
          {error && (
            <p className="ip-info-inline-error" role="status">
              {t("Last refresh failed: {error}", "上次刷新失败：{error}", {
                error,
              })}
            </p>
          )}
        </>
      ) : null}
    </Card>
  );
}
