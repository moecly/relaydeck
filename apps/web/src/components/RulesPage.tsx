import { useCallback, useEffect, useMemo, useState } from "react";
import { api } from "../api/client";
import type {
  AppConfig,
  CoreState,
  Rule,
  RulesUpdateRequest,
  RuntimeRule,
} from "../api/types";
import { useDraft } from "../hooks/useDraft";
import { errorMessage } from "../format";
import { useI18n } from "../i18n";
import { ConfirmDialog } from "./Modal";
import { Icon } from "./icons";
import {
  Badge,
  Banner,
  Button,
  Card,
  DirtyBadge,
  EmptyState,
  PageHeader,
  Spinner,
  Toggle,
} from "./primitives";

type RuleBucket = "rules" | "prepend" | "append";
type EditableRules = Pick<RulesUpdateRequest, "rules" | "prepend" | "append" | "delete">;

function newRuleId() {
  return globalThis.crypto?.randomUUID?.() ?? `rule-${Date.now()}-${Math.random()}`;
}

function editableRules(config: AppConfig): EditableRules {
  return {
    rules: config.rules.rules ?? [],
    prepend: config.rules.prepend ?? [],
    append: config.rules.append ?? [],
    delete: config.rules.delete ?? [],
  };
}

function matchesRuntimeRule(rule: RuntimeRule, query: string) {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return (
    rule.payload.toLowerCase().includes(needle) ||
    rule.type.toLowerCase().includes(needle) ||
    rule.proxy.toLowerCase().includes(needle)
  );
}

function runtimeRuleTone(proxy: string) {
  const normalized = proxy.trim().toUpperCase();
  if (normalized === "REJECT" || normalized === "REJECT-DROP") return "danger";
  if (normalized === "DIRECT") return "neutral";
  return "info";
}

