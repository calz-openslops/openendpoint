<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api, apiUpload } from '../api'
import { toast, copyText } from '../toast'
import { confirmDialog } from '../confirm'
import { onLive } from '../live'
import { canOperate, isAdmin } from '../session'
import { findToolById } from '../tools'
import { fmtBytes, fmtDateTime, initials, relative } from '../utils'
import type { Agent } from '../types'

interface QuickPackage {
  id: string
  name: string
  version: string
  os: string
  source_type?: string
  filename?: string
  install_cmd: string
}

const SILENT_PRESETS = [
  { key: 'auto', label: 'Auto-detect silent flags (Recommended)', flags: 'auto' },
  { key: 'inno', label: 'Inno Setup (.exe) — /VERYSILENT /NORESTART', flags: '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-' },
  { key: 'nsis', label: 'NSIS (.exe) — /S', flags: '/S' },
  { key: 'wix', label: 'WiX / .NET / MSI Bootstrapper — /quiet /norestart', flags: '/quiet /norestart' },
  { key: 'installshield', label: 'InstallShield (.exe) — /s /v"/qn /norestart"', flags: '/s /v"/qn /norestart"' },
  { key: 'msi', label: 'MSI Package (.msi) — /qn /norestart', flags: '/qn /norestart' },
  { key: 'custom', label: 'Custom flags…', flags: '' },
]

interface RemoteAction {
  id: string
  agent_id: string | null
  agent_name: string | null
  agent_hostname: string | null
  kind: string
  status: string
  detail: string
  command: string
  output: string
  created_by: string
  created_at: number
}

interface InstalledSoftware {
  name: string
  version: string
  publisher: string
  install_date: string
  size_kb: number | null
  source: string
  uninstall_cmd: string
  product_code: string
}

const QUICK_PS_COMMANDS = [
  'Get-ComputerInfo | Select CsName, OsName, OsVersion',
  'Get-Process | Sort CPU -Desc | Select -First 10',
  'ipconfig /all',
  'Get-Service | Where Status -eq Running | Select -First 15',
  'gpupdate /force',
]

const QUICK_LINUX_COMMANDS = [
  'uname -a && uptime',
  'ps aux --sort=-%cpu | head -n 12',
  'ip -br addr',
  'df -h',
  'systemctl --failed',
]

const QUICK_FIXES = [
  {
    key: 'empty_recycle_bin',
    title: 'Empty Recycle Bin / Trash',
    desc: 'Safely empties Recycle Bin (Windows) or Trash folders (Linux) across local accounts and reports freed space.',
    badge: 'Cleanup',
    confirm: false,
  },
  {
    key: 'clean_temp',
    title: 'Clean Temp & Cache Files',
    desc: 'Clears temporary directories and stale caches while skipping active/in-use files.',
    badge: 'Cleanup',
    confirm: false,
  },
  {
    key: 'check_disk',
    title: 'Check Disk & Bad Sectors',
    desc: 'Runs a non-destructive online NTFS scan (Windows) or SMART short self-test & kernel disk error check (Linux).',
    badge: 'Disk Health',
    confirm: false,
  },
  {
    key: 'schedule_disk_repair',
    title: 'Schedule Bad-Sector Repair',
    desc: 'Schedules chkdsk /f /r (Windows) or boot-time fsck (Linux) on the next reboot to repair bad sectors.',
    badge: 'Disk Repair',
    confirm: true,
  },
  {
    key: 'flush_dns',
    title: 'Flush DNS Cache',
    desc: 'Clears stale local DNS resolver entries to fix name resolution issues immediately.',
    badge: 'Network',
    confirm: false,
  },
  {
    key: 'repair_os_files',
    title: 'Repair System Files',
    desc: 'Runs sfc /scannow (Windows) or dpkg --configure -a & apt-get check (Linux) to repair OS integrity.',
    badge: 'OS Integrity',
    confirm: false,
  },
  {
    key: 'trim_drives',
    title: 'Optimize / TRIM SSDs',
    desc: 'Runs Optimize-Volume -ReTrim (Windows) or fstrim -av (Linux) to keep SSD performance fast.',
    badge: 'Storage',
    confirm: false,
  },
]

const route = useRoute()
const router = useRouter()
const toolTabs = findToolById('tool4')?.tabs || []
const operator = computed(() => canOperate())
const admin = computed(() => isAdmin())

// Quick Deploy Software Modal (opened immediately when clicking Deploy on any computer)
const showQuickDeploy = ref(false)
const quickTarget = ref<Agent | null>(null)
const quickMode = ref<'upload' | 'library' | 'command'>('upload')
const quickPackages = ref<QuickPackage[]>([])
const quickFile = ref<File | null>(null)
const quickPreset = ref('auto')
const quickBusy = ref(false)
const quickForm = reactive({
  name: '',
  version: '1.0.0',
  silent_args: '',
  command: '',
  selectedPackageId: '',
})

const computers = ref<Agent[]>([])
const actions = ref<RemoteAction[]>([])
const activeEmergencyCount = ref(0)
const loading = ref(true)
const search = ref('')
const statusFilter = ref('all')

// Active Remote Portal session state
const activeComputer = ref<Agent | null>(null)
const portalMode = ref<'powershell' | 'display' | 'quick_fix' | 'software'>('powershell')
const psInput = ref('')
const sendingCmd = ref(false)
const runningFixKey = ref('')
const displayControl = ref<'view' | 'control'>('control')
const displayQuality = ref<'auto' | 'balanced' | 'high'>('auto')
const displayMonitor = ref('all')
const displaySessionActive = ref(false)

// Installed Software & Silent Uninstall (Phase 5.3)
const installedApps = ref<InstalledSoftware[]>([])
const loadingApps = ref(false)
const appsScannedAt = ref<number | null>(null)
const appsScanIntervalMins = ref<number>(360)
const appsSearch = ref('')
const appsSort = ref<'name' | 'size' | 'date'>('name')
const scanningApps = ref(false)
const uninstallingKey = ref('')

let offLive: (() => void) | undefined

// Network Isolation (Block Internet failsafe) modal state
const showIsolate = ref(false)
const isolateTarget = ref<Agent | null>(null)
const isolateReason = ref('')
const isolatingId = ref('')
let liveReloadTimer: number | undefined

const isolatedComputers = computed(() => computers.value.filter((c) => c.network_isolated))

