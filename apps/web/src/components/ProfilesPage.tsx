import { useEffect, useState } from "react";
import { api } from "../api/client";
import type { AppConfig, Profile, ProfileKind } from "../api/types";
import { errorMessage, formatDate, profileKindTone } from "../format";
import { ConfirmDialog, Modal } from "./Modal";
import { Icon } from "./icons";
import {
  Badge,
  Banner,
  Button,
  Card,
  EmptyState,
  Field,
  PageHeader,
  Toggle,
} from "./primitives";
import { SelectField } from "./SelectField";

const DEFAULT_CONTENT = "proxies: []\n";

function formatBytes(bytes: number) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const index = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  return `${(bytes / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`;
}

function parseUserinfo(raw: string | null) {
  if (!raw) return null;
  const values: Record<string, number> = {};
  for (const part of raw.split(";")) {
    const [key, value] = part.split("=").map((item) => item.trim());
    if (!key || !value) continue;
    const parsed = Number(value);
    if (Number.isFinite(parsed)) values[key] = parsed;
  }
  if (!values.total && !values.upload && !values.download) return null;
  return values;
}

export function ProfilesPage({
  profiles,
  config,
  onRefresh,
  onError,
  onNotice,
  onDirtyChange,
}: {
  profiles: Profile[];
  config: AppConfig | null;
  onRefresh: () => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
  onDirtyChange: (dirty: boolean) => void;
}) {
  const [createOpen, setCreateOpen] = useState(false);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<ProfileKind>("local");
  const [url, setUrl] = useState("");
  const [intervalMinutes, setIntervalMinutes] = useState(60);
  const [content, setContent] = useState(DEFAULT_CONTENT);
  const [createError, setCreateError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [editing, setEditing] = useState<Profile | null>(null);
  const [editContent, setEditContent] = useState("");
  const [editOriginal, setEditOriginal] = useState("");
  const [editUrl, setEditUrl] = useState("");
  const [editInterval, setEditInterval] = useState(60);
  const [editAutoUpdate, setEditAutoUpdate] = useState(true);
  const [editError, setEditError] = useState<string | null>(null);
  const [discard, setDiscard] = useState<"create" | "edit" | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<Profile | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [importUrl, setImportUrl] = useState("");
  const [importName, setImportName] = useState("");
  const [importInterval, setImportInterval] = useState(60);
  const [importSelect, setImportSelect] = useState(true);
  const [importStart, setImportStart] = useState(true);
  const [importError, setImportError] = useState<string | null>(null);

  const createDirty =
    createOpen &&
    (kind === "subscription"
      ? name.trim() !== "" || url.trim() !== "" || intervalMinutes !== 60
      : name.trim() !== "" || content !== DEFAULT_CONTENT);
  const editDirty =
    editing !== null &&
    (editContent !== editOriginal ||
      (editing.kind === "subscription" &&
        (editUrl.trim() !== (editing.url ?? "") ||
          editInterval !== editing.interval_minutes ||
          editAutoUpdate !== editing.auto_update)));
  const activeProfileName = config?.active_profile
    ? profiles.find((profile) => profile.id === config.active_profile)?.name ??
      config.active_profile
    : "未选择";

  useEffect(() => {
    onDirtyChange(createDirty || editDirty);
  }, [createDirty, editDirty, onDirtyChange]);

  useEffect(
    () => () => {
      onDirtyChange(false);
    },
    [onDirtyChange],
  );

  function resetCreate() {
    setName("");
    setKind("local");
    setUrl("");
    setIntervalMinutes(60);
    setContent(DEFAULT_CONTENT);
    setCreateError(null);
  }

  function openCreate() {
    resetCreate();
    setCreateOpen(true);
  }

  function closeCreate() {
    setCreateOpen(false);
    resetCreate();
  }

  function openImport() {
    setImportUrl("");
    setImportName("");
    setImportInterval(60);
    setImportSelect(true);
    setImportStart(true);
    setImportError(null);
    setImportOpen(true);
  }

  function closeImport() {
    if (busy === "import") return;
    setImportOpen(false);
    setImportError(null);
  }

  function requestCloseCreate() {
    if (busy === "create") return;
    if (createDirty) {
      setDiscard("create");
      return;
    }
    closeCreate();
  }

  function closeEditor() {
    setEditing(null);
    setEditContent("");
    setEditOriginal("");
    setEditUrl("");
    setEditInterval(60);
    setEditAutoUpdate(true);
    setEditError(null);
  }

  function requestCloseEditor() {
    if (editing && busy === editing.id) return;
    if (editDirty) {
      setDiscard("edit");
      return;
    }
    closeEditor();
  }

  async function createProfile(event: React.FormEvent) {
    event.preventDefault();
    if (!name.trim()) {
      setCreateError("名称不能为空");
      return;
    }
    if (kind === "subscription" && !url.trim()) {
      setCreateError("订阅 URL 不能为空");
      return;
    }
    setBusy("create");
    setCreateError(null);
    try {
      await api.createProfile({
        content: kind === "local" ? content : undefined,
        interval_minutes: kind === "subscription" ? intervalMinutes : undefined,
        kind,
        name: name.trim(),
        url: kind === "subscription" ? url.trim() : undefined,
      });
      closeCreate();
      await onRefresh();
      onNotice("profile 已创建");
    } catch (error) {
      setCreateError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function selectProfile(profile: Profile) {
    setBusy(profile.id);
    try {
      await api.selectProfile(profile.id);
      await onRefresh();
      onNotice(`已选择 ${profile.name}`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function confirmDelete() {
    if (!deleteTarget) return;
    const profile = deleteTarget;
    setBusy(profile.id);
    try {
      await api.deleteProfile(profile.id);
      setDeleteTarget(null);
      await onRefresh();
      onNotice("profile 已删除");
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function updateSubscription(profile: Profile) {
    setBusy(profile.id);
    try {
      const result = await api.updateSubscription(profile.id);
      await onRefresh();
      onNotice(
        result.bytes === 0
          ? `${profile.name} 未变化（304）`
          : `${profile.name} 已更新 ${result.bytes} bytes`,
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function updateAll() {
    setBusy("all");
    try {
      const results = await api.updateAllSubscriptions();
      await onRefresh();
      onNotice(`已更新 ${results.length} 个订阅`);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function importSubscription(event: React.FormEvent) {
    event.preventDefault();
    if (!importUrl.trim()) {
      setImportError("订阅 URL 不能为空");
      return;
    }
    setBusy("import");
    setImportError(null);
    try {
      const result = await api.importProfile({
        name: importName.trim() || null,
        url: importUrl.trim(),
        interval_minutes: importInterval,
        select: importSelect,
        start_core: importStart,
      });
      setImportOpen(false);
      await onRefresh();
      onNotice(
        `已导入 ${result.profile.name}（${formatBytes(result.update.bytes)}）${
          result.core_started ? "，内核已启动" : ""
        }`,
      );
      for (const warning of result.warnings) onError(warning);
    } catch (error) {
      setImportError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function openEditor(profile: Profile) {
    setBusy(profile.id);
    try {
      const result = await api.profileContent(profile.id);
      setEditing(profile);
      setEditContent(result.content);
      setEditOriginal(result.content);
      setEditUrl(profile.url ?? "");
      setEditInterval(profile.interval_minutes);
      setEditAutoUpdate(profile.auto_update);
      setEditError(null);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function saveContent() {
    if (!editing) return;
    setBusy(editing.id);
    setEditError(null);
    try {
      if (editing.kind === "subscription") {
        await api.updateProfile({
          auto_update: editAutoUpdate,
          id: editing.id,
          interval_minutes: editInterval,
          url: editUrl.trim(),
        });
      }
      await api.updateProfileContent(editing.id, editContent);
      closeEditor();
      await onRefresh();
      onNotice(
        editing.kind === "subscription"
          ? "profile 内容与订阅设置已保存"
          : "profile 内容已保存",
      );
    } catch (error) {
      setEditError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  function confirmDiscard() {
    if (discard === "create") closeCreate();
    if (discard === "edit") closeEditor();
    setDiscard(null);
  }

  return (
    <div className="page-stack">
      <PageHeader
        actions={
          <div className="button-row">
            <Button
              icon={<Icon name="download" size={15} />}
              onClick={openImport}
              size="sm"
              variant="secondary"
            >
              导入订阅
            </Button>
            <Button
              icon={<Icon name="refresh" size={15} />}
              loading={busy === "all"}
              onClick={() => void updateAll()}
              size="sm"
              variant="secondary"
            >
              更新全部订阅
            </Button>
            <Button
              icon={<Icon name="plus" size={15} />}
              onClick={openCreate}
              size="sm"
              variant="primary"
            >
              新建 profile
            </Button>
          </div>
        }
        description="基础 profile 决定代理内容；Merge 与 Script 按顺序叠加，控制面字段始终由 daemon 覆盖。"
        eyebrow="PROFILES"
        meta={
          config ? (
            <span>
              当前激活：<strong>{activeProfileName}</strong>
            </span>
          ) : undefined
        }
        title="Profile 与订阅"
      />

      <Card
        actions={<Badge tone="neutral">{profiles.length} 个</Badge>}
        icon="profiles"
        subtitle="订阅更新和内容写入都只通过 daemon API 完成。"
        title="Profile 列表"
      >
        {profiles.length === 0 ? (
          <EmptyState
            action={
              <Button onClick={openCreate} variant="primary">
                新建第一个 profile
              </Button>
            }
            hint="创建一个本地 profile 或添加订阅。"
            icon="profiles"
            title="没有 profile"
          />
        ) : (
          <div className="profile-list">
            {profiles.map((profile) => {
              const rowBusy = busy === profile.id;
              const quota = parseUserinfo(profile.subscription_userinfo);
              return (
                <div className="profile-row" key={profile.id}>
                  <div className="profile-main">
                    <div className="profile-title">
                      <strong>{profile.name}</strong>
                      <Badge tone={profileKindTone(profile.kind)}>{profile.kind}</Badge>
                      {profile.selected && <Badge tone="success">active</Badge>}
                    </div>
                    <div className="profile-meta">
                      <span className="mono">{profile.file ?? "no file"}</span>
                      {profile.url && <span className="mono truncate">{profile.url}</span>}
                      <span>updated {formatDate(profile.updated_at)}</span>
                      {profile.kind === "subscription" && (
                        <span>
                          every {profile.interval_minutes}m · auto{" "}
                          {profile.auto_update ? "on" : "off"}
                        </span>
                      )}
                      {quota && (
                        <span>
                          ↓ {formatBytes(quota.download ?? 0)} · ↑{" "}
                          {formatBytes(quota.upload ?? 0)}
                          {quota.total
                            ? ` / ${formatBytes(quota.total)}`
                            : ""}
                          {quota.expire
                            ? ` · 到期 ${formatDate(
                                new Date(quota.expire * 1000).toISOString(),
                              )}`
                            : ""}
                        </span>
                      )}
                    </div>
                  </div>
                  <div className="profile-actions">
                    <Button
                      disabled={rowBusy || profile.selected}
                      onClick={() => void selectProfile(profile)}
                      size="sm"
                      variant="secondary"
                    >
                      选择
                    </Button>
                    <Button
                      disabled={rowBusy}
                      icon={<Icon name="edit" size={14} />}
                      onClick={() => void openEditor(profile)}
                      size="sm"
                      variant="secondary"
                    >
                      内容
                    </Button>
                    {profile.kind === "subscription" && (
                      <Button
                        disabled={rowBusy}
                        icon={<Icon name="refresh" size={14} />}
                        onClick={() => void updateSubscription(profile)}
                        size="sm"
                        variant="secondary"
                      >
                        更新
                      </Button>
                    )}
                    <Button
                      className="btn-quiet-danger"
                      disabled={rowBusy || profile.selected}
                      icon={<Icon name="trash" size={14} />}
                      onClick={() => setDeleteTarget(profile)}
                      size="sm"
                      variant="ghost"
                    >
                      删除
                    </Button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </Card>

      <Modal
        description="Merge/Script 由默认配置创建，不在 UI 中新增。"
        footer={
          <>
            <Button
              disabled={busy === "create"}
              onClick={requestCloseCreate}
              variant="secondary"
            >
              取消
            </Button>
            <Button
              disabled={
                !name.trim() || (kind === "subscription" && !url.trim())
              }
              form="create-profile-form"
              loading={busy === "create"}
              type="submit"
              variant="primary"
            >
              创建
            </Button>
          </>
        }
        onClose={requestCloseCreate}
        open={createOpen}
        size="lg"
        title="新建 profile"
      >
        <form className="form-grid" id="create-profile-form" onSubmit={createProfile}>
          <Field htmlFor="profile-name" label="名称">
            <input
              autoFocus
              className="input"
              data-autofocus
              id="profile-name"
              onChange={(event) => setName(event.target.value)}
              required
              value={name}
            />
          </Field>
          <Field htmlFor="profile-kind" label="类型">
            <SelectField
              id="profile-kind"
              onChange={(next) => setKind(next)}
              options={[
                { value: "local", label: "local" },
                { value: "subscription", label: "subscription" },
              ]}
              value={kind}
            />
          </Field>
          {kind === "subscription" ? (
            <>
              <Field
                className="span-full"
                hint="订阅会由 daemon 定期更新；URL 只保存在 daemon 配置中。"
                htmlFor="profile-url"
                label="订阅 URL"
              >
                <input
                  className="input mono"
                  id="profile-url"
                  onChange={(event) => setUrl(event.target.value)}
                  placeholder="https://example.com/sub.yaml"
                  required
                  value={url}
                />
              </Field>
              <Field
                hint="按分钟保存；后端调度按到期时间更新。"
                htmlFor="profile-interval"
                label="更新间隔（分钟）"
              >
                <input
                  className="input mono"
                  id="profile-interval"
                  min={1}
                  onChange={(event) =>
                    setIntervalMinutes(Math.max(1, Number(event.target.value)))
                  }
                  type="number"
                  value={intervalMinutes}
                />
              </Field>
            </>
          ) : (
            <Field
              className="span-full"
              hint="保存后仍可在此页面编辑内容。"
              htmlFor="profile-content"
              label="初始 YAML"
            >
              <textarea
                className="input textarea mono"
                id="profile-content"
                onChange={(event) => setContent(event.target.value)}
                rows={12}
                spellCheck={false}
                value={content}
              />
            </Field>
          )}
          {createError && (
            <div className="span-full">
              <Banner title="创建失败" tone="danger">
                {createError}
              </Banner>
            </div>
          )}
        </form>
      </Modal>

      <Modal
        description="一次完成创建、下载、校验、选中和应用；失败会删除刚创建的 profile。"
        footer={
          <>
            <Button disabled={busy === "import"} onClick={closeImport} variant="secondary">
              取消
            </Button>
            <Button
              disabled={!importUrl.trim()}
              form="import-profile-form"
              loading={busy === "import"}
              type="submit"
              variant="primary"
            >
              导入并应用
            </Button>
          </>
        }
        onClose={closeImport}
        open={importOpen}
        size="lg"
        title="导入订阅"
      >
        <form className="form-grid" id="import-profile-form" onSubmit={importSubscription}>
          <Field
            className="span-full"
            hint="支持 Clash/mihomo YAML；内容会先写入 profile 再校验。"
            htmlFor="import-url"
            label="订阅 URL"
          >
            <input
              autoFocus
              className="input mono"
              data-autofocus
              id="import-url"
              onChange={(event) => setImportUrl(event.target.value)}
              placeholder="https://example.com/sub.yaml"
              required
              value={importUrl}
            />
          </Field>
          <Field htmlFor="import-name" label="名称（可选）">
            <input
              className="input"
              id="import-name"
              onChange={(event) => setImportName(event.target.value)}
              placeholder="留空使用订阅主机名"
              value={importName}
            />
          </Field>
          <Field htmlFor="import-interval" label="更新间隔（分钟）">
            <input
              className="input mono"
              id="import-interval"
              min={1}
              onChange={(event) =>
                setImportInterval(Math.max(1, Number(event.target.value)))
              }
              type="number"
              value={importInterval}
            />
          </Field>
          <Toggle
            checked={importSelect}
            label="导入后选中并应用"
            onChange={setImportSelect}
          />
          <Toggle
            checked={importStart}
            label="应用后启动内核"
            onChange={setImportStart}
          />
          {importError && (
            <div className="span-full">
              <Banner title="导入失败" tone="danger">
                {importError}
              </Banner>
            </div>
          )}
        </form>
      </Modal>

      <Modal
        description={
          editing ? (
            <span className="mono">{editing.file ?? "profile content"}</span>
          ) : undefined
        }
        footer={
          <>
            <Button
              disabled={editing ? busy === editing.id : false}
              onClick={requestCloseEditor}
              variant="secondary"
            >
              取消
            </Button>
            <Button
              loading={editing ? busy === editing.id : false}
              onClick={() => void saveContent()}
              variant="primary"
            >
              保存更改
            </Button>
          </>
        }
        onClose={requestCloseEditor}
        open={editing !== null}
        size="xl"
        title={editing?.name ?? "编辑 profile"}
      >
        {editError && (
          <Banner title="保存失败" tone="danger">
            {editError}
          </Banner>
        )}
        {editing?.kind === "subscription" && (
          <div className="form-grid">
            <Field
              className="span-full"
              htmlFor="profile-edit-url"
              label="订阅 URL"
            >
              <input
                className="input mono"
                id="profile-edit-url"
                onChange={(event) => setEditUrl(event.target.value)}
                value={editUrl}
              />
            </Field>
            <Field
              hint="按分钟保存；后端调度按到期时间更新。"
              htmlFor="profile-edit-interval"
              label="更新间隔（分钟）"
            >
              <input
                className="input mono"
                id="profile-edit-interval"
                min={1}
                onChange={(event) =>
                  setEditInterval(Math.max(1, Number(event.target.value)))
                }
                type="number"
                value={editInterval}
              />
            </Field>
            <Field htmlFor="profile-edit-auto" label="自动更新">
              <SelectField
                id="profile-edit-auto"
                onChange={(value) => setEditAutoUpdate(value === "on")}
                options={[
                  { value: "on", label: "on" },
                  { value: "off", label: "off" },
                ]}
                value={editAutoUpdate ? "on" : "off"}
              />
            </Field>
          </div>
        )}
        <textarea
          className="editor-area"
          data-autofocus
          onChange={(event) => setEditContent(event.target.value)}
          spellCheck={false}
          value={editContent}
        />
      </Modal>

      <ConfirmDialog
        confirmLabel="删除"
        description={
          deleteTarget
            ? `删除 profile「${deleteTarget.name}」及其内容？当前激活的 profile 不能删除。`
            : undefined
        }
        busy={deleteTarget !== null && busy === deleteTarget.id}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => void confirmDelete()}
        open={deleteTarget !== null}
        title="删除 profile？"
      />

      <ConfirmDialog
        confirmLabel="放弃并关闭"
        description="关闭后，当前弹窗中的未保存内容会丢失。"
        onCancel={() => setDiscard(null)}
        onConfirm={confirmDiscard}
        open={discard !== null}
        title="放弃未保存的内容？"
      />
    </div>
  );
}
