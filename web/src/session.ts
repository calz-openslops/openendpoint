import { reactive } from 'vue'
import type { SessionUser } from './types'

const TOKEN_KEY = 'openendpoint.token'
const USER_KEY = 'openendpoint.user'

function readUser(): SessionUser | null {
  try {
    const raw = localStorage.getItem(USER_KEY)
    return raw ? (JSON.parse(raw) as SessionUser) : null
  } catch {
    return null
  }
}

export const session = reactive<{ token: string; user: SessionUser | null }>({
  token: localStorage.getItem(TOKEN_KEY) || '',
  user: readUser(),
})

export function setSession(token: string, user: SessionUser) {
  session.token = token
  session.user = user
  localStorage.setItem(TOKEN_KEY, token)
  localStorage.setItem(USER_KEY, JSON.stringify(user))
}

/** Refresh the cached profile after login or when the server reports changes. */
export function refreshUser(user: SessionUser) {
  session.user = user
  localStorage.setItem(USER_KEY, JSON.stringify(user))
}

export function clearSession() {
  session.token = ''
  session.user = null
  localStorage.removeItem(TOKEN_KEY)
  localStorage.removeItem(USER_KEY)
}

export function isAuthed() {
  return !!session.token
}

export function roleRank(role: string | undefined | null) {
  switch ((role || '').toLowerCase()) {
    case 'admin':
      return 2
    case 'normal':
    case 'operator':
      return 1
    default:
      return 0
  }
}

/** Admin: settings, users, rules, updates and destructive actions. */
export function isAdmin() {
  return roleRank(session.user?.role) >= 2
}

/** Normal/operator: triage alerts and edit endpoint metadata. */
export function canOperate() {
  return roleRank(session.user?.role) >= 1
}