const filtered = computed(() =>
  computers.value.filter((c) => {
    const statusOk =
      statusFilter.value === 'all' ||
      (statusFilter.value === 'online' && c.online) ||
      (statusFilter.value === 'offline' && !c.online)
    const q = search.value.trim().toLowerCase()
    const qOk =
      !q ||
      c.name.toLowerCase().includes(q) ||
      c.hostname.toLowerCase().includes(q) ||
      c.os.toLowerCase().includes(q) ||
      (c.organization || '').toLowerCase().includes(q) ||
      (c.location || '').toLowerCase().includes(q) ||
      (c.department || '').toLowerCase().includes(q)
    return statusOk && qOk
  }),
)

const activeShellHistory = computed(() => {
  if (!activeComputer.value) return []
  return actions.value
    .filter((a) => a.agent_id === activeComputer.value?.id && (a.kind === 'powershell' || a.kind === 'shell'))
    .slice(0, 20)
    .reverse()
})

const activeQuickFixHistory = computed(() => {
  if (!activeComputer.value) return []
  return actions.value
    .filter((a) => a.agent_id === activeComputer.value?.id && a.kind === 'quick_fix')
    .slice(0, 12)
})

const activeSoftwareHistory = computed(() => {
  if (!activeComputer.value) return []
  return actions.value
    .filter((a) => a.agent_id === activeComputer.value?.id && (a.kind === 'uninstall_software' || a.kind === 'scan_software'))
    .slice(0, 10)
})

const filteredApps = computed(() => {
  const q = appsSearch.value.trim().toLowerCase()
  const list = installedApps.value.filter((app) => {
    if (!q) return true
    return (
      app.name.toLowerCase().includes(q) ||
      (app.publisher || '').toLowerCase().includes(q) ||
      (app.version || '').toLowerCase().includes(q) ||
      (app.source || '').toLowerCase().includes(q)
    )
  })
  return list.slice().sort((a, b) => {
    if (appsSort.value === 'size') {
      return (b.size_kb || 0) - (a.size_kb || 0) || a.name.localeCompare(b.name)
    }
    if (appsSort.value === 'date') {
      return (b.install_date || '').localeCompare(a.install_date || '') || a.name.localeCompare(b.name)
    }
    return a.name.localeCompare(b.name)
  })
})

function fmtAppSize(sizeKb: number | null) {
  if (sizeKb == null || sizeKb <= 0) return '—'
  if (sizeKb >= 1024 * 1024) return `${(sizeKb / (1024 * 1024)).toFixed(2)} GB`
  if (sizeKb >= 1024) return `${(sizeKb / 1024).toFixed(1)} MB`
  return `${sizeKb} KB`
}

function fmtScanSchedule(mins: number) {
  if (!mins || mins <= 0) return 'Manual scan only'
  if (mins < 60) return `Auto every ${mins}m`
  if (mins % 60 === 0) {
    const h = mins / 60
    return h === 1 ? 'Auto every 1h' : `Auto every ${h}h`
  }
  return `Auto every ${mins}m`
}

function appSourceLabel(source: string) {
  const s = (source || '').toLowerCase()
  if (s === 'msi') return 'MSI'
  if (s === 'exe') return 'EXE'
  if (s === 'apt') return 'APT'
  if (s === 'snap') return 'Snap'
  if (s === 'flatpak') return 'Flatpak'
  if (s === 'rpm') return 'RPM'
  return source ? source.toUpperCase() : 'APP'
}

async function loadInstalledApps(agentId: string, quiet = false) {
  if (!quiet) loadingApps.value = true
  try {
    const res = await api<{
      software: InstalledSoftware[]
      scanned_at: number | null
      scan_interval_mins: number
    }>(`/remote/software/${agentId}`)
    if (activeComputer.value?.id !== agentId) return
    installedApps.value = Array.isArray(res.software) ? res.software : []
    appsScannedAt.value = res.scanned_at ?? null
    appsScanIntervalMins.value = res.scan_interval_mins ?? 360
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load installed software', 'error')
  } finally {
    loadingApps.value = false
  }
}

async function scanAppsNow() {
  if (!activeComputer.value || !operator.value) return
  scanningApps.value = true
  try {
    await api(`/remote/software/${activeComputer.value.id}/scan`, { method: 'POST' })
    toast(`Software scan queued for ${activeComputer.value.name} — list updates automatically`)
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to queue software scan', 'error')
  } finally {
    scanningApps.value = false
  }
}

async function uninstallApp(app: InstalledSoftware) {
  if (!activeComputer.value || !operator.value) return
  const target = activeComputer.value
  const ver = app.version ? ` (v${app.version})` : ''
  const ok = await confirmDialog({
    title: 'Uninstall Application',
    message: `Silently uninstall "${app.name}"${ver} from ${target.name}?\n\nThe agent will run the uninstaller silently in the background and refresh the software list automatically.`,
    confirmText: 'Uninstall Silently',
    tone: 'danger',
  })
  if (!ok) return
  const key = `${app.source}:${app.name}:${app.product_code}`
  uninstallingKey.value = key
  try {
    await api(`/remote/software/${target.id}/uninstall`, {
      method: 'POST',
      body: {
        name: app.name,
        source: app.source,
        uninstall_cmd: app.uninstall_cmd,
        product_code: app.product_code,
      },
    })
    toast(`Silent uninstall queued for "${app.name}" on ${target.name}`)
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to queue silent uninstall', 'error')
  } finally {
    uninstallingKey.value = ''
  }
}

function isWindows(a: Agent | null | undefined) {
  return (a?.os || '').toLowerCase() === 'windows'
}

function shellLabel(a: Agent | null | undefined) {
  return isWindows(a) ? 'Remote PowerShell' : 'Remote SSH'
}

function shellShortLabel(a: Agent | null | undefined) {
  return isWindows(a) ? 'PowerShell' : 'Remote SSH'
}

const quickCommands = computed(() => {
  if (!activeComputer.value) return QUICK_PS_COMMANDS
  return activeComputer.value.os.toLowerCase() === 'windows' ? QUICK_PS_COMMANDS : QUICK_LINUX_COMMANDS
})

const promptLabel = computed(() => {
  if (!activeComputer.value) return 'PS>'
  const host = activeComputer.value.hostname || activeComputer.value.name
  return activeComputer.value.os.toLowerCase() === 'windows' ? `PS ${host}>` : `root@${host}:~#`
})

const fallbackRdpCmd = computed(() => {
  if (!activeComputer.value) return ''
  const host = activeComputer.value.hostname
  return activeComputer.value.os.toLowerCase() === 'windows' ? `mstsc /v:${host}` : `xfreerdp /v:${host}`
})

