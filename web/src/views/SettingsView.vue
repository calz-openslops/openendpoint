<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { useRoute } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import { api, apiUpload, downloadBlob } from '../api'
import { onLive } from '../live'
import { toast, copyText } from '../toast'
import { confirmDialog } from '../confirm'
import { isAdmin, session } from '../session'
import { fmtBytes, fmtDuration, fmtDateTime, relative, initials, money } from '../utils'
import type { Agent, AgentVersion, User } from '../types'

type SettingsTab = 'general' | 'monitoring' | 'alerts' | 'updates' | 'deployment' | 'users' | 'logs' | 'account'

const route = useRoute()
const initialTab = (() => {
  const q = String(route.query.tab || '')
  if (isAdmin() && ['general', 'monitoring', 'alerts', 'updates', 'deployment', 'users', 'logs', 'account'].includes(q)) {
    return q as SettingsTab
  }
  return isAdmin() ? 'general' : 'account'
})()
const tab = ref<SettingsTab>(initialTab)
const admin = computed(() => isAdmin())
const loading = ref(true)
const saving = ref(false)
const testing = ref(false)
const testingUrl = ref(false)
const urlTestResult = ref<{ ok: boolean; https?: boolean; latency_ms?: number; version?: string; error?: string } | null>(null)
const proxyKind = ref<'caddy' | 'nginx' | 'cloudflare'>('caddy')
const versions = ref<AgentVersion[]>([])
const loadingVersions = ref(false)
const syncingGithub = ref(false)
const pushingBatch = ref(false)
const showManualUpload = ref(false)
const fleetAgents = ref<Agent[]>([])
const loadingFleet = ref(false)
const updateSearch = ref('')
const selectedAgentIds = ref<string[]>([])
let offLive: (() => void) | undefined
let fleetTimer: number | undefined
const uploading = ref(false)
const fileInput = ref<HTMLInputElement | null>(null)
const installOS = ref<'linux' | 'windows' | 'ad'>('linux')
const password = reactive({ current: '', next: '', confirm: '' })

// Optional 2FA (Google Authenticator / TOTP) state
const twoFaStatus = reactive<{ enabled: boolean; enabledAt: number | null; recoveryRemaining: number }>({
  enabled: false,
  enabledAt: null,
  recoveryRemaining: 0,
})
const show2FaSetup = ref(false)
const twoFaLoading = ref(false)
const twoFaSetupData = ref<{ secret: string; otpauth_uri: string; qr_svg: string; issuer: string } | null>(null)
const twoFaVerifyCode = ref('')
const twoFaRecoveryCodes = ref<string[]>([])
const show2FaDisable = ref(false)
const disable2FaForm = reactive({ password: '', code: '' })
const show2FaRegen = ref(false)
const regen2FaCode = ref('')

const users = ref<User[]>([])
const loadingUsers = ref(false)
const showUser = ref(false)
const editingUser = ref<User | null>(null)
const savingUser = ref(false)
const userForm = reactive({ username: '', password: '', role: 'normal', disabled: false })

// OpenEndpoint Server System Logs (Phase 4.5)
interface ServerLogEntry {
  seq: number
  ts: number
  level: string
  target: string
  message: string
}
const serverLogs = ref<ServerLogEntry[]>([])
const loadingServerLogs = ref(false)
const serverLogLevel = ref<'ALL' | 'ERROR' | 'WARN' | 'INFO'>('ALL')
const serverLogQuery = ref('')
const serverLogAutoRefresh = ref(true)
const serverLogMeta = reactive({
  buffered: 0,
  capacity: 2000,
  total_captured: 0,
  version: '',
  uptime_secs: 0,
  redis: '',
  counts: { error: 0, warn: 0, info: 0 },
})
let serverLogTimer: number | undefined

async function loadServerLogs(quiet = false) {
  if (!admin.value) return
  if (!quiet) loadingServerLogs.value = true
  try {
    const params = new URLSearchParams()
    if (serverLogLevel.value !== 'ALL') params.set('level', serverLogLevel.value)
    if (serverLogQuery.value.trim()) params.set('q', serverLogQuery.value.trim())
    params.set('limit', '500')
    const data = await api<any>(`/settings/logs?${params.toString()}`)
    serverLogs.value = Array.isArray(data.entries) ? data.entries : []
    serverLogMeta.buffered = data.buffered ?? 0
    serverLogMeta.capacity = data.capacity ?? 2000
    serverLogMeta.total_captured = data.total_captured ?? 0
    serverLogMeta.version = data.version ?? form.version
    serverLogMeta.uptime_secs = data.uptime_secs ?? 0
    serverLogMeta.redis = data.redis ?? ''
    serverLogMeta.counts = data.counts ?? { error: 0, warn: 0, info: 0 }
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load system logs', 'error')
  } finally {
    loadingServerLogs.value = false
  }
}

async function clearServerLogs() {
  const ok = await confirmDialog({
    title: 'Clear System Logs',
    message: 'Clear the in-memory OpenEndpoint server log buffer?',
    confirmText: 'Clear Logs',
    tone: 'warning',
  })
  if (!ok) return
  try {
    await api('/settings/logs', { method: 'DELETE' })
    toast('System log buffer cleared')
    await loadServerLogs()
  } catch (e: any) {
    toast(e?.message || 'Failed to clear logs', 'error')
  }
}

function formatServerLogsText() {
  return serverLogs.value
    .slice()
    .reverse()
    .map((e) => `${new Date(e.ts).toISOString()} [${e.level.padEnd(5)}] ${e.target}: ${e.message}`)
    .join('\n')
}

function downloadServerLogs() {
  const text = formatServerLogsText()
  if (!text) {
    toast('No log lines to export', 'error')
    return
  }
  const blob = new Blob([text + '\n'], { type: 'text/plain;charset=utf-8' })
  const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19)
  downloadBlob(blob, `openendpoint-server-${stamp}.log`)
  toast('Downloaded server log file')
}

function logLevelClass(level: string) {
  if (level === 'ERROR') return 'badge-critical'
  if (level === 'WARN') return 'badge-warning'
  return 'badge-info'
}

watch(tab, (t) => {
  clearInterval(serverLogTimer)
  serverLogTimer = undefined
  if (t === 'logs' && admin.value) {
    loadServerLogs()
    if (serverLogAutoRefresh.value) {
      serverLogTimer = window.setInterval(() => loadServerLogs(true), 5000)
    }
  }
})

watch(serverLogAutoRefresh, (on) => {
  clearInterval(serverLogTimer)
  serverLogTimer = undefined
  if (on && tab.value === 'logs' && admin.value) {
    serverLogTimer = window.setInterval(() => loadServerLogs(true), 5000)
  }
})

const form = reactive<Record<string, string>>({
  site_name: 'openendpoint',
  public_url: '',
  local_server_url: '',
  auto_migrate_agents: 'false',
  agent_auto_update: 'false',
  currency: 'USD',
  electricity_rate: '0.87',
  retention_days: '90',
  alert_cooldown_secs: '600',
  agent_interval_secs: '10',
  agent_log_interval_secs: '60',
  software_scan_interval_mins: '360',
  default_cpu_tdp_w: '125',
  default_gpu_tdp_w: '250',
  default_system_base_w: '45',
  log_tail_lines: '400',
  collect_security_logs: 'true',
  collect_error_logs: 'true',
  fps_file: '',
  telegram_enabled: 'false',
  telegram_bot_token: '',
  telegram_chat_id: '',
  telegram_min_severity: 'warning',
  enrollment_key: '',
  version: '0.1.0',
})

const upload = reactive({
  version: '0.1.0',
  platform: 'linux',
  arch: 'x86_64',
  notes: '',
  is_latest: true,
})

const origin = computed(() => (form.public_url || '').trim().replace(/\/+$/, '') || window.location.origin)
const isHttpsEndpoint = computed(() => origin.value.startsWith('https://'))
const enrollmentKey = computed(() => form.enrollment_key || '<enrollment-key>')

const proxyDomain = computed(() => {
  try {
    const raw = (form.public_url || '').trim()
    if (raw) return new URL(raw).host
  } catch {
    /* ignore */
  }
  return 'endpoint.yourdomain.com'
})

const proxySnippet = computed(() => {
  const domain = proxyDomain.value
  if (proxyKind.value === 'caddy') {
    return `${domain} {\n    reverse_proxy 127.0.0.1:10084\n}`
  }
  if (proxyKind.value === 'nginx') {
    return `server {\n    listen 443 ssl http2;\n    server_name ${domain};\n\n    ssl_certificate     /etc/letsencrypt/live/${domain}/fullchain.pem;\n    ssl_certificate_key /etc/letsencrypt/live/${domain}/privkey.pem;\n\n    client_max_body_size 128m;\n\n    location / {\n        proxy_pass http://127.0.0.1:10084;\n        proxy_http_version 1.1;\n        proxy_set_header Upgrade $http_upgrade;\n        proxy_set_header Connection "upgrade";\n        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n        proxy_set_header X-Forwarded-Proto $scheme;\n    }\n}`
  }
  return `# Cloudflare Tunnel (Zero Trust → Tunnels → Public Hostname)\n# Subdomain / Domain: ${domain}\n# Service Type: HTTP\n# Service URL:  localhost:10084`
})

const repointCommand = computed(() => {
  const local = (form.local_server_url || '').trim()
  return local
    ? `openendpoint-agent set-server ${origin.value} --local-server ${local}`
    : `openendpoint-agent set-server ${origin.value}`
})

