<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import EndpointChart from '../components/EndpointChart.vue'
import SeverityBadge from '../components/SeverityBadge.vue'
import ToolTabs from '../components/ToolTabs.vue'
import { api } from '../api'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { canOperate } from '../session'
import { findToolById } from '../tools'
import { baseOption, lineSeries, timeAxis, valueAxis, tooltipTimeFormatter, getPalette } from '../charts'
import { theme } from '../theme'
import { fmtBytes, fmtEnergy, fmtNumber, fmtPct, fmtTemp, fmtW, relative } from '../utils'

interface WidgetCatalogItem {
  type: string
  label: string
  tool: string
  wide?: boolean
}

const WIDGET_CATALOG: WidgetCatalogItem[] = [
  { type: 'fleet_summary', label: 'Fleet Status (Online / Offline)', tool: 'Platform' },
  { type: 'hardware_kpis', label: 'Hardware & Energy KPIs', tool: 'Tool 1' },
  { type: 'power_chart', label: 'Power Draw Chart', tool: 'Tool 1', wide: true },
  { type: 'resource_chart', label: 'CPU / Memory / GPU Chart', tool: 'Tool 1', wide: true },
  { type: 'log_summary', label: 'Log Counts by Severity', tool: 'Tool 2' },
  { type: 'security_logs', label: 'Recent Security Logs', tool: 'Tool 2', wide: true },
  { type: 'inventory_summary', label: 'Computer Inventory Summary', tool: 'Tool 3' },
  { type: 'remote_summary', label: 'Remote & Software Deployments', tool: 'Tool 4' },
  { type: 'open_alerts', label: 'Open Alerts Feed', tool: 'Tool 5', wide: true },
]

interface CustomDashboard {
  id: string
  name: string
  description: string
  widgets: string[]
  hours: number
  created_by: string
  updated_at: number
}

const toolTabs = findToolById('tool6')?.tabs || []
const operator = computed(() => canOperate())
const dashboards = ref<CustomDashboard[]>([])
const activeId = ref('')
const editingLayout = ref(false)
const loading = ref(true)
const saving = ref(false)

// Live data backing all widgets
const dashData = ref<any>(null)
const reportData = ref<any>(null)

// Draft state when customizing
const draftName = ref('Default Custom Dashboard')
const draftHours = ref(24)
const draftWidgets = ref<string[]>(['fleet_summary', 'hardware_kpis', 'power_chart', 'open_alerts'])

const showCreate = ref(false)
const newForm = reactive({ name: '', description: '' })

const activeDashboard = computed(() => dashboards.value.find((d) => d.id === activeId.value) || null)

async function loadDashboards() {
  loading.value = true
  try {
    const res = await api<{ dashboards: CustomDashboard[] }>('/reporting/dashboards')
    dashboards.value = res.dashboards
    if (dashboards.value.length && !activeId.value) {
      selectDashboard(dashboards.value[0])
    } else if (activeDashboard.value) {
      selectDashboard(activeDashboard.value)
    } else {
      await loadWidgetData(draftHours.value)
    }
  } catch (e: any) {
    toast(e?.message || 'Failed to load custom dashboards', 'error')
  } finally {
    loading.value = false
  }
}

async function selectDashboard(d: CustomDashboard) {
  activeId.value = d.id
  draftName.value = d.name
  draftHours.value = d.hours || 24
  draftWidgets.value = Array.isArray(d.widgets) && d.widgets.length ? [...d.widgets] : ['fleet_summary', 'hardware_kpis']
  editingLayout.value = false
  await loadWidgetData(draftHours.value)
}

async function loadWidgetData(hours: number) {
  try {
    const [d, r] = await Promise.all([
      api<any>(`/dashboard?hours=${hours}`),
      api<any>('/reporting/run', {
        method: 'POST',
        body: { sources: ['tool1', 'tool2', 'tool3', 'tool4', 'tool5'], hours, agent_ids: [] },
      }),
    ])
    dashData.value = d
    reportData.value = r
  } catch {
    /* ignore */
  }
}

function addWidget(type: string) {
  if (!draftWidgets.value.includes(type)) {
    draftWidgets.value = [...draftWidgets.value, type]
  }
}

function removeWidget(type: string) {
  draftWidgets.value = draftWidgets.value.filter((w) => w !== type)
}

function moveWidget(index: number, delta: number) {
  const target = index + delta
  if (target < 0 || target >= draftWidgets.value.length) return
  const next = [...draftWidgets.value]
  const [item] = next.splice(index, 1)
  next.splice(target, 0, item)
  draftWidgets.value = next
}

