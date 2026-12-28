<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { RouterLink, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast, copyText } from '../toast'
import { onLive } from '../live'
import { canOperate } from '../session'
import { findToolById } from '../tools'
import { fmtDateTime, initials, relative } from '../utils'
import type { Agent } from '../types'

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

const router = useRouter()
const toolTabs = findToolById('tool4')?.tabs || []
const operator = computed(() => canOperate())

const computers = ref<Agent[]>([])
const actions = ref<RemoteAction[]>([])
const activeEmergencyCount = ref(0)
const loading = ref(true)
const search = ref('')
const statusFilter = ref('all')

// Active Remote Portal session state
const activeComputer = ref<Agent | null>(null)
const portalMode = ref<'powershell' | 'display'>('powershell')
const psInput = ref('')
const sendingCmd = ref(false)
const displayControl = ref<'view' | 'control'>('control')
const displayQuality = ref<'auto' | 'balanced' | 'high'>('auto')
const displayMonitor = ref('all')
const displaySessionActive = ref(false)

let offLive: (() => void) | undefined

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

async function load() {
  loading.value = true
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
    toast(e?.message || 'Failed to load remote endpoints', 'error')
  } finally {
    loading.value = false
  }
}

function openPortal(c: Agent, mode: 'powershell' | 'display') {
  activeComputer.value = c
  portalMode.value = mode
  displaySessionActive.value = false
  displayMonitor.value = 'all'
  window.scrollTo({ top: 0, behavior: 'smooth' })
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
  if (['reboot', 'lock'].includes(kind) && !confirm(`Queue "${kind}" action for ${agent.name}?`)) {
    return
  }
  try {
    await api('/remote/actions', {
      method: 'POST',
      body: { agent_id: agent.id, kind, detail },
    })
    toast(`Queued ${kind} for ${agent.name}`)
    await load()
  } catch (e: any) {
    toast(e?.message || 'Failed to queue action', 'error')
  }
}

onMounted(() => {
  load()
  offLive = onLive((event) => {
    if (['remote_action', 'agent_seen', 'agent_enrolled', 'emergency_broadcast', 'emergency_cleared'].includes(event.type)) {
      load()
    }
  })
})

onBeforeUnmount(() => offLive?.())
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Remote Portal</h1>
        <p class="page-sub">PowerShell remote console, Display Portal screen access, and instant endpoint control.</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="load"><Icon name="refresh" :size="15" /> Refresh</button>
        <RouterLink to="/tools/remote/emergency" class="btn btn-emergency">
          <Icon name="alert" :size="15" />
          {{ activeEmergencyCount ? `EMERGENCY ACTIVE (${activeEmergencyCount})` : 'Emergency Broadcast' }}
        </RouterLink>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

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
            <button class="range-pill" :class="{ active: portalMode === 'powershell' }" @click="portalMode = 'powershell'">
              PowerShell / Shell
            </button>
            <button class="range-pill" :class="{ active: portalMode === 'display' }" @click="portalMode = 'display'">
              Display Portal
            </button>
          </div>
          <button class="btn btn-sm" @click="router.push(`/tools/remote/software?agent_id=${activeComputer.id}`)">
            <Icon name="box" :size="13" /> Deploy Software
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
              <span>{{ activeComputer.os.toLowerCase() === 'windows' ? 'Windows PowerShell Remote Portal' : 'Linux Remote Shell Portal' }} · {{ activeComputer.hostname }}</span>
              <span>Agent relay · audited</span>
            </div>
            <div class="ps-output">
              <div v-if="!activeShellHistory.length" style="color: #7d8ea3">
                Ready to execute commands on {{ activeComputer.hostname }}. Type a command below or click a quick command chip above.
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
                :placeholder="operator ? 'Enter PowerShell / shell command and press Enter…' : 'Operator permissions required'"
              />
              <button type="submit" class="btn btn-sm btn-primary" :disabled="!operator || sendingCmd || !psInput.trim()">
                {{ sendingCmd ? 'Sending…' : 'Run' }}
              </button>
            </form>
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
                <span class="badge" :class="c.online ? 'badge-good' : 'badge-warning'">
                  <span class="status-dot" :class="{ online: c.online }"></span>
                  {{ c.online ? 'online' : 'offline' }}
                </span>
              </td>
              <td>
                <div class="cell-actions">
                  <button class="btn btn-sm btn-primary" @click="openPortal(c, 'powershell')">
                    <Icon name="terminal" :size="13" /> PowerShell
                  </button>
                  <button class="btn btn-sm" @click="openPortal(c, 'display')">
                    <Icon name="monitor" :size="13" /> Display Portal
                  </button>
                  <RouterLink :to="`/tools/remote/software?agent_id=${c.id}`" class="btn btn-sm">
                    <Icon name="box" :size="13" /> Deploy
                  </RouterLink>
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
  </div>
</template>
