import { useState } from "react";
import { api, ApiError } from "../api/client";
import type { AppConfig, Profile, ProfileKind } from "../api/types";
import {
  Badge,
  Card,
  EmptyState,
  Field,
  formatDate,
  profileKindTone,
} from "./ui";

function errorMessage(error: unknown) {
  if (error instanceof ApiError) return `${error.code}: ${error.message}`;
  return error instanceof Error ? error.message : "操作失败";
}

export function ProfilesPage({
  profiles,
  config,
  onRefresh,
  onError,
  onNotice,
}: {
  profiles: Profile[];
  config: AppConfig | null;
  onRefresh: () => Promise<void>;
  onError: (message: string) => void;
  onNotice: (message: string) => void;
}) {
  const [createOpen, setCreateOpen] = useState(false);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<ProfileKind>("local");
  const [url, setUrl] = useState("");
  const [intervalMinutes, setIntervalMinutes] = useState(60);
  const [content, setContent] = useState("proxies: []\n");
  const [busy, setBusy] = useState<string | null>(null);
  const [editing, setEditing] = useState<Profile | null>(null);
  const [editContent, setEditContent] = useState("");
  const [editUrl, setEditUrl] = useState("");
  const [editInterval, setEditInterval] = useState(60);
  const [editAutoUpdate, setEditAutoUpdate] = useState(true);

  async function createProfile(event: React.FormEvent) {
    event.preventDefault();
    setBusy("create");
    try {
      await api.createProfile({
        name: name.trim(),
        kind,
        url: kind === "subscription" ? url.trim() : undefined,
        content: kind === "local" ? content : undefined,
        interval_minutes: kind === "subscription" ? intervalMinutes : undefined,
      });
      setCreateOpen(false);
      setName("");
      setUrl("");
      setIntervalMinutes(60);
      setContent("proxies: []\n");
      await onRefresh();
      onNotice("profile 已创建");
    } catch (error) {
      onError(errorMessage(error));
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

  async function deleteProfile(profile: Profile) {
    if (!window.confirm(`删除 profile「${profile.name}」？`)) return;
    setBusy(profile.id);
    try {
      await api.deleteProfile(profile.id);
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

  async function openEditor(profile: Profile) {
    setBusy(profile.id);
    try {
      const result = await api.profileContent(profile.id);
      setEditing(profile);
      setEditContent(result.content);
      setEditUrl(profile.url ?? "");
      setEditInterval(profile.interval_minutes);
      setEditAutoUpdate(profile.auto_update);
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  async function saveContent() {
    if (!editing) return;
    setBusy(editing.id);
    try {
      if (editing.kind === "subscription") {
        await api.updateProfile({
          id: editing.id,
          url: editUrl.trim(),
          interval_minutes: editInterval,
          auto_update: editAutoUpdate,
        });
      }
      await api.updateProfileContent(editing.id, editContent);
      setEditing(null);
      await onRefresh();
      onNotice(
        editing.kind === "subscription"
          ? "profile 内容与订阅设置已保存"
          : "profile 内容已保存",
      );
    } catch (error) {
      onError(errorMessage(error));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="page-stack">
      <div className="hero">
        <div>
          <span className="eyebrow">PROFILES</span>
          <h1>Profile 与订阅</h1>
          <p className="muted">
            基础 profile 决定代理内容；Merge 与 Script 按顺序叠加，控制面字段始终由 daemon 覆盖。
          </p>
        </div>
        <div className="button-row">
          <button className="btn" onClick={() => void updateAll()} disabled={busy === "all"}>
            更新全部订阅
          </button>
          <button className="btn btn-primary" onClick={() => setCreateOpen(true)}>
            新建 profile
          </button>
        </div>
      </div>

      <Card
        title="Profile 列表"
        subtitle={config ? `当前激活：${config.active_profile ?? "未选择"}` : undefined}
      >
        {profiles.length === 0 ? (
          <EmptyState title="没有 profile" hint="创建一个本地 profile 或添加订阅。" />
        ) : (
          <div className="profile-list">
            {profiles.map((profile) => (
              <div
                className={`profile-row ${profile.selected ? "selected" : ""}`}
                key={profile.id}
              >
                <div className="profile-main">
                  <div className="profile-title">
                    <strong>{profile.name}</strong>
                    <Badge tone={profileKindTone(profile.kind)}>{profile.kind}</Badge>
                    {profile.selected && <Badge tone="green">active</Badge>}
                  </div>
                  <div className="profile-meta">
                    <span className="mono">{profile.file ?? "no file"}</span>
                    {profile.url && <span className="mono truncate">{profile.url}</span>}
                    <span>updated {formatDate(profile.updated_at)}</span>
                    {profile.kind === "subscription" && (
                      <span>
                        every {profile.interval_minutes}m · auto {profile.auto_update ? "on" : "off"}
                      </span>
                    )}
                  </div>
                </div>
                <div className="profile-actions">
                  <button
                    className="btn btn-small"
                    disabled={busy === profile.id || profile.selected}
                    onClick={() => void selectProfile(profile)}
                  >
                    选择
                  </button>
                  <button
                    className="btn btn-small"
                    disabled={busy === profile.id}
                    onClick={() => void openEditor(profile)}
                  >
                    内容
                  </button>
                  {profile.kind === "subscription" && (
                    <button
                      className="btn btn-small"
                      disabled={busy === profile.id}
                      onClick={() => void updateSubscription(profile)}
                    >
                      更新
                    </button>
                  )}
                  <button
                    className="btn btn-small btn-danger"
                    disabled={busy === profile.id || profile.selected}
                    onClick={() => void deleteProfile(profile)}
                  >
                    删除
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </Card>

      {createOpen && (
        <div className="modal-backdrop" onClick={() => setCreateOpen(false)}>
          <div className="modal" onClick={(event) => event.stopPropagation()}>
            <div className="modal-head">
              <h2>新建 profile</h2>
              <button className="btn btn-small" onClick={() => setCreateOpen(false)}>
                关闭
              </button>
            </div>
            <form onSubmit={createProfile} className="form-grid">
              <Field label="名称">
                <input
                  className="input"
                  value={name}
                  onChange={(event) => setName(event.target.value)}
                  required
                />
              </Field>
              <Field label="类型" hint="Merge/Script 由默认配置创建，不在 UI 中新增。">
                <select
                  className="input"
                  value={kind}
                  onChange={(event) => setKind(event.target.value as ProfileKind)}
                >
                  <option value="local">local</option>
                  <option value="subscription">subscription</option>
                </select>
              </Field>
              {kind === "subscription" ? (
                <>
                  <Field label="订阅 URL">
                    <input
                      className="input mono"
                      value={url}
                      onChange={(event) => setUrl(event.target.value)}
                      placeholder="https://example.com/sub.yaml"
                      required
                    />
                  </Field>
                  <Field label="更新间隔（分钟）" hint="按分钟保存；后端调度按到期时间更新。">
                    <input
                      className="input mono"
                      type="number"
                      min={1}
                      value={intervalMinutes}
                      onChange={(event) =>
                        setIntervalMinutes(Math.max(1, Number(event.target.value)))
                      }
                    />
                  </Field>
                </>
              ) : (
                <Field label="初始 YAML">
                  <textarea
                    className="input textarea mono"
                    value={content}
                    onChange={(event) => setContent(event.target.value)}
                    rows={12}
                    spellCheck={false}
                  />
                </Field>
              )}
              <div className="modal-actions">
                <button type="button" className="btn" onClick={() => setCreateOpen(false)}>
                  取消
                </button>
                <button className="btn btn-primary" disabled={busy === "create"}>
                  {busy === "create" ? "创建中…" : "创建"}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {editing && (
        <div className="modal-backdrop" onClick={() => setEditing(null)}>
          <div className="modal modal-wide" onClick={(event) => event.stopPropagation()}>
            <div className="modal-head">
              <div>
                <h2>{editing.name}</h2>
                <p className="muted mono">{editing.file}</p>
              </div>
              <button className="btn btn-small" onClick={() => setEditing(null)}>
                关闭
              </button>
            </div>
            {editing.kind === "subscription" && (
              <div className="form-grid">
                <Field label="订阅 URL">
                  <input
                    className="input mono"
                    value={editUrl}
                    onChange={(event) => setEditUrl(event.target.value)}
                  />
                </Field>
                <div className="two-column">
                  <Field label="更新间隔（分钟）">
                    <input
                      className="input mono"
                      type="number"
                      min={1}
                      value={editInterval}
                      onChange={(event) =>
                        setEditInterval(Math.max(1, Number(event.target.value)))
                      }
                    />
                  </Field>
                  <Field label="自动更新">
                    <select
                      className="input"
                      value={editAutoUpdate ? "on" : "off"}
                      onChange={(event) => setEditAutoUpdate(event.target.value === "on")}
                    >
                      <option value="on">on</option>
                      <option value="off">off</option>
                    </select>
                  </Field>
                </div>
              </div>
            )}
            <textarea
              className="input textarea mono editor"
              value={editContent}
              onChange={(event) => setEditContent(event.target.value)}
              spellCheck={false}
            />
            <div className="modal-actions">
              <button className="btn" onClick={() => setEditing(null)}>
                取消
              </button>
              <button
                className="btn btn-primary"
                disabled={busy === editing.id}
                onClick={() => void saveContent()}
              >
                {busy === editing.id ? "保存中…" : "保存内容"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
