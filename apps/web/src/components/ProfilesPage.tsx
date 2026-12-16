import { useEffect, useState } from "react";
import { api } from "../api/client";
import type { AppConfig, Profile, ProfileKind } from "../api/types";
import {
  errorMessage,
  formatBytes,
  formatDate,
  parseSubscriptionUserinfo,
  profileKindTone,
} from "../format";
import { useI18n } from "../i18n";
import { ConfirmDialog, Modal } from "./Modal";
import { Icon } from "./icons";
import {
  Badge,
  Banner,
  Button,
  Card,
  CopyValue,
  EmptyState,
  Field,
  IconButton,
  PageHeader,
  Toggle,
} from "./primitives";
import { SelectField } from "./SelectField";
import { ActionMenu } from "./ActionMenu";
import type { ActionMenuItem, ActionMenuAnchor } from "./ActionMenu";

const DEFAULT_CONTENT = "proxies: []\n";

interface ProfileMenuState {
  profileId: string;
  anchor: ActionMenuAnchor;
  returnFocusTo: HTMLElement;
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
  const { t } = useI18n();
  const [createOpen, setCreateOpen] = useState(false);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<ProfileKind>("subscription");
  const [url, setUrl] = useState("");
  const [intervalMinutes, setIntervalMinutes] = useState(60);
  const [content, setContent] = useState(DEFAULT_CONTENT);
  const [createError, setCreateError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [editing, setEditing] = useState<Profile | null>(null);
  const [editName, setEditName] = useState("");
  const [editContent, setEditContent] = useState("");
  const [editOriginal, setEditOriginal] = useState("");
  const [editUrl, setEditUrl] = useState("");
  const [editInterval, setEditInterval] = useState(60);
  const [editAutoUpdate, setEditAutoUpdate] = useState(true);
  const [editError, setEditError] = useState<string | null>(null);
  const [discard, setDiscard] = useState<"create" | "edit" | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<Profile | null>(null);
  const [menu, setMenu] = useState<ProfileMenuState | null>(null);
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
    (editName !== editing.name ||
      editContent !== editOriginal ||
      (editing.kind === "subscription" &&
        (editUrl.trim() !== (editing.url ?? "") ||
          editInterval !== editing.interval_minutes ||
          editAutoUpdate !== editing.auto_update)));
  const activeProfileName = config?.active_profile
    ? profiles.find((profile) => profile.id === config.active_profile)?.name ??
      config.active_profile
    : t("Not selected", "未选择");

  useEffect(() => {
    onDirtyChange(createDirty || editDirty);
  }, [createDirty, editDirty, onDirtyChange]);

  useEffect(
    () => () => {
      onDirtyChange(false);
    },
    [onDirtyChange],
  );

  useEffect(() => {
    if (menu && !profiles.some((profile) => profile.id === menu.profileId)) {
      setMenu(null);
    }
  }, [menu, profiles]);

  function resetCreate() {
    setName("");
    setKind("subscription");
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
    setEditName("");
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
    if (kind === "local" && !name.trim()) {
      setCreateError(t("Name cannot be empty.", "名称不能为空。"));
      return;
    }
    if (kind === "subscription" && !url.trim()) {
      setCreateError(t("Subscription URL cannot be empty.", "订阅 URL 不能为空。"));
      return;
    }
    setBusy("create");
    setCreateError(null);
    try {
      if (kind === "subscription") {
        const result = await api.importProfile({
          name: name.trim() || null,
          url: url.trim(),
          interval_minutes: intervalMinutes,
          select: false,
          start_core: false,
        });
        closeCreate();
        await onRefresh();
        onNotice(
          t(
            "Subscription \"{name}\" created ({size}).",
            "订阅「{name}」已创建（{size}）。",
            {
              name: result.profile.name,
              size: formatBytes(result.update.bytes),
            },
          ),
        );
        for (const warning of result.warnings) onError(warning);
      } else {
        await api.createProfile({
          content,
          kind: "local",
          name: name.trim(),
        });
        closeCreate();
        await onRefresh();
        onNotice(t("Profile created.", "profile 已创建。"));
      }
    } catch (error) {
      setCreateError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function selectProfile(profile: Profile) {
    if (busy || profile.selected) return;
    setBusy(profile.id);
    try {
      await api.selectProfile(profile.id);
      await onRefresh();
      onNotice(
        t("Selected {name}.", "已选择 {name}。", { name: profile.name }),
      );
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
      onNotice(t("Profile deleted.", "profile 已删除。"));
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
          ? t("{name} is unchanged (304).", "{name} 未变化（304）。", {
              name: profile.name,
            })
          : t(
              "{name} updated ({bytes} bytes).",
              "{name} 已更新（{bytes} 字节）。",
              { name: profile.name, bytes: result.bytes },
            ),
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
      onNotice(
        t(
          "Updated {count} subscription(s).",
          "已更新 {count} 个订阅。",
          { count: results.length },
        ),
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function importSubscription(event: React.FormEvent) {
    event.preventDefault();
    if (!importUrl.trim()) {
      setImportError(t("Subscription URL cannot be empty.", "订阅 URL 不能为空。"));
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
        t(
          "Imported {name} ({size}){core}.",
          "已导入 {name}（{size}）{core}。",
          {
            name: result.profile.name,
            size: formatBytes(result.update.bytes),
            core: result.core_started
              ? t("; core started", "；内核已启动")
              : "",
          },
        ),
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
      setEditName(profile.name);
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
    const trimmedName = editName.trim();
    if (!trimmedName) {
      setEditError(t("Name cannot be empty.", "名称不能为空。"));
      return;
    }
    setBusy(editing.id);
    setEditError(null);
    try {
      if (editing.kind === "subscription") {
        await api.updateProfile({
          auto_update: editAutoUpdate,
          id: editing.id,
          interval_minutes: editInterval,
          name: trimmedName,
          url: editUrl.trim(),
        });
      } else if (trimmedName !== editing.name) {
        await api.updateProfile({
          id: editing.id,
          name: trimmedName,
        });
      }
      await api.updateProfileContent(editing.id, editContent);
      closeEditor();
      await onRefresh();
      onNotice(
        editing.kind === "subscription"
          ? t("Profile and subscription saved.", "profile 与订阅设置已保存。")
          : t("Profile saved.", "profile 已保存。"),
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

  const menuProfile = menu
    ? profiles.find((profile) => profile.id === menu.profileId) ?? null
    : null;
  const menuItems: ActionMenuItem[] = menuProfile
    ? [
        {
          id: "edit",
          icon: "edit",
          label: t("Edit", "编辑"),
          onSelect: () => void openEditor(menuProfile),
        },
        ...(menuProfile.kind === "subscription"
          ? [
              {
                id: "update",
                icon: "refresh" as const,
                label: t("Update", "更新"),
                onSelect: () => void updateSubscription(menuProfile),
              },
            ]
          : []),
        {
          id: "delete",
          icon: "trash",
          tone: "danger" as const,
          disabled: menuProfile.selected || busy === menuProfile.id,
          label: t("Delete", "删除"),
          onSelect: () => setDeleteTarget(menuProfile),
        },
      ]
    : [];

  return (
    <div className="page-stack motion-view-in">
      <PageHeader
        actions={
          <div className="button-row">
            <Button
              icon={<Icon name="download" size={15} />}
              onClick={openImport}
              size="sm"
              variant="secondary"
            >
              {t("Import subscription", "导入订阅")}
            </Button>
            <Button
              icon={<Icon name="refresh" size={15} />}
              loading={busy === "all"}
              onClick={() => void updateAll()}
              size="sm"
              variant="secondary"
            >
              {t("Update all subscriptions", "更新全部订阅")}
            </Button>
            <Button
              icon={<Icon name="plus" size={15} />}
              onClick={openCreate}
              size="sm"
              variant="primary"
            >
              {t("New profile", "新建 profile")}
            </Button>
          </div>
        }
        description={t(
          "The base profile provides proxy content. Optional Merge and Script layers apply in order when present, and the daemon always rewrites control-plane fields.",
          "基础 profile 决定代理内容；可选的 Merge 与 Script 存在时按顺序叠加，控制面字段始终由 daemon 覆盖。",
        )}
        eyebrow="PROFILES"
        meta={
          config ? (
            <span>
              {t("Active:", "当前激活：")} <strong>{activeProfileName}</strong>
            </span>
          ) : undefined
        }
        title={t("Profiles and subscriptions", "Profile 与订阅")}
      />

      <Card
        actions={
          <Badge tone="neutral">
            {t("{count} total", "{count} 个", { count: profiles.length })}
          </Badge>
        }
        icon="profiles"
        subtitle={t(
          "Subscription updates and content writes go through the daemon API only.",
          "订阅更新和内容写入都只通过 daemon API 完成。",
        )}
        title={t("Profile list", "Profile 列表")}
      >
        {profiles.length === 0 ? (
          <EmptyState
            action={
              <Button onClick={openCreate} variant="secondary">
                {t("Create the first profile", "新建第一个 profile")}
              </Button>
            }
            hint={t(
              "Add a subscription or create a local profile.",
              "添加订阅，或创建本地 profile。",
            )}
            icon="profiles"
            title={t("No profiles", "没有 profile")}
          />
        ) : (
          <div className="profile-list">
            {profiles.map((profile) => {
              const rowBusy = busy === profile.id;
              const quota = parseSubscriptionUserinfo(profile.subscription_userinfo);
              const rowLabel = profile.selected
                ? t(
                    "{name} is the active profile",
                    "{name} 当前已激活",
                    { name: profile.name },
                  )
                : t("Switch to {name}", "切换到 {name}", {
                    name: profile.name,
                  });
              const menuOpen = menu?.profileId === profile.id;
              return (
                <div
                  className={`profile-row${profile.selected ? " is-selected" : ""}${
                    rowBusy ? " is-busy" : ""
                  }`}
                  key={profile.id}
                  onContextMenu={(event) => {
                    if (rowBusy) return;
                    event.preventDefault();
                    const focusTarget =
                      event.currentTarget.querySelector<HTMLButtonElement>(
                        ".profile-hit",
                      );
                    if (!focusTarget) return;
                    setMenu({
                      profileId: profile.id,
                      anchor: {
                        kind: "point",
                        x: event.clientX,
                        y: event.clientY,
                      },
                      returnFocusTo: focusTarget,
                    });
                  }}
                >
                  <button
                    aria-label={rowLabel}
                    aria-pressed={profile.selected}
                    className="profile-hit"
                    disabled={rowBusy || profile.selected}
                    onClick={() => void selectProfile(profile)}
                    title={rowLabel}
                    type="button"
                  />
                  <div className="profile-main">
                    <div className="profile-title">
                      <strong>{profile.name}</strong>
                      <Badge tone={profileKindTone(profile.kind)}>{profile.kind}</Badge>
                      {profile.selected && (
                        <Badge tone="success">{t("active", "当前")}</Badge>
                      )}
                    </div>
                    <div className="profile-meta">
                      {profile.file ? (
                        <CopyValue
                          label={t("Profile file path", "Profile 文件路径")}
                          value={profile.file}
                        />
                      ) : (
                        <span className="mono">{t("no file", "无文件")}</span>
                      )}
                      {profile.url && (
                        <span className="mono truncate" title={profile.url}>
                          {profile.url}
                        </span>
                      )}
                      <span>
                        {t("updated", "更新于")} {formatDate(profile.updated_at)}
                      </span>
                      {profile.kind === "subscription" && (
                        <span>
                          {t("every", "每")} {profile.interval_minutes}m ·{" "}
                          {t("auto", "自动")}{" "}
                          {profile.auto_update ? t("on", "开") : t("off", "关")}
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
                            ? t(" · expires {date}", " · 到期 {date}", {
                                date: formatDate(
                                  new Date(quota.expire * 1000).toISOString(),
                                ),
                              })
                            : ""}
                        </span>
                      )}
                    </div>
                  </div>
                  <div className="profile-actions">
                    <IconButton
                      aria-expanded={menuOpen}
                      aria-haspopup="menu"
                      aria-label={t(
                        "Profile actions for {name}",
                        "{name} 的操作",
                        { name: profile.name },
                      )}
                      className="profile-menu-trigger"
                      disabled={rowBusy}
                      label={t(
                        "Profile actions for {name}",
                        "{name} 的操作",
                        { name: profile.name },
                      )}
                      onClick={(event) => {
                        const trigger = event.currentTarget;
                        setMenu((current) =>
                          current?.profileId === profile.id
                            ? null
                            : {
                                profileId: profile.id,
                                anchor: {
                                  kind: "element",
                                  element: trigger,
                                },
                                returnFocusTo: trigger,
                              },
                        );
                      }}
                    >
                      <Icon name="more" size={16} />
                    </IconButton>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </Card>

      <Modal
        description={t(
          "Subscriptions are downloaded and validated before being added. Optional legacy Merge/Script profiles are not created automatically and cannot be added here.",
          "订阅会先下载并校验，成功后才添加。可选的旧版 Merge/Script 不会自动创建，也不在 UI 中新增。",
        )}
        footer={
          <>
            <Button
              disabled={busy === "create"}
              onClick={requestCloseCreate}
              variant="secondary"
            >
              {t("Cancel", "取消")}
            </Button>
            <Button
              disabled={
                (kind === "local" && !name.trim()) ||
                (kind === "subscription" && !url.trim())
              }
              form="create-profile-form"
              loading={busy === "create"}
              type="submit"
              variant="primary"
            >
              {t("Create", "创建")}
            </Button>
          </>
        }
        onClose={requestCloseCreate}
        open={createOpen}
        size="lg"
        title={t("New profile", "新建 profile")}
      >
        <form className="form-grid" id="create-profile-form" onSubmit={createProfile}>
          <Field
            htmlFor="profile-name"
            label={
              kind === "subscription"
                ? t("Name (optional)", "名称（可选）")
                : t("Name", "名称")
            }
          >
            <input
              autoFocus
              className="input"
              data-autofocus
              id="profile-name"
              onChange={(event) => setName(event.target.value)}
              placeholder={
                kind === "subscription"
                  ? t(
                      "Leave empty to use the subscription name",
                      "留空使用订阅名称",
                    )
                  : undefined
              }
              required={kind === "local"}
              value={name}
            />
          </Field>
          <Field htmlFor="profile-kind" label={t("Type", "类型")}>
            <SelectField
              id="profile-kind"
              onChange={(next) => setKind(next)}
              options={[
                { value: "subscription", label: "subscription" },
                { value: "local", label: "local" },
              ]}
              value={kind}
            />
          </Field>
          {kind === "subscription" ? (
            <>
              <Field
                className="span-full"
                hint={t(
                  "Downloaded and validated before creation; failure leaves no profile. The URL is stored only in daemon config.",
                  "创建前会先下载并校验；失败不会添加 profile。URL 只保存在 daemon 配置中。",
                )}
                htmlFor="profile-url"
                label={t("Subscription URL", "订阅 URL")}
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
                hint={t(
                  "Stored in minutes; the scheduler updates when due.",
                  "按分钟保存；后端调度按到期时间更新。",
                )}
                htmlFor="profile-interval"
                label={t("Update interval (minutes)", "更新间隔（分钟）")}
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
              hint={t(
                "Content remains editable on this page after saving.",
                "保存后仍可在此页面编辑内容。",
              )}
              htmlFor="profile-content"
              label={t("Initial YAML", "初始 YAML")}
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
              <Banner title={t("Create failed", "创建失败")} tone="danger">
                {createError}
              </Banner>
            </div>
          )}
        </form>
      </Modal>

      <Modal
        description={t(
          "Download and validate first, then create and optionally select and apply; failure leaves no new profile.",
          "先下载并校验，再创建并可选选中和应用；失败不会留下新 profile。",
        )}
        footer={
          <>
            <Button disabled={busy === "import"} onClick={closeImport} variant="secondary">
              {t("Cancel", "取消")}
            </Button>
            <Button
              disabled={!importUrl.trim()}
              form="import-profile-form"
              loading={busy === "import"}
              type="submit"
              variant="primary"
            >
              {t("Import and apply", "导入并应用")}
            </Button>
          </>
        }
        onClose={closeImport}
        open={importOpen}
        size="lg"
        title={t("Import subscription", "导入订阅")}
      >
        <form className="form-grid" id="import-profile-form" onSubmit={importSubscription}>
          <Field
            className="span-full"
            hint={t(
              "Supports Clash/mihomo YAML; content is downloaded and validated before the profile is created.",
              "支持 Clash/mihomo YAML；创建 profile 前会先下载并校验内容。",
            )}
            htmlFor="import-url"
            label={t("Subscription URL", "订阅 URL")}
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
          <Field htmlFor="import-name" label={t("Name (optional)", "名称（可选）")}>
            <input
              className="input"
              id="import-name"
              onChange={(event) => setImportName(event.target.value)}
              placeholder={t(
                "Leave empty to use the subscription name",
                "留空使用订阅名称",
              )}
              value={importName}
            />
          </Field>
          <Field
            htmlFor="import-interval"
            label={t("Update interval (minutes)", "更新间隔（分钟）")}
          >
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
            label={t("Select and apply after import", "导入后选中并应用")}
            onChange={setImportSelect}
          />
          <Toggle
            checked={importStart}
            label={t("Start core after applying", "应用后启动内核")}
            onChange={setImportStart}
          />
          {importError && (
            <div className="span-full">
              <Banner title={t("Import failed", "导入失败")} tone="danger">
                {importError}
              </Banner>
            </div>
          )}
        </form>
      </Modal>

      <Modal
        description={
          editing ? (
            <span className="mono">
              {editing.file ?? t("profile content", "profile 内容")}
            </span>
          ) : undefined
        }
        footer={
          <>
            <Button
              disabled={editing ? busy === editing.id : false}
              onClick={requestCloseEditor}
              variant="secondary"
            >
              {t("Cancel", "取消")}
            </Button>
            <Button
              loading={editing ? busy === editing.id : false}
              onClick={() => void saveContent()}
              variant="primary"
            >
              {t("Save changes", "保存更改")}
            </Button>
          </>
        }
        onClose={requestCloseEditor}
        open={editing !== null}
        size="xl"
        title={editing?.name ?? t("Edit profile", "编辑 profile")}
      >
        {editError && (
          <Banner title={t("Save failed", "保存失败")} tone="danger">
            {editError}
          </Banner>
        )}
        <div className="form-grid">
          <Field
            className="span-full"
            htmlFor="profile-edit-name"
            label={t("Name", "名称")}
          >
            <input
              className="input"
              id="profile-edit-name"
              onChange={(event) => setEditName(event.target.value)}
              value={editName}
            />
          </Field>
          {editing?.kind === "subscription" && (
            <>
              <Field
                className="span-full"
                htmlFor="profile-edit-url"
                label={t("Subscription URL", "订阅 URL")}
              >
                <input
                  className="input mono"
                  id="profile-edit-url"
                  onChange={(event) => setEditUrl(event.target.value)}
                  value={editUrl}
                />
              </Field>
              <Field
                hint={t(
                  "Stored in minutes; the scheduler updates when due.",
                  "按分钟保存；后端调度按到期时间更新。",
                )}
                htmlFor="profile-edit-interval"
                label={t("Update interval (minutes)", "更新间隔（分钟）")}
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
              <Field htmlFor="profile-edit-auto" label={t("Automatic updates", "自动更新")}>
                <SelectField
                  id="profile-edit-auto"
                  onChange={(value) => setEditAutoUpdate(value === "on")}
                  options={[
                    { value: "on", label: t("on", "开") },
                    { value: "off", label: t("off", "关") },
                  ]}
                  value={editAutoUpdate ? "on" : "off"}
                />
              </Field>
            </>
          )}
        </div>
        <textarea
          aria-label={t("Profile content", "Profile 内容")}
          className="editor-area"
          data-autofocus
          onChange={(event) => setEditContent(event.target.value)}
          spellCheck={false}
          value={editContent}
        />
      </Modal>

      <ActionMenu
        anchor={menu?.anchor ?? null}
        items={menuItems}
        label={
          menuProfile
            ? t("Actions for {name}", "{name} 的操作", {
                name: menuProfile.name,
              })
            : t("Profile actions", "Profile 操作")
        }
        onClose={() => setMenu(null)}
        open={menu !== null && menuProfile !== null}
        returnFocusTo={menu?.returnFocusTo ?? null}
      />

      <ConfirmDialog
        confirmLabel={t("Delete", "删除")}
        description={
          deleteTarget
            ? t(
                "Delete profile \"{name}\" and its content? The active profile cannot be deleted.",
                "删除 profile「{name}」及其内容？当前激活的 profile 不能删除。",
                { name: deleteTarget.name },
              )
            : undefined
        }
        busy={deleteTarget !== null && busy === deleteTarget.id}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => void confirmDelete()}
        open={deleteTarget !== null}
        title={t("Delete profile?", "删除 profile？")}
      />

      <ConfirmDialog
        confirmLabel={t("Discard and close", "放弃并关闭")}
        description={t(
          "Unsaved content in this dialog will be lost.",
          "关闭后，当前弹窗中的未保存内容会丢失。",
        )}
        onCancel={() => setDiscard(null)}
        onConfirm={confirmDiscard}
        open={discard !== null}
        title={t("Discard unsaved content?", "放弃未保存的内容？")}
      />
    </div>
  );
}
