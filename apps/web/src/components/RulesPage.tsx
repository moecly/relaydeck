import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "../api/client";
import type { AppConfig, Rule } from "../api/types";
import { Card, EmptyState } from "./ui";

function newRuleId() {
  return globalThis.crypto?.randomUUID?.() ?? `rule-${Date.now()}-${Math.random()}`;
}

function errorMessage(error: unknown) {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`;
  return error instanceof Error ? error.message : "操作失败";
}

export function RulesPage({
  config,
  onRefresh,
  onError,
  onNotice,
}: {
  config: AppConfig | null;
  onRefresh: () => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
}) {
  const [rules, setRules] = useState<Rule[]>([]);
  const [mode, setMode] = useState("rule");
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  const configKey = config ? JSON.stringify(config.rules) : "";
  const lastConfigKey = useRef("");

  useEffect(() => {
    if (!config) return;
    if (lastConfigKey.current === configKey) return;
    lastConfigKey.current = configKey;
    setRules(config.rules.rules);
    setMode(config.rules.mode);
    setDirty(false);
  }, [config, configKey]);

  function updateRule(id: string, patch: Partial<Rule>) {
    setRules((current) =>
      current.map((rule) => (rule.id === id ? { ...rule, ...patch } : rule)),
    );
    setDirty(true);
  }

  function addRule() {
    setRules((current) => [...current, { id: newRuleId(), value: "MATCH,DIRECT", enabled: true }]);
    setDirty(true);
  }

  function removeRule(id: string) {
    setRules((current) => current.filter((rule) => rule.id !== id));
    setDirty(true);
  }

  async function save() {
    if (rules.some((rule) => !rule.value.trim())) {
      onError("规则值不能为空");
      return;
    }
    setSaving(true);
    try {
      await api.updateRules(rules);
      await onRefresh();
      setDirty(false);
      onNotice("规则已保存");
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="page-stack">
      <div className="hero">
        <div>
          <span className="eyebrow">RULES</span>
          <h1>规则编辑</h1>
          <p className="muted">
            规则按顺序匹配；保存后写入 daemon 配置，并在 core running 时由重载流程应用。
          </p>
        </div>
        <div className="button-row">
          <button className="btn" onClick={addRule}>
            添加规则
          </button>
          <button className="btn btn-primary" disabled={!dirty || saving} onClick={() => void save()}>
            {saving ? "保存中…" : "保存"}
          </button>
        </div>
      </div>

      <Card
        title="规则列表"
        subtitle={`mode: ${mode} · ${rules.length} rules`}
        actions={dirty ? <span className="badge badge-yellow">未保存</span> : undefined}
      >
        {rules.length === 0 ? (
          <EmptyState title="没有规则" hint="至少保留一条 MATCH 兜底规则。" />
        ) : (
          <div className="rule-list">
            {rules.map((rule, index) => (
              <div className="rule-row" key={rule.id}>
                <span className="rule-index mono">{String(index + 1).padStart(2, "0")}</span>
                <input
                  className="input mono"
                  value={rule.value}
                  onChange={(event) => updateRule(rule.id, { value: event.target.value })}
                  spellCheck={false}
                />
                <label className="check">
                  <input
                    type="checkbox"
                    checked={rule.enabled}
                    onChange={(event) => updateRule(rule.id, { enabled: event.target.checked })}
                  />
                  启用
                </label>
                <button className="btn btn-small btn-danger" onClick={() => removeRule(rule.id)}>
                  删除
                </button>
              </div>
            ))}
          </div>
        )}
      </Card>
    </div>
  );
}