async function load(quiet = false) {
  if (!quiet) loading.value = true
  try {
    const [fleet, act, emerg] = await Promise.all([
      api<{ agents: Agent[] }>('/agents'),
      api<{ actions: RemoteAction[] }>('/remote/actions'),
      api<{ broadcasts: Array<{ status: string }> }>('/remote/emergency'),
    ])
    computers.value = fleet.agents
    actions.value = act.actions
    activeEmergencyCount.value = emerg.broadcasts.filter((b) => b.status === 'active').length
    if (activeComputer.value) {
      activeComputer.value = computers.value.find((c) => c.id === activeComputer.value?.id) || activeComputer.value
    }
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load remote endpoints', 'error')
  } finally {
    loading.value = false
  }
}

function openPortal(c: Agent, mode: 'powershell' | 'display' | 'quick_fix' | 'software') {
  activeComputer.value = c
  portalMode.value = mode
  displaySessionActive.value = false
  displayMonitor.value = 'all'
  if (mode === 'software') {
    appsSearch.value = ''
    loadInstalledApps(c.id, false)
  }
  window.scrollTo({ top: 0, behavior: 'smooth' })
}

function switchPortalMode(mode: 'powershell' | 'display' | 'quick_fix' | 'software') {
  portalMode.value = mode
  if (mode === 'software' && activeComputer.value) {
    loadInstalledApps(activeComputer.value.id, false)
  }
}

async function runQuickFix(fix: (typeof QUICK_FIXES)[number]) {
  if (!activeComputer.value || !operator.value) return
  if (fix.confirm) {
    const ok = await confirmDialog({
      title: fix.title,
      message: `Run "${fix.title}" on ${activeComputer.value.name}?`,
      confirmText: 'Run Quick Fix',
      tone: 'warning',
    })
    if (!ok) return
  }
  runningFixKey.value = fix.key
  try {
    await api('/remote/actions', {
      method: 'POST',
      body: {
        agent_id: activeComputer.value.id,
        kind: 'quick_fix',
        command: fix.key,
        detail: `Quick Fix: ${fix.title}`,
      },
    })
    toast(`Queued "${fix.title}" for ${activeComputer.value.name}`)
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to queue quick fix', 'error')
  } finally {
    runningFixKey.value = ''
  }
}

function closePortal() {
  activeComputer.value = null
  displaySessionActive.value = false
}

async function sendPowerShell(cmdOverride?: string) {
  if (!activeComputer.value || !operator.value) return
  const cmd = (cmdOverride ?? psInput.value).trim()
  if (!cmd) return
  sendingCmd.value = true
  try {
    await api('/remote/actions', {
      method: 'POST',
      body: {
        agent_id: activeComputer.value.id,
        kind: activeComputer.value.os.toLowerCase() === 'windows' ? 'powershell' : 'shell',
        command: cmd,
        detail: cmd,
      },
    })
    psInput.value = ''
    toast('Command queued for agent')
    await load()
  } catch (e: any) {
    toast(e?.message || 'Failed to queue command', 'error')
  } finally {
    sendingCmd.value = false
  }
}

async function startDisplaySession() {
  if (!activeComputer.value || !operator.value) return
  try {
    await api('/remote/actions', {
      method: 'POST',
      body: {
        agent_id: activeComputer.value.id,
        kind: 'display_portal',
        command: `mode=${displayControl.value};quality=${displayQuality.value};monitor=${displayMonitor.value}`,
        detail: `Display Portal (${displayControl.value}, quality: ${displayQuality.value}, monitor: ${displayMonitor.value})`,
      },
    })
    displaySessionActive.value = true
    toast(`Display Portal session requested for ${activeComputer.value.name}`)
    await load()
  } catch (e: any) {
    toast(e?.message || 'Failed to start display session', 'error')
  }
}

async function queueAction(agent: Agent, kind: string, detail = '') {
  if (!operator.value) return
  if (['reboot', 'lock'].includes(kind)) {
    const ok = await confirmDialog({
      title: kind === 'reboot' ? 'Reboot Endpoint' : 'Lock Screen',
      message: `Queue "${kind}" action for ${agent.name}?`,
      confirmText: kind === 'reboot' ? 'Reboot Now' : 'Lock Screen',
      tone: kind === 'reboot' ? 'danger' : 'warning',
    })
    if (!ok) return
  }
  try {
    await api('/remote/actions', {
      method: 'POST',
      body: { agent_id: agent.id, kind, detail },
    })
    toast(`Queued ${kind} for ${agent.name}`)
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to queue action', 'error')
  }
}

function openIsolateModal(agent: Agent) {
  isolateTarget.value = agent
  isolateReason.value = ''
  showIsolate.value = true
}

async function confirmIsolate() {
  if (!isolateTarget.value || !operator.value) return
  const target = isolateTarget.value
  isolatingId.value = target.id
  try {
    await api('/remote/isolate', {
      method: 'POST',
      body: { agent_id: target.id, reason: isolateReason.value.trim() },
    })
    toast(`Internet Block queued for ${target.name} — agent will isolate & self-test OpenEndpoint connection`)
    showIsolate.value = false
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to queue Internet block', 'error')
  } finally {
    isolatingId.value = ''
  }
}

async function restoreInternet(agent: Agent) {
  if (!operator.value) return
  const ok = await confirmDialog({
    title: 'Restore Internet Access',
    message: `Restore full Internet & LAN access on "${agent.name}"?`,
    confirmText: 'Restore Internet',
    tone: 'primary',
  })
  if (!ok) return
  isolatingId.value = agent.id
  try {
    await api('/remote/unisolate', {
      method: 'POST',
      body: { agent_id: agent.id },
    })
    toast(`Restore Internet queued for ${agent.name}`)
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to queue Internet restore', 'error')
  } finally {
    isolatingId.value = ''
  }
}

async function openQuickDeploy(agent: Agent) {
  quickTarget.value = agent
  quickFile.value = null
  quickPreset.value = 'auto'
  quickForm.name = ''
  quickForm.version = '1.0.0'
  quickForm.silent_args = ''
  quickForm.command = ''
  quickForm.selectedPackageId = ''
  quickMode.value = admin.value ? 'upload' : 'library'
  showQuickDeploy.value = true
  try {
    const res = await api<{ packages: QuickPackage[] }>('/remote/packages')
    const os = agent.os.toLowerCase()
    quickPackages.value = res.packages.filter((p) => p.os === 'any' || p.os.toLowerCase() === os)
    if (!admin.value && quickPackages.value.length) {
      quickForm.selectedPackageId = quickPackages.value[0].id
    }
  } catch {
    quickPackages.value = []
  }
}

function onQuickFileChange(e: Event) {
  const input = e.target as HTMLInputElement
  const f = input.files?.[0] || null
  quickFile.value = f
  if (f && !quickForm.name.trim()) {
    quickForm.name = f.name.replace(/\.[^.]+$/, '')
  }
  if (f && f.name.toLowerCase().endsWith('.msi')) {
    quickPreset.value = 'msi'
  }
}

