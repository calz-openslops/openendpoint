<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { RouterLink, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import StatCard from '../components/StatCard.vue'
import { api } from '../api'
import { toast, copyText } from '../toast'
import { onLive } from '../live'
import { fmtPct, fmtW, fmtTemp, relative, initials, fmtBytes } from '../utils'
import type { Agent } from '../types'

const router = useRouter()
const agents = ref<Agent[]>([])
const loading = ref(true)
const search = ref('')
const statusFilter = ref('all')
const showDeploy = ref(false)
const showSettings = ref(false)
const enrollmentKey = ref('')
const publicUrl = ref('')
const serverVersion = ref('0.4.1')
const deployOS = ref<'linux' | 'windows'>('linux')
const linuxKind = ref<'universal' | 'debian' | 'fedora' | 'arch'>('universal')
let offLive: (() => void) | undefined

const origin = computed(() => (publicUrl.value || '').trim().replace(/\/+$/, '') || window.location.origin)
const isHttpsOrigin = computed(() => origin.value.startsWith('https://'))
const filtered = computed(() =>
  agents.value.filter((a) => {
    const statusOk =
      statusFilter.value === 'all' ||
      (statusFilter.value === 'online' && a.online) ||
      (statusFilter.value === 'offline' && !a.online) ||
      (statusFilter.value === 'disabled' && a.disabled)
    const q = search.value.trim().toLowerCase()
    const searchOk = !q || a.name.toLowerCase().includes(q) || a.hostname.toLowerCase().includes(q) || a.tags.join(' ').toLowerCase().includes(q)
    return statusOk && searchOk
  }),
)

const online = computed(() => agents.value.filter((a) => a.online).length)
const pending = computed(() => agents.value.filter((a) => a.pending_update).length)

async function load(quiet = false) {
  if (!quiet) loading.value = true
  try {
    const res = await api<{ agents: Agent[]; public_url?: string }>('/agents')
    agents.value = res.agents
    if (res.public_url !== undefined) publicUrl.value = res.public_url || ''
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load agents', 'error')
  } finally {
    loading.value = false
  }
}

async function openDeploy() {
  showDeploy.value = true
  if (!enrollmentKey.value) {
    try {
      const s = await api<Record<string, string>>('/settings')
      enrollmentKey.value = s.enrollment_key || ''
      if (s.public_url) publicUrl.value = s.public_url
      serverVersion.value = s.version || serverVersion.value
    } catch {
      /* ignore */
    }
  }
}

const linuxCommand = computed(() => {
  const key = enrollmentKey.value || '<enrollment-key>'
  const base = `--server ${origin.value} --key ${key}`
  if (linuxKind.value === 'debian') {
    return `curl -fLO ${origin.value}/download/openendpoint-agent.deb\nsudo apt install ./openendpoint-agent.deb\nsudo openendpoint-agent enroll ${base}\nsudo openendpoint-agent install-service`
  }
  if (linuxKind.value === 'fedora') {
    return `curl -fLO ${origin.value}/download/openendpoint-agent.rpm\nsudo dnf install ./openendpoint-agent.rpm\nsudo openendpoint-agent enroll ${base}\nsudo openendpoint-agent install-service`
  }
  if (linuxKind.value === 'arch') {
    return `# static binary (works on Arch)\ncurl -fsSL ${origin.value}/download/install.sh | sudo sh -s -- ${base}`
  }
  return `curl -fsSL ${origin.value}/download/install.sh | sudo sh -s -- ${base}`
})

const windowsCommand = computed(() => {
  const key = enrollmentKey.value || '<enrollment-key>'
  return `Invoke-WebRequest "${origin.value}/download/OpenEndpoint-Agent-Setup.exe" -OutFile "$env:TEMP\\OpenEndpoint-Setup.exe"\nStart-Process "$env:TEMP\\OpenEndpoint-Setup.exe" -ArgumentList '--server "${origin.value}" --key "${key}"' -Verb RunAs`
})

const windowsPortable = computed(() => {
  const key = enrollmentKey.value || '<enrollment-key>'
  return `Invoke-WebRequest "${origin.value}/download/agent/windows/x86_64" -OutFile "openendpoint-agent.exe"\n.\\openendpoint-agent.exe enroll --server ${origin.value} --key ${key}\n.\\openendpoint-agent.exe install-service`
})

async function pushUpdate(agent: Agent) {
  try {
    await api(`/agents/${agent.id}/push-update`, { method: 'POST' })
    toast(`Update queued for ${agent.name}`)
    load()
  } catch (e: any) {
    toast(e?.message || 'Failed to queue update', 'error')
  }
}

async function removeAgent(agent: Agent) {
  if (!confirm(`Delete agent "${agent.name}" and all of its telemetry? This cannot be undone.`)) return
  try {
    await api(`/agents/${agent.id}`, { method: 'DELETE' })
    toast('Agent deleted')
    load()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

async function toggleDisabled(agent: Agent) {
  try {
    await api(`/agents/${agent.id}`, { method: 'PATCH', body: { disabled: !agent.disabled } })
    toast(agent.disabled ? 'Agent enabled' : 'Agent disabled')
    load()
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

onMounted(() => {
  load(false)
  offLive = onLive((event) => {
    if (event.type === 'agent_seen' && event.agent_id) {
      const target = agents.value.find((a) => a.id === event.agent_id)
      if (target) {
        target.online = !target.disabled
        target.last_seen = Date.now()
        return
      }
    }
    if (['agent_enrolled', 'update_status', 'agent_updated', 'agent_deleted'].includes(event.type)) {
      clearTimeout(refreshTimer)
      refreshTimer = window.setTimeout(() => load(true), 900)
    }
  })
})
let refreshTimer: number | undefined
onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(refreshTimer)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Fleet endpoints</h1>
        <p class="page-sub">Enrolled PCs and servers shared across Tool 1 (Hardware Monitoring) and Tool 2 (Computer Logs).</p>
      </div>
      <div class="page-actions">
        <button class="btn" @click="showSettings = true"><Icon name="settings" :size="15" /> Enrollment</button>
        <button class="btn btn-primary" @click="openDeploy"><Icon name="plus" :size="15" /> Deploy endpoint</button>
      </div>
    </div>

    <div class="grid cols-4 mb">
      <StatCard label="Total endpoints" :value="String(agents.length)" icon="servers" :hint="`${pending} update${pending === 1 ? '' : 's'} queued`" />
      <StatCard label="Online" :value="String(online)" icon="activity" tone="good" hint="Reported within 2 minutes" />
      <StatCard label="Offline" :value="String(agents.length - online)" icon="clock" :tone="agents.length - online > 0 ? 'warn' : 'default'" hint="Check agent service" />
      <StatCard label="Outdated" :value="String(agents.filter((a) => a.version !== serverVersion).length)" icon="refresh" :tone="agents.filter((a) => a.version !== serverVersion).length ? 'warn' : 'default'" :hint="`Server ${serverVersion}`" />
    </div>

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%">
          <div class="search-box">
            <Icon name="search" />
            <input v-model="search" class="input" placeholder="Search name, hostname or tag…" />
          </div>
          <select v-model="statusFilter" class="select" style="width: 150px">
            <option value="all">All status</option>
            <option value="online">Online</option>
            <option value="offline">Offline</option>
            <option value="disabled">Disabled</option>
          </select>
          <span class="faint" style="font-size: 12px; margin-left: auto">{{ filtered.length }} shown</span>
          <button class="btn btn-sm" @click="load(true)"><Icon name="refresh" :size="14" /> Refresh</button>
        </div>
      </div>
      <div class="table-wrap">
        <table class="data">
          <thead>
            <tr>
              <th>Endpoint</th>
              <th>Status</th>
              <th>Platform</th>
              <th>Version</th>
              <th>CPU</th>
              <th>Memory</th>
              <th>Temp</th>
              <th>Power</th>
              <th>Last seen</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading"><td colspan="10"><div class="empty"><span class="spinner"></span> Loading endpoints…</div></td></tr>
            <tr v-else-if="!filtered.length"><td colspan="10"><div class="empty"><Icon name="servers" /> No endpoints match this filter.</div></td></tr>
            <tr v-for="a in filtered" :key="a.id" class="pointer" @click="router.push(`/endpoints/${a.id}`)">
              <td>
                <div class="agent-cell">
                  <div class="agent-avatar">{{ initials(a.name) }}</div>
                  <div>
                    <div class="cell-main">{{ a.name }}</div>
                    <div class="cell-sub">{{ a.hostname }}<span v-if="a.tags.length"> · {{ a.tags.join(', ') }}</span></div>
                  </div>
                </div>
              </td>
              <td>
                <div class="inline" style="gap: 6px">
                  <span class="badge" :class="a.disabled ? 'badge-neutral' : a.online ? 'badge-good' : 'badge-warning'">
                    <span class="status-dot" :class="{ online: a.online && !a.disabled }"></span>
                    {{ a.disabled ? 'disabled' : a.online ? 'online' : 'offline' }}
                  </span>
                  <span
                    v-if="a.connected_via"
                    class="badge"
                    :class="a.connected_via === 'https' ? 'badge-good' : 'badge-neutral'"
                    :title="a.last_ip ? `Connected via ${a.connected_via.toUpperCase()} from ${a.last_ip}` : a.connected_via.toUpperCase()"
                  >
                    {{ a.connected_via.toUpperCase() }}
                  </span>
                </div>
              </td>
              <td><span class="inline" style="text-transform: capitalize"><Icon :name="a.os === 'windows' ? 'monitor' : 'servers'" :size="14" /> {{ a.os }} · {{ a.arch }}</span></td>
              <td>
                <span class="mono">v{{ a.version }}</span>
                <span v-if="a.pending_update" class="badge badge-warning" style="margin-left: 6px">update</span>
              </td>
              <td class="num">{{ fmtPct(a.cpu_pct) }}</td>
              <td class="num">{{ fmtPct(a.mem_pct) }} <span class="faint">· {{ fmtBytes(a.mem_used) }}</span></td>
              <td><span class="temperature">{{ fmtTemp(a.cpu_temp_c) }}<span class="temp-bar" :class="a.cpu_temp_c && a.cpu_temp_c >= 85 ? 'hot' : a.cpu_temp_c && a.cpu_temp_c >= 70 ? 'warm' : ''"><i :style="{ width: Math.min(100, a.cpu_temp_c || 0) + '%' }"></i></span></span></td>
              <td class="num">{{ fmtW(a.system_power_w) }}</td>
              <td class="nowrap" :title="a.last_seen ? new Date(a.last_seen).toLocaleString() : 'never'">{{ relative(a.last_seen) }}</td>
              <td @click.stop>
                <div class="cell-actions">
                  <button class="btn btn-icon btn-sm" title="Push update" @click="pushUpdate(a)"><Icon name="upload" :size="14" /></button>
                  <button class="btn btn-icon btn-sm" title="Enable / disable" @click="toggleDisabled(a)"><Icon :name="a.disabled ? 'play' : 'lock'" :size="14" /></button>
                  <button class="btn btn-icon btn-sm btn-danger" title="Delete" @click="removeAgent(a)"><Icon name="trash" :size="14" /></button>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <Modal :open="showDeploy" title="Deploy an OpenEndpoint agent" subtitle="Enrollment key is required once; the agent stores a unique key afterwards." width="780px" @close="showDeploy = false">
      <div class="mini-stat mb" style="display: flex; align-items: center; justify-content: space-between; gap: 10px; flex-wrap: wrap">
        <div class="inline wrap" style="gap: 8px">
          <span class="badge" :class="isHttpsOrigin ? 'badge-good' : 'badge-warning'">
            <Icon :name="isHttpsOrigin ? 'lock' : 'alert'" :size="12" />
            {{ isHttpsOrigin ? 'HTTPS' : 'HTTP' }}
          </span>
          <span style="font-size: 12.5px">Pointing agents to <code class="mono">{{ origin }}</code></span>
        </div>
        <RouterLink to="/settings?tab=deployment" class="btn btn-sm" @click="showDeploy = false">
          Configure HTTPS domain
        </RouterLink>
      </div>

      <div class="tabs">
        <button class="tab" :class="{ active: deployOS === 'linux' }" @click="deployOS = 'linux'">Linux</button>
        <button class="tab" :class="{ active: deployOS === 'windows' }" @click="deployOS = 'windows'">Windows</button>
      </div>

      <div v-if="deployOS === 'linux'">
        <div class="toolbar mb">
          <button class="chip" :class="{ active: linuxKind === 'universal' }" @click="linuxKind = 'universal'">Universal / static</button>
          <button class="chip" :class="{ active: linuxKind === 'debian' }" @click="linuxKind = 'debian'">Debian / Ubuntu</button>
          <button class="chip" :class="{ active: linuxKind === 'fedora' }" @click="linuxKind = 'fedora'">Fedora / RHEL</button>
          <button class="chip" :class="{ active: linuxKind === 'arch' }" @click="linuxKind = 'arch'">Arch</button>
        </div>
        <p class="page-sub mb">
          <template v-if="linuxKind === 'universal'">One-line installer for any glibc or musl distribution. It installs a systemd unit and starts the agent.</template>
          <template v-else-if="linuxKind === 'debian'">Native <code>.deb</code> package with systemd integration.</template>
          <template v-else-if="linuxKind === 'fedora'">Native RPM package for Fedora, RHEL, Alma and Rocky Linux.</template>
          <template v-else>The static binary and universal installer are fully compatible with Arch; a PKGBUILD is included in the source tree.</template>
        </p>
        <div class="code-block">{{ linuxCommand }}<button class="copy-btn" @click="copyText(linuxCommand)"><Icon name="copy" :size="14" /></button></div>
        <div class="auth-note" style="margin-top: 12px">Run as root. Collection of RAPL power counters and <code>/var/log/auth.log</code> requires the systemd service privileges.</div>
      </div>

      <div v-else>
        <p class="page-sub mb">
          Self-contained <strong>one-time Windows installer</strong>. It installs the agent, registers a boot task running as SYSTEM, enrolls the machine and starts streaming immediately. Re-running it upgrades the installation.
        </p>
        <div class="code-block">{{ windowsCommand }}<button class="copy-btn" @click="copyText(windowsCommand)"><Icon name="copy" :size="14" /></button></div>
        <div class="divider"></div>
        <div class="label mb">Or use the portable agent binary</div>
        <div class="code-block">{{ windowsPortable }}<button class="copy-btn" @click="copyText(windowsPortable)"><Icon name="copy" :size="14" /></button></div>
      </div>

      <template #footer>
        <button class="btn" @click="copyText(origin + '/download/install.sh')"><Icon name="copy" :size="14" /> Copy installer URL</button>
        <button class="btn btn-primary" @click="showDeploy = false">Done</button>
      </template>
    </Modal>

    <Modal :open="showSettings" title="Fleet enrollment" subtitle="Rotate the shared enrollment key if it leaks." @close="showSettings = false">
      <div class="field mb">
        <label class="label">Enrollment key</label>
        <div class="inline">
          <input class="input mono" :value="enrollmentKey || '••••••••••••'" readonly />
          <button class="btn btn-icon" @click="copyText(enrollmentKey)"><Icon name="copy" :size="15" /></button>
        </div>
        <p class="auth-note" style="margin-top: 6px">Changing the key prevents new enrollments but existing agents remain authenticated. Manage rotation in Settings.</p>
      </div>
      <div class="kv">
        <dt>Server version</dt><dd>v{{ serverVersion }}</dd>
        <dt>Install scripts</dt><dd class="mono">{{ origin }}/download/install.sh</dd>
        <dt>Agent downloads</dt><dd class="mono">{{ origin }}/download/agent/linux/x86_64</dd>
      </div>
      <template #footer><button class="btn btn-primary" @click="showSettings = false">Close</button></template>
    </Modal>
  </div>
</template>
