// 通知偏好與語言由樂觀開關自己維護，其他 PATCH 回傳的整份 user 可能較舊，不可蓋掉
export function applyMe(user: { value: any }, r: any) {
  user.value = { ...r, notification_prefs: user.value?.notification_prefs ?? r.notification_prefs, locale: user.value?.locale ?? r.locale }
}