async function submitQuickDeploy() {
  if (!quickTarget.value) return
  quickBusy.value = true
  try {
    let packageId = ''
    if (quickMode.value === 'upload') {
      if (!quickFile.value) {
        toast('Choose an installer file (.exe, .msi, .deb, .ps1) first', 'error')
        return
      }
      const preset = SILENT_PRESETS.find((p) => p.key === quickPreset.value)
      const silentFlags = quickPreset.value === 'custom' ? quickForm.silent_args.trim() : (preset?.flags || 'auto')
      const fd = new FormData()
      fd.append('file', quickFile.value)
      fd.append('name', quickForm.name.trim() || quickFile.value.name)
      fd.append('version', quickForm.version.trim() || '1.0.0')
      fd.append('os', quickTarget.value.os.toLowerCase())
      fd.append('silent_args', silentFlags)
      fd.append('notes', `Direct silent deploy to ${quickTarget.value.name}`)
      const up = await apiUpload<{ id: string }>('/remote/packages/upload', fd)
      packageId = up.id
    } else if (quickMode.value === 'command') {
      if (!quickForm.name.trim() || !quickForm.command.trim()) {
        toast('Enter software name and install command or direct .exe URL', 'error')
        return
      }
      const preset = SILENT_PRESETS.find((p) => p.key === quickPreset.value)
      const silentFlags = quickPreset.value === 'custom' ? quickForm.silent_args.trim() : (preset?.flags || 'auto')
      const created = await api<{ id: string }>('/remote/packages', {
        method: 'POST',
        body: {
          name: quickForm.name.trim(),
          version: quickForm.version.trim() || '1.0.0',
          os: quickTarget.value.os.toLowerCase(),
          install_cmd: quickForm.command.trim(),
          silent_args: silentFlags,
        },
      })
      packageId = created.id
    } else {
      if (!quickForm.selectedPackageId) {
        toast('Select a package from the library first', 'error')
        return
      }
      packageId = quickForm.selectedPackageId
    }

    await api('/remote/deployments', {
      method: 'POST',
      body: { package_id: packageId, agent_ids: [quickTarget.value.id] },
    })
    toast(`Silent deployment queued for ${quickTarget.value.name}`)
    showQuickDeploy.value = false
    router.push(`/tools/remote/software?agent_id=${quickTarget.value.id}`)
  } catch (e: any) {
    toast(e?.message || 'Deployment failed', 'error')
  } finally {
    quickBusy.value = false
  }
}

onMounted(async () => {
  await load(false)
  const qAgent = String(route.query.agent_id || '')
  const qMode = String(route.query.mode || '')
  if (qAgent) {
    const found = computers.value.find((c) => c.id === qAgent)
    if (found) {
      const mode: 'powershell' | 'display' | 'quick_fix' | 'software' =
        qMode === 'quick_fix'
          ? 'quick_fix'
          : qMode === 'software'
            ? 'software'
            : qMode === 'display'
              ? 'display'
              : 'powershell'
      openPortal(found, mode)
    }
  }
  offLive = onLive((event) => {
    // Patch heartbeat timestamps in-place without flickering the table
    if (event.type === 'agent_seen' && event.agent_id) {
      const target = computers.value.find((c) => c.id === event.agent_id)
      if (target) {
        target.online = !target.disabled
        target.last_seen = Date.now()
        return
      }
    }
    if (event.type === 'software_updated' && activeComputer.value && event.agent_id === activeComputer.value.id) {
      loadInstalledApps(activeComputer.value.id, true)
      return
    }
    if (['remote_action', 'agent_enrolled', 'agent_updated', 'agent_deleted', 'emergency_broadcast', 'emergency_cleared'].includes(event.type)) {
      clearTimeout(liveReloadTimer)
      liveReloadTimer = window.setTimeout(() => {
        load(true)
        if (portalMode.value === 'software' && activeComputer.value && event.agent_id === activeComputer.value.id) {
          loadInstalledApps(activeComputer.value.id, true)
        }
      }, 400)
    }
  })
})

onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(liveReloadTimer)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Remote Portal</h1>
        <p class="page-sub">Remote PowerShell (Windows), Remote SSH (Linux), Quick Fixes, Display Portal, and instant endpoint control.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="load(true)"><Icon name="refresh" :size="15" /> Refresh</button>
        <RouterLink to="/tools/remote/emergency" class="btn btn-emergency">
          <Icon name="alert" :size="15" />
          {{ activeEmergencyCount ? `EMERGENCY ACTIVE (${activeEmergencyCount})` : 'Emergency Broadcast' }}
        </RouterLink>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <!-- Active Network Isolation Alert Strip -->
    <div v-if="isolatedComputers.length" class="card mb" style="padding: 12px 16px; border-color: var(--crit)">
      <div class="between wrap" style="gap: 10px">
        <div class="inline wrap" style="gap: 8px">
          <span class="badge badge-critical">INTERNET BLOCKED ({{ isolatedComputers.length }})</span>
          <span style="font-size: 13px; color: var(--text)">
            <strong>{{ isolatedComputers.map((c) => c.name).join(', ') }}</strong>
            — all external Internet &amp; LAN traffic blocked; OpenEndpoint management channel active.
          </span>
        </div>
        <div v-if="operator" class="inline wrap" style="gap: 6px">
          <button
            v-for="ic in isolatedComputers"
            :key="ic.id"
            class="btn btn-sm btn-primary"
            :disabled="isolatingId === ic.id"
            @click="restoreInternet(ic)"
          >
            <Icon name="check" :size="13" /> Restore {{ ic.name }}
          </button>
        </div>
      </div>
    </div>

    <!-- Active Interactive Remote Portal Workspace (PowerShell & Display Portal) -->
    <div v-if="activeComputer" class="card mb">
      <div class="card-head" style="padding-bottom: 12px; border-bottom: 1px solid var(--line)">
        <div class="inline wrap" style="gap: 10px">
          <div class="agent-avatar">{{ initials(activeComputer.name) }}</div>
          <div>
            <h3 class="card-title">
              {{ activeComputer.hostname || activeComputer.name }}
              <span class="badge" :class="activeComputer.online ? 'badge-good' : 'badge-warning'" style="margin-left: 6px">
                {{ activeComputer.online ? 'online' : 'offline' }}
              </span>
            </h3>
            <p class="card-sub">
              <span style="text-transform: capitalize">{{ activeComputer.os }}</span> / {{ activeComputer.arch }}
              <template v-if="activeComputer.location"> · {{ activeComputer.location }}</template>
              <template v-if="activeComputer.department"> · {{ activeComputer.department }}</template>
            </p>
          </div>
        </div>

        <div class="card-actions">
          <div class="range-pills">
            <button class="range-pill" :class="{ active: portalMode === 'powershell' }" @click="switchPortalMode('powershell')">
              {{ shellLabel(activeComputer) }}
            </button>
            <button class="range-pill" :class="{ active: portalMode === 'quick_fix' }" @click="switchPortalMode('quick_fix')">
              Quick Fixes
            </button>
            <button class="range-pill" :class="{ active: portalMode === 'software' }" @click="switchPortalMode('software')">
              Installed Apps
            </button>
            <button class="range-pill" :class="{ active: portalMode === 'display' }" @click="switchPortalMode('display')">
              Display Portal
            </button>
          </div>
          <button class="btn btn-sm" @click="openQuickDeploy(activeComputer)">
            <Icon name="box" :size="13" /> Deploy Software
          </button>
          <button
            v-if="operator && activeComputer.network_isolated"
            class="btn btn-sm btn-primary"
            :disabled="isolatingId === activeComputer.id"
            @click="restoreInternet(activeComputer)"
          >
            <Icon name="check" :size="13" /> Restore Internet
          </button>
          <button
            v-else-if="operator"
            class="btn btn-sm btn-danger"
            :disabled="isolatingId === activeComputer.id"
            @click="openIsolateModal(activeComputer)"
          >
            <Icon name="shield" :size="13" /> Block Internet
          </button>
          <button class="btn btn-icon btn-sm" title="Close portal" @click="closePortal">
            <Icon name="x" :size="14" />
          </button>
        </div>
      </div>

      <div class="card-body">
        <!-- PowerShell Remote Console -->
        <div v-if="portalMode === 'powershell'">
          <div class="inline wrap mb" style="gap: 6px">
            <span class="faint" style="font-size: 11.5px">Quick commands:</span>
            <button
              v-for="cmd in quickCommands"
              :key="cmd"
              class="chip mono"
              style="font-size: 11px"
              :disabled="!operator || sendingCmd"
              @click="sendPowerShell(cmd)"
            >
              {{ cmd.length > 34 ? cmd.slice(0, 34) + '…' : cmd }}
            </button>
          </div>

          <div class="ps-console">
            <div class="ps-bar">
              <span>{{ isWindows(activeComputer) ? 'Windows Remote PowerShell Portal' : 'Linux Remote SSH / Shell Portal' }} · {{ activeComputer.hostname }}</span>
              <span>Agent relay · audited</span>
            </div>
            <div class="ps-output">
              <div v-if="!activeShellHistory.length" style="color: #7d8ea3">
                Ready to execute {{ isWindows(activeComputer) ? 'PowerShell' : 'SSH / shell' }} commands on {{ activeComputer.hostname }}. Type a command below or click a quick command chip above.
              </div>
              <div v-for="entry in activeShellHistory" :key="entry.id" class="ps-entry">
                <div class="ps-prompt-line">{{ promptLabel }} {{ entry.command || entry.detail }}</div>
                <div class="ps-resp-line">
                  <template v-if="entry.output">{{ entry.output }}</template>
                  <template v-else>[{{ entry.status }} · {{ fmtDateTime(entry.created_at) }} by {{ entry.created_by }}] Waiting for agent execution…</template>
                </div>
              </div>
            </div>
            <form class="ps-input-row" @submit.prevent="sendPowerShell()">
              <span class="ps-prompt-line" style="font-size: 12px; white-space: nowrap">{{ promptLabel }}</span>
              <input
                v-model="psInput"
                :disabled="!operator || sendingCmd"
                :placeholder="operator ? (isWindows(activeComputer) ? 'Enter PowerShell command and press Enter…' : 'Enter Linux SSH / shell command and press Enter…') : 'Operator permissions required'"
              />
              <button type="submit" class="btn btn-sm btn-primary" :disabled="!operator || sendingCmd || !psInput.trim()">
                {{ sendingCmd ? 'Sending…' : 'Run' }}
              </button>
            </form>
          </div>
        </div>

        <!-- Native System Quick Fixes -->
        <div v-else-if="portalMode === 'quick_fix'">
          <div class="grid cols-3 mb" style="gap: 12px">
            <div
              v-for="fix in QUICK_FIXES"
              :key="fix.key"
              class="card"
              style="padding: 14px; display: flex; flex-direction: column; justify-content: space-between; gap: 10px"
            >
              <div>
                <div class="between" style="gap: 8px; margin-bottom: 6px">
                  <strong style="font-size: 13.5px">{{ fix.title }}</strong>
                  <span class="badge badge-neutral" style="font-size: 10px">{{ fix.badge }}</span>
                </div>
                <p class="faint" style="font-size: 12px; margin: 0; line-height: 1.45">{{ fix.desc }}</p>
              </div>
              <div>
                <button
                  class="btn btn-sm btn-primary"
                  style="width: 100%"
                  :disabled="!operator || runningFixKey === fix.key"
                  @click="runQuickFix(fix)"
                >
                  <span v-if="runningFixKey === fix.key" class="spinner"></span>
                  <Icon v-else name="play" :size="12" />
                  Run on {{ activeComputer.name }}
                </button>
              </div>
            </div>
          </div>

          <div v-if="activeQuickFixHistory.length" class="ps-console">
            <div class="ps-bar">
              <span>Quick Fix Results · {{ activeComputer.hostname }}</span>
              <span>Audited native actions</span>
            </div>
            <div class="ps-output" style="max-height: 220px">
              <div v-for="entry in activeQuickFixHistory" :key="entry.id" class="ps-entry">
                <div class="ps-prompt-line">
                  [{{ entry.status.toUpperCase() }}] {{ entry.detail || entry.command }} · {{ fmtDateTime(entry.created_at) }}
                </div>
                <div class="ps-resp-line">
                  {{ entry.output || 'Queued — waiting for agent to report results…' }}
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- Installed Applications & Silent Remote Uninstall -->
        <div v-else-if="portalMode === 'software'">
          <div class="toolbar mb" style="gap: 10px; flex-wrap: wrap">
            <div class="search-box" style="flex: 1; min-width: 220px">
              <Icon name="search" />
              <input v-model="appsSearch" class="input" placeholder="Filter by application, publisher, version, or type…" />
            </div>
            <select v-model="appsSort" class="select" style="width: 150px">
              <option value="name">Sort: Name A–Z</option>
              <option value="size">Sort: Largest</option>
              <option value="date">Sort: Newest</option>
            </select>
            <div class="inline wrap" style="gap: 8px; margin-left: auto">
              <span class="faint" style="font-size: 12px">
                <template v-if="appsScannedAt">Scanned {{ relative(appsScannedAt) }}</template>
                <template v-else>Not scanned yet</template>
                · {{ fmtScanSchedule(appsScanIntervalMins) }}
              </span>
              <RouterLink
                v-if="admin"
                to="/settings?tab=monitoring"
                class="btn btn-sm"
                title="Change scheduled software scan interval"
              >
                Schedule
              </RouterLink>
              <button
                v-if="operator"
                class="btn btn-sm btn-primary"
                :disabled="scanningApps"
                @click="scanAppsNow"
              >
                <span v-if="scanningApps" class="spinner"></span>
                <Icon v-else name="refresh" :size="13" />
                Scan Now
              </button>
            </div>
          </div>

          <div class="faint mb" style="font-size: 12px; display: flex; justify-content: space-between; gap: 10px; flex-wrap: wrap">
            <span>
              Showing <strong>{{ filteredApps.length }}</strong> of {{ installedApps.length }} main applications
              ({{ isWindows(activeComputer) ? 'Windows drivers, KBs & runtimes filtered out' : 'Linux core OS libraries & auto-dependencies filtered out' }}).
            </span>
            <span>Low-resource scheduled scan · paused automatically during gaming</span>
          </div>

          <div class="table-wrap" style="border: 1px solid var(--line); border-radius: 10px; max-height: 430px; overflow: auto">
            <table class="data">
              <thead>
                <tr>
                  <th>Application</th>
                  <th>Version</th>
                  <th>Size</th>
                  <th>Type</th>
                  <th>Installed</th>
                  <th v-if="operator" class="right">Action</th>
                </tr>
              </thead>
              <tbody>
                <tr v-if="loadingApps">
                  <td :colspan="operator ? 6 : 5"><div class="empty"><span class="spinner"></span> Loading installed applications…</div></td>
                </tr>
                <tr v-else-if="!filteredApps.length">
                  <td :colspan="operator ? 6 : 5">
                    <div class="empty" style="padding: 28px 16px">
                      <Icon name="layers" />
                      <div style="font-weight: 600; color: var(--text)">
                        {{ installedApps.length ? 'No applications match your filter' : 'No software inventory reported yet' }}
                      </div>
                      <p style="max-width: 440px; margin: 6px auto 12px">
                        {{
                          installedApps.length
                            ? 'Try clearing your search query.'
                            : 'Agents automatically report main installed applications on schedule, or click Scan Now to inspect this endpoint immediately.'
                        }}
                      </p>
                      <button v-if="operator && !installedApps.length" class="btn btn-sm btn-primary" :disabled="scanningApps" @click="scanAppsNow">
                        <Icon name="refresh" :size="13" /> Scan Now
                      </button>
                    </div>
                  </td>
                </tr>
                <tr v-for="app in filteredApps" :key="`${app.source}:${app.name}:${app.version}:${app.product_code}`">
                  <td>
                    <div class="cell-main">{{ app.name }}</div>
                    <div v-if="app.publisher" class="cell-sub">{{ app.publisher }}</div>
                  </td>
                  <td class="mono faint">{{ app.version || '—' }}</td>
                  <td class="mono faint nowrap">{{ fmtAppSize(app.size_kb) }}</td>
                  <td><span class="badge badge-neutral" style="font-size: 10.5px">{{ appSourceLabel(app.source) }}</span></td>
                  <td class="mono faint nowrap">{{ app.install_date || '—' }}</td>
                  <td v-if="operator" class="right">
                    <button
                      class="btn btn-sm btn-danger"
                      :disabled="uninstallingKey === `${app.source}:${app.name}:${app.product_code}` || (!app.uninstall_cmd && !app.product_code)"
                      :title="app.uninstall_cmd || app.product_code ? `Silently uninstall ${app.name}` : 'No uninstall command available'"
                      @click="uninstallApp(app)"
                    >
                      <span v-if="uninstallingKey === `${app.source}:${app.name}:${app.product_code}`" class="spinner"></span>
                      <Icon v-else name="trash" :size="12" />
                      Uninstall
                    </button>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>

          <div v-if="activeSoftwareHistory.length" class="ps-console mt">
            <div class="ps-bar">
              <span>Software Scan &amp; Uninstall Activity · {{ activeComputer.hostname }}</span>
              <span>Silent background execution</span>
            </div>
            <div class="ps-output" style="max-height: 180px">
              <div v-for="entry in activeSoftwareHistory" :key="entry.id" class="ps-entry">
                <div class="ps-prompt-line">
                  [{{ entry.status.toUpperCase() }}] {{ entry.detail || entry.kind }} · {{ fmtDateTime(entry.created_at) }}
                </div>
                <div class="ps-resp-line">
                  {{ entry.output || 'Queued — waiting for agent to report results…' }}
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- Display Portal (Remote Screen) -->
        <div v-else class="display-viewport">
          <div class="display-toolbar">
            <div class="inline wrap" style="gap: 8px">
              <div class="range-pills">
                <button class="range-pill" :class="{ active: displayControl === 'view' }" @click="displayControl = 'view'">View Only</button>
                <button class="range-pill" :class="{ active: displayControl === 'control' }" @click="displayControl = 'control'">Full Control</button>
              </div>
              <select v-model="displayMonitor" class="select" style="width: 170px; height: 30px; font-size: 12px">
                <option value="all">All Monitors</option>
                <option
                  v-for="(m, idx) in activeComputer.monitors || []"
                  :key="idx"
                  :value="String(idx)"
                >
                  Display {{ idx + 1 }}: {{ m.name || 'Monitor' }}{{ m.port ? ` (${m.port})` : '' }}
                </option>
              </select>
              <select v-model="displayQuality" class="select" style="width: 120px; height: 30px; font-size: 12px">
                <option value="auto">Auto quality</option>
                <option value="balanced">Balanced</option>
                <option value="high">High (lossless)</option>
              </select>
            </div>
            <div class="inline" style="gap: 6px">
              <button v-if="operator" class="btn btn-sm" @click="queueAction(activeComputer, 'lock', 'Lock from Display Portal')">Lock Screen</button>
              <button class="btn btn-sm" @click="copyText(fallbackRdpCmd)">Copy RDP cmd</button>
              <button v-if="operator && !displaySessionActive" class="btn btn-sm btn-primary" @click="startDisplaySession">
                <Icon name="play" :size="12" /> Start Display Session
              </button>
              <button v-else-if="displaySessionActive" class="btn btn-sm btn-danger" @click="displaySessionActive = false">
                Disconnect
              </button>
            </div>
          </div>

          <div class="display-stage">
            <Icon name="monitor" :size="38" style="color: var(--primary); margin-bottom: 10px" />
            <div style="font-size: 16px; font-weight: 700; color: #f8fafc">
              {{ displaySessionActive ? `Waiting for Display Portal stream from ${activeComputer.hostname}…` : `Display Portal · ${activeComputer.hostname}` }}
            </div>
            <p style="max-width: 480px; font-size: 12.5px; color: #94a3b8; margin: 8px auto 16px">
              {{
                displaySessionActive
                  ? `Session request queued (${displayControl === 'control' ? 'Full Control' : 'View Only'}, ${displayQuality} quality). Live interactive video canvas activates once the updated agent connects.`
                  : 'Connect directly to this computer’s screen inside your browser via the OpenEndpoint agent — no VPN or inbound port forwarding required.'
              }}
            </p>
            <button v-if="operator && !displaySessionActive" class="btn btn-primary" @click="startDisplaySession">
              <Icon name="monitor" :size="15" /> Connect Display Portal
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Computers Table -->
    <div class="card flush mb">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%">
          <div class="search-box">
            <Icon name="search" />
            <input v-model="search" class="input" placeholder="Search computer, hostname, location, or department…" />
          </div>
          <select v-model="statusFilter" class="select" style="width: 140px">
            <option value="all">All status</option>
            <option value="online">Online</option>
            <option value="offline">Offline</option>
          </select>
          <span class="faint" style="font-size: 12px; margin-left: auto">{{ filtered.length }} computers</span>
        </div>
      </div>

      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Computer</th>
              <th>Org / Location</th>
              <th>OS</th>
              <th>Status</th>
              <th class="right">Remote &amp; Deploy</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td colspan="5"><div class="empty"><span class="spinner"></span> Loading computers…</div></td>
            </tr>
            <tr v-else-if="!filtered.length">
              <td colspan="5">
                <div class="empty">
                  <Icon name="monitor" />
                  <div style="font-weight: 600; color: var(--text)">No computers enrolled yet</div>
                  <p style="max-width: 440px; margin: 6px auto 14px">
                    Enroll endpoints to open PowerShell remote consoles, connect via Display Portal, or push software directly to any computer.
                  </p>
                  <RouterLink to="/endpoints" class="btn btn-primary btn-sm">Deploy Endpoint</RouterLink>
                </div>
              </td>
            </tr>
            <tr v-for="c in filtered" :key="c.id">
              <td>
                <div class="agent-cell">
                  <div class="agent-avatar">{{ initials(c.name) }}</div>
                  <div>
                    <div class="cell-main">{{ c.name }}</div>
                    <div class="cell-sub">{{ c.hostname }} · {{ relative(c.last_seen) }}</div>
                  </div>
                </div>
              </td>
              <td>
                <div v-if="c.organization || c.location || c.department" class="inline wrap" style="gap: 4px">
                  <span v-if="c.location" class="badge badge-neutral">{{ c.location }}</span>
                  <span v-if="c.department" class="badge badge-info">{{ c.department }}</span>
                </div>
                <span v-else class="faint">—</span>
              </td>
              <td style="text-transform: capitalize">{{ c.os }} · {{ c.arch }}</td>
              <td>
                <div class="inline wrap" style="gap: 6px">
                  <span class="badge" :class="c.online ? 'badge-good' : 'badge-warning'">
                    <span class="status-dot" :class="{ online: c.online }"></span>
                    {{ c.online ? 'online' : 'offline' }}
                  </span>
                  <span
                    v-if="c.network_isolated"
                    class="badge badge-critical"
                    :title="c.isolated_reason || 'Internet traffic blocked; OpenEndpoint channel active'"
                  >
                    Isolated
                  </span>
                </div>
              </td>
              <td>
                <div class="cell-actions">
                  <button class="btn btn-sm btn-primary" @click="openPortal(c, 'powershell')">
                    <Icon name="terminal" :size="13" /> {{ shellShortLabel(c) }}
                  </button>
                  <button class="btn btn-sm" @click="openPortal(c, 'quick_fix')">
                    <Icon name="wrench" :size="13" /> Quick Fix
                  </button>
                  <button class="btn btn-sm" @click="openPortal(c, 'display')">
                    <Icon name="monitor" :size="13" /> Display Portal
                  </button>
                  <button class="btn btn-sm" @click="openQuickDeploy(c)">
                    <Icon name="box" :size="13" /> Deploy
                  </button>
                  <button class="btn btn-sm" title="View installed applications & silently uninstall" @click="openPortal(c, 'software')">
                    <Icon name="layers" :size="13" /> Apps
                  </button>
                  <button
                    v-if="operator && c.network_isolated"
                    class="btn btn-sm btn-primary"
                    :disabled="isolatingId === c.id"
                    title="Re-enable normal Internet & LAN access"
                    @click="restoreInternet(c)"
                  >
                    <Icon name="check" :size="13" /> Restore Internet
                  </button>
                  <button
                    v-else-if="operator"
                    class="btn btn-sm btn-danger"
                    :disabled="isolatingId === c.id"
                    title="Quarantine: block all Internet/LAN traffic except OpenEndpoint server"
                    @click="openIsolateModal(c)"
                  >
                    <Icon name="shield" :size="13" /> Block Internet
                  </button>
                  <button v-if="operator" class="btn btn-icon btn-sm" title="Lock screen" @click="queueAction(c, 'lock')">
                    <Icon name="lock" :size="13" />
                  </button>
                  <button v-if="operator" class="btn btn-icon btn-sm" title="Reboot" @click="queueAction(c, 'reboot')">
                    <Icon name="power" :size="13" />
                  </button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Audited Action History -->
    <div class="card flush">
      <div class="card-head" style="padding-bottom: 12px">
        <div>
          <h3 class="card-title">Recent Remote Activity</h3>
          <p class="card-sub">Audited PowerShell commands, Display Portal sessions, and lock/reboot actions</p>
        </div>
      </div>
      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Time</th>
              <th>Computer</th>
              <th>Portal / Action</th>
              <th>Status</th>
              <th>Operator</th>
              <th>Command / Details</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="!actions.length">
              <td colspan="6"><div class="empty">No remote actions recorded yet.</div></td>
            </tr>
            <tr v-for="a in actions" :key="a.id">
              <td class="mono faint nowrap">{{ fmtDateTime(a.created_at) }}</td>
              <td>{{ a.agent_name || a.agent_hostname || 'Unknown' }}</td>
              <td><span class="badge badge-info">{{ a.kind }}</span></td>
              <td><span class="badge badge-neutral">{{ a.status }}</span></td>
              <td class="muted">{{ a.created_by }}</td>
              <td class="mono faint" style="max-width: 380px"><div class="truncate" :title="a.command || a.detail">{{ a.command || a.detail }}</div></td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <!-- Immediate Quick Deploy Modal -->
    <Modal
      :open="showQuickDeploy"
      :title="`Deploy Software to ${quickTarget?.name || ''}`"
      :subtitle="quickTarget ? `${quickTarget.hostname} · ${quickTarget.os} — installs silently in the background via agent` : ''"
      width="560px"
      @close="showQuickDeploy = false"
    >
      <div class="form-grid">
        <div class="range-pills">
          <button v-if="admin" class="range-pill" :class="{ active: quickMode === 'upload' }" @click="quickMode = 'upload'">
            Upload .exe / .msi
          </button>
          <button class="range-pill" :class="{ active: quickMode === 'library' }" @click="quickMode = 'library'">
            Saved Library ({{ quickPackages.length }})
          </button>
          <button v-if="admin" class="range-pill" :class="{ active: quickMode === 'command' }" @click="quickMode = 'command'">
            Winget / Direct URL
          </button>
        </div>

        <template v-if="quickMode === 'upload'">
          <div class="field">
            <label class="label">Installer file (.exe, .msi, .deb, .ps1, .sh — up to 250 MB)</label>
            <input type="file" class="input" @change="onQuickFileChange" />
            <div v-if="quickFile" class="faint mono mt-sm" style="font-size: 11.5px">
              {{ quickFile.name }} · {{ fmtBytes(quickFile.size, 1) }}
            </div>
          </div>
          <div class="form-row">
            <div class="field">
              <label class="label">Software name</label>
              <input v-model="quickForm.name" class="input" placeholder="e.g. 7-Zip, Chrome, VPN Client" />
            </div>
            <div class="field">
              <label class="label">Version</label>
              <input v-model="quickForm.version" class="input" placeholder="1.0.0" />
            </div>
          </div>
          <div class="field">
            <label class="label">Silent install mode</label>
            <select v-model="quickPreset" class="select">
              <option v-for="p in SILENT_PRESETS" :key="p.key" :value="p.key">{{ p.label }}</option>
            </select>
          </div>
          <div v-if="quickPreset === 'custom'" class="field">
            <label class="label">Custom silent flags</label>
            <input v-model="quickForm.silent_args" class="input mono" placeholder="/S  or  /VERYSILENT /NORESTART  or  /qn" />
          </div>
        </template>

        <template v-else-if="quickMode === 'library'">
          <div v-if="!quickPackages.length" class="empty" style="padding: 20px">
            No saved packages for {{ quickTarget?.os }} yet. Switch to <strong>Upload .exe / .msi</strong> or <strong>Winget / Direct URL</strong> above.
          </div>
          <div v-else style="display: flex; flex-direction: column; gap: 6px; max-height: 240px; overflow: auto">
            <label
              v-for="p in quickPackages"
              :key="p.id"
              class="check"
              style="padding: 9px 12px; border: 1px solid var(--line); border-radius: 8px; justify-content: space-between"
            >
              <span class="inline">
                <input v-model="quickForm.selectedPackageId" type="radio" :value="p.id" />
                <span style="font-weight: 600; color: var(--text)">{{ p.name }}</span>
                <span class="mono faint">v{{ p.version }}</span>
              </span>
              <span class="badge badge-neutral">{{ p.filename || p.source_type || 'command' }}</span>
            </label>
          </div>
        </template>

        <template v-else>
          <div class="form-row">
            <div class="field">
              <label class="label">Software name</label>
              <input v-model="quickForm.name" class="input" placeholder="e.g. 7-Zip" />
            </div>
            <div class="field">
              <label class="label">Version</label>
              <input v-model="quickForm.version" class="input" placeholder="1.0.0" />
            </div>
          </div>
          <div class="field">
            <label class="label">Command or direct .exe / .msi URL</label>
            <input
              v-model="quickForm.command"
              class="input mono"
              placeholder="winget install --id 7zip.7zip -e --silent   or   https://.../setup.exe"
            />
          </div>
        </template>
      </div>
      <template #footer>
        <RouterLink
          :to="quickTarget ? `/tools/remote/software?agent_id=${quickTarget.id}` : '/tools/remote/software'"
          class="btn"
          style="margin-right: auto"
          @click="showQuickDeploy = false"
        >
          Full Software Library
        </RouterLink>
        <button class="btn" @click="showQuickDeploy = false">Cancel</button>
        <button class="btn btn-primary" :disabled="quickBusy" @click="submitQuickDeploy">
          <span v-if="quickBusy" class="spinner"></span>
          <Icon v-else name="play" :size="13" />
          {{ quickBusy ? 'Deploying…' : 'Deploy Silently Now' }}
        </button>
      </template>
    </Modal>

    <!-- Block Internet / Network Isolation Failsafe Modal -->
    <Modal
      :open="showIsolate"
      :title="`Block Internet on ${isolateTarget?.name || ''}`"
      subtitle="Failsafe quarantine: immediately cuts off attackers, C2, and all Internet/LAN traffic while keeping OpenEndpoint connected."
      width="520px"
      @close="showIsolate = false"
    >
      <div class="form-grid">
        <div style="padding: 12px 14px; border-radius: 10px; border: 1px solid var(--line); background: var(--surface-2); font-size: 12.5px; line-height: 1.6">
          <strong>Built-in safety checks:</strong>
          <ul style="margin: 6px 0 0; padding-left: 18px">
            <li>Blocks all other inbound &amp; outbound traffic (browsers, malware, RATs, RDP, SMB).</li>
            <li>Preserves <strong>OpenEndpoint HTTPS / HTTP</strong> agent channel + DNS so you can still run PowerShell and click <strong>Restore Internet</strong> anytime.</li>
            <li>Runs an immediate live <code>/api/health</code> self-test after isolating — if the server cannot be reached, the firewall <strong>rolls back automatically</strong>.</li>
            <li>Local backstop: running <code>openendpoint-agent unisolate</code> on the machine also restores access.</li>
          </ul>
        </div>
        <div class="field">
          <label class="label">Incident reason (optional)</label>
          <input
            v-model="isolateReason"
            class="input"
            placeholder="e.g. Suspected malware / unauthorized remote access"
            @keyup.enter="confirmIsolate"
          />
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showIsolate = false">Cancel</button>
        <button class="btn btn-danger" :disabled="Boolean(isolatingId)" @click="confirmIsolate">
          <Icon name="shield" :size="14" /> Block Internet Now
        </button>
      </template>
    </Modal>
  </div>
</template>
