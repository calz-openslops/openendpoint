<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import Icon from '../components/Icon.vue'
import { api } from '../api'
import { onLive } from '../live'
import { fmtBytes, fmtPct, fmtTemp, fmtW, initials, relative } from '../utils'
import type { Agent, GpuDeviceTelemetry, StorageDriveTelemetry } from '../types'

type SortKey = 'name' | 'cpu_pct' | 'mem_pct' | 'gpu_pct' | 'disk_pct' | 'system_power_w' | 'battery_health_pct' | 'online'

const route = useRoute()
const router = useRouter()

const agents = ref<Agent[]>([])
const loading = ref(true)
const refreshing = ref(false)
const error = ref('')
const search = ref('')
const statusFilter = ref<'all' | 'online' | 'offline'>('all')
const sortKey = ref<SortKey>('name')
const sortDir = ref<'asc' | 'desc'>('asc')
const updatedAt = ref(0)

let liveOff: (() => void) | undefined
let syncTimer: number | undefined

async function load(quiet = false) {
  if (!quiet) loading.value = true
  else refreshing.value = true
  error.value = ''
  try {
    const res = await api<{ agents: Agent[] }>('/agents')
    agents.value = res.agents
    updatedAt.value = Date.now()
  } catch (e: any) {
    error.value = e?.message || 'Could not load computers'
  } finally {
    loading.value = false
    refreshing.value = false
  }
}

function toggleSort(key: SortKey) {
  if (sortKey.value === key) {
    sortDir.value = sortDir.value === 'asc' ? 'desc' : 'asc'
  } else {
    sortKey.value = key
    sortDir.value = key === 'name' ? 'asc' : 'desc'
  }
}

function sortMark(key: SortKey) {
  if (sortKey.value !== key) return ''
  return sortDir.value === 'asc' ? ' ↑' : ' ↓'
}

const onlineCount = computed(() => agents.value.filter((a) => a.online && !a.disabled).length)
const totalLiveWatts = computed(() =>
  agents.value
    .filter((a) => a.online && !a.disabled)
    .reduce((acc, a) => acc + (a.system_power_w || 0), 0),
)

const filtered = computed(() => {
  const q = search.value.trim().toLowerCase()
  const list = agents.value.filter((a) => {
    if (statusFilter.value === 'online' && !(a.online && !a.disabled)) return false
    if (statusFilter.value === 'offline' && (a.online && !a.disabled)) return false
    if (!q) return true
    return (
      a.name.toLowerCase().includes(q) ||
      a.hostname.toLowerCase().includes(q) ||
      a.os.toLowerCase().includes(q) ||
      a.tags.join(' ').toLowerCase().includes(q)
    )
  })

  const dir = sortDir.value === 'asc' ? 1 : -1
  return [...list].sort((a, b) => {
    if (sortKey.value === 'name') {
      return a.name.localeCompare(b.name) * dir
    }
    if (sortKey.value === 'online') {
      return ((a.online ? 1 : 0) - (b.online ? 1 : 0)) * dir
    }
    const av = (a as any)[sortKey.value] ?? -1
    const bv = (b as any)[sortKey.value] ?? -1
    return (Number(av) - Number(bv)) * dir
  })
})

function pctTone(v: number | null | undefined) {
  if (v == null) return ''
  if (v >= 85) return 'crit'
  if (v >= 65) return 'warn'
  return ''
}

function batteryTone(health: number | null | undefined) {
  if (health == null) return ''
  if (health < 60) return 'crit'
  if (health < 80) return 'warn'
  return 'good'
}

function hasBattery(a: Agent) {
  return a.battery_health_pct != null || a.battery_pct != null
}