function RuleBucketEditor({
  bucket,
  title,
  description,
  emptyLabel,
  addLabel,
  placeholder,
  rules,
  onAdd,
  onChangeRule,
  onMoveRule,
  onRequestDelete,
}: {
  bucket: RuleBucket;
  title: string;
  description: string;
  emptyLabel: string;
  addLabel: string;
  placeholder?: string;
  rules: Rule[];
  onAdd: () => void;
  onChangeRule: (id: string, patch: Partial<Rule>) => void;
  onMoveRule: (index: number, offset: number) => void;
  onRequestDelete: (rule: Rule, index: number) => void;
}) {
  const { t } = useI18n();
  return (
    <section className="rule-bucket">
      <div className="rule-bucket-head">
        <div>
          <strong>{title}</strong>
          <p className="section-note">{description}</p>
        </div>
        <Button
          icon={<Icon name="plus" size={14} />}
          onClick={onAdd}
          size="sm"
          variant="secondary"
        >
          {addLabel}
        </Button>
      </div>
      {rules.length === 0 ? (
        <p className="section-note">{emptyLabel}</p>
      ) : (
        <div className="rule-list">
          {rules.map((rule, index) => (
            <div className="rule-row" key={rule.id}>
              <span className="rule-index mono">
                {String(index + 1).padStart(2, "0")}
              </span>
              <input
                aria-label={t(
                  "{bucket} rule {number}",
                  "{bucket}第 {number} 条规则",
                  { bucket: title, number: index + 1 },
                )}
                className="input mono rule-input"
                data-rule-bucket={bucket}
                onChange={(event) => onChangeRule(rule.id, { value: event.target.value })}
                placeholder={placeholder}
                spellCheck={false}
                value={rule.value}
              />
              <div className="rule-toggle">
                <Toggle
                  checked={rule.enabled}
                  compact
                  label={t("Enabled", "启用")}
                  onChange={(checked) => onChangeRule(rule.id, { enabled: checked })}
                />
              </div>
              <div className="button-row">
                <Button
                  disabled={index === 0}
                  onClick={() => onMoveRule(index, -1)}
                  size="sm"
                  variant="ghost"
                >
                  {t("Move up", "上移")}
                </Button>
                <Button
                  disabled={index === rules.length - 1}
                  onClick={() => onMoveRule(index, 1)}
                  size="sm"
                  variant="ghost"
                >
                  {t("Move down", "下移")}
                </Button>
              </div>
              <Button
                className="btn-quiet-danger rule-delete"
                icon={<Icon name="trash" size={14} />}
                onClick={() => onRequestDelete(rule, index)}
                size="sm"
                variant="ghost"
              >
                {t("Delete", "删除")}
              </Button>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}

export function RulesPage({
  config,
  coreState,
  onRefresh,
  onError,
  onNotice,
  onDirtyChange,
}: {
  config: AppConfig;
  coreState: CoreState;
  onRefresh: () => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onDirtyChange: (dirty: boolean) => void;
}) {
  const { t } = useI18n();
  const serverRules = editableRules(config);
  const draft = useDraft<EditableRules>(serverRules, JSON.stringify(serverRules));
  const [runtimeRules, setRuntimeRules] = useState<RuntimeRule[] | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(false);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const [runtimeQuery, setRuntimeQuery] = useState("");
  const [saving, setSaving] = useState(false);
  const [validation, setValidation] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<{
    bucket: RuleBucket;
    rule: Rule;
    index: number;
  } | null>(null);

  const loadRuntimeRules = useCallback(async () => {
    if (config.core.kind !== "mihomo") {
      setRuntimeRules(null);
      setRuntimeError(null);
      return;
    }
    setRuntimeLoading(true);
    setRuntimeError(null);
    try {
      const result = await api.runtimeRules();
      setRuntimeRules(result.rules);
    } catch (error) {
      setRuntimeRules(null);
      setRuntimeError(errorMessage(error));
    } finally {
      setRuntimeLoading(false);
    }
  }, [config.core.kind]);

  useEffect(() => {
    void loadRuntimeRules();
  }, [loadRuntimeRules, coreState, config.active_profile]);

  const filteredRuntimeRules = useMemo(
    () =>
      (runtimeRules ?? [])
        .map((rule, index) => ({ rule, index }))
        .filter(({ rule }) => matchesRuntimeRule(rule, runtimeQuery)),
    [runtimeRules, runtimeQuery],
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

  function bucketTitle(bucket: RuleBucket) {
    if (bucket === "prepend") return t("Prepend", "前置");
    if (bucket === "append") return t("Append", "后置");
    return t("Override", "整表覆盖");
  }

  function updateBucket(
    bucket: RuleBucket,
    updater: (rules: Rule[]) => Rule[],
  ) {
    draft.update((current) => ({
      ...current,
      [bucket]: updater(current[bucket]),
    }));
    setValidation(null);
  }

  function updateRule(bucket: RuleBucket, id: string, patch: Partial<Rule>) {
    updateBucket(bucket, (current) =>
      current.map((rule) => (rule.id === id ? { ...rule, ...patch } : rule)),
    );
  }

  function addRule(bucket: RuleBucket) {
    updateBucket(bucket, (current) => [
      ...current,
      {
        enabled: true,
        id: newRuleId(),
        value: bucket === "rules" ? "MATCH,DIRECT" : "",
      },
    ]);
  }

  function moveRule(bucket: RuleBucket, index: number, offset: number) {
    draft.update((current) => {
      const rules = current[bucket];
      const target = index + offset;
      if (target < 0 || target >= rules.length) return current;
      const next = [...rules];
      [next[index], next[target]] = [next[target], next[index]];
      return { ...current, [bucket]: next };
    });
    setValidation(null);
  }

  function updateDelete(next: string[]) {
    draft.update((current) => ({ ...current, delete: next }));
    setValidation(null);
  }

  function confirmRemove() {
    if (!deleteTarget) return;
    updateBucket(deleteTarget.bucket, (current) =>
      current.filter((rule) => rule.id !== deleteTarget.rule.id),
    );
    setDeleteTarget(null);
  }

  async function save() {
    const invalidRule = (["rules", "prepend", "append"] as const).some((bucket) =>
      draft.value[bucket].some((rule) => !rule.value.trim()),
    );
    if (invalidRule) {
      setValidation(t("Rule values cannot be empty.", "规则值不能为空。"));
      return;
    }
    if (draft.value.delete.some((value) => !value.trim())) {
      setValidation(
        t("Deleted rule values cannot be empty.", "删除项不能为空。"),
      );
      return;
    }
    setSaving(true);
    setValidation(null);
    try {
      const request: RulesUpdateRequest = {
        rules: draft.value.rules,
        prepend: draft.value.prepend,
        append: draft.value.append,
        delete: draft.value.delete.map((value) => value.trim()),
      };
      await api.updateRules(request);
      await onRefresh();
      await loadRuntimeRules();
      draft.markSaved(draft.value);
      onNotice(t("Rules saved.", "规则已保存。"));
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

  const ruleCount =
    draft.value.rules.length +
    draft.value.prepend.length +
    draft.value.append.length;

  return (
    <div className="page-stack motion-view-in">
      <PageHeader
        actions={
          <div className="button-row">
            <Button
              disabled={!draft.dirty || saving}
              onClick={reset}
              size="sm"
              variant="secondary"
            >
              {t("Reset", "重置")}
            </Button>
            <Button
              disabled={!draft.dirty}
              loading={saving}
              onClick={() => void save()}
              size="sm"
              variant="primary"
            >
              {t("Save changes", "保存更改")}
            </Button>
          </div>
        }
        description={t(
          "Subscription rules are kept by default. Prepend and append rules extend them, delete entries remove exact matches, and a non-empty override replaces the profile list before extensions.",
          "默认保留订阅规则；前置与后置规则做增补，删除项按完整规则移除，非空整表覆盖会先替换订阅规则再应用扩展。",
        )}
        eyebrow="RULES"
        meta={
          <>
            <span>mode: {config.rules.mode}</span>
            <span>{t("{count} rules", "{count} 条", { count: ruleCount })}</span>
            {draft.value.delete.length > 0 && (
              <Badge tone="warning">
                {t("{count} deletions", "{count} 项删除", {
                  count: draft.value.delete.length,
                })}
              </Badge>
            )}
            {draft.value.rules.length > 0 && (
              <Badge tone="warning">
                {t("override active", "整表覆盖生效")}
              </Badge>
            )}
            <DirtyBadge dirty={draft.dirty} />
          </>
        }
        title={t("Rule editor", "规则编辑")}
      />

      {validation && (
        <Banner
          onDismiss={() => setValidation(null)}
          title={t("Cannot save", "无法保存")}
          tone="danger"
        >
          {validation}
        </Banner>
      )}

      <Card
        actions={
          <div className="button-row">
            {runtimeRules && (
              <Badge tone="neutral">
                {t("{count} rules", "{count} 条", {
                  count: runtimeRules.length,
                })}
              </Badge>
            )}
            <Button
              icon={<Icon name="refresh" size={14} />}
              loading={runtimeLoading}
              onClick={() => void loadRuntimeRules()}
              size="sm"
              variant="secondary"
            >
              {t("Refresh", "刷新")}
            </Button>
          </div>
        }
        icon="rules"
        subtitle={t(
          "Effective rules reported by mihomo after profile rules, extensions, Merge and Script are applied. Read-only.",
          "mihomo 实际生效的规则列表，包含订阅规则、规则扩展、Merge 与 Script 的结果；只读。",
        )}
        title={t("Runtime rules", "运行时规则")}
      >
        {config.core.kind !== "mihomo" ? (
          <EmptyState
            hint={t(
              "Switch core.kind to mihomo to load runtime rules.",
              "将 core.kind 设为 mihomo 后即可读取运行时规则。",
            )}
            icon="rules"
            title={t("Runtime rules unavailable", "运行时规则不可用")}
          />
        ) : runtimeError ? (
          <Banner
            title={
              coreState === "running"
                ? t("Cannot load runtime rules", "无法读取运行时规则")
                : t(
                    "Start the mihomo core to load runtime rules",
                    "启动 mihomo 内核后读取运行时规则",
                  )
            }
            tone="warning"
          >
            {coreState === "running" ? (
              runtimeError
            ) : (
              <>
                {t(
                  "Runtime rules come from the running mihomo controller. Start the core in Settings, then refresh.",
                  "运行时规则来自正在运行的 mihomo 控制器；请在设置页启动内核后刷新。",
                )}
                <span className="runtime-rule-error-detail">{runtimeError}</span>
              </>
            )}
          </Banner>
        ) : runtimeLoading && runtimeRules === null ? (
          <Spinner label={t("Loading runtime rules", "正在读取运行时规则")} />
        ) : runtimeRules === null || runtimeRules.length === 0 ? (
          <EmptyState
            hint={t(
              "Select a profile and start the mihomo core to load effective rules.",
              "选择 profile 并启动 mihomo 内核后，这里会显示实际生效的规则。",
            )}
            icon="rules"
            title={t("No runtime rules", "暂无运行时规则")}
          />
        ) : (
          <>
            <div className="runtime-rules-toolbar">
              <input
                aria-label={t("Search runtime rules", "搜索运行时规则")}
                className="input"
                onChange={(event) => setRuntimeQuery(event.target.value)}
                placeholder={t(
                  "Search payload, type or proxy",
                  "搜索 payload、类型或代理",
                )}
                spellCheck={false}
                value={runtimeQuery}
              />
              <span className="section-note">
                {t(
                  "{shown} of {total}",
                  "显示 {shown} / {total}",
                  {
                    shown: filteredRuntimeRules.length,
                    total: runtimeRules.length,
                  },
                )}
              </span>
            </div>
            {filteredRuntimeRules.length === 0 ? (
              <EmptyState
                action={
                  <Button
                    onClick={() => setRuntimeQuery("")}
                    size="sm"
                    variant="secondary"
                  >
                    {t("Clear search", "清除搜索")}
                  </Button>
                }
                hint={t(
                  "Try a different payload, type, or proxy, or clear the search.",
                  "请尝试其他 payload、类型或代理，或清除搜索。",
                )}
                title={t(
                  "No runtime rules match the search",
                  "没有匹配的运行时规则",
                )}
              />
            ) : (
              <div className="runtime-rules-list" data-runtime-rules="true">
                {filteredRuntimeRules.map(({ rule, index }) => (
                  <div
                    className="runtime-rule-row"
                    key={`${index}-${rule.type}-${rule.payload}-${rule.proxy}`}
                  >
                    <span className="rule-index mono">
                      {String(index + 1).padStart(2, "0")}
                    </span>
                    <div className="runtime-rule-body">
                      <span className="runtime-rule-payload mono">
                        {rule.payload || "-"}
                      </span>
                      <span className="runtime-rule-meta">
                        <Badge tone="neutral">{rule.type || "Unknown"}</Badge>
                        <Badge tone={runtimeRuleTone(rule.proxy)}>
                          {rule.proxy || "-"}
                        </Badge>
                      </span>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </>
        )}
      </Card>

      <Card
        icon="rules"
        subtitle={t(
          "Extensions apply before the profile list is merged into the runtime config. Disabled rules keep their position but are omitted from rendering.",
          "扩展规则会先于 Merge/Script 写入运行时配置；停用的规则保留位置，但不会进入最终配置。",
        )}
        title={t("Rule extensions", "规则扩展")}
      >
        <RuleBucketEditor
          addLabel={t("Add prepend rule", "添加前置规则")}
          bucket="prepend"
          description={t(
            "Inserted before subscription rules.",
            "插入到订阅规则之前。",
          )}
          emptyLabel={t(
            "No prepend rules. Subscription rules stay first.",
            "没有前置规则，订阅规则保持原顺序。",
          )}
          onChangeRule={(id, patch) => updateRule("prepend", id, patch)}
          onAdd={() => addRule("prepend")}
          onMoveRule={(index, offset) => moveRule("prepend", index, offset)}
          onRequestDelete={(rule, index) =>
            setDeleteTarget({ bucket: "prepend", index, rule })
          }
          placeholder="DOMAIN-SUFFIX,example.com,PROXY"
          rules={draft.value.prepend}
          title={t("Prepend", "前置")}
        />
        <div className="section-divider" />
        <RuleBucketEditor
          addLabel={t("Add append rule", "添加后置规则")}
          bucket="append"
          description={t(
            "Appended after subscription rules.",
            "追加到订阅规则之后。",
          )}
          emptyLabel={t(
            "No append rules. Subscription rules end as-is.",
            "没有后置规则，订阅规则顺序保持不变。",
          )}
          onChangeRule={(id, patch) => updateRule("append", id, patch)}
          onAdd={() => addRule("append")}
          onMoveRule={(index, offset) => moveRule("append", index, offset)}
          onRequestDelete={(rule, index) =>
            setDeleteTarget({ bucket: "append", index, rule })
          }
          placeholder="MATCH,PROXY"
          rules={draft.value.append}
          title={t("Append", "后置")}
        />
      </Card>

      <Card
        actions={
          <Button
            icon={<Icon name="plus" size={14} />}
            onClick={() => updateDelete([...draft.value.delete, ""])}
            size="sm"
            variant="secondary"
          >
            {t("Add deleted rule", "添加删除项")}
          </Button>
        }
        icon="rules"
        subtitle={t(
          "Exact rule strings removed from the profile or override list before prepend/append. No mainland whitelist or LAN rules are built in.",
          "按完整规则字符串从订阅或整表覆盖规则中移除，然后再应用前置/后置；不内置大陆白名单或 LAN 规则。",
        )}
        title={t("Delete profile rules", "删除订阅规则")}
      >
        {draft.value.delete.length === 0 ? (
          <p className="section-note">
            {t(
              "No rules will be removed from the profile list.",
              "当前不会从订阅规则中移除任何条目。",
            )}
          </p>
        ) : (
          <div className="list-editor">
            {draft.value.delete.map((value, index) => (
              <div className="list-editor-row" key={index}>
                <input
                  aria-label={t("Deleted rule {number}", "删除项 {number}", {
                    number: index + 1,
                  })}
                  className="input mono"
                  data-rule-delete="true"
                  onChange={(event) =>
                    updateDelete(
                      draft.value.delete.map((item, itemIndex) =>
                        itemIndex === index ? event.target.value : item,
                      ),
                    )
                  }
                  placeholder="DOMAIN-SUFFIX,example.com,DIRECT"
                  spellCheck={false}
                  value={value}
                />
                <Button
                  onClick={() =>
                    updateDelete(
                      draft.value.delete.filter((_, itemIndex) => itemIndex !== index),
                    )
                  }
                  size="sm"
                  variant="ghost"
                >
                  {t("Delete", "删除")}
                </Button>
              </div>
            ))}
          </div>
        )}
      </Card>

      <Card
        actions={
          draft.value.rules.length > 0 ? (
            <Badge tone="warning">{t("override active", "整表覆盖生效")}</Badge>
          ) : undefined
        }
        icon="rules"
        subtitle={t(
          "When non-empty, replaces every subscription/profile rule. Leave empty to preserve profile rules; prepend, append and delete still apply.",
          "非空时替换全部订阅/profile 规则；留空则保留订阅规则，前置、后置与删除项仍然生效。",
        )}
        title={t("Full override", "整表覆盖")}
      >
        <RuleBucketEditor
          addLabel={t("Add override rule", "添加覆盖规则")}
          bucket="rules"
          description={t(
            "Replaces the subscription rule list when at least one rule is present.",
            "至少存在一条规则时，替换订阅的规则列表。",
          )}
          emptyLabel={t(
            "No override rules; subscription/profile rules are preserved.",
            "没有覆盖规则，订阅/profile 规则会被保留。",
          )}
          onChangeRule={(id, patch) => updateRule("rules", id, patch)}
          onAdd={() => addRule("rules")}
          onMoveRule={(index, offset) => moveRule("rules", index, offset)}
          onRequestDelete={(rule, index) =>
            setDeleteTarget({ bucket: "rules", index, rule })
          }
          placeholder="MATCH,DIRECT"
          rules={draft.value.rules}
          title={t("Override rules", "覆盖规则")}
        />
      </Card>

      <ConfirmDialog
        confirmLabel={t("Delete rule", "删除规则")}
        description={
          deleteTarget
            ? t(
                "{bucket} rule {number}: {value}",
                "{bucket}第 {number} 条：{value}",
                {
                  bucket: bucketTitle(deleteTarget.bucket),
                  number: deleteTarget.index + 1,
                  value:
                    deleteTarget.rule.value || t("(empty rule)", "（空规则）"),
                },
              )
            : undefined
        }
        onCancel={() => setDeleteTarget(null)}
        onConfirm={confirmRemove}
        open={deleteTarget !== null}
        title={t("Delete this rule?", "删除这条规则？")}
      />
    </div>
  );
}