const installCommand = computed(() => {
  const local = (form.local_server_url || '').trim()
  if (installOS.value === 'ad') {
    const localArg = local ? ` -LocalServer "${local}"` : ''
    return `# 1. Download the GPO startup script to your Domain Controller SYSVOL:\nInvoke-WebRequest "${origin.value}/download/ad-deploy.ps1" -OutFile "\\\\YOURDOMAIN\\NETLOGON\\ad-deploy-openendpoint.ps1"\n\n# 2. In Group Policy Management (gpmc.msc):\n#    Computer Configuration -> Policies -> Windows Settings -> Scripts -> Startup -> PowerShell Scripts\n#    Script Name:       \\\\YOURDOMAIN\\NETLOGON\\ad-deploy-openendpoint.ps1\n#    Script Parameters: -Server "${origin.value}"${localArg} -Key "${enrollmentKey.value}" -TagFromOU`
  }
  if (installOS.value === 'windows') {
    return `# Standalone .exe setup:\nInvoke-WebRequest "${origin.value}/download/OpenEndpoint-Agent-Setup.exe" -OutFile "$env:TEMP\\OpenEndpoint-Setup.exe"\nStart-Process "$env:TEMP\\OpenEndpoint-Setup.exe" -ArgumentList '--server "${origin.value}" --key "${enrollmentKey.value}"' -Verb RunAs\n\n# Or Enterprise MSI silent install:\nmsiexec /i OpenEndpoint-Agent-Setup.msi /qn SERVER_URL="${origin.value}" ENROLL_KEY="${enrollmentKey.value}"`
  }
  return `curl -fsSL ${origin.value}/download/install.sh | sudo sh -s -- --server ${origin.value} --key ${enrollmentKey.value}`
})

async function testPublicUrl() {
  const url = (form.public_url || '').trim()
  if (!url) {
    toast('Enter a public HTTPS URL first (e.g. https://endpoint.yourdomain.com)', 'error')
    return
  }
  testingUrl.value = true
  urlTestResult.value = null
  try {
    const res = await api<{ ok: boolean; https?: boolean; latency_ms?: number; version?: string; error?: string }>(
      '/settings/public-url/test',
      { method: 'POST', body: { url } },
    )
    urlTestResult.value = res
    if (res.ok) toast(`Connected over ${res.https ? 'HTTPS' : 'HTTP'} (${res.latency_ms} ms)`)
    else toast(res.error || 'Connection test failed', 'error')
  } catch (e: any) {
    urlTestResult.value = { ok: false, error: e?.message || 'Test failed' }
    toast(e?.message || 'Test failed', 'error')
  } finally {
    testingUrl.value = false
  }
}

const enabled = computed(() => form.telegram_enabled === 'true')

async function load() {
  loading.value = true
  try {
    const data = await api<Record<string, any>>('/settings')
    for (const key of Object.keys(form)) {
      if (data[key] !== undefined && data[key] !== null) form[key] = String(data[key])
    }
  } catch (e: any) {
    toast(e?.message || 'Failed to load settings', 'error')
  } finally {
    loading.value = false
  }
}

async function save(keys: string[], message = 'Settings saved') {
  saving.value = true
  try {
    const body: Record<string, string> = {}
    for (const key of keys) body[key] = form[key]
    await api('/settings', { method: 'PATCH', body })
    toast(message)
  } catch (e: any) {
    toast(e?.message || 'Failed to save settings', 'error')
  } finally {
    saving.value = false
  }
}

async function testTelegram() {
  testing.value = true
  try {
    await api('/settings/telegram/test', {
      method: 'POST',
      body: { bot_token: form.telegram_bot_token, chat_id: form.telegram_chat_id },
    })
    toast('Telegram test sent successfully')
  } catch (e: any) {
    toast(e?.message || 'Telegram test failed', 'error')
  } finally {
    testing.value = false
  }
}

async function rotateKey() {
  const ok = await confirmDialog({
    title: 'Rotate Enrollment Key',
    message: 'Rotate the enrollment key? New agents will need the new key, while existing connected agents remain unaffected.',
    confirmText: 'Rotate Key',
    tone: 'warning',
  })
  if (!ok) return
  try {
    const data = await api<{ enrollment_key: string }>('/settings/enrollment-key/rotate', { method: 'POST' })
    form.enrollment_key = data.enrollment_key
    toast('Enrollment key rotated')
  } catch (e: any) {
    toast(e?.message || 'Rotation failed', 'error')
  }
}

async function loadVersions() {
  loadingVersions.value = true
  try {
    const data = await api<{ versions: AgentVersion[] }>('/versions')
    versions.value = data.versions
  } catch (e: any) {
    toast(e?.message || 'Failed to load agent builds', 'error')
  } finally {
    loadingVersions.value = false
  }
}

async function loadFleetAgents(quiet = false) {
  if (!quiet) loadingFleet.value = true
  try {
    const data = await api<{ agents: Agent[] }>('/agents')
    fleetAgents.value = data.agents
    const liveIds = new Set(data.agents.map((a) => a.id))
    selectedAgentIds.value = selectedAgentIds.value.filter((id) => liveIds.has(id))
  } catch {
    /* ignore */
  } finally {
    loadingFleet.value = false
  }
}

const latestByPlatform = computed(() => {
  const map = new Map<string, AgentVersion>()
  for (const v of versions.value) {
    if (v.is_latest) map.set(`${v.platform}/${v.arch}`, v)
  }
  return map
})

const latestVersionsList = computed(() => Array.from(latestByPlatform.value.values()))

function targetBuildFor(a: Agent): AgentVersion | undefined {
  return latestByPlatform.value.get(`${a.platform}/${a.arch}`)
}

function isOutdated(a: Agent): boolean {
  const target = targetBuildFor(a)
  return Boolean(target && target.version !== a.version)
}

const filteredFleetAgents = computed(() => {
  const q = updateSearch.value.trim().toLowerCase()
  return fleetAgents.value.filter((a) => {
    if (!q) return true
    return `${a.name} ${a.hostname} ${a.os} ${a.version}`.toLowerCase().includes(q)
  })
})

const outdatedCount = computed(() => fleetAgents.value.filter((a) => !a.disabled && isOutdated(a)).length)
const allFilteredSelected = computed(
  () =>
    filteredFleetAgents.value.length > 0 &&
    filteredFleetAgents.value.every((a) => selectedAgentIds.value.includes(a.id)),
)

function toggleSelectAllFiltered() {
  if (allFilteredSelected.value) {
    selectedAgentIds.value = []
  } else {
    selectedAgentIds.value = filteredFleetAgents.value.filter((a) => !a.disabled).map((a) => a.id)
  }
}

function toggleSelectAgent(id: string) {
  if (selectedAgentIds.value.includes(id)) {
    selectedAgentIds.value = selectedAgentIds.value.filter((x) => x !== id)
  } else {
    selectedAgentIds.value = [...selectedAgentIds.value, id]
  }
}

async function syncFromGithub() {
  syncingGithub.value = true
  try {
    const res = await api<{ tag: string; synced: string[] }>('/versions/sync-github', { method: 'POST' })
    toast(`Synced ${res.tag} (${res.synced.join(', ')})`)
    await Promise.all([loadVersions(), loadFleetAgents(true)])
  } catch (e: any) {
    toast(e?.message || 'GitHub sync failed', 'error')
  } finally {
    syncingGithub.value = false
  }
}