function internalStorageSummary(a: Agent) {
  const drives = (a.storage_health || []).filter((d) => {
    const iface = (d.interface || '').toLowerCase()
    return !iface.includes('usb') && !iface.includes('removable')
  })
  const fallbackCount = (a.storage_drives || []).filter((d) => {
    const iface = (d.interface || '').toLowerCase()
    return !iface.includes('usb') && !iface.includes('removable')
  }).length
  const count = drives.length || fallbackCount
  const temps = drives.map((d) => d.temp_c).filter((v): v is number => typeof v === 'number')
  const lives = drives.map((d) => d.lifespan_pct).filter((v): v is number => typeof v === 'number')
  const maxTemp = temps.length ? Math.max(...temps) : null
  const minLife = lives.length ? Math.min(...lives) : null
  const unhealthy = drives.some((d) => ['unhealthy', 'critical', 'failed'].includes((d.health_status || '').toLowerCase()))
  const pct = a.disk_pct
  let tone = pctTone(pct)
  if (unhealthy || (maxTemp != null && maxTemp >= 70) || (minLife != null && minLife <= 15)) tone = 'crit'
  else if ((maxTemp != null && maxTemp >= 55) || (minLife != null && minLife <= 30)) tone = tone || 'warn'
  return { count, pct, maxTemp, minLife, tone }
}

function gpuSummary(a: Agent) {
  const list = Array.isArray(a.gpu_telemetry) ? a.gpu_telemetry : []
  const primary = list.find((g) => g.kind === 'Discrete' && (g.pct ?? 0) > 0) || list[0] || null
  const pct = a.gpu_pct ?? primary?.pct ?? null
  const temp = a.gpu_temp_c ?? primary?.temp_c ?? null
  const rawName = primary?.name || a.gpu_model || ''
  const shortName = rawName
    .replace(/\(R\)|\(TM\)|Graphics|Corporation/gi, '')
    .replace(/\s+/g, ' ')
    .trim()
  const label = list.length > 1
    ? `${list.length} GPUs`
    : primary
      ? `GPU ${primary.index}${primary.kind === 'Integrated' ? ' iGPU' : ''}`
      : shortName
        ? shortName.slice(0, 18)
        : ''
  return { pct, temp, label, title: list.map((g) => `GPU ${g.index}: ${g.name} (${g.kind})`).join('\n') || rawName }
}

function patchLiveMetric(event: any) {
  const idx = agents.value.findIndex((a) => a.id === event.agent_id)
  if (idx === -1) {
    scheduleSync()
    return
  }
  const cur = agents.value[idx]
  const memUsed = typeof event.mem_used === 'number' ? event.mem_used : cur.mem_used
  const memTotal = typeof event.mem_total === 'number' ? event.mem_total : cur.mem_total
  const memPct = memUsed != null && memTotal && memTotal > 0 ? (memUsed / memTotal) * 100 : cur.mem_pct
  const diskUsed = typeof event.disk_used === 'number' ? event.disk_used : cur.disk_used
  const diskTotal = typeof event.disk_total === 'number' ? event.disk_total : cur.disk_total
  const diskPct = diskUsed != null && diskTotal && diskTotal > 0 ? (diskUsed / diskTotal) * 100 : cur.disk_pct
  const storageHealth = Array.isArray(event.extra?.storage_drives)
    ? (event.extra.storage_drives as StorageDriveTelemetry[])
    : cur.storage_health
  const gpuTelemetry = Array.isArray(event.extra?.gpus)
    ? (event.extra.gpus as GpuDeviceTelemetry[])
    : cur.gpu_telemetry
  agents.value[idx] = {
    ...cur,
    online: !cur.disabled,
    last_seen: Date.now(),
    cpu_pct: typeof event.cpu_pct === 'number' ? event.cpu_pct : cur.cpu_pct,
    mem_used: memUsed,
    mem_total: memTotal,
    mem_pct: memPct,
    gpu_pct: typeof event.gpu_pct === 'number' ? event.gpu_pct : cur.gpu_pct,
    cpu_temp_c: typeof event.cpu_temp_c === 'number' ? event.cpu_temp_c : cur.cpu_temp_c,
    gpu_temp_c: typeof event.gpu_temp_c === 'number' ? event.gpu_temp_c : cur.gpu_temp_c,
    system_power_w: typeof event.system_power_w === 'number' ? event.system_power_w : cur.system_power_w,
    cpu_power_w: typeof event.cpu_power_w === 'number' ? event.cpu_power_w : cur.cpu_power_w,
    gpu_power_w: typeof event.gpu_power_w === 'number' ? event.gpu_power_w : cur.gpu_power_w,
    disk_used: diskUsed,
    disk_total: diskTotal,
    disk_pct: diskPct,
    storage_health: storageHealth,
    gpu_telemetry: gpuTelemetry,
    battery_pct: typeof event.battery_pct === 'number' ? event.battery_pct : cur.battery_pct,
    battery_health_pct: typeof event.battery_health_pct === 'number' ? event.battery_health_pct : cur.battery_health_pct,
    battery_cycles: typeof event.battery_cycles === 'number' ? event.battery_cycles : cur.battery_cycles,
    battery_state: typeof event.battery_state === 'string' ? event.battery_state : cur.battery_state,
  }
  updatedAt.value = Date.now()
}