async function createDashboard() {
  if (!newForm.name.trim()) {
    toast('Dashboard name is required', 'error')
    return
  }
  saving.value = true
  try {
    const res = await api<{ id: string }>('/reporting/dashboards', {
      method: 'POST',
      body: {
        name: newForm.name.trim(),
        description: newForm.description.trim(),
        widgets: ['fleet_summary', 'hardware_kpis', 'power_chart', 'open_alerts'],
        hours: 24,
      },
    })
    showCreate.value = false
    newForm.name = ''
    newForm.description = ''
    activeId.value = res.id
    await loadDashboards()
    editingLayout.value = true
    toast('Custom dashboard created')
  } catch (e: any) {
    toast(e?.message || 'Failed to create dashboard', 'error')
  } finally {
    saving.value = false
  }
}

async function saveLayout() {
  saving.value = true
  try {
    if (activeDashboard.value) {
      await api(`/reporting/dashboards/${activeDashboard.value.id}`, {
        method: 'PATCH',
        body: {
          name: draftName.value.trim() || activeDashboard.value.name,
          description: activeDashboard.value.description || '',
          widgets: draftWidgets.value,
          hours: draftHours.value,
        },
      })
      toast('Dashboard saved')
    } else {
      const res = await api<{ id: string }>('/reporting/dashboards', {
        method: 'POST',
        body: {
          name: draftName.value.trim() || 'My Dashboard',
          description: '',
          widgets: draftWidgets.value,
          hours: draftHours.value,
        },
      })
      activeId.value = res.id
      toast('Dashboard saved')
    }
    editingLayout.value = false
    await loadDashboards()
  } catch (e: any) {
    toast(e?.message || 'Failed to save dashboard', 'error')
  } finally {
    saving.value = false
  }
}

