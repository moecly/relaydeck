export type NotificationSupport =
  | "unsupported"
  | NotificationPermission;

export function notificationSupport(): NotificationSupport {
  if (typeof window === "undefined" || !("Notification" in window)) {
    return "unsupported";
  }
  return Notification.permission;
}

export async function requestNotifications(): Promise<NotificationSupport> {
  if (typeof window === "undefined" || !("Notification" in window)) {
    return "unsupported";
  }
  return Notification.requestPermission();
}

export function notify(title: string, body: string, tag?: string) {
  if (notificationSupport() !== "granted") return;
  try {
    new Notification(title, { body, tag });
  } catch {
    // Notifications are best-effort in browsers without a desktop backend.
  }
}