function scheduleSync() {
  clearTimeout(syncTimer)
  syncTimer = window.setTimeout(() => load(true), 1200)
}

onMounted(async () => {
  const legacyId = typeof route.query.agent_id === 'string' ? route.query.agent_id : ''
  if (legacyId) {
    router.replace(`/tools/hardware/${encodeURIComponent(legacyId)}`)
    return
  }
  await load()
  liveOff = onLive((event) => {
    if (event.type === 'metrics' && event.agent_id) {
      patchLiveMetric(event)
    } else if (event.type === 'agent_seen' && event.agent_id) {
      const target = agents.value.find((a) => a.id === event.agent_id)
      if (target) {
        target.online = !target.disabled
        target.last_seen = Date.now()
      } else {
        scheduleSync()
      }
    } else if (['agent_enrolled', 'agent_updated', 'agent_deleted'].includes(event.type)) {
      scheduleSync()
    }
  })
})

onBeforeUnmount(() => {
  liveOff?.()
  clearTimeout(syncTimer)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Hardware &amp; Energy</h1>
        <p class="page-sub">
          Live performance and power table across all computers. Click any computer to open detailed graphs.
        </p>
      </div>
      <div class="page-actions">
        <span class="live-pill" :title="updatedAt ? `Last update ${relative(updatedAt)}` : 'Listening for live updates'">
          <span class="live-pill-dot"></span>
          Live · {{ onlineCount }}/{{ agents.length }} online
        </span>
        <button class="btn btn-icon" :disabled="refreshing" title="Refresh" @click="load(true)">
          <Icon name="refresh" :size="16" :class="refreshing ? 'spinner' : ''" />
        </button>
        <RouterLink to="/tools/reporting/energy" class="btn">
          <Icon name="file" :size="15" /> Org Monthly Energy
        </RouterLink>
      </div>
    </div>

    <div v-if="error" class="card mb" style="padding: 16px; border-color: var(--crit)">
      <div class="inline" style="color: var(--crit)"><Icon name="alert" :size="16" /> {{ error }}</div>
    </div>

    <div class="card flush">
      <div class="card-head" style="padding-bottom: 14px">
        <div class="toolbar" style="width: 100%">
          <div class="search-box">
            <Icon name="search" />
            <input v-model="search" class="input" placeholder="Search hostname, computer name, OS, or tag…" />
          </div>
          <div class="range-pills">
            <button class="range-pill" :class="{ active: statusFilter === 'all' }" @click="statusFilter = 'all'">All ({{ agents.length }})</button>
            <button class="range-pill" :class="{ active: statusFilter === 'online' }" @click="statusFilter = 'online'">Online ({{ onlineCount }})</button>
            <button class="range-pill" :class="{ active: statusFilter === 'offline' }" @click="statusFilter = 'offline'">Offline ({{ agents.length - onlineCount }})</button>
          </div>
          <div class="faint mono" style="font-size: 12px; margin-left: auto">
            Live draw: <strong style="color: var(--text)">{{ fmtW(totalLiveWatts) }}</strong>
          </div>
        </div>
      </div>

      <div class="table-wrap">
        <table class="data sheet-table">
          <thead>
            <tr>
              <th class="sortable" @click="toggleSort('name')">Computer / Hostname{{ sortMark('name') }}</th>
              <th class="sortable" @click="toggleSort('cpu_pct')">CPU{{ sortMark('cpu_pct') }}</th>
              <th class="sortable" @click="toggleSort('mem_pct')">RAM{{ sortMark('mem_pct') }}</th>
              <th class="sortable" @click="toggleSort('gpu_pct')">GPU{{ sortMark('gpu_pct') }}</th>
              <th class="sortable" @click="toggleSort('disk_pct')">Storage{{ sortMark('disk_pct') }}</th>
              <th class="sortable num" @click="toggleSort('system_power_w')">Power{{ sortMark('system_power_w') }}</th>
              <th class="sortable" @click="toggleSort('battery_health_pct')">Battery Lifespan{{ sortMark('battery_health_pct') }}</th>
              <th class="sortable" @click="toggleSort('online')">Status{{ sortMark('online') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-if="loading">
              <td colspan="8"><div class="empty"><span class="spinner"></span> Loading live computers…</div></td>
            </tr>
            <tr v-else-if="!agents.length">
              <td colspan="8">
                <div class="empty">
                  <Icon name="servers" />
                  <div style="font-size: 15px; color: var(--text); font-weight: 600">No computers enrolled yet</div>
                  <p style="max-width: 420px; margin: 8px auto 16px">
                    Enroll your organization’s endpoints to monitor live CPU, RAM, GPU, internal storage, power draw and laptop battery lifespan here.
                  </p>
                  <RouterLink to="/endpoints" class="btn btn-primary">
                    <Icon name="plus" :size="15" /> Deploy an endpoint
                  </RouterLink>
                </div>
              </td>
            </tr>
            <tr v-else-if="!filtered.length">
              <td colspan="8"><div class="empty">No computers match your filter.</div></td>
            </tr>
            <tr
              v-for="a in filtered"
              :key="a.id"
              class="pointer"
              @click="router.push(`/tools/hardware/${a.id}`)"
            >
              <td>
                <div class="agent-cell">
                  <div class="agent-avatar">{{ initials(a.name) }}</div>
                  <div style="min-width: 0">
                    <div class="cell-main truncate">{{ a.name }}</div>
                    <div class="cell-sub">{{ a.hostname }} · <span style="text-transform: capitalize">{{ a.os }}</span></div>
                  </div>
                </div>
              </td>

              <!-- CPU -->
              <td>
                <div class="meter-cell">
                  <div class="meter-top">
                    <span class="mono" style="font-weight: 700">{{ fmtPct(a.cpu_pct, 1) }}</span>
                    <span v-if="a.cpu_temp_c != null" class="faint mono" style="font-size: 11px">{{ fmtTemp(a.cpu_temp_c) }}</span>
                  </div>
                  <div class="meter-bar" :class="pctTone(a.cpu_pct)">
                    <i :style="{ width: Math.min(100, Math.max(0, a.cpu_pct || 0)) + '%' }"></i>
                  </div>
                </div>
              </td>

              <!-- RAM -->
              <td>
                <div class="meter-cell">
                  <div class="meter-top">
                    <span class="mono" style="font-weight: 700">{{ fmtPct(a.mem_pct, 1) }}</span>
                    <span v-if="a.mem_total" class="faint mono" style="font-size: 11px">{{ fmtBytes(a.mem_used, 1) }} / {{ fmtBytes(a.mem_total, 0) }}</span>
                  </div>
                  <div class="meter-bar" :class="pctTone(a.mem_pct)">
                    <i :style="{ width: Math.min(100, Math.max(0, a.mem_pct || 0)) + '%' }"></i>
                  </div>
                </div>
              </td>

              <!-- GPU (Auto GPU 0 Integrated + Discrete) -->
              <td :title="gpuSummary(a).title">
                <div v-if="gpuSummary(a).pct != null" class="meter-cell">
                  <div class="meter-top">
                    <span class="mono" style="font-weight: 700">{{ fmtPct(gpuSummary(a).pct, 1) }}</span>
                    <span class="faint mono" style="font-size: 11px">
                      <template v-if="gpuSummary(a).temp != null">{{ fmtTemp(gpuSummary(a).temp) }}</template>
                      <template v-else-if="gpuSummary(a).label">{{ gpuSummary(a).label }}</template>
                    </span>
                  </div>
                  <div class="meter-bar" :class="pctTone(gpuSummary(a).pct)">
                    <i :style="{ width: Math.min(100, Math.max(0, gpuSummary(a).pct || 0)) + '%' }"></i>
                  </div>
                </div>
                <span v-else-if="a.gpu_model" class="faint" style="font-size: 11.5px">{{ gpuSummary(a).label || 'GPU 0' }}</span>
                <span v-else class="faint">—</span>
              </td>

              <!-- Storage (Internal Motherboard Drives) -->
              <td>
                <div v-if="internalStorageSummary(a).pct != null || internalStorageSummary(a).count > 0" class="meter-cell">
                  <div class="meter-top">
                    <span class="mono" style="font-weight: 700">{{ fmtPct(internalStorageSummary(a).pct, 0) }}</span>
                    <span class="faint mono" style="font-size: 11px">
                      <template v-if="internalStorageSummary(a).maxTemp != null">{{ fmtTemp(internalStorageSummary(a).maxTemp) }}</template>
                      <template v-if="internalStorageSummary(a).minLife != null"> · {{ internalStorageSummary(a).minLife?.toFixed(0) }}% life</template>
                      <template v-if="internalStorageSummary(a).maxTemp == null && internalStorageSummary(a).minLife == null && internalStorageSummary(a).count > 0">
                        {{ internalStorageSummary(a).count }} {{ internalStorageSummary(a).count === 1 ? 'drive' : 'drives' }}
                      </template>
                    </span>
                  </div>
                  <div class="meter-bar" :class="internalStorageSummary(a).tone">
                    <i :style="{ width: Math.min(100, Math.max(0, internalStorageSummary(a).pct || 0)) + '%' }"></i>
                  </div>
                </div>
                <span v-else class="faint">—</span>
              </td>

              <!-- Power -->
              <td class="num">
                <div class="mono" style="font-weight: 700; color: var(--primary-ink)">{{ fmtW(a.system_power_w) }}</div>
                <div v-if="a.cpu_power_w != null || a.gpu_power_w != null" class="cell-sub mono">
                  CPU {{ fmtW(a.cpu_power_w) }} · GPU {{ fmtW(a.gpu_power_w) }}
                </div>
              </td>

              <!-- Battery Lifespan -->
              <td>
                <div v-if="hasBattery(a)" class="meter-cell">
                  <div class="meter-top">
                    <span class="mono" style="font-weight: 700">
                      {{ a.battery_health_pct != null ? `${a.battery_health_pct.toFixed(0)}% health` : `${a.battery_pct?.toFixed(0)}% charge` }}
                    </span>
                    <span class="faint mono" style="font-size: 11px">
                      <template v-if="a.battery_pct != null && a.battery_health_pct != null">{{ a.battery_pct.toFixed(0) }}%</template>
                      <template v-if="a.battery_cycles != null"> · {{ a.battery_cycles }} cyc</template>
                    </span>
                  </div>
                  <div class="meter-bar" :class="batteryTone(a.battery_health_pct ?? a.battery_pct)">
                    <i :style="{ width: Math.min(100, Math.max(0, a.battery_health_pct ?? a.battery_pct ?? 0)) + '%' }"></i>
                  </div>
                </div>
                <span v-else class="faint" style="font-size: 12px">Desktop / AC</span>
              </td>

              <!-- Status -->
              <td>
                <span class="badge" :class="a.disabled ? 'badge-neutral' : a.online ? 'badge-good' : 'badge-warning'">
                  <span class="status-dot" :class="{ online: a.online && !a.disabled }"></span>
                  {{ a.disabled ? 'disabled' : a.online ? 'online' : 'offline' }}
                </span>
                <div class="cell-sub">{{ relative(a.last_seen) }}</div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>