async function pushUpdateBatch(mode: 'selected' | 'outdated' | 'all') {
  const body =
    mode === 'selected'
      ? { agent_ids: selectedAgentIds.value }
      : mode === 'outdated'
        ? { all_outdated: true }
        : { all: true }
  if (mode === 'all') {
    const ok = await confirmDialog({
      title: 'Push Update to All Devices',
      message: 'Push silent agent update/reinstall to ALL enabled devices across the fleet?',
      confirmText: 'Push to All',
      tone: 'warning',
    })
    if (!ok) return
  }
  pushingBatch.value = true
  try {
    const res = await api<{ queued: number; message: string }>('/agents/push-update-batch', {
      method: 'POST',
      body,
    })
    toast(res.message || `Update queued for ${res.queued} device(s)`)
    selectedAgentIds.value = []
    await loadFleetAgents(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to queue updates', 'error')
  } finally {
    pushingBatch.value = false
  }
}

async function pushSingleUpdate(a: Agent) {
  try {
    await api(`/agents/${a.id}/push-update`, { method: 'POST' })
    toast(`Silent update queued for ${a.name}`)
    await loadFleetAgents(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to queue update', 'error')
  }
}

async function cancelSingleUpdate(a: Agent) {
  try {
    await api(`/agents/${a.id}/push-update`, { method: 'DELETE' })
    toast(`Cancelled queued update for ${a.name}`)
    await loadFleetAgents(true)
  } catch (e: any) {
    toast(e?.message || 'Cancel failed', 'error')
  }
}

async function toggleAutoUpdate(checked: boolean) {
  form.agent_auto_update = checked ? 'true' : 'false'
  await save(['agent_auto_update'], checked ? 'Auto-update enabled for outdated devices' : 'Manual push-only update mode enabled')
}

async function submitUpload() {
  const file = fileInput.value?.files?.[0]
  if (!file) {
    toast('Choose an agent binary first', 'error')
    return
  }
  const data = new FormData()
  data.set('file', file)
  data.set('version', upload.version)
  data.set('platform', upload.platform)
  data.set('arch', upload.arch)
  data.set('notes', upload.notes)
  data.set('is_latest', upload.is_latest ? 'true' : 'false')
  uploading.value = true
  try {
    await apiUpload('/versions', data)
    toast('Agent build uploaded')
    if (fileInput.value) fileInput.value.value = ''
    upload.notes = ''
    showManualUpload.value = false
    loadVersions()
  } catch (e: any) {
    toast(e?.message || 'Upload failed', 'error')
  } finally {
    uploading.value = false
  }
}

async function deleteVersion(version: AgentVersion) {
  const ok = await confirmDialog({
    title: 'Delete Agent Build',
    message: `Delete stored package "${version.filename}"?`,
    confirmText: 'Delete',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/versions/${version.id}`, { method: 'DELETE' })
    toast('Build deleted')
    loadVersions()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

async function changePassword() {
  if (password.next.length < 8) {
    toast('New password must be at least 8 characters', 'error')
    return
  }
  if (password.next !== password.confirm) {
    toast('Passwords do not match', 'error')
    return
  }
  try {
    await api('/auth/password', {
      method: 'POST',
      body: { current_password: password.current, new_password: password.next },
    })
    toast('Password changed')
    password.current = ''
    password.next = ''
    password.confirm = ''
  } catch (e: any) {
    toast(e?.message || 'Password change failed', 'error')
  }
}

async function loadUsers() {
  if (!admin.value) return
  loadingUsers.value = true
  try {
    const data = await api<{ users: User[] }>('/users')
    users.value = data.users
  } catch (e: any) {
    toast(e?.message || 'Failed to load users', 'error')
  } finally {
    loadingUsers.value = false
  }
}

function openNewUser() {
  editingUser.value = null
  userForm.username = ''
  userForm.password = ''
  userForm.role = 'normal'
  userForm.disabled = false
  showUser.value = true
}

function openEditUser(user: User) {
  editingUser.value = user
  userForm.username = user.username
  userForm.password = ''
  userForm.role = user.role
  userForm.disabled = user.disabled
  showUser.value = true
}

async function saveUser() {
  if (!admin.value) return
  savingUser.value = true
  try {
    if (editingUser.value) {
      const body: Record<string, any> = {
        role: userForm.role,
        disabled: userForm.disabled,
      }
      if (userForm.password) body.password = userForm.password
      await api(`/users/${editingUser.value.id}`, { method: 'PATCH', body })
      toast('User updated')
    } else {
      if (!userForm.username.trim() || userForm.password.length < 8) {
        toast('Username and a password of at least 8 characters are required', 'error')
        return
      }
      await api('/users', {
        method: 'POST',
        body: {
          username: userForm.username.trim(),
          password: userForm.password,
          role: userForm.role,
        },
      })
      toast('User created')
    }
    showUser.value = false
    loadUsers()
  } catch (e: any) {
    toast(e?.message || 'Failed to save user', 'error')
  } finally {
    savingUser.value = false
  }
}

async function toggleUser(user: User) {
  if (!admin.value) return
  try {
    await api(`/users/${user.id}`, { method: 'PATCH', body: { disabled: !user.disabled } })
    toast(user.disabled ? 'Account enabled' : 'Account suspended')
    loadUsers()
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

async function deleteUser(user: User) {
  if (!admin.value) return
  const ok = await confirmDialog({
    title: 'Delete User',
    message: `Delete user "${user.username}"? Their active sessions will stop working immediately.`,
    confirmText: 'Delete User',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/users/${user.id}`, { method: 'DELETE' })
    toast('User deleted')
    loadUsers()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

async function resetUser2Fa(user: User) {
  if (!admin.value) return
  const ok = await confirmDialog({
    title: 'Reset Two-Factor Authentication',
    message: `Reset Two-Factor Authentication for "${user.username}"? They will sign in with password only until they re-enable 2FA.`,
    confirmText: 'Reset 2FA',
    tone: 'warning',
  })
  if (!ok) return
  try {
    await api(`/users/${user.id}/reset-2fa`, { method: 'POST' })
    toast(`2FA reset for ${user.username}`)
    loadUsers()
    if (user.id === session.user?.id) load2FaStatus()
  } catch (e: any) {
    toast(e?.message || 'Reset failed', 'error')
  }
}

async function load2FaStatus() {
  try {
    const me = await api<{ totp_enabled?: boolean; totp_enabled_at?: number | null; recovery_remaining?: number }>('/me')
    twoFaStatus.enabled = Boolean(me.totp_enabled)
    twoFaStatus.enabledAt = me.totp_enabled_at ?? null
    twoFaStatus.recoveryRemaining = me.recovery_remaining ?? 0
  } catch {
    /* ignore */
  }
}

async function start2FaSetup() {
  twoFaLoading.value = true
  twoFaVerifyCode.value = ''
  twoFaRecoveryCodes.value = []
  twoFaSetupData.value = null
  try {
    const res = await api<{ secret: string; otpauth_uri: string; qr_svg: string; issuer: string }>('/auth/2fa/setup', {
      method: 'POST',
    })
    twoFaSetupData.value = res
    show2FaSetup.value = true
  } catch (e: any) {
    toast(e?.message || 'Failed to start 2FA setup', 'error')
  } finally {
    twoFaLoading.value = false
  }
}

async function confirm2FaSetup() {
  const code = twoFaVerifyCode.value.trim()
  if (code.replace(/\D/g, '').length !== 6) {
    toast('Enter the 6-digit code from Google Authenticator', 'error')
    return
  }
  twoFaLoading.value = true
  try {
    const res = await api<{ ok: boolean; recovery_codes: string[] }>('/auth/2fa/verify', {
      method: 'POST',
      body: { code },
    })
    twoFaRecoveryCodes.value = res.recovery_codes || []
    toast('Two-Factor Authentication enabled!')
    await load2FaStatus()
    if (admin.value) loadUsers()
  } catch (e: any) {
    toast(e?.message || 'Invalid 6-digit code', 'error')
  } finally {
    twoFaLoading.value = false
  }
}

async function submitDisable2Fa() {
  if (!disable2FaForm.password || !disable2FaForm.code.trim()) {
    toast('Enter your current password and 6-digit code', 'error')
    return
  }
  twoFaLoading.value = true
  try {
    await api('/auth/2fa/disable', {
      method: 'POST',
      body: { password: disable2FaForm.password, code: disable2FaForm.code.trim() },
    })
    toast('Two-Factor Authentication disabled')
    show2FaDisable.value = false
    disable2FaForm.password = ''
    disable2FaForm.code = ''
    await load2FaStatus()
    if (admin.value) loadUsers()
  } catch (e: any) {
    toast(e?.message || 'Could not disable 2FA', 'error')
  } finally {
    twoFaLoading.value = false
  }
}

async function submitRegenRecovery() {
  const code = regen2FaCode.value.trim()
  if (code.replace(/\D/g, '').length !== 6) {
    toast('Enter the current 6-digit authenticator code', 'error')
    return
  }
  twoFaLoading.value = true
  try {
    const res = await api<{ ok: boolean; recovery_codes: string[] }>('/auth/2fa/recovery/regenerate', {
      method: 'POST',
      body: { code },
    })
    twoFaRecoveryCodes.value = res.recovery_codes || []
    regen2FaCode.value = ''
    show2FaRegen.value = false
    show2FaSetup.value = true
    toast('New recovery codes generated')
    await load2FaStatus()
  } catch (e: any) {
    toast(e?.message || 'Failed to regenerate recovery codes', 'error')
  } finally {
    twoFaLoading.value = false
  }
}

function roleLabel(role: string) {
  if (role === 'admin') return 'Administrator'
  if (role === 'normal' || role === 'operator') return 'Operator'
  return 'Guest'
}

onMounted(() => {
  load2FaStatus()
  if (admin.value) {
    load()
    loadVersions()
    loadFleetAgents()
    loadUsers()
    if (tab.value === 'logs') {
      loadServerLogs()
      if (serverLogAutoRefresh.value) {
        serverLogTimer = window.setInterval(() => loadServerLogs(true), 5000)
      }
    }
    offLive = onLive((event) => {
      if (['agent_seen', 'agent_updated', 'update_status', 'agent_enrolled', 'agent_deleted'].includes(event.type)) {
        clearTimeout(fleetTimer)
        fleetTimer = window.setTimeout(() => loadFleetAgents(true), 900)
      } else if (event.type === 'versions_changed') {
        loadVersions()
      } else if (event.type === 'users_changed') {
        loadUsers()
      }
    })
  } else {
    loading.value = false
  }
})

onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(fleetTimer)
  clearInterval(serverLogTimer)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Settings</h1>
        <p class="page-sub">Platform configuration, monitoring defaults, integrations, agent builds and deployment.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="admin ? load() : undefined"><Icon name="refresh" :size="15" /> Reload</button>
        <button v-if="admin" class="btn btn-primary" :disabled="saving" @click="save(Object.keys(form).filter((k) => !['enrollment_key', 'version', 'telegram_bot_token'].includes(k)))">{{ saving ? 'Saving…' : 'Save all settings' }}</button>
      </div>
    </div>

    <div class="tabs">
      <template v-if="admin">
        <button class="tab" :class="{ active: tab === 'general' }" @click="tab = 'general'">General</button>
        <button class="tab" :class="{ active: tab === 'monitoring' }" @click="tab = 'monitoring'">Monitoring</button>
        <button class="tab" :class="{ active: tab === 'alerts' }" @click="tab = 'alerts'">Alerts &amp; Telegram</button>
        <button class="tab" :class="{ active: tab === 'updates' }" @click="tab = 'updates'">Agent updates</button>
        <button class="tab" :class="{ active: tab === 'deployment' }" @click="tab = 'deployment'">Deployment</button>
        <button class="tab" :class="{ active: tab === 'users' }" @click="tab = 'users'">Users</button>
        <button class="tab" :class="{ active: tab === 'logs' }" @click="tab = 'logs'">
          System Logs
          <span v-if="serverLogMeta.counts.error > 0" class="badge badge-critical" style="margin-left: 6px; padding: 0 5px; font-size: 10px">{{ serverLogMeta.counts.error }}</span>
        </button>
      </template>
      <button class="tab" :class="{ active: tab === 'account' }" @click="tab = 'account'">Account</button>
    </div>

    <div v-if="loading" class="loading-page"><span class="spinner" style="width: 26px; height: 26px"></span> Loading settings…</div>

    <template v-else>
      <div v-if="tab === 'general'" class="grid cols-3">
        <div class="card span-2">
          <div class="card-head"><div><h3 class="card-title">Instance</h3><p class="card-sub">Branding and energy cost configuration</p></div></div>
          <div class="card-body form-grid">
            <div class="form-row">
              <div class="field"><label class="label">Site name</label><input v-model="form.site_name" class="input" /></div>
              <div class="field">
                <label class="label">Electricity currency</label>
                <select v-model="form.currency" class="select"><option value="USD">USD — US dollar ($)</option><option value="KHR">KHR — Khmer Riel (៛)</option><option value="EUR">EUR — Euro (€)</option><option value="GBP">GBP — Pound sterling (£)</option><option value="JPY">JPY — Yen (¥)</option><option value="CAD">CAD — Canadian dollar (C$)</option><option value="AUD">AUD — Australian dollar (A$)</option></select>
                <div class="faint" style="font-size: 11px">Used for energy &amp; power cost reports. Inventory device prices are always in USD ($).</div>
              </div>
            </div>
            <div class="form-row">
              <div class="field"><label class="label">Electricity rate ({{ form.currency }} per kWh)</label><input v-model="form.electricity_rate" class="input" type="number" step="0.0001" min="0" /><div class="faint" style="font-size: 11px">Applied to every dashboard and report cost calculation.</div></div>
              <div class="field"><label class="label">Metric retention (days)</label><input v-model="form.retention_days" class="input" type="number" min="1" max="3650" /><div class="faint" style="font-size: 11px">Older metrics and logs are deleted automatically.</div></div>
            </div>
            <div class="field"><label class="label">Default alert cooldown (seconds)</label><input v-model="form.alert_cooldown_secs" class="input" type="number" min="10" max="86400" /><div class="faint" style="font-size: 11px">Baseline for new rules; each rule can override it.</div></div>
            <div class="inline between" style="margin-top: 6px"><span class="faint" style="font-size: 12px">Server version v{{ form.version }}</span><button class="btn btn-primary" :disabled="saving" @click="save(['site_name', 'currency', 'electricity_rate', 'retention_days', 'alert_cooldown_secs'])">Save general</button></div>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Cost preview</h3><p class="card-sub">At the configured rate</p></div></div>
          <div class="card-body">
            <div class="legend-list">
              <div class="legend-row"><span>100 Wh</span><strong>{{ money(Number(form.electricity_rate) * 0.1, form.currency) }}</strong></div>
              <div class="legend-row"><span>1 kWh</span><strong>{{ money(Number(form.electricity_rate) * 1, form.currency) }}</strong></div>
              <div class="legend-row"><span>10 kWh</span><strong>{{ money(Number(form.electricity_rate) * 10, form.currency) }}</strong></div>
              <div class="legend-row"><span>100 kWh</span><strong>{{ money(Number(form.electricity_rate) * 100, form.currency) }}</strong></div>
              <div class="legend-row"><span>1 MWh</span><strong>{{ money(Number(form.electricity_rate) * 1000, form.currency) }}</strong></div>
            </div>
            <div class="divider"></div>
            <p class="auth-note">Example: at {{ money(Number(form.electricity_rate), form.currency) }} per kWh, a 250 W machine running continuously for 30 days consumes 180 kWh and costs {{ money(Number(form.electricity_rate) * 180, form.currency) }}.</p>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'monitoring'" class="grid cols-3">
        <div class="card span-2">
          <div class="card-head"><div><h3 class="card-title">Agent collection defaults</h3><p class="card-sub">Pushed to agents on every check-in; changes take effect without reinstall.</p></div></div>
          <div class="card-body form-grid">
            <div class="form-row">
              <div class="field"><label class="label">Metrics interval (seconds)</label><input v-model="form.agent_interval_secs" class="input" type="number" min="2" max="3600" /><div class="faint" style="font-size: 11px">Default 10 s. Lower means more data and more disk.</div></div>
              <div class="field"><label class="label">Log collection interval (seconds)</label><input v-model="form.agent_log_interval_secs" class="input" type="number" min="10" max="3600" /></div>
            </div>
            <div class="form-row-3">
              <div class="field"><label class="label">CPU TDP (W)</label><input v-model="form.default_cpu_tdp_w" class="input" type="number" step="0.1" /><div class="faint" style="font-size: 11px">Fallback estimate when RAPL is absent.</div></div>
              <div class="field"><label class="label">GPU TDP (W)</label><input v-model="form.default_gpu_tdp_w" class="input" type="number" step="0.1" /><div class="faint" style="font-size: 11px">Fallback when no GPU power sensor.</div></div>
              <div class="field"><label class="label">System base (W)</label><input v-model="form.default_system_base_w" class="input" type="number" step="0.1" /><div class="faint" style="font-size: 11px">Motherboard, RAM, disks, fans.</div></div>
            </div>
            <div class="form-row">
              <div class="field"><label class="label">Log tail lines on install</label><input v-model="form.log_tail_lines" class="input" type="number" min="50" max="5000" /></div>
              <div class="field"><label class="label">FPS overlay file (optional override)</label><input v-model="form.fps_file" class="input" placeholder="Leave blank for automatic zero-overlay Windows ETW FPS capture" /><div class="faint" style="font-size: 11px">Windows agents automatically capture gaming FPS via native ETW with no overlay. Optionally point to a JSON file (avg, max, low1) to override.</div></div>
            </div>
            <div class="form-row">
              <div class="field"><label class="label">Collect security logs</label><select v-model="form.collect_security_logs" class="select"><option value="true">Enabled</option><option value="false">Disabled</option></select></div>
              <div class="field"><label class="label">Collect error logs</label><select v-model="form.collect_error_logs" class="select"><option value="true">Enabled</option><option value="false">Disabled</option></select></div>
            </div>
            <div class="field">
              <label class="label">Installed software scan schedule</label>
              <select v-model="form.software_scan_interval_mins" class="select">
                <option value="0">Manual only (scan on demand from Tool 4)</option>
                <option value="60">Every 1 hour</option>
                <option value="180">Every 3 hours</option>
                <option value="360">Every 6 hours (Recommended)</option>
                <option value="720">Every 12 hours</option>
                <option value="1440">Every 24 hours</option>
              </select>
              <div class="faint" style="font-size: 11px">Agents scan main applications using native OS APIs (&lt;5 ms, no PowerShell) and automatically defer scans while gaming is active.</div>
            </div>
            <div class="inline between" style="margin-top: 6px"><span class="faint" style="font-size: 12px">Agents apply these values on their next ingest.</span><button class="btn btn-primary" :disabled="saving" @click="save(['agent_interval_secs', 'agent_log_interval_secs', 'software_scan_interval_mins', 'default_cpu_tdp_w', 'default_gpu_tdp_w', 'default_system_base_w', 'log_tail_lines', 'fps_file', 'collect_security_logs', 'collect_error_logs'], 'Monitoring defaults saved')">Save monitoring</button></div>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Power sources</h3><p class="card-sub">How OpenEndpoint measures wattage</p></div></div>
          <div class="card-body">
            <div class="legend-list">
              <div class="legend-row"><span class="badge badge-good">RAPL</span><strong>Intel / AMD CPU</strong></div>
              <div class="legend-row"><span class="badge badge-good">nvidia-smi</span><strong>NVIDIA GPU</strong></div>
              <div class="legend-row"><span class="badge badge-good">sysfs</span><strong>AMD GPU</strong></div>
              <div class="legend-row"><span class="badge badge-neutral">estimate</span><strong>TDP fallback</strong></div>
            </div>
            <p class="auth-note mt">Linux RAPL requires the service to run as root. On Windows, install NVIDIA drivers so <code>nvidia-smi</code> is on PATH. Estimates use the values on the left and are labelled in each sample.</p>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'alerts'" class="grid cols-3">
        <div class="card span-2">
          <div class="card-head"><div><h3 class="card-title">Telegram integration</h3><p class="card-sub">Instant push notifications for threshold breaches and security events.</p></div><div class="card-actions"><span class="badge" :class="enabled ? 'badge-good' : 'badge-neutral'">{{ enabled ? 'enabled' : 'disabled' }}</span></div></div>
          <div class="card-body form-grid">
            <div class="form-row">
              <div class="field"><label class="label">Integration</label><select v-model="form.telegram_enabled" class="select"><option value="true">Enabled</option><option value="false">Disabled</option></select></div>
              <div class="field"><label class="label">Minimum severity</label><select v-model="form.telegram_min_severity" class="select"><option value="info">Info</option><option value="warning">Warning</option><option value="error">Error</option><option value="critical">Critical</option><option value="security">Security</option></select></div>
            </div>
            <div class="field"><label class="label">Bot token</label><input v-model="form.telegram_bot_token" class="input mono" placeholder="123456789:AA…" autocomplete="off" /><div class="faint" style="font-size: 11px">Create a bot with @BotFather. Tokens are stored server-side and masked in this UI.</div></div>
            <div class="field"><label class="label">Chat ID</label><input v-model="form.telegram_chat_id" class="input mono" placeholder="-1001234567890" /><div class="faint" style="font-size: 11px">Send a message to the bot, then read <code>getUpdates</code> to find the chat id.</div></div>
            <div class="inline between" style="margin-top: 6px">
              <button class="btn" :disabled="testing" @click="testTelegram"><span v-if="testing" class="spinner"></span><Icon v-else name="send" :size="15" /> Send test message</button>
              <button class="btn btn-primary" :disabled="saving" @click="save(['telegram_enabled', 'telegram_bot_token', 'telegram_chat_id', 'telegram_min_severity'], 'Telegram settings saved')">Save Telegram</button>
            </div>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Notification policy</h3><p class="card-sub">Per-rule delivery</p></div></div>
          <div class="card-body">
            <p class="auth-note" style="margin-top: 0">Manage all alert rules, per-tool toggles, global pause switch, and channels directly in <strong>Tool 5 · Alerting</strong>.</p>
            <div class="divider"></div>
            <div class="kv">
              <dt>Default cooldown</dt><dd>{{ form.alert_cooldown_secs }} s</dd>
              <dt>Security rule</dt><dd>Suspicious log heuristic</dd>
              <dt>Offline rule</dt><dd>Silence threshold</dd>
            </div>
            <div class="divider"></div>
            <p class="auth-note">Telegram failures are logged in <code>notification_log</code> and never block ingestion.</p>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'updates'" class="form-grid" style="gap: 16px">
        <!-- 1-Click Release & Rollout Header -->
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">One-Click Silent Agent Updates</h3>
              <p class="card-sub">Push the latest verified build silently to selected devices or your entire fleet. Agents download, verify SHA-256, replace themselves, and restart automatically.</p>
            </div>
            <div class="card-actions">
              <button class="btn" :disabled="syncingGithub" @click="syncFromGithub">
                <span v-if="syncingGithub" class="spinner"></span>
                <Icon v-else name="download" :size="15" />
                {{ syncingGithub ? 'Syncing GitHub…' : 'Sync Latest from GitHub' }}
              </button>
              <button class="btn" @click="showManualUpload = true">
                <Icon name="upload" :size="15" /> Manual Upload
              </button>
            </div>
          </div>
          <div class="card-body between wrap" style="gap: 12px">
            <div class="inline wrap" style="gap: 8px">
              <span class="faint" style="font-size: 12px">Ready on server:</span>
              <span v-for="v in latestVersionsList" :key="v.id" class="badge badge-good">
                <Icon :name="v.platform === 'windows' ? 'monitor' : 'servers'" :size="12" />
                {{ v.platform }}/{{ v.arch }} · v{{ v.version }}
              </span>
              <span v-if="!latestVersionsList.length" class="badge badge-warning">No builds synced yet — click Sync Latest from GitHub</span>
            </div>
            <label class="check" style="margin: 0">
              <input
                type="checkbox"
                :checked="form.agent_auto_update === 'true'"
                @change="toggleAutoUpdate(($event.target as HTMLInputElement).checked)"
              />
              <span style="font-size: 12.5px">Auto-update outdated devices on check-in</span>
            </label>
          </div>
        </div>

        <!-- Fleet Devices Update Table (Select 1, Several, or Update All Outdated) -->
        <div class="card flush">
          <div class="card-head" style="padding-bottom: 12px">
            <div class="toolbar" style="width: 100%">
              <div class="search-box" style="max-width: 280px">
                <Icon name="search" />
                <input v-model="updateSearch" class="input" placeholder="Search devices…" />
              </div>

              <button
                class="btn btn-primary"
                :disabled="pushingBatch || outdatedCount === 0"
                @click="pushUpdateBatch('outdated')"
              >
                <span v-if="pushingBatch" class="spinner"></span>
                <Icon v-else name="upload" :size="14" />
                Update All Outdated ({{ outdatedCount }})
              </button>

              <button
                class="btn"
                :disabled="pushingBatch || selectedAgentIds.length === 0"
                @click="pushUpdateBatch('selected')"
              >
                Update Selected ({{ selectedAgentIds.length }})
              </button>

              <button
                class="btn"
                :disabled="pushingBatch || !fleetAgents.length"
                @click="pushUpdateBatch('all')"
              >
                Push to All
              </button>

              <button class="btn btn-sm" style="margin-left: auto" @click="loadFleetAgents(false)">
                <Icon name="refresh" :size="14" /> Refresh
              </button>
            </div>
          </div>

          <div class="table-wrap">
            <table class="data">
              <thead>
                <tr>
                  <th style="width: 38px">
                    <input type="checkbox" :checked="allFilteredSelected" @change="toggleSelectAllFiltered" />
                  </th>
                  <th>Device</th>
                  <th>Platform</th>
                  <th>Installed</th>
                  <th>Latest Build</th>
                  <th>Update Status</th>
                  <th class="right">Action</th>
                </tr>
              </thead>
              <tbody>
                <tr v-if="loadingFleet"><td colspan="7"><div class="empty"><span class="spinner"></span> Loading fleet…</div></td></tr>
                <tr v-else-if="!filteredFleetAgents.length"><td colspan="7"><div class="empty"><Icon name="servers" /> No devices enrolled yet.</div></td></tr>
                <tr v-for="a in filteredFleetAgents" :key="a.id">
                  <td>
                    <input
                      type="checkbox"
                      :disabled="a.disabled"
                      :checked="selectedAgentIds.includes(a.id)"
                      @change="toggleSelectAgent(a.id)"
                    />
                  </td>
                  <td>
                    <div class="inline" style="gap: 8px">
                      <span class="status-dot" :class="{ online: a.online && !a.disabled }"></span>
                      <div>
                        <div class="cell-main">{{ a.name }}</div>
                        <div class="cell-sub">{{ a.hostname }} · {{ a.online ? 'online' : `offline (${relative(a.last_seen)})` }}</div>
                      </div>
                    </div>
                  </td>
                  <td><span class="badge badge-neutral">{{ a.platform }} / {{ a.arch }}</span></td>
                  <td class="mono" style="font-weight: 600">v{{ a.version }}</td>
                  <td class="mono faint">{{ targetBuildFor(a) ? `v${targetBuildFor(a)!.version}` : '—' }}</td>
                  <td>
                    <div class="inline wrap" style="gap: 6px">
                      <span v-if="a.pending_update" class="badge badge-info">
                        Updating silently on next check-in…
                      </span>
                      <span v-else-if="isOutdated(a)" class="badge badge-warning">
                        Update available
                      </span>
                      <span v-else class="badge badge-good">
                        Up to date
                      </span>
                      <span
                        v-if="a.update_status && !a.pending_update"
                        class="faint"
                        style="font-size: 11px"
                        :title="a.update_status.message"
                      >
                        {{ a.update_status.success ? `✓ v${a.update_status.from_version} → v${a.update_status.to_version}` : `✗ ${a.update_status.message}` }}
                      </span>
                    </div>
                  </td>
                  <td class="right">
                    <div class="inline" style="justify-content: flex-end; gap: 6px">
                      <button v-if="a.pending_update" class="btn btn-sm" @click="cancelSingleUpdate(a)">Cancel</button>
                      <button
                        v-else
                        class="btn btn-sm"
                        :class="{ 'btn-primary': isOutdated(a) }"
                        :disabled="a.disabled || !targetBuildFor(a)"
                        @click="pushSingleUpdate(a)"
                      >
                        <Icon name="upload" :size="13" />
                        {{ isOutdated(a) ? 'Update Now' : 'Reinstall' }}
                      </button>
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>

        <!-- Compact Stored Builds List -->
        <div class="card flush">
          <div class="card-head" style="padding-bottom: 10px">
            <div><h3 class="card-title">Stored Agent Packages</h3><p class="card-sub">Automatically seeded from server releases or GitHub sync.</p></div>
            <div class="card-actions"><button class="btn btn-sm" @click="loadVersions"><Icon name="refresh" :size="14" /> Refresh</button></div>
          </div>
          <div class="table-wrap">
            <table class="data">
              <thead><tr><th>Version</th><th>Platform</th><th>File</th><th>Size</th><th>Status</th><th>Updated</th><th></th></tr></thead>
              <tbody>
                <tr v-if="loadingVersions"><td colspan="7"><div class="empty"><span class="spinner"></span> Loading…</div></td></tr>
                <tr v-else-if="!versions.length"><td colspan="7"><div class="empty"><Icon name="upload" /> No agent packages yet.</div></td></tr>
                <tr v-for="v in versions" :key="v.id">
                  <td class="mono" style="font-weight: 700">v{{ v.version }}</td>
                  <td><span class="badge badge-neutral">{{ v.platform }} / {{ v.arch }}</span></td>
                  <td class="mono faint" style="font-size: 11px">{{ v.filename }}</td>
                  <td class="num">{{ fmtBytes(v.size) }}</td>
                  <td><span class="badge" :class="v.is_latest ? 'badge-good' : 'badge-neutral'">{{ v.is_latest ? 'latest' : 'archived' }}</span></td>
                  <td class="nowrap faint" style="font-size: 11px">{{ relative(v.created_at) }}</td>
                  <td><div class="cell-actions"><button class="btn btn-icon btn-sm" title="Copy SHA-256" @click="copyText(v.sha256)"><Icon name="copy" :size="13" /></button><button class="btn btn-icon btn-sm btn-danger" title="Delete" @click="deleteVersion(v)"><Icon name="trash" :size="13" /></button></div></td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'deployment'" class="form-grid" style="gap: 16px">
        <!-- HTTPS Endpoint Pointing & Reverse Proxy Card -->
        <div class="grid cols-3">
          <div class="card span-2">
            <div class="card-head">
              <div>
                <h3 class="card-title">HTTPS Public Endpoint Pointing</h3>
                <p class="card-sub">Point agents to your HTTPS reverse-proxy subdomain (Caddy, Nginx, or Cloudflare Tunnel) so devices connect securely from anywhere on the internet.</p>
              </div>
              <div class="card-actions">
                <span class="badge" :class="isHttpsEndpoint ? 'badge-good' : 'badge-warning'">
                  <Icon :name="isHttpsEndpoint ? 'lock' : 'alert'" :size="12" />
                  {{ isHttpsEndpoint ? 'HTTPS · Internet-ready' : 'HTTP · Local LAN' }}
                </span>
              </div>
            </div>
            <div class="card-body form-grid">
              <div class="field">
                <label class="label">Public Endpoint URL</label>
                <div class="inline">
                  <input
                    v-model="form.public_url"
                    class="input mono"
                    placeholder="https://endpoint.yourdomain.com"
                    @input="urlTestResult = null"
                  />
                  <button class="btn" :disabled="testingUrl || !form.public_url.trim()" @click="testPublicUrl">
                    <span v-if="testingUrl" class="spinner"></span>
                    <Icon v-else name="activity" :size="14" />
                    Test HTTPS
                  </button>
                  <button
                    class="btn btn-primary"
                    :disabled="saving"
                    @click="save(['public_url', 'local_server_url', 'auto_migrate_agents'], 'Endpoint routing settings saved')"
                  >
                    Save
                  </button>
                </div>
                <div class="faint" style="font-size: 11.5px; margin-top: 4px">
                  Leave empty to use the browser's current URL (<code>{{ origin }}</code>). When set, all install scripts and deploy commands use this URL automatically.
                </div>
              </div>

              <div class="field">
                <label class="label">Local LAN Server URL (optional smart failover)</label>
                <input
                  v-model="form.local_server_url"
                  class="input mono"
                  placeholder="http://192.168.1.50:10084"
                />
                <div class="faint" style="font-size: 11.5px; margin-top: 4px">
                  Zero-overhead dual-route failover: when on the local network, agents connect directly via LAN IP; if the local IP is unreachable (e.g. laptop off-site), agents instantly switch to the HTTPS URL above and only re-check LAN once every 5 minutes (paused while gaming).
                </div>
              </div>

              <div v-if="urlTestResult" class="mini-stat" :style="{ borderColor: urlTestResult.ok ? 'var(--good)' : 'var(--crit)' }">
                <div v-if="urlTestResult.ok" style="color: var(--good); font-weight: 600; font-size: 12.5px">
                  ✓ Reachable over {{ urlTestResult.https ? 'HTTPS (valid TLS)' : 'HTTP' }} · {{ urlTestResult.latency_ms }} ms · openendpoint v{{ urlTestResult.version }}
                </div>
                <div v-else style="color: var(--crit); font-size: 12.5px">
                  ✗ {{ urlTestResult.error }}
                </div>
              </div>

              <label class="check" style="margin-top: 2px">
                <input
                  type="checkbox"
                  :checked="form.auto_migrate_agents === 'true'"
                  @change="form.auto_migrate_agents = ($event.target as HTMLInputElement).checked ? 'true' : 'false'"
                />
                <span>
                  <strong>Auto-point existing online agents</strong> to this URL
                  <span class="faint">(each agent verifies <code>/api/health</code> over HTTPS first before switching, so no machine is ever stranded)</span>
                </span>
              </label>

              <div v-if="form.public_url.trim()" class="field" style="margin-top: 2px">
                <label class="label">Or repoint an existing machine manually</label>
                <div class="code-block">{{ repointCommand }}<button class="copy-btn" @click="copyText(repointCommand)"><Icon name="copy" :size="14" /></button></div>
              </div>
            </div>
          </div>

          <div class="card">
            <div class="card-head">
              <div>
                <h3 class="card-title">Reverse proxy setup</h3>
                <p class="card-sub">Ready-to-paste HTTPS config</p>
              </div>
            </div>
            <div class="card-body">
              <div class="range-pills mb">
                <button class="range-pill" :class="{ active: proxyKind === 'caddy' }" @click="proxyKind = 'caddy'">Caddy</button>
                <button class="range-pill" :class="{ active: proxyKind === 'nginx' }" @click="proxyKind = 'nginx'">Nginx</button>
                <button class="range-pill" :class="{ active: proxyKind === 'cloudflare' }" @click="proxyKind = 'cloudflare'">Cloudflare</button>
              </div>
              <div class="code-block" style="font-size: 11px">{{ proxySnippet }}<button class="copy-btn" @click="copyText(proxySnippet)"><Icon name="copy" :size="13" /></button></div>
              <p class="auth-note mt" style="margin-bottom: 0">
                <template v-if="proxyKind === 'caddy'">Caddy provisions automatic Let's Encrypt HTTPS certificates and forwards WebSockets and client IP headers out of the box.</template>
                <template v-else-if="proxyKind === 'nginx'">Ensure <code>X-Forwarded-Proto</code> and <code>X-Forwarded-For</code> are passed so real client IPs and WebSockets work.</template>
                <template v-else>No open ports required. Cloudflare automatically terminates HTTPS and passes real client IPs via <code>CF-Connecting-IP</code>.</template>
              </p>
            </div>
          </div>
        </div>

        <div class="grid cols-3">
          <div class="card span-2">
            <div class="card-head"><div><h3 class="card-title">Enroll a new agent</h3><p class="card-sub">The one-time enrollment key authorizes a machine to join the fleet at <code>{{ origin }}</code>.</p></div></div>
            <div class="card-body">
              <div class="field mb">
                <label class="label">Enrollment key</label>
                <div class="inline">
                  <input class="input mono" :value="form.enrollment_key" readonly />
                  <button class="btn btn-icon" title="Copy key" @click="copyText(form.enrollment_key)"><Icon name="copy" :size="15" /></button>
                  <button class="btn" @click="rotateKey"><Icon name="refresh" :size="15" /> Rotate</button>
                </div>
              </div>
              <div class="range-pills mb">
                <button class="range-pill" :class="{ active: installOS === 'linux' }" @click="installOS = 'linux'">Linux</button>
                <button class="range-pill" :class="{ active: installOS === 'windows' }" @click="installOS = 'windows'">Windows (.exe / .msi)</button>
                <button class="range-pill" :class="{ active: installOS === 'ad' }" @click="installOS = 'ad'">Active Directory (GPO)</button>
              </div>
              <div class="code-block">{{ installCommand }}<button class="copy-btn" @click="copyText(installCommand)"><Icon name="copy" :size="14" /></button></div>
              <div class="grid cols-2 mt">
                <div class="mini-stat"><div class="k">Linux installer</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/install.sh</div></div>
                <div class="mini-stat"><div class="k">Windows Setup (.exe)</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/OpenEndpoint-Agent-Setup.exe</div></div>
                <div class="mini-stat"><div class="k">Windows Enterprise (.msi)</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/OpenEndpoint-Agent-Setup.msi</div></div>
                <div class="mini-stat"><div class="k">Active Directory GPO script</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/ad-deploy.ps1</div></div>
                <div class="mini-stat"><div class="k">Debian package (.deb)</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/openendpoint-agent.deb</div></div>
                <div class="mini-stat"><div class="k">PowerShell script</div><div class="mono" style="font-size: 11px; word-break: break-all">{{ origin }}/download/install.ps1</div></div>
              </div>
            </div>
          </div>
          <div class="card">
            <div class="card-head"><div><h3 class="card-title">Fleet operations</h3><p class="card-sub">Zero-reinstall updates</p></div></div>
            <div class="card-body">
              <ol style="padding-left: 18px; margin: 0; color: var(--muted); font-size: 12.5px; line-height: 1.9">
                <li>Point your subdomain to port <code>10084</code> via Caddy/Nginx.</li>
                <li>Save &amp; test the HTTPS URL above.</li>
                <li>Agents verify TLS via built-in Mozilla root CAs (or <code>--ca-cert</code>).</li>
                <li>Use <strong>Push update</strong> on any agent to upgrade over HTTPS.</li>
              </ol>
              <div class="divider"></div>
              <p class="auth-note">Rotation invalidates the old enrollment key for <em>new</em> machines only. Existing agent keys are unaffected.</p>
            </div>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'logs'" class="form-grid" style="gap: 16px">
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">OpenEndpoint Server Logs</h3>
              <p class="card-sub">
                Live in-memory diagnostic logs from the server container (v{{ serverLogMeta.version || form.version }} · uptime {{ fmtDuration(serverLogMeta.uptime_secs) }} · Redis {{ serverLogMeta.redis || 'ok' }}). Sensitive credentials are automatically redacted.
              </p>
            </div>
            <div class="card-actions inline wrap" style="gap: 8px">
              <label class="check" style="margin: 0; font-size: 12px">
                <input v-model="serverLogAutoRefresh" type="checkbox" />
                <span>Auto-refresh (5s)</span>
              </label>
              <button class="btn btn-sm" :disabled="loadingServerLogs" @click="loadServerLogs()">
                <Icon name="refresh" :size="14" :class="loadingServerLogs ? 'spinner' : ''" /> Refresh
              </button>
              <button class="btn btn-sm" :disabled="!serverLogs.length" @click="copyText(formatServerLogsText())">
                <Icon name="copy" :size="14" /> Copy
              </button>
              <button class="btn btn-sm" :disabled="!serverLogs.length" @click="downloadServerLogs">
                <Icon name="download" :size="14" /> Download .log
              </button>
              <button class="btn btn-sm btn-danger" :disabled="!serverLogs.length" @click="clearServerLogs">
                <Icon name="trash" :size="14" /> Clear
              </button>
            </div>
          </div>

          <div class="card-body">
            <div class="between wrap mb" style="gap: 10px">
              <div class="range-pills">
                <button
                  class="range-pill"
                  :class="{ active: serverLogLevel === 'ALL' }"
                  @click="serverLogLevel = 'ALL'; loadServerLogs()"
                >All ({{ serverLogMeta.buffered }})</button>
                <button
                  class="range-pill"
                  :class="{ active: serverLogLevel === 'ERROR' }"
                  @click="serverLogLevel = 'ERROR'; loadServerLogs()"
                >Errors ({{ serverLogMeta.counts.error }})</button>
                <button
                  class="range-pill"
                  :class="{ active: serverLogLevel === 'WARN' }"
                  @click="serverLogLevel = 'WARN'; loadServerLogs()"
                >Warn+ ({{ serverLogMeta.counts.warn + serverLogMeta.counts.error }})</button>
                <button
                  class="range-pill"
                  :class="{ active: serverLogLevel === 'INFO' }"
                  @click="serverLogLevel = 'INFO'; loadServerLogs()"
                >Info ({{ serverLogMeta.counts.info }})</button>
              </div>
              <div class="inline" style="gap: 8px; flex: 1; max-width: 380px">
                <input
                  v-model="serverLogQuery"
                  class="input"
                  placeholder="Filter by module, agent, or error text…"
                  @keyup.enter="loadServerLogs()"
                />
                <button class="btn btn-sm" @click="loadServerLogs()">Filter</button>
              </div>
            </div>

            <div class="faint mono" style="font-size: 11px; margin-bottom: 10px">
              Showing {{ serverLogs.length }} of {{ serverLogMeta.buffered }} buffered entries (ring capacity {{ serverLogMeta.capacity }}, {{ serverLogMeta.total_captured }} total since start) · newest first
            </div>

            <div
              style="max-height: 540px; overflow: auto; border: 1px solid var(--line); border-radius: 10px; background: var(--surface-2); font-family: var(--font-mono); font-size: 12px"
            >
              <div v-if="loadingServerLogs && !serverLogs.length" class="empty" style="padding: 40px">
                <span class="spinner"></span> Loading system logs…
              </div>
              <div v-else-if="!serverLogs.length" class="empty" style="padding: 40px">
                No matching log entries.
              </div>
              <div
                v-for="entry in serverLogs"
                :key="entry.seq"
                style="display: grid; grid-template-columns: 155px 68px 210px 1fr; gap: 10px; padding: 7px 12px; border-bottom: 1px solid var(--line); align-items: baseline"
              >
                <span class="faint" style="font-size: 11px; white-space: nowrap">{{ fmtDateTime(entry.ts) }}</span>
                <span>
                  <span class="badge" :class="logLevelClass(entry.level)" style="font-size: 10px; padding: 1px 6px">{{ entry.level }}</span>
                </span>
                <span class="faint truncate" :title="entry.target" style="font-size: 11px">{{ entry.target }}</span>
                <span style="word-break: break-word; color: var(--text)">{{ entry.message }}</span>
              </div>
            </div>
          </div>
        </div>
      </div>

      <div v-else-if="tab === 'users'" class="grid cols-4">
        <div class="card span-3 flush">
          <div class="card-head" style="padding-bottom: 12px">
            <div><h3 class="card-title">Users</h3><p class="card-sub">Administrators configure the instance, operators triage alerts, guests can only read.</p></div>
            <div class="card-actions"><button class="btn btn-sm btn-primary" @click="openNewUser"><Icon name="plus" :size="14" /> Add user</button></div>
          </div>
          <div class="table-wrap">
            <table class="data">
              <thead><tr><th>User</th><th>Role</th><th>2FA</th><th>Status</th><th>Created</th><th>Last sign-in</th><th></th></tr></thead>
              <tbody>
                <tr v-if="loadingUsers"><td colspan="7"><div class="empty"><span class="spinner"></span> Loading users…</div></td></tr>
                <tr v-else-if="!users.length"><td colspan="7"><div class="empty"><Icon name="user" /> No users yet.</div></td></tr>
                <tr v-for="u in users" :key="u.id">
                  <td>
                    <div class="inline" style="gap: 9px">
                      <span class="agent-avatar" style="width: 26px; height: 26px; font-size: 10px">{{ initials(u.username) }}</span>
                      <div><div class="cell-main">{{ u.username }}</div><div class="cell-sub">{{ u.id === session.user?.id ? 'you' : roleLabel(u.role) }}</div></div>
                    </div>
                  </td>
                  <td><span class="badge" :class="u.role === 'admin' ? 'badge-good' : u.role === 'guest' ? 'badge-neutral' : 'badge-warning'">{{ roleLabel(u.role) }}</span></td>
                  <td>
                    <span class="badge" :class="u.totp_enabled ? 'badge-good' : 'badge-neutral'">
                      {{ u.totp_enabled ? '2FA On' : 'Off' }}
                    </span>
                  </td>
                  <td><span class="badge" :class="u.disabled ? 'badge-critical' : 'badge-good'">{{ u.disabled ? 'suspended' : 'active' }}</span></td>
                  <td class="faint nowrap" style="font-size: 11px">{{ relative(u.created_at) }}</td>
                  <td class="faint nowrap" style="font-size: 11px">{{ u.last_login ? relative(u.last_login) : 'never' }}</td>
                  <td><div class="cell-actions">
                    <button v-if="u.totp_enabled" class="btn btn-icon btn-sm" title="Reset user 2FA" @click="resetUser2Fa(u)"><Icon name="shield" :size="13" /></button>
                    <button class="btn btn-icon btn-sm" title="Edit user" @click="openEditUser(u)"><Icon name="edit" :size="13" /></button>
                    <button class="btn btn-icon btn-sm" :title="u.disabled ? 'Enable account' : 'Suspend account'" @click="toggleUser(u)"><Icon :name="u.disabled ? 'check' : 'lock'" :size="13" /></button>
                    <button v-if="u.id !== session.user?.id" class="btn btn-icon btn-sm btn-danger" title="Delete user" @click="deleteUser(u)"><Icon name="trash" :size="13" /></button>
                  </div></td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Role guide</h3><p class="card-sub">Least privilege</p></div></div>
          <div class="card-body">
            <div class="legend-list">
              <div class="legend-row"><span class="badge badge-good">Admin</span><strong>Full control</strong></div>
              <div class="legend-row"><span class="badge badge-warning">Operator</span><strong>Triage + agent notes</strong></div>
              <div class="legend-row"><span class="badge badge-neutral">Guest</span><strong>Read-only</strong></div>
            </div>
            <div class="divider"></div>
            <p class="auth-note" style="margin: 0">Administrators manage settings, detection rules, agent updates, enrollment and users. Operators can acknowledge and resolve alerts with notes. Guests can view dashboards, logs and reports.</p>
          </div>
        </div>
      </div>

      <div v-else class="grid cols-3">
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Your profile</h3><p class="card-sub">Signed-in account</p></div></div>
          <div class="card-body">
            <div class="inline" style="gap: 12px; margin-bottom: 14px">
              <div class="avatar" style="width: 44px; height: 44px; font-size: 15px">{{ initials(session.user?.username || 'O') }}</div>
              <div>
                <div style="font-size: 15px; font-weight: 700; color: var(--text)">{{ session.user?.username || 'operator' }}</div>
                <span class="badge" :class="session.user?.role === 'admin' ? 'badge-good' : session.user?.role === 'guest' ? 'badge-neutral' : 'badge-warning'">{{ roleLabel(session.user?.role || 'guest') }}</span>
              </div>
            </div>
            <div class="kv">
              <dt>Access</dt><dd>{{ roleLabel(session.user?.role || 'guest') }}</dd>
              <dt>Session</dt><dd>7 day JWT</dd>
              <dt>Password</dt><dd>Argon2 hash</dd>
              <dt>2FA</dt>
              <dd>
                <span class="badge" :class="twoFaStatus.enabled ? 'badge-good' : 'badge-neutral'">
                  {{ twoFaStatus.enabled ? 'Google Authenticator Active' : 'Optional · Off' }}
                </span>
              </dd>
            </div>
            <p class="auth-note mt" style="margin-bottom: 0">{{ admin ? 'You can manage users, settings, rules and agent builds.' : 'Ask an administrator if you need more access.' }}</p>
          </div>
        </div>
        <div class="card">
          <div class="card-head"><div><h3 class="card-title">Change password</h3><p class="card-sub">Argon2 hashed; sessions remain valid for 7 days.</p></div></div>
          <div class="card-body form-grid">
            <div class="field"><label class="label">Current password</label><input v-model="password.current" class="input" type="password" autocomplete="current-password" /></div>
            <div class="form-row">
              <div class="field"><label class="label">New password</label><input v-model="password.next" class="input" type="password" autocomplete="new-password" /></div>
              <div class="field"><label class="label">Confirm</label><input v-model="password.confirm" class="input" type="password" autocomplete="new-password" /></div>
            </div>
            <button class="btn btn-primary" @click="changePassword">Update password</button>
          </div>
        </div>
        <div class="card">
          <div class="card-head">
            <div>
              <h3 class="card-title">Two-Factor Authentication (2FA)</h3>
              <p class="card-sub">Optional Google Authenticator / TOTP protection</p>
            </div>
            <span class="badge" :class="twoFaStatus.enabled ? 'badge-good' : 'badge-neutral'">
              {{ twoFaStatus.enabled ? 'Enabled' : 'Disabled' }}
            </span>
          </div>
          <div class="card-body form-grid">
            <template v-if="!twoFaStatus.enabled">
              <p class="faint" style="font-size: 12.5px; margin: 0; line-height: 1.6">
                Protect remote control and software deployment with a 6-digit code from <strong>Google Authenticator</strong>, Authy, or any TOTP app.
              </p>
              <button class="btn btn-primary" :disabled="twoFaLoading" @click="start2FaSetup">
                <span v-if="twoFaLoading" class="spinner"></span>
                <Icon v-else name="shield" :size="15" /> Enable Google Authenticator 2FA
              </button>
            </template>
            <template v-else>
              <div class="kv">
                <dt>Status</dt><dd style="color: var(--good); font-weight: 600">Protected (RFC 6238 TOTP)</dd>
                <dt>Enabled</dt><dd>{{ twoFaStatus.enabledAt ? relative(twoFaStatus.enabledAt) : 'Active' }}</dd>
                <dt>Backup codes</dt><dd>{{ twoFaStatus.recoveryRemaining }} remaining</dd>
              </div>
              <div class="inline wrap" style="gap: 8px; margin-top: 6px">
                <button class="btn btn-sm" @click="regen2FaCode = ''; show2FaRegen = true">
                  <Icon name="refresh" :size="13" /> Regenerate Backup Codes
                </button>
                <button class="btn btn-sm btn-danger" @click="disable2FaForm.password = ''; disable2FaForm.code = ''; show2FaDisable = true">
                  Disable 2FA
                </button>
              </div>
            </template>
          </div>
        </div>
      </div>
    </template>

    <Modal :open="showUser" :title="editingUser ? 'Edit user' : 'Create user'" :subtitle="editingUser ? editingUser.username : 'Give a teammate access to OpenEndpoint'" width="560px" @close="showUser = false">
      <div class="form-grid">
        <div class="field">
          <label class="label">Username</label>
          <input v-model="userForm.username" class="input" :disabled="Boolean(editingUser)" placeholder="operator-02" autocomplete="off" />
        </div>
        <div class="field">
          <label class="label">{{ editingUser ? 'New password (optional)' : 'Password' }}</label>
          <input v-model="userForm.password" class="input" type="password" autocomplete="new-password" :placeholder="editingUser ? 'Leave blank to keep the current password' : 'At least 8 characters'" />
        </div>
        <div class="field">
          <label class="label">Role</label>
          <select v-model="userForm.role" class="select">
            <option value="admin">Administrator — full control</option>
            <option value="normal">Operator — triage alerts and edit agent notes</option>
            <option value="guest">Guest — read-only dashboards and reports</option>
          </select>
        </div>
        <label v-if="editingUser" class="check"><input v-model="userForm.disabled" type="checkbox" /> Suspend this account</label>
      </div>
      <template #footer>
        <button class="btn" @click="showUser = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingUser" @click="saveUser">{{ savingUser ? 'Saving…' : editingUser ? 'Save user' : 'Create user' }}</button>
      </template>
    </Modal>

    <Modal :open="showManualUpload" title="Manual Agent Binary Upload" subtitle="Optional: upload a custom internal agent build instead of syncing from GitHub Releases." width="480px" @close="showManualUpload = false">
      <div class="form-grid">
        <div class="form-row">
          <div class="field"><label class="label">Version</label><input v-model="upload.version" class="input" placeholder="0.4.2" /></div>
          <div class="field"><label class="label">Platform</label><select v-model="upload.platform" class="select"><option value="linux">Linux</option><option value="windows">Windows</option></select></div>
        </div>
        <div class="field"><label class="label">Architecture</label><input v-model="upload.arch" class="input" placeholder="x86_64" /></div>
        <div class="field"><label class="label">Notes</label><textarea v-model="upload.notes" class="input" rows="2" placeholder="Optional release notes…"></textarea></div>
        <div class="field"><label class="label">Agent binary</label><input ref="fileInput" type="file" class="input" /></div>
        <label class="check"><input v-model="upload.is_latest" type="checkbox" /> Mark as latest for this platform/arch</label>
      </div>
      <template #footer>
        <button class="btn" @click="showManualUpload = false">Cancel</button>
        <button class="btn btn-primary" :disabled="uploading" @click="submitUpload">
          <span v-if="uploading" class="spinner"></span>
          <Icon v-else name="upload" :size="15" /> Upload Build
        </button>
      </template>
    </Modal>

    <!-- Enable 2FA / Backup Codes Modal -->
    <Modal
      :open="show2FaSetup"
      :title="twoFaRecoveryCodes.length ? 'Save Your Backup Recovery Codes' : 'Set Up Google Authenticator (2FA)'"
      :subtitle="twoFaRecoveryCodes.length ? 'Store these one-time codes safely — they will only be shown once.' : 'Scan this QR code in Google Authenticator, Authy, or 1Password.'"
      width="500px"
      @close="show2FaSetup = false"
    >
      <div v-if="twoFaRecoveryCodes.length" class="form-grid">
        <p class="faint" style="font-size: 12.5px; margin: 0">
          If you ever lose your phone, you can sign in using any of these 8 single-use backup codes:
        </p>
        <div
          class="mono"
          style="display: grid; grid-template-columns: repeat(2, 1fr); gap: 8px; padding: 14px; border-radius: 10px; border: 1px solid var(--line); background: var(--surface-2); font-size: 13.5px; text-align: center"
        >
          <div v-for="rc in twoFaRecoveryCodes" :key="rc" style="padding: 4px 0; font-weight: 700">{{ rc }}</div>
        </div>
      </div>

      <div v-else-if="twoFaSetupData" class="form-grid">
        <div style="display: flex; justify-content: center; padding: 12px; background: #ffffff; border-radius: 12px; border: 1px solid var(--line)" v-html="twoFaSetupData.qr_svg"></div>
        <div class="field">
          <label class="label">Manual setup key (if you cannot scan the QR code)</label>
          <div class="inline">
            <input class="input mono" :value="twoFaSetupData.secret" readonly />
            <button class="btn btn-icon" title="Copy secret" @click="copyText(twoFaSetupData.secret)">
              <Icon name="copy" :size="15" />
            </button>
          </div>
        </div>
        <div class="field">
          <label class="label">Enter 6-digit code from Google Authenticator to activate</label>
          <input
            v-model="twoFaVerifyCode"
            class="input mono"
            inputmode="numeric"
            autocomplete="one-time-code"
            placeholder="123456"
            style="font-size: 18px; letter-spacing: 0.16em; text-align: center"
            @keyup.enter="confirm2FaSetup"
          />
        </div>
      </div>

      <template #footer>
        <template v-if="twoFaRecoveryCodes.length">
          <button class="btn" @click="copyText(twoFaRecoveryCodes.join('\n'))">
            <Icon name="copy" :size="14" /> Copy All Codes
          </button>
          <button class="btn btn-primary" @click="show2FaSetup = false; twoFaRecoveryCodes = []">Done</button>
        </template>
        <template v-else>
          <button class="btn" @click="show2FaSetup = false">Cancel</button>
          <button class="btn btn-primary" :disabled="twoFaLoading" @click="confirm2FaSetup">
            {{ twoFaLoading ? 'Verifying…' : 'Verify & Enable 2FA' }}
          </button>
        </template>
      </template>
    </Modal>

    <!-- Disable 2FA Modal -->
    <Modal
      :open="show2FaDisable"
      title="Disable Two-Factor Authentication"
      subtitle="Confirm your password and a current 6-digit authenticator (or recovery) code."
      width="440px"
      @close="show2FaDisable = false"
    >
      <div class="form-grid">
        <div class="field">
          <label class="label">Current password</label>
          <input v-model="disable2FaForm.password" class="input" type="password" autocomplete="current-password" />
        </div>
        <div class="field">
          <label class="label">Authenticator or recovery code</label>
          <input v-model="disable2FaForm.code" class="input mono" placeholder="123456" @keyup.enter="submitDisable2Fa" />
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="show2FaDisable = false">Cancel</button>
        <button class="btn btn-danger" :disabled="twoFaLoading" @click="submitDisable2Fa">
          {{ twoFaLoading ? 'Disabling…' : 'Disable 2FA' }}
        </button>
      </template>
    </Modal>

    <!-- Regenerate Recovery Codes Modal -->
    <Modal
      :open="show2FaRegen"
      title="Regenerate Backup Recovery Codes"
      subtitle="Previous unused recovery codes will be invalidated."
      width="440px"
      @close="show2FaRegen = false"
    >
      <div class="form-grid">
        <div class="field">
          <label class="label">Current 6-digit Google Authenticator code</label>
          <input
            v-model="regen2FaCode"
            class="input mono"
            inputmode="numeric"
            placeholder="123456"
            @keyup.enter="submitRegenRecovery"
          />
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="show2FaRegen = false">Cancel</button>
        <button class="btn btn-primary" :disabled="twoFaLoading" @click="submitRegenRecovery">
          {{ twoFaLoading ? 'Generating…' : 'Generate New Codes' }}
        </button>
      </template>
    </Modal>
  </div>
</template>
