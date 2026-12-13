import { useEffect, useState } from "react";
import { api } from "../api/client";
import type { AppConfig, Rule } from "../api/types";
import { useDraft } from "../hooks/useDraft";
import { errorMessage } from "../format";
import { ConfirmDialog } from "./Modal";
import { Icon } from "./icons";
import {
  Banner,
  Button,
  Card,
  DirtyBadge,
  EmptyState,
  PageHeader,
  Toggle,
} from "./primitives";

function newRuleId() {
  return globalThis.crypto?.randomUUID?.() ?? `rule-${Date.now()}-${Math.random()}`;
}

export function RulesPage({
  config,
  onRefresh,
  onError,
  onNotice,
  onDirtyChange,
}: {
  config: AppConfig;
  onRefresh: () => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onDirtyChange: (dirty: boolean) => void;
}) {
  const serverRules = config.rules.rules;
  const draft = useDraft<Rule[]>(serverRules, JSON.stringify(serverRules));
  const [saving, setSaving] = useState(false);
  const [validation, setValidation] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<{ rule: Rule; index: number } | null>(
    null,
  );

  useEffect(() => {
    onDirtyChange(draft.dirty);
  }, [draft.dirty, onDirtyChange]);

  useEffect(
    () => () => {
      onDirtyChange(false);
    },
    [onDirtyChange],
  );

  function updateRule(id: string, patch: Partial<Rule>) {
    draft.update((current) =>
      current.map((rule) => (rule.id === id ? { ...rule, ...patch } : rule)),
    );
    setValidation(null);
  }

  function addRule() {
    draft.update((current) => [
      ...current,
      { enabled: true, id: newRuleId(), value: "MATCH,DIRECT" },
    ]);
    setValidation(null);
  }

  function moveRule(index: number, offset: number) {
    const target = index + offset;
    if (target < 0 || target >= draft.value.length) return;
    draft.update((current) => {
      const next = [...current];
      [next[index], next[target]] = [next[target], next[index]];
      return next;
    });
    setValidation(null);
  }

  function confirmRemove() {
    if (!deleteTarget) return;
    draft.update((current) => current.filter((rule) => rule.id !== deleteTarget.rule.id));
    setDeleteTarget(null);
    setValidation(null);
  }

  async function save() {
    if (draft.value.some((rule) => !rule.value.trim())) {
      setValidation("规则值不能为空");
      return;
    }
    setSaving(true);
    setValidation(null);
    try {
      await api.updateRules(draft.value);
      await onRefresh();
      draft.markSaved(draft.value);
      onNotice("规则已保存");
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setSaving(false);
    }
  }

  function reset() {
    draft.reset();
    setValidation(null);
  }

  return (
    <div className="page-stack">
      <PageHeader
        actions={
          <div className="button-row">
            <Button
              disabled={!draft.dirty || saving}
              onClick={reset}
              size="sm"
              variant="secondary"
            >
              重置
            </Button>
            <Button
              disabled={!draft.dirty}
              loading={saving}
              onClick={() => void save()}
              size="sm"
              variant="primary"
            >
              保存更改
            </Button>
          </div>
        }
        description="规则按顺序匹配；保存后写入 daemon 配置，并在 core running 时由重载流程应用。"
        eyebrow="RULES"
        meta={
          <>
            <span>mode: {config.rules.mode}</span>
            <span>{draft.value.length} 条</span>
            <DirtyBadge dirty={draft.dirty} />
          </>
        }
        title="规则编辑"
      />

      {validation && (
        <Banner onDismiss={() => setValidation(null)} title="无法保存" tone="danger">
          {validation}
        </Banner>
      )}

      <Card
        actions={
          <Button
            icon={<Icon name="plus" size={14} />}
            onClick={addRule}
            size="sm"
            variant="secondary"
          >
            添加规则
          </Button>
        }
        icon="rules"
        subtitle="至少保留一条 MATCH 兜底规则；停用的规则仍保留顺序。"
        title="规则列表"
      >
        {draft.value.length === 0 ? (
          <EmptyState
            action={
              <Button onClick={addRule} variant="primary">
                添加第一条规则
              </Button>
            }
            hint="建议以 MATCH,DIRECT 或 MATCH,PROXY 作为最后一条兜底规则。"
            icon="rules"
            title="没有规则"
          />
        ) : (
          <div className="rule-list">
            {draft.value.map((rule, index) => (
              <div className="rule-row" key={rule.id}>
                <span className="rule-index mono">
                  {String(index + 1).padStart(2, "0")}
                </span>
                <input
                  aria-label={`第 ${index + 1} 条规则`}
                  className="input mono rule-input"
                  onChange={(event) => updateRule(rule.id, { value: event.target.value })}
                  spellCheck={false}
                  value={rule.value}
                />
                <div className="rule-toggle">
                  <Toggle
                    checked={rule.enabled}
                    compact
                    label="启用"
                    onChange={(checked) => updateRule(rule.id, { enabled: checked })}
                  />
                </div>
                <div className="button-row">
                  <Button
                    disabled={index === 0}
                    onClick={() => moveRule(index, -1)}
                    size="sm"
                    variant="ghost"
                  >
                    上移
                  </Button>
                  <Button
                    disabled={index === draft.value.length - 1}
                    onClick={() => moveRule(index, 1)}
                    size="sm"
                    variant="ghost"
                  >
                    下移
                  </Button>
                </div>
                <Button
                  className="btn-quiet-danger rule-delete"
                  icon={<Icon name="trash" size={14} />}
                  onClick={() => setDeleteTarget({ index, rule })}
                  size="sm"
                  variant="ghost"
                >
                  删除
                </Button>
              </div>
            ))}
          </div>
        )}
      </Card>

      <ConfirmDialog
        confirmLabel="删除规则"
        description={
          deleteTarget
            ? `第 ${deleteTarget.index + 1} 条：${deleteTarget.rule.value || "（空规则）"}`
            : undefined
        }
        onCancel={() => setDeleteTarget(null)}
        onConfirm={confirmRemove}
        open={deleteTarget !== null}
        title="删除这条规则？"
      />
    </div>
  );
}