async function deleteDashboard() {
  if (!activeDashboard.value) return
  const ok = await confirmDialog({
    title: 'Delete Dashboard',
    message: `Delete custom dashboard "${activeDashboard.value.name}"?`,
    confirmText: 'Delete Dashboard',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/reporting/dashboards/${activeDashboard.value.id}`, { method: 'DELETE' })
    activeId.value = ''
    toast('Dashboard deleted')
    await loadDashboards()
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

function widgetMeta(type: string) {
  return WIDGET_CATALOG.find((w) => w.type === type) || { type, label: type, tool: 'Tool' }
}

const powerOption = computed(() => {
  void theme.mode
  const c = getPalette()
  const s = dashData.value?.series || []
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtW }, { valueFormatter: fmtW }]) },
    xAxis: timeAxis(draftHours.value * 3_600_000),
    yAxis: valueAxis('Watts', (v: number) => `${v}W`),
    series: [
      lineSeries('System', s.map((p: any) => [p.ts, p.system_power_w]), c.primary, true),
      lineSeries('CPU', s.map((p: any) => [p.ts, p.cpu_power_w]), c.accent),
    ],
  }
})

const resourceOption = computed(() => {
  void theme.mode
  const c = getPalette()
  const s = dashData.value?.series || []
  return {
    ...baseOption(),
    tooltip: { ...baseOption().tooltip, formatter: tooltipTimeFormatter([{ valueFormatter: fmtPct }, { valueFormatter: fmtPct }]) },
    xAxis: timeAxis(draftHours.value * 3_600_000),
    yAxis: valueAxis('%', (v: number) => `${v}%`),
    series: [
      lineSeries('CPU', s.map((p: any) => [p.ts, p.cpu_pct]), c.primary, true),
      lineSeries('Memory', s.map((p: any) => [p.ts, p.mem_pct]), c.violet, true),
    ],
  }
})

onMounted(loadDashboards)
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Custom Dashboards</h1>
        <p class="page-sub">Pin widgets from any tool to build your own live control view.</p>
      </div>
      <div class="page-actions">
        <select
          v-if="dashboards.length"
          :value="activeId"
          class="select"
          style="width: 210px"
          @change="(e) => { const d = dashboards.find((x) => x.id === (e.target as HTMLSelectElement).value); if (d) selectDashboard(d) }"
        >
          <option v-for="d in dashboards" :key="d.id" :value="d.id">{{ d.name }}</option>
        </select>
        <button v-if="operator" class="btn" @click="showCreate = true"><Icon name="plus" :size="15" /> New</button>
        <button v-if="operator && !editingLayout" class="btn btn-primary" @click="editingLayout = true">
          <Icon name="edit" :size="15" /> Customize
        </button>
        <button v-if="operator && editingLayout" class="btn btn-primary" :disabled="saving" @click="saveLayout">
          <Icon name="check" :size="15" /> {{ saving ? 'Saving…' : 'Save layout' }}
        </button>
        <button v-if="operator && activeDashboard && editingLayout" class="btn btn-danger btn-icon" title="Delete dashboard" @click="deleteDashboard">
          <Icon name="trash" :size="15" />
        </button>
      </div>
    </div>

    <ToolTabs :tabs="toolTabs" />

    <!-- Customize Panel -->
    <div v-if="editingLayout" class="card mb">
      <div class="card-body form-grid">
        <div class="form-row">
          <div class="field">
            <label class="label">Dashboard name</label>
            <input v-model="draftName" class="input" placeholder="My Security Dashboard" />
          </div>
          <div class="field">
            <label class="label">Default time range</label>
            <div class="range-pills">
              <button v-for="r in [{ h: 1, l: '1H' }, { h: 6, l: '6H' }, { h: 24, l: '24H' }, { h: 168, l: '7D' }, { h: 720, l: '30D' }]" :key="r.h" class="range-pill" :class="{ active: draftHours === r.h }" @click="draftHours = r.h; loadWidgetData(r.h)">{{ r.l }}</button>
            </div>
          </div>
        </div>
        <div class="field">
          <label class="label">Add or remove widgets</label>
          <div class="inline wrap" style="gap: 7px">
            <button
              v-for="w in WIDGET_CATALOG"
              :key="w.type"
              class="chip"
              :class="{ active: draftWidgets.includes(w.type) }"
              @click="draftWidgets.includes(w.type) ? removeWidget(w.type) : addWidget(w.type)"
            >
              <span>{{ w.tool }} · {{ w.label }}</span>
            </button>
          </div>
        </div>
      </div>
    </div>

    <div v-if="loading" class="loading-page"><span class="spinner" style="width: 24px; height: 24px"></span> Loading dashboard…</div>

    <div v-else-if="!draftWidgets.length" class="card">
      <div class="empty">No widgets on this dashboard. Click <strong>Customize</strong> to add widgets from any tool.</div>
    </div>

    <div v-else class="grid cols-2">
      <div
        v-for="(wType, idx) in draftWidgets"
        :key="wType"
        class="card"
        :class="{ 'span-2': widgetMeta(wType).wide }"
      >
        <div class="card-head">
          <div>
            <h3 class="card-title">{{ widgetMeta(wType).label }}</h3>
            <p class="card-sub">{{ widgetMeta(wType).tool }}</p>
          </div>
          <div v-if="editingLayout" class="card-actions">
            <button class="btn btn-icon btn-sm" :disabled="idx === 0" title="Move earlier" @click="moveWidget(idx, -1)"><Icon name="chevronLeft" :size="13" /></button>
            <button class="btn btn-icon btn-sm" :disabled="idx === draftWidgets.length - 1" title="Move later" @click="moveWidget(idx, 1)"><Icon name="chevronRight" :size="13" /></button>
            <button class="btn btn-icon btn-sm btn-danger" title="Remove" @click="removeWidget(wType)"><Icon name="x" :size="13" /></button>
          </div>
        </div>

        <div class="card-body">
          <!-- Fleet Summary -->
          <div v-if="wType === 'fleet_summary'" class="grid cols-2">
            <div class="mini-stat"><div class="k">Endpoints online</div><div class="v">{{ dashData?.summary?.agents_online ?? 0 }} / {{ dashData?.summary?.agents_total ?? 0 }}</div></div>
            <div class="mini-stat"><div class="k">Open alerts</div><div class="v">{{ fmtNumber(dashData?.summary?.open_alerts || 0) }}</div></div>
          </div>

          <!-- Hardware KPIs -->
          <div v-else-if="wType === 'hardware_kpis'" class="grid cols-2">
            <div class="mini-stat"><div class="k">CPU / Memory</div><div class="v">{{ fmtPct(dashData?.summary?.cpu_pct) }} / {{ fmtPct(dashData?.summary?.mem_pct) }}</div></div>
            <div class="mini-stat"><div class="k">Power / Energy</div><div class="v">{{ fmtW(dashData?.summary?.system_power_w) }} · {{ fmtEnergy(dashData?.summary?.energy_kwh) }}</div></div>
            <div class="mini-stat"><div class="k">CPU Peak Temp</div><div class="v">{{ fmtTemp(dashData?.summary?.cpu_temp_max) }}</div></div>
            <div class="mini-stat"><div class="k">GPU Peak Temp</div><div class="v">{{ fmtTemp(dashData?.summary?.gpu_temp_max) }}</div></div>
          </div>

          <!-- Power Chart -->
          <EndpointChart v-else-if="wType === 'power_chart'" :option="powerOption" height="240px" />

          <!-- Resource Chart -->
          <EndpointChart v-else-if="wType === 'resource_chart'" :option="resourceOption" height="240px" />

          <!-- Log Summary -->
          <div v-else-if="wType === 'log_summary'" class="inline wrap" style="gap: 8px">
            <div class="mini-stat" style="min-width: 110px">
              <div class="k">Total logs</div>
              <div class="v">{{ fmtNumber(reportData?.sections?.tool2?.total_logs || 0) }}</div>
            </div>
            <span v-for="(cnt, sev) in reportData?.sections?.tool2?.by_severity || {}" :key="sev" class="badge" :class="`badge-${sev}`">
              {{ sev }}: {{ fmtNumber(cnt) }}
            </span>
          </div>

          <!-- Recent Security Logs -->
          <div v-else-if="wType === 'security_logs'" class="feed" style="margin: -15px -18px -18px">
            <div v-if="!dashData?.threats?.length" class="empty" style="padding: 20px">No security logs in range.</div>
            <div v-for="t in (dashData?.threats || []).slice(0, 5)" :key="t.id" class="feed-item">
              <div class="feed-main">
                <div class="feed-title mono" style="font-size: 12px">{{ t.message }}</div>
                <div class="feed-meta"><SeverityBadge :severity="t.severity" /><span>{{ t.agent_name || 'system' }}</span><span>· {{ relative(t.ts) }}</span></div>
              </div>
            </div>
          </div>

          <!-- Inventory Summary -->
          <div v-else-if="wType === 'inventory_summary'" class="grid cols-2">
            <div class="mini-stat"><div class="k">OS Breakdown</div><div class="v">{{ reportData?.sections?.tool3?.linux || 0 }} Linux · {{ reportData?.sections?.tool3?.windows || 0 }} Win</div></div>
            <div class="mini-stat"><div class="k">Fleet RAM</div><div class="v">{{ reportData?.sections?.tool3?.total_ram_bytes ? fmtBytes(reportData.sections.tool3.total_ram_bytes, 0) : '—' }}</div></div>
          </div>

          <!-- Remote & Software Summary -->
          <div v-else-if="wType === 'remote_summary'" class="grid cols-3">
            <div class="mini-stat"><div class="k">Packages</div><div class="v">{{ reportData?.sections?.tool4?.packages || 0 }}</div></div>
            <div class="mini-stat"><div class="k">Deploy Jobs</div><div class="v">{{ reportData?.sections?.tool4?.deployments_total || 0 }}</div></div>
            <div class="mini-stat"><div class="k">Remote Actions</div><div class="v">{{ reportData?.sections?.tool4?.remote_actions || 0 }}</div></div>
          </div>

          <!-- Open Alerts -->
          <div v-else-if="wType === 'open_alerts'" class="feed" style="margin: -15px -18px -18px">
            <div v-if="!dashData?.alerts?.length" class="empty" style="padding: 20px">No open alerts.</div>
            <div v-for="a in (dashData?.alerts || []).slice(0, 5)" :key="a.id" class="feed-item">
              <div class="feed-main">
                <div class="feed-title">{{ a.title }}</div>
                <div class="feed-meta"><SeverityBadge :severity="a.severity" /><span>{{ a.agent_name || 'system' }}</span><span>· {{ relative(a.created_at) }}</span></div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>

    <Modal :open="showCreate" title="Create custom dashboard" subtitle="Start a new dashboard and pin widgets from any tool." width="480px" @close="showCreate = false">
      <div class="form-grid">
        <div class="field"><label class="label">Dashboard name</label><input v-model="newForm.name" class="input" placeholder="e.g. SOC Wallboard" /></div>
        <div class="field"><label class="label">Description (optional)</label><input v-model="newForm.description" class="input" placeholder="What this view tracks" /></div>
      </div>
      <template #footer>
        <button class="btn" @click="showCreate = false">Cancel</button>
        <button class="btn btn-primary" :disabled="saving" @click="createDashboard">{{ saving ? 'Creating…' : 'Create' }}</button>
      </template>
    </Modal>
  </div>
</template>
