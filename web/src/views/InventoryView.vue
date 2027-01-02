<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref } from 'vue'
import { RouterLink } from 'vue-router'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import { api, downloadBlob } from '../api'
import { toast } from '../toast'
import { confirmDialog } from '../confirm'
import { onLive } from '../live'
import { canOperate, isAdmin } from '../session'
import { fmtBytes, fmtDateTime, initials, money, relative } from '../utils'
import type { Agent, InventoryAutoRule, InventoryColumn, MacEntry, MonitorInfo, StorageDrive } from '../types'

interface DisposalRecord {
  id: string
  source_agent_id: string | null
  hostname: string
  computer_model: string
  serial_number: string
  mac_address: string
  cpu_model: string
  gpu_model: string
  ram_detail: string
  storage_summary: string
  monitor_summary: string
  category: string
  campus: string
  floor: string
  location: string
  purchase_date: string
  purchase_price_usd: number | null
  disposal_method: 'donate' | 'junk_sale' | 'trash' | string
  disposal_status: 'pending' | 'disposed' | string
  disposal_value_usd: number | null
  recipient: string
  reason: string
  notes: string
  disposed_by: string
  disposed_at: number
  approved_by: string
  approved_at: number | null
}

// Reliable auto-focus directive for inline cell inputs inside v-for
const vFocus = {
  mounted(el: HTMLInputElement) {
    el.focus()
    if (el.type !== 'date') el.select()
  },
}

const DATA_SOURCE_OPTIONS = [
  { value: 'manual', label: 'Manual cell (editable)', defaultName: '', width: 145 },
  { value: 'agent.computer_model', label: 'Agent · Computer Model (editable override)', defaultName: 'Model', width: 175 },
  { value: 'agent.gpu', label: 'Agent · GPU', defaultName: 'GPU', width: 205 },
  { value: 'agent.hostname', label: 'Agent · Hostname', defaultName: 'Hostname', width: 175 },
  { value: 'agent.mac_address', label: 'Agent · MAC Address', defaultName: 'MAC Address', width: 165 },
  { value: 'agent.monitor', label: 'Agent · Monitor (HDMI / DP / VGA)', defaultName: 'Monitor', width: 195 },
  { value: 'agent.ram', label: 'Agent · RAM', defaultName: 'RAM', width: 110 },
  { value: 'agent.cpu', label: 'Agent · CPU', defaultName: 'CPU', width: 215 },
  { value: 'agent.storage', label: 'Agent · HDD / SSD / M.2', defaultName: 'HDD/SSD/M.2', width: 190 },
  { value: 'agent.status', label: 'Agent · Status (Online / Offline)', defaultName: 'Status', width: 115 },
  { value: 'agent.location', label: 'Agent · Location (editable)', defaultName: 'Location', width: 145 },
  { value: 'agent.organization', label: 'Agent · Organization (editable)', defaultName: 'Organization', width: 150 },
  { value: 'agent.department', label: 'Agent · Department (editable)', defaultName: 'Department', width: 145 },
  { value: 'agent.assigned_user', label: 'Agent · Assigned User (editable)', defaultName: 'Assigned User', width: 150 },
  { value: 'agent.asset_tag', label: 'Agent · Asset Tag (editable)', defaultName: 'Asset Tag', width: 125 },
  { value: 'agent.note', label: 'Agent · Note (editable)', defaultName: 'Note', width: 220 },
  { value: 'agent.os', label: 'Agent · Operating System', defaultName: 'OS', width: 145 },
  { value: 'agent.version', label: 'Agent · Agent Version', defaultName: 'Agent Version', width: 115 },
  { value: 'agent.hardware_id', label: 'Agent · Unique Hardware ID', defaultName: 'Hardware ID', width: 185 },
  { value: 'agent.serial_number', label: 'Agent · BIOS Serial Number', defaultName: 'Serial Number', width: 165 },
  { value: 'auto_no', label: 'Auto · Row Number (1, 2, 3…)', defaultName: 'No', width: 56 },
]

const QUICK_INSERT_SOURCES = [
  'agent.computer_model',
  'agent.gpu',
  'agent.serial_number',
  'agent.hardware_id',
  'agent.organization',
  'agent.department',
  'agent.assigned_user',
  'agent.asset_tag',
  'agent.os',
]

const CATEGORY_PRESETS = ['Laptop', 'Desktop', 'Workstation', 'Server', 'All-in-One', 'Mini PC']

const READONLY_SOURCES = new Set([
  'auto_no',
  'agent.hostname',
  'agent.mac_address',
  'agent.monitor',
  'agent.ram',
  'agent.cpu',
  'agent.gpu',
  'agent.storage',
  'agent.status',
  'agent.os',
  'agent.version',
  'agent.hardware_id',
  'agent.serial_number',
])

const operator = computed(() => canOperate())
const admin = computed(() => isAdmin())
const activeTab = ref<'active' | 'disposal' | 'trash'>('active')
const columns = ref<InventoryColumn[]>([])
const computers = ref<Agent[]>([])
const rules = ref<InventoryAutoRule[]>([])
// Inventory device prices are always recorded & displayed in US Dollars (USD),
// completely separate from the Electricity billing currency in Settings.
const INVENTORY_CURRENCY = 'USD'
const initialLoading = ref(true)
const saveState = ref<'idle' | 'saving' | 'saved'>('idle')

// Multi-row checkbox selection & toolbar Action dropdown (Phase 5.0)
const selectedIds = ref<string[]>([])
const actionMenuPos = ref<{ x: number; y: number } | null>(null)

// Trash Bin state (brought right into Tool 3 next to Disposal Register)
const trashedAgents = ref<Agent[]>([])
const trashCount = ref(0)
const loadingTrash = ref(false)
const autoDestructDays = ref(30)
const savingPolicy = ref(false)
const showTrashModal = ref(false)
const trashReason = ref('')
const movingToTrash = ref(false)
const destructTarget = ref<Agent | null>(null)
const triggeringDestruct = ref(false)

// IT Asset Disposal Register state
const disposals = ref<DisposalRecord[]>([])
const disposalSummary = reactive({
  total: 0,
  pending: 0,
  disposed: 0,
  donate: 0,
  junk_sale: 0,
  trash: 0,
  purchase_total_usd: 0,
  recovered_total_usd: 0,
})
const disposalFilter = ref<'all' | 'donate' | 'junk_sale' | 'trash'>('all')
const disposalStatusFilter = ref<'all' | 'pending' | 'disposed'>('all')
const disposalSearch = ref('')
const showDisposeModal = ref(false)
const disposeTargets = ref<Agent[]>([])
const savingDisposal = ref(false)
const approvingDisposalId = ref('')
const returningDisposalId = ref('')
const disposeForm = reactive({
  hostname: '',
  computer_model: '',
  serial_number: '',
  category: 'Desktop',
  campus: '',
  floor: '',
  location: '',
  purchase_date: '',
  purchase_price_usd: '',
  disposal_method: 'donate' as 'donate' | 'junk_sale' | 'trash',
  disposal_status: 'pending' as 'pending' | 'disposed',
  disposal_value_usd: '',
  recipient: '',
  reason: '',
  notes: '',
  move_to_trash: false,
})

// Clean search, column dropdown filters, and sorting
const search = ref('')
const colFilters = reactive<Record<string, string>>({})
const sortColKey = ref('')
const sortDir = ref<'asc' | 'desc'>('asc')

// Clean single-click inline editing
const editing = ref<{
  agentId: string
  colKey: string
  rowIdx: number
  colIdx: number
  original: string
} | null>(null)
const editDraft = ref('')

// Column header dropdown menu (includes clean Google-Sheets-style filter!)
const menuState = ref<{ col: InventoryColumn; x: number; y: number } | null>(null)

// Insert / Edit Column Modal
const showColModal = ref(false)
const editingCol = ref<InventoryColumn | null>(null)
const savingCol = ref(false)
const colForm = reactive({
  label: '',
  data_source: 'manual',
  col_type: 'text',
  position: 0,
  width_px: 145,
})

// Auto-Assign Rules Modal
const showRules = ref(false)
const savingRule = ref(false)
const applyingRules = ref(false)
const ruleForm = reactive({
  name: '',
  match_field: 'hostname',
  match_value: '',
  organization: '',
  location: '',
  department: '',
})

let resizeState: { col: InventoryColumn; startX: number; startW: number } | null = null
const isResizing = ref(false)
const sheetWrapRef = ref<HTMLElement | null>(null)
const dragColId = ref<string | null>(null)
const dropIndicator = ref<{ colId: string; side: 'left' | 'right' } | null>(null)
let offLive: (() => void) | undefined
let syncTimer: number | undefined

function macList(a: Agent): MacEntry[] {
  const all = (a.mac_addresses || [])
    .map((m) => (typeof m === 'string' ? { mac: m } : m))
    .filter((m) => m && m.mac)
  // Put physical adapters ahead of virtual VMware/VirtualBox/Hyper-V adapters
  const isVirt = (m: MacEntry) => {
    const n = (m.interface || '').toLowerCase()
    return n.includes('vmware') || n.includes('virtual') || n.includes('vethernet') || n.includes('hyper-v')
  }
  return [...all.filter((m) => !isVirt(m)), ...all.filter((m) => isVirt(m))]
}

function driveList(a: Agent): StorageDrive[] {
  return Array.isArray(a.storage_drives) ? a.storage_drives : []
}

function monitorList(a: Agent): MonitorInfo[] {
  return Array.isArray(a.monitors) ? a.monitors : []
}

function isAgentSynced(col: InventoryColumn): boolean {
  return col.data_source.startsWith('agent.') && READONLY_SOURCES.has(col.data_source)
}

function isCellEditable(col: InventoryColumn): boolean {
  if (!operator.value) return false
  if (col.col_type === 'readonly') return false
  return !READONLY_SOURCES.has(col.data_source)
}

function rawCellValue(agent: Agent, col: InventoryColumn, rowIndex: number): string {
  switch (col.data_source) {
    case 'auto_no':
      return String(rowIndex + 1)
    case 'agent.computer_model':
      return (agent.custom_fields?.[col.col_key] || '').trim() || agent.computer_model || ''
    case 'agent.hostname':
      return agent.hostname || agent.name || ''
    case 'agent.mac_address':
      return macList(agent).map((m) => m.mac).join(', ')
    case 'agent.monitor':
      return monitorList(agent)
        .map((m) => `${m.name || 'Monitor'}${m.port ? ` (${m.port})` : ''}`)
        .join(', ')
    case 'agent.ram':
      return agent.ram_detail || (agent.mem_total ? fmtBytes(agent.mem_total, 0) : '')
    case 'agent.cpu':
      return agent.cpu_model || ''
    case 'agent.gpu':
      return agent.gpu_model || ''
    case 'agent.storage': {
      const drives = driveList(agent)
      if (drives.length) {
        return drives
          .map((d) => `${d.kind || 'Drive'} ${d.size_bytes ? fmtBytes(d.size_bytes, 0) : ''}`.trim())
          .join(' · ')
      }
      return agent.disk_total ? fmtBytes(agent.disk_total, 0) : ''
    }
    case 'agent.status':
      return agent.disabled ? 'Disabled' : agent.online ? 'Online' : 'Offline'
    case 'agent.location':
      return agent.location || ''
    case 'agent.organization':
      return agent.organization || ''
    case 'agent.department':
      return agent.department || ''
    case 'agent.assigned_user':
      return agent.assigned_user || ''
    case 'agent.asset_tag':
      return agent.asset_tag || ''
    case 'agent.note':
      return agent.notes || ''
    case 'agent.os':
      return `${agent.os} / ${agent.arch}`
    case 'agent.version':
      return agent.version ? `v${agent.version}` : ''
    case 'agent.hardware_id':
      return agent.hardware_id || ''
    case 'agent.serial_number':
      return agent.serial_number || ''
    default:
      return agent.custom_fields?.[col.col_key] ?? ''
  }
}

function displayCellValue(agent: Agent, col: InventoryColumn, rowIndex: number): string {
  if (col.data_source === 'agent.mac_address') {
    const list = macList(agent)
    if (!list.length) return ''
    return list.length > 1 ? `${list[0].mac} (+${list.length - 1})` : list[0].mac
  }
  const raw = rawCellValue(agent, col, rowIndex)
  if (!raw) return ''
  if (col.col_type === 'currency') {
    const num = Number(raw.replace(/[^0-9.-]/g, ''))
    if (Number.isFinite(num) && raw.trim() !== '') return money(num, INVENTORY_CURRENCY)
  }
  return raw
}

function tooltipCellValue(agent: Agent, col: InventoryColumn, rowIndex: number): string {
  if (col.data_source === 'agent.mac_address') {
    return macList(agent)
      .map((m) => (m.interface ? `${m.interface}: ${m.mac}` : m.mac))
      .join('\n')
  }
  if (col.data_source === 'agent.storage') {
    const drives = driveList(agent)
    if (drives.length) {
      return drives
        .map((d) => `${d.kind || 'Drive'} · ${d.model || ''} ${d.size_bytes ? `(${fmtBytes(d.size_bytes, 0)})` : ''}`.trim())
        .join('\n')
    }
  }
  return rawCellValue(agent, col, rowIndex)
}

const activeFilterChips = computed(() =>
  columns.value
    .filter((c) => (colFilters[c.col_key] || '').trim().length > 0)
    .map((c) => ({ colKey: c.col_key, label: c.label, value: colFilters[c.col_key].trim() })),
)

const filteredRows = computed(() => {
  const q = search.value.trim().toLowerCase()
  const cols = columns.value

  let rows = computers.value.filter((agent, idx) => {
    if (q) {
      const hit = cols.some((c) => rawCellValue(agent, c, idx).toLowerCase().includes(q))
      if (!hit) return false
    }
    for (const col of cols) {
      const f = (colFilters[col.col_key] || '').trim().toLowerCase()
      if (!f) continue
      if (!rawCellValue(agent, col, idx).toLowerCase().includes(f)) return false
    }
    return true
  })

  if (sortColKey.value) {
    const col = cols.find((c) => c.col_key === sortColKey.value)
    if (col) {
      const dir = sortDir.value === 'asc' ? 1 : -1
      rows = [...rows].sort((a, b) => {
        const av = rawCellValue(a, col, 0)
        const bv = rawCellValue(b, col, 0)
        if (col.col_type === 'currency' || col.col_type === 'number') {
          const an = Number(av.replace(/[^0-9.-]/g, ''))
          const bn = Number(bv.replace(/[^0-9.-]/g, ''))
          if (Number.isFinite(an) && Number.isFinite(bn)) return (an - bn) * dir
        }
        return av.localeCompare(bv, undefined, { numeric: true, sensitivity: 'base' }) * dir
      })
    }
  }
  return rows
})

const totalPrice = computed(() => {
  const priceCol = columns.value.find((c) => c.col_type === 'currency' || c.col_key === 'price')
  if (!priceCol) return 0
  return filteredRows.value.reduce((acc, a, idx) => {
    const raw = rawCellValue(a, priceCol, idx)
    const n = Number(raw.replace(/[^0-9.-]/g, ''))
    return acc + (Number.isFinite(n) ? n : 0)
  }, 0)
})

const categoriesCol = computed(() =>
  columns.value.find(
    (c) =>
      c.col_key === 'categories' ||
      c.label.trim().toLowerCase() === 'categories' ||
      c.label.trim().toLowerCase() === 'category',
  ),
)

function agentCategory(agent: Agent, idx = 0): string {
  const col = categoriesCol.value
  const val = col ? rawCellValue(agent, col, idx) : agent.custom_fields?.categories || ''
  return val.trim()
}

const totalMonitors = computed(() =>
  filteredRows.value.reduce((acc, a) => acc + monitorList(a).length, 0),
)

const totalLaptops = computed(() =>
  filteredRows.value.filter((a, idx) => agentCategory(a, idx).toLowerCase().includes('laptop')).length,
)

const categoryBreakdown = computed(() => {
  const map = new Map<string, { label: string; count: number; uncategorized?: boolean }>()
  filteredRows.value.forEach((a, idx) => {
    const raw = agentCategory(a, idx)
    if (!raw) {
      const cur = map.get('__none__') || { label: 'Uncategorized', count: 0, uncategorized: true }
      cur.count += 1
      map.set('__none__', cur)
      return
    }
    const norm = raw.toLowerCase()
    const cur = map.get(norm) || { label: raw, count: 0 }
    cur.count += 1
    map.set(norm, cur)
  })
  return Array.from(map.values()).sort((a, b) => {
    if (a.uncategorized !== b.uncategorized) return a.uncategorized ? 1 : -1
    return b.count - a.count || a.label.localeCompare(b.label)
  })
})

const categorySuggestions = computed(() => {
  const set = new Set<string>(CATEGORY_PRESETS)
  computers.value.forEach((a, idx) => {
    const v = agentCategory(a, idx)
    if (v) set.add(v)
  })
  return Array.from(set)
})

function isCategoryCol(col: InventoryColumn): boolean {
  return (
    col.col_key === 'categories' ||
    col.label.trim().toLowerCase() === 'categories' ||
    col.label.trim().toLowerCase() === 'category'
  )
}

function toggleCategoryQuickFilter(label: string) {
  const col = categoriesCol.value
  if (!col) return
  const current = (colFilters[col.col_key] || '').trim().toLowerCase()
  colFilters[col.col_key] = current === label.toLowerCase() ? '' : label
}

function applyDataSourcePreset(source: string) {
  colForm.data_source = source
  const opt = DATA_SOURCE_OPTIONS.find((o) => o.value === source)
  if (!opt) return
  if (!editingCol.value && opt.defaultName) {
    const prevWasPreset = !colForm.label.trim() || DATA_SOURCE_OPTIONS.some((o) => o.defaultName === colForm.label.trim())
    if (prevWasPreset) colForm.label = opt.defaultName
    colForm.width_px = opt.width
  }
}

function uniqueValuesForColumn(col: InventoryColumn): string[] {
  const set = new Set<string>()
  computers.value.forEach((a, idx) => {
    const v = rawCellValue(a, col, idx).trim()
    if (v) set.add(v)
  })
  return Array.from(set).sort().slice(0, 8)
}

const filteredDisposals = computed(() => {
  const q = disposalSearch.value.trim().toLowerCase()
  return disposals.value.filter((d) => {
    if (disposalFilter.value !== 'all' && d.disposal_method !== disposalFilter.value) return false
    const st = d.disposal_status || 'disposed'
    if (disposalStatusFilter.value !== 'all' && st !== disposalStatusFilter.value) return false
    if (!q) return true
    return [
      d.hostname,
      d.computer_model,
      d.serial_number,
      d.category,
      d.campus,
      d.location,
      d.recipient,
      d.reason,
      d.notes,
      d.disposed_by,
      d.approved_by,
      st,
    ]
      .join(' ')
      .toLowerCase()
      .includes(q)
  })
})

function setDisposeFormStatus(status: 'pending' | 'disposed') {
  disposeForm.disposal_status = status
}

async function approveDisposalRecord(d: DisposalRecord) {
  if (!operator.value) return
  const ok = await confirmDialog({
    title: 'Approve Disposal',
    message: `Approve and mark "${d.hostname || d.computer_model}" as officially Disposed?`,
    confirmText: 'Approve & Dispose',
    tone: 'primary',
  })
  if (!ok) return
  approvingDisposalId.value = d.id
  try {
    await api(`/inventory/disposals/${d.id}/approve`, { method: 'POST', body: {} })
    toast(`Approved disposal for "${d.hostname || d.computer_model}"`)
    await load(false)
  } catch (e: any) {
    toast(e?.message || 'Approval failed', 'error')
  } finally {
    approvingDisposalId.value = ''
  }
}

async function returnDisposalToInventory(d: DisposalRecord) {
  if (!operator.value) return
  const label = d.hostname || d.computer_model || 'this device'
  const ok = await confirmDialog({
    title: 'Return to Active Inventory',
    message: `Return "${label}" back to Active Inventory and remove it from the Disposal Register?`,
    confirmText: 'Return to Inventory',
    tone: 'primary',
  })
  if (!ok) return
  returningDisposalId.value = d.id
  try {
    const res = await api<{ ok: boolean; restored_agent: boolean }>(`/inventory/disposals/${d.id}/return`, {
      method: 'POST',
    })
    toast(
      res.restored_agent
        ? `Returned "${label}" back to Active Inventory`
        : `Removed manual record "${label}" from Disposal Register`,
    )
    await Promise.all([load(false), loadTrash(true)])
  } catch (e: any) {
    toast(e?.message || 'Could not return device to inventory', 'error')
  } finally {
    returningDisposalId.value = ''
  }
}

async function reopenDisposalPending(d: DisposalRecord) {
  if (!admin.value) return
  try {
    await api(`/inventory/disposals/${d.id}`, {
      method: 'PATCH',
      body: { disposal_status: 'pending' },
    })
    toast(`Moved "${d.hostname || d.computer_model}" back to Pending`)
    await load(false)
  } catch (e: any) {
    toast(e?.message || 'Update failed', 'error')
  }
}

function disposalMethodLabel(m: string) {
  if (m === 'donate') return 'Donated'
  if (m === 'junk_sale') return 'Sold to Junk Collector'
  return 'Thrown Away / Recycled'
}

function disposalMethodClass(m: string) {
  if (m === 'donate') return 'badge-good'
  if (m === 'junk_sale') return 'badge-warning'
  return 'badge-neutral'
}

const selectedAgents = computed(() => {
  const idSet = new Set(selectedIds.value)
  return computers.value.filter((a) => idSet.has(a.id))
})

const allVisibleSelected = computed(
  () => filteredRows.value.length > 0 && filteredRows.value.every((a) => selectedIds.value.includes(a.id)),
)

const someVisibleSelected = computed(
  () => filteredRows.value.some((a) => selectedIds.value.includes(a.id)) && !allVisibleSelected.value,
)

function toggleSelectAll() {
  if (allVisibleSelected.value) {
    const visibleSet = new Set(filteredRows.value.map((a) => a.id))
    selectedIds.value = selectedIds.value.filter((id) => !visibleSet.has(id))
  } else {
    const merged = new Set(selectedIds.value)
    filteredRows.value.forEach((a) => merged.add(a.id))
    selectedIds.value = Array.from(merged)
  }
}

function toggleSelectRow(agentId: string) {
  if (selectedIds.value.includes(agentId)) {
    selectedIds.value = selectedIds.value.filter((id) => id !== agentId)
  } else {
    selectedIds.value = [...selectedIds.value, agentId]
  }
}

function toggleActionMenu(e: MouseEvent) {
  e.stopPropagation()
  menuState.value = null
  if (actionMenuPos.value) {
    actionMenuPos.value = null
    return
  }
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
  const menuW = 240
  const x = Math.max(8, Math.min(rect.right - menuW, window.innerWidth - menuW - 12))
  const y = Math.min(rect.bottom + 6, window.innerHeight - 180)
  actionMenuPos.value = { x, y }
}

function openActionTrash() {
  actionMenuPos.value = null
  if (!selectedAgents.value.length) {
    toast('Select one or more devices using the checkboxes first', 'error')
    return
  }
  if (!admin.value) {
    toast('Administrator permission required to move endpoints to Trash', 'error')
    return
  }
  trashReason.value = ''
  showTrashModal.value = true
}

function openActionDispose() {
  actionMenuPos.value = null
  if (!selectedAgents.value.length) {
    toast('Select one or more devices using the checkboxes first', 'error')
    return
  }
  openDisposeAgents(selectedAgents.value)
}

async function confirmMoveSelectedToTrash() {
  const targets = selectedAgents.value
  if (!targets.length) return
  movingToTrash.value = true
  try {
    for (const a of targets) {
      await api(`/agents/${a.id}/trash`, {
        method: 'POST',
        body: { reason: trashReason.value.trim() },
      })
    }
    toast(
      targets.length === 1
        ? `Moved "${targets[0].hostname || targets[0].name}" to Trash`
        : `Moved ${targets.length} devices to Trash`,
    )
    showTrashModal.value = false
    selectedIds.value = []
    await Promise.all([load(false), loadTrash(true)])
  } catch (e: any) {
    toast(e?.message || 'Could not move devices to Trash', 'error')
  } finally {
    movingToTrash.value = false
  }
}

async function loadTrash(quiet = false) {
  if (!quiet) loadingTrash.value = true
  try {
    const res = await api<{ agents: Agent[]; total: number; auto_destruct_days: number }>('/agents/trash')
    trashedAgents.value = res.agents || []
    trashCount.value = res.total ?? trashedAgents.value.length
    autoDestructDays.value = res.auto_destruct_days ?? 30
  } catch (e: any) {
    if (!quiet) toast(e?.message || 'Failed to load trash bin', 'error')
  } finally {
    loadingTrash.value = false
  }
}

function switchTab(next: 'active' | 'disposal' | 'trash') {
  activeTab.value = next
  actionMenuPos.value = null
  if (next === 'trash') loadTrash(false)
}

async function saveAutoDestructPolicy(days: number) {
  savingPolicy.value = true
  try {
    await api('/settings', { method: 'PATCH', body: { trash_auto_destruct_days: String(days) } })
    autoDestructDays.value = days
    toast(days === 0 ? 'Auto self-destruct disabled (manual only)' : `Trashed devices will auto self-destruct after ${days} day(s)`)
  } catch (e: any) {
    toast(e?.message || 'Failed to update auto self-destruct policy', 'error')
  } finally {
    savingPolicy.value = false
  }
}

function autoDestructCountdown(a: Agent): string {
  if (a.self_destruct_requested_at) return 'Self-Destruct Pending'
  if (!autoDestructDays.value || !a.trashed_at) return 'Manual only'
  const dueAt = a.trashed_at + autoDestructDays.value * 86_400_000
  const leftMs = dueAt - Date.now()
  if (leftMs <= 0) return 'Queued for auto self-destruct'
  const days = Math.ceil(leftMs / 86_400_000)
  return days <= 1 ? 'Auto self-destruct < 24h' : `Auto self-destruct in ${days}d`
}

async function restoreTrashedAgent(agent: Agent) {
  try {
    await api(`/agents/${agent.id}/restore`, { method: 'POST' })
    toast(`Restored "${agent.hostname || agent.name}" to Active Inventory`)
    await Promise.all([load(false), loadTrash(true)])
  } catch (e: any) {
    toast(e?.message || 'Restore failed', 'error')
  }
}

async function triggerSelfDestruct(force = false) {
  if (!destructTarget.value) return
  const target = destructTarget.value
  triggeringDestruct.value = true
  try {
    await api(`/agents/${target.id}${force ? '?force=true' : ''}`, { method: 'DELETE' })
    toast(
      force
        ? `Removed "${target.hostname || target.name}" immediately from server`
        : `Self-destruct armed for "${target.hostname || target.name}" — agent will uninstall itself on next contact`,
    )
    destructTarget.value = null
    await Promise.all([load(false), loadTrash(true)])
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  } finally {
    triggeringDestruct.value = false
  }
}

function openDisposeAgents(agents: Agent[]) {
  disposeTargets.value = [...agents]
  const first = agents[0]
  disposeForm.hostname = first?.hostname || first?.name || ''
  disposeForm.computer_model = first?.custom_fields?.model || first?.computer_model || ''
  disposeForm.serial_number = first?.serial_number || ''
  disposeForm.category = first?.custom_fields?.categories || ''
  disposeForm.campus = first?.custom_fields?.campus || ''
  disposeForm.floor = first?.custom_fields?.floor || ''
  disposeForm.location = first?.location || ''
  disposeForm.purchase_date = first?.custom_fields?.purchase_date || ''
  disposeForm.purchase_price_usd = first?.custom_fields?.price || ''
  disposeForm.disposal_method = 'donate'
  disposeForm.disposal_status = 'pending'
  disposeForm.disposal_value_usd = ''
  disposeForm.recipient = ''
  disposeForm.reason = ''
  disposeForm.notes = ''
  disposeForm.move_to_trash = false
  showDisposeModal.value = true
}

function openManualDisposal() {
  disposeTargets.value = []
  disposeForm.hostname = ''
  disposeForm.computer_model = ''
  disposeForm.serial_number = ''
  disposeForm.category = 'Desktop'
  disposeForm.campus = ''
  disposeForm.floor = ''
  disposeForm.location = ''
  disposeForm.purchase_date = ''
  disposeForm.purchase_price_usd = ''
  disposeForm.disposal_method = 'donate'
  disposeForm.disposal_status = 'pending'
  disposeForm.disposal_value_usd = ''
  disposeForm.recipient = ''
  disposeForm.reason = ''
  disposeForm.notes = ''
  disposeForm.move_to_trash = false
  showDisposeModal.value = true
}

async function submitDisposal() {
  savingDisposal.value = true
  try {
    const valUsd = disposeForm.disposal_value_usd.trim()
      ? Number(disposeForm.disposal_value_usd.replace(/[^0-9.]/g, ''))
      : null
    if (disposeTargets.value.length) {
      const count = disposeTargets.value.length
      const perItemVal =
        valUsd != null && Number.isFinite(valUsd) ? Math.round((valUsd / count) * 100) / 100 : null
      for (const target of disposeTargets.value) {
        await api(`/inventory/agents/${target.id}/dispose`, {
          method: 'POST',
          body: {
            disposal_method: disposeForm.disposal_method,
            disposal_status: disposeForm.disposal_status,
            disposal_value_usd: perItemVal,
            recipient: disposeForm.recipient.trim(),
            reason: disposeForm.reason.trim(),
            notes: disposeForm.notes.trim(),
            move_to_trash: disposeForm.move_to_trash,
          },
        })
      }
      const statusText = disposeForm.disposal_status === 'pending' ? 'Queued for Disposal (Pending Approval)' : `Disposed (${disposalMethodLabel(disposeForm.disposal_method)})`
      toast(
        count === 1
          ? `${statusText}: "${disposeTargets.value[0].hostname || disposeTargets.value[0].name}"`
          : `${statusText}: ${count} devices`,
      )
      selectedIds.value = []
    } else {
      if (!disposeForm.hostname.trim() && !disposeForm.computer_model.trim()) {
        toast('Enter a device hostname or model', 'error')
        return
      }
      const origUsd = disposeForm.purchase_price_usd.trim()
        ? Number(disposeForm.purchase_price_usd.replace(/[^0-9.]/g, ''))
        : null
      await api('/inventory/disposals', {
        method: 'POST',
        body: {
          hostname: disposeForm.hostname.trim(),
          computer_model: disposeForm.computer_model.trim(),
          serial_number: disposeForm.serial_number.trim(),
          category: disposeForm.category.trim(),
          campus: disposeForm.campus.trim(),
          floor: disposeForm.floor.trim(),
          location: disposeForm.location.trim(),
          purchase_date: disposeForm.purchase_date.trim(),
          purchase_price_usd: origUsd != null && Number.isFinite(origUsd) ? origUsd : null,
          disposal_method: disposeForm.disposal_method,
          disposal_status: disposeForm.disposal_status,
          disposal_value_usd: valUsd != null && Number.isFinite(valUsd) ? valUsd : null,
          recipient: disposeForm.recipient.trim(),
          reason: disposeForm.reason.trim(),
          notes: disposeForm.notes.trim(),
        },
      })
      toast(disposeForm.disposal_status === 'pending' ? 'Added to Disposal Register (Pending Approval)' : 'Recorded disposed device')
    }
    showDisposeModal.value = false
    await Promise.all([load(false), loadTrash(true)])
  } catch (e: any) {
    toast(e?.message || 'Disposal failed', 'error')
  } finally {
    savingDisposal.value = false
  }
}

async function deleteDisposalRecord(d: DisposalRecord) {
  if (!admin.value) return
  const ok = await confirmDialog({
    title: 'Delete Disposal Record',
    message: `Permanently remove the disposal record for "${d.hostname || d.computer_model}"? This cannot be undone.`,
    confirmText: 'Delete Record',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/inventory/disposals/${d.id}`, { method: 'DELETE' })
    toast('Disposal record deleted')
    await load(false)
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

function exportDisposalCsv() {
  const headers = [
    'Requested Date',
    'Status',
    'Approved By',
    'Approved Date',
    'Method',
    'Hostname',
    'Model',
    'Serial Number',
    'Category',
    'Campus',
    'Floor',
    'Location',
    'CPU',
    'RAM',
    'Storage',
    'Original Price (USD)',
    'Salvage Value (USD)',
    'Recipient / Buyer',
    'Reason',
    'Notes',
    'Requested By',
  ]
  const esc = (v: any) => `"${String(v ?? '').replace(/"/g, '""')}"`
  const lines = [headers.map(esc).join(',')]
  for (const d of filteredDisposals.value) {
    lines.push(
      [
        new Date(d.disposed_at).toISOString().slice(0, 10),
        d.disposal_status === 'pending' ? 'Pending' : 'Disposed',
        d.approved_by || '',
        d.approved_at ? new Date(d.approved_at).toISOString().slice(0, 10) : '',
        disposalMethodLabel(d.disposal_method),
        d.hostname,
        d.computer_model,
        d.serial_number,
        d.category,
        d.campus,
        d.floor,
        d.location,
        d.cpu_model,
        d.ram_detail,
        d.storage_summary,
        d.purchase_price_usd ?? '',
        d.disposal_value_usd ?? '',
        d.recipient,
        d.reason,
        d.notes,
        d.disposed_by,
      ]
        .map(esc)
        .join(','),
    )
  }
  const blob = new Blob([lines.join('\n') + '\n'], { type: 'text/csv;charset=utf-8' })
  downloadBlob(blob, `openendpoint-disposal-register-${new Date().toISOString().slice(0, 10)}.csv`)
  toast('Exported Disposal Register CSV')
}

async function load(showSpinner = false) {
  if (showSpinner) initialLoading.value = true
  try {
    const [colRes, agRes, ruleRes, dispRes] = await Promise.all([
      api<{ columns: InventoryColumn[] }>('/inventory/columns'),
      api<{ agents: Agent[]; trash_count?: number }>('/agents'),
      api<{ rules: InventoryAutoRule[] }>('/inventory/rules'),
      api<{ disposals: DisposalRecord[]; summary: typeof disposalSummary }>('/inventory/disposals').catch(() => null),
    ])
    columns.value = colRes.columns
    computers.value = agRes.agents
    rules.value = ruleRes.rules
    if (typeof agRes.trash_count === 'number') trashCount.value = agRes.trash_count
    const validIds = new Set(computers.value.map((a) => a.id))
    selectedIds.value = selectedIds.value.filter((id) => validIds.has(id))
    if (dispRes) {
      disposals.value = dispRes.disposals || []
      Object.assign(disposalSummary, dispRes.summary || {})
    }
  } catch (e: any) {
    toast(e?.message || 'Failed to load inventory sheet', 'error')
  } finally {
    initialLoading.value = false
  }
}

function isEditingCell(agentId: string, colKey: string) {
  return editing.value?.agentId === agentId && editing.value?.colKey === colKey
}

function beginEdit(agent: Agent, col: InventoryColumn, rowIdx: number, colIdx: number) {
  if (!isCellEditable(col)) return
  if (isEditingCell(agent.id, col.col_key)) return
  const current = rawCellValue(agent, col, rowIdx)
  editing.value = { agentId: agent.id, colKey: col.col_key, rowIdx, colIdx, original: current }
  editDraft.value = current
}

function cancelEdit() {
  editing.value = null
}

async function saveCell(agent: Agent, col: InventoryColumn, value: string) {
  const trimmed = value.trim()
  if (col.data_source === 'agent.location') agent.location = trimmed
  else if (col.data_source === 'agent.note') agent.notes = trimmed
  else if (col.data_source === 'agent.organization') agent.organization = trimmed
  else if (col.data_source === 'agent.department') agent.department = trimmed
  else if (col.data_source === 'agent.assigned_user') agent.assigned_user = trimmed
  else if (col.data_source === 'agent.asset_tag') agent.asset_tag = trimmed
  else {
    agent.custom_fields = { ...(agent.custom_fields || {}), [col.col_key]: trimmed }
  }

  saveState.value = 'saving'
  try {
    await api('/inventory/cell', {
      method: 'PATCH',
      body: {
        agent_id: agent.id,
        col_key: col.col_key,
        data_source: col.data_source,
        value: trimmed,
      },
    })
    saveState.value = 'saved'
    window.setTimeout(() => {
      if (saveState.value === 'saved') saveState.value = 'idle'
    }, 1500)
  } catch (e: any) {
    saveState.value = 'idle'
    toast(e?.message || 'Failed to save cell', 'error')
  }
}

async function finishEdit(move?: 'down' | 'right') {
  const active = editing.value
  if (!active) return
  const draft = editDraft.value
  editing.value = null

  const agent = computers.value.find((a) => a.id === active.agentId)
  const col = columns.value.find((c) => c.col_key === active.colKey)
  if (agent && col && draft.trim() !== active.original.trim()) {
    await saveCell(agent, col, draft)
  }

  if (move === 'down') {
    const nextRow = filteredRows.value[active.rowIdx + 1]
    const sameCol = columns.value[active.colIdx]
    if (nextRow && sameCol && isCellEditable(sameCol)) {
      beginEdit(nextRow, sameCol, active.rowIdx + 1, active.colIdx)
    }
  } else if (move === 'right') {
    const row = filteredRows.value[active.rowIdx]
    if (row) {
      for (let i = active.colIdx + 1; i < columns.value.length; i++) {
        if (isCellEditable(columns.value[i])) {
          beginEdit(row, columns.value[i], active.rowIdx, i)
          break
        }
      }
    }
  }
}

// Column header dropdown menu
function openColMenu(col: InventoryColumn, e: MouseEvent) {
  e.stopPropagation()
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
  const x = Math.min(rect.left, window.innerWidth - 245)
  const y = Math.min(rect.bottom + 4, window.innerHeight - 360)
  menuState.value = { col, x, y }
}

function closeColMenu() {
  menuState.value = null
  actionMenuPos.value = null
}

function sortBy(colKey: string, dir: 'asc' | 'desc') {
  sortColKey.value = colKey
  sortDir.value = dir
  closeColMenu()
}

function setColFilter(colKey: string, value: string) {
  colFilters[colKey] = value
}

function clearAllFilters() {
  search.value = ''
  sortColKey.value = ''
  for (const k of Object.keys(colFilters)) colFilters[k] = ''
}

function openInsertColumn(pos?: number) {
  closeColMenu()
  editingCol.value = null
  colForm.label = ''
  colForm.data_source = 'manual'
  colForm.col_type = 'text'
  colForm.position = pos ?? columns.value.length
  colForm.width_px = 145
  showColModal.value = true
}

function openEditColumn(col: InventoryColumn) {
  closeColMenu()
  editingCol.value = col
  colForm.label = col.label
  colForm.data_source = col.data_source
  colForm.col_type = col.col_type
  colForm.position = col.position
  colForm.width_px = col.width_px
  showColModal.value = true
}

async function saveColumn() {
  if (!colForm.label.trim()) {
    toast('Column name is required', 'error')
    return
  }
  savingCol.value = true
  try {
    if (editingCol.value) {
      await api(`/inventory/columns/${editingCol.value.id}`, {
        method: 'PATCH',
        body: {
          label: colForm.label.trim(),
          data_source: colForm.data_source,
          col_type: colForm.col_type,
          width_px: colForm.width_px,
        },
      })
      toast('Column updated')
    } else {
      await api('/inventory/columns', {
        method: 'POST',
        body: {
          label: colForm.label.trim(),
          data_source: colForm.data_source,
          col_type: colForm.col_type,
          position: colForm.position,
          width_px: colForm.width_px,
        },
      })
      toast(`Inserted column "${colForm.label.trim()}"`)
    }
    showColModal.value = false
    await load(false)
  } catch (e: any) {
    toast(e?.message || 'Column save failed', 'error')
  } finally {
    savingCol.value = false
  }
}

async function persistColumnOrder(ordered: InventoryColumn[]) {
  const prev = [...columns.value]
  ordered.forEach((c, idx) => {
    c.position = idx
  })
  columns.value = ordered
  saveState.value = 'saving'
  try {
    await api('/inventory/columns/reorder', {
      method: 'POST',
      body: { column_ids: ordered.map((c) => c.id) },
    })
    saveState.value = 'saved'
    window.setTimeout(() => {
      if (saveState.value === 'saved') saveState.value = 'idle'
    }, 1500)
  } catch (e: any) {
    columns.value = prev
    saveState.value = 'idle'
    toast(e?.message || 'Reorder failed', 'error')
  }
}

async function moveColumn(col: InventoryColumn, delta: number) {
  closeColMenu()
  const idx = columns.value.findIndex((c) => c.id === col.id)
  const nextIdx = idx + delta
  if (idx === -1 || nextIdx < 0 || nextIdx >= columns.value.length) return
  const list = [...columns.value]
  const [moved] = list.splice(idx, 1)
  list.splice(nextIdx, 0, moved)
  await persistColumnOrder(list)
}

// Google-Sheets-style direct drag-and-drop column reordering
function onColDragStart(col: InventoryColumn, e: DragEvent) {
  if (!operator.value || isResizing.value) {
    e.preventDefault()
    return
  }
  const target = e.target as HTMLElement | null
  if (target?.closest('.gsheet-resize, .gsheet-th-menu-btn')) {
    e.preventDefault()
    return
  }
  closeColMenu()
  dragColId.value = col.id
  dropIndicator.value = null
  if (e.dataTransfer) {
    e.dataTransfer.effectAllowed = 'move'
    e.dataTransfer.setData('text/plain', col.id)
  }
}

function onColDragOver(col: InventoryColumn, e: DragEvent) {
  if (!dragColId.value) return
  e.preventDefault()
  if (e.dataTransfer) e.dataTransfer.dropEffect = 'move'

  // Smoothly auto-scroll horizontally when dragging near viewport edges
  const wrap = sheetWrapRef.value
  if (wrap) {
    const wRect = wrap.getBoundingClientRect()
    if (e.clientX < wRect.left + 64) wrap.scrollLeft -= 18
    else if (e.clientX > wRect.right - 64) wrap.scrollLeft += 18
  }

  if (col.id === dragColId.value) {
    dropIndicator.value = null
    return
  }
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
  const side: 'left' | 'right' = e.clientX < rect.left + rect.width / 2 ? 'left' : 'right'
  if (dropIndicator.value?.colId !== col.id || dropIndicator.value?.side !== side) {
    dropIndicator.value = { colId: col.id, side }
  }
}

async function onColDrop(col: InventoryColumn, e: DragEvent) {
  e.preventDefault()
  const fromId = dragColId.value || e.dataTransfer?.getData('text/plain') || null
  const rect = (e.currentTarget as HTMLElement).getBoundingClientRect()
  const side: 'left' | 'right' =
    dropIndicator.value?.colId === col.id
      ? dropIndicator.value.side
      : e.clientX < rect.left + rect.width / 2
        ? 'left'
        : 'right'

  dragColId.value = null
  dropIndicator.value = null

  if (!fromId || fromId === col.id) return
  const list = [...columns.value]
  const fromIdx = list.findIndex((c) => c.id === fromId)
  if (fromIdx === -1) return
  const [moved] = list.splice(fromIdx, 1)
  const targetIdx = list.findIndex((c) => c.id === col.id)
  if (targetIdx === -1) return
  const insertAt = side === 'right' ? targetIdx + 1 : targetIdx
  if (insertAt === fromIdx) return
  list.splice(insertAt, 0, moved)
  await persistColumnOrder(list)
}

function onColDragEnd() {
  dragColId.value = null
  dropIndicator.value = null
}

async function removeColumn(col: InventoryColumn) {
  closeColMenu()
  const ok = await confirmDialog({
    title: 'Delete Column',
    message: `Delete column "${col.label}" from the inventory sheet?`,
    confirmText: 'Delete Column',
    tone: 'danger',
  })
  if (!ok) return
  try {
    await api(`/inventory/columns/${col.id}`, { method: 'DELETE' })
    toast(`Deleted column "${col.label}"`)
    await load(false)
  } catch (e: any) {
    toast(e?.message || 'Delete failed', 'error')
  }
}

async function resetDefaultColumns() {
  const ok = await confirmDialog({
    title: 'Reset Default Columns',
    message: 'Reset columns back to the 16 default columns? Your saved cell values are kept.',
    confirmText: 'Reset Columns',
    tone: 'warning',
  })
  if (!ok) return
  try {
    await api('/inventory/columns/reset', { method: 'POST' })
    toast('Default columns restored')
    await load(false)
  } catch (e: any) {
    toast(e?.message || 'Reset failed', 'error')
  }
}

// Column drag-to-resize
function startResize(col: InventoryColumn, e: MouseEvent) {
  e.preventDefault()
  e.stopPropagation()
  isResizing.value = true
  resizeState = { col, startX: e.clientX, startW: col.width_px }
  window.addEventListener('mousemove', onResizeMove)
  window.addEventListener('mouseup', onResizeEnd)
}

function onResizeMove(e: MouseEvent) {
  if (!resizeState) return
  resizeState.col.width_px = Math.min(520, Math.max(56, resizeState.startW + (e.clientX - resizeState.startX)))
}

async function onResizeEnd() {
  window.removeEventListener('mousemove', onResizeMove)
  window.removeEventListener('mouseup', onResizeEnd)
  isResizing.value = false
  if (!resizeState) return
  const { col } = resizeState
  resizeState = null
  if (operator.value) {
    api(`/inventory/columns/${col.id}`, { method: 'PATCH', body: { width_px: Math.round(col.width_px) } }).catch(() => {})
  }
}

function exportCsv() {
  const cols = columns.value
  const header = cols.map((c) => `"${c.label.replace(/"/g, '""')}"`).join(',') + '\n'
  const lines = filteredRows.value
    .map((agent, idx) =>
      cols.map((c) => `"${rawCellValue(agent, c, idx).replace(/"/g, '""')}"`).join(','),
    )
    .join('\n')
  const blob = new Blob([header + lines + '\n'], { type: 'text/csv;charset=utf-8' })
  downloadBlob(blob, `openendpoint-inventory-${new Date().toISOString().slice(0, 10)}.csv`)
  toast('Inventory exported (CSV)')
}

// Auto-assign rules
async function createAutoRule() {
  if (!ruleForm.name.trim() || !ruleForm.match_value.trim()) {
    toast('Rule name and match value are required', 'error')
    return
  }
  savingRule.value = true
  try {
    await api('/inventory/rules', { method: 'POST', body: { ...ruleForm } })
    ruleForm.name = ''
    ruleForm.match_value = ''
    ruleForm.organization = ''
    ruleForm.location = ''
    ruleForm.department = ''
    toast('Auto-assign rule added')
    await load(false)
  } catch (e: any) {
    toast(e?.message || 'Failed to add rule', 'error')
  } finally {
    savingRule.value = false
  }
}

async function toggleAutoRule(r: InventoryAutoRule) {
  await api(`/inventory/rules/${r.id}`, { method: 'PATCH', body: { enabled: !r.enabled } })
  r.enabled = !r.enabled
}

async function deleteAutoRule(r: InventoryAutoRule) {
  await api(`/inventory/rules/${r.id}`, { method: 'DELETE' })
  toast('Rule deleted')
  await load(false)
}

async function applyAutoRulesNow() {
  applyingRules.value = true
  try {
    const res = await api<{ updated: number }>('/inventory/rules/apply', {
      method: 'POST',
      body: { overwrite: false },
    })
    toast(`Auto-assign rules applied (${res.updated} updated)`)
    await load(false)
  } catch (e: any) {
    toast(e?.message || 'Apply failed', 'error')
  } finally {
    applyingRules.value = false
  }
}

onMounted(() => {
  load(true)
  window.addEventListener('click', closeColMenu)
  offLive = onLive((event) => {
    // Update online indicator quietly in-place without flickering or interrupting edits
    if (event.type === 'agent_seen' && event.agent_id) {
      const target = computers.value.find((a) => a.id === event.agent_id)
      if (target) {
        target.online = !target.disabled
        target.last_seen = Date.now()
      }
      return
    }
    if (['agent_enrolled', 'agent_deleted', 'agent_updated', 'inventory_columns_changed', 'inventory_changed'].includes(event.type)) {
      if (editing.value) return
      clearTimeout(syncTimer)
      syncTimer = window.setTimeout(() => {
        load(false)
        if (activeTab.value === 'trash') loadTrash(true)
      }, 1200)
    }
  })
})

onBeforeUnmount(() => {
  window.removeEventListener('click', closeColMenu)
  offLive?.()
  clearTimeout(syncTimer)
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Computer Inventory</h1>
        <p class="page-sub">Click any editable cell to type directly. Drag any column header to move it left or right, or use <strong>▾</strong> to filter, sort, insert, or delete columns.</p>
      </div>
      <div class="page-actions">
        <button v-if="activeTab === 'active'" class="btn" @click="showRules = true">
          <Icon name="sliders" :size="15" /> Auto-Assign
        </button>
        <button v-if="activeTab === 'disposal' && operator" class="btn btn-primary" @click="openManualDisposal">
          <Icon name="plus" :size="15" /> Record Disposal
        </button>
        <button class="btn" @click="activeTab === 'trash' ? loadTrash(false) : load(false)"><Icon name="refresh" :size="15" /> Refresh</button>
        <button
          v-if="activeTab === 'active'"
          class="btn btn-primary"
          :disabled="!filteredRows.length"
          @click="exportCsv"
        >
          <Icon name="download" :size="15" /> Export CSV
        </button>
        <button
          v-else-if="activeTab === 'disposal'"
          class="btn"
          :disabled="!filteredDisposals.length"
          @click="exportDisposalCsv"
        >
          <Icon name="download" :size="15" /> Export Disposal CSV
        </button>
      </div>
    </div>

    <div class="tabs mb">
      <button class="tab" :class="{ active: activeTab === 'active' }" @click="switchTab('active')">
        Active Inventory <span class="faint">({{ computers.length }})</span>
      </button>
      <button class="tab" :class="{ active: activeTab === 'disposal' }" @click="switchTab('disposal')">
        Disposal Register <span class="faint">({{ disposals.length }})</span>
        <span
          v-if="disposalSummary.pending > 0"
          class="badge badge-warning"
          style="margin-left: 6px; font-size: 10.5px; padding: 1px 6px"
        >{{ disposalSummary.pending }} pending</span>
      </button>
      <button class="tab" :class="{ active: activeTab === 'trash' }" @click="switchTab('trash')">
        <Icon name="trash" :size="13" style="margin-right: 5px; vertical-align: -2px" />
        Trash
        <span v-if="trashCount > 0" class="badge badge-warning" style="margin-left: 6px; font-size: 10.5px; padding: 1px 6px">{{ trashCount }}</span>
        <span v-else class="faint" style="margin-left: 4px">(0)</span>
      </button>
    </div>

    <template v-if="activeTab === 'active'">

    <!-- Clean Inventory Totals Summary Strip -->
    <div class="gsheet-summary">
      <div class="gsheet-stat">
        <span class="gsheet-stat-label"><Icon name="servers" :size="13" /> Total Computers</span>
        <div class="gsheet-stat-val">
          <span>{{ filteredRows.length }}</span>
          <span v-if="filteredRows.length !== computers.length" class="gsheet-stat-sub">of {{ computers.length }}</span>
        </div>
      </div>

      <div class="gsheet-stat">
        <span class="gsheet-stat-label"><Icon name="monitor" :size="13" /> Total Monitors</span>
        <div class="gsheet-stat-val">
          <span>{{ totalMonitors }}</span>
          <span class="gsheet-stat-sub">connected</span>
        </div>
      </div>

      <div
        class="gsheet-stat"
        :class="{
          clickable: Boolean(categoriesCol),
          active: Boolean(categoriesCol && (colFilters[categoriesCol.col_key] || '').trim().toLowerCase() === 'laptop'),
        }"
        :title="categoriesCol ? 'Click to filter Laptops from Categories' : undefined"
        @click="toggleCategoryQuickFilter('Laptop')"
      >
        <span class="gsheet-stat-label"><Icon name="laptop" :size="13" /> Total Laptops</span>
        <div class="gsheet-stat-val">
          <span>{{ totalLaptops }}</span>
          <span class="gsheet-stat-sub">by category</span>
        </div>
      </div>

      <div class="gsheet-cat-card">
        <span class="gsheet-stat-label">Total by Categories</span>
        <div v-if="categoryBreakdown.length" class="gsheet-cat-pills">
          <button
            v-for="cat in categoryBreakdown"
            :key="cat.label"
            class="gsheet-cat-pill"
            :class="{
              active: Boolean(
                !cat.uncategorized &&
                  categoriesCol &&
                  (colFilters[categoriesCol.col_key] || '').trim().toLowerCase() === cat.label.toLowerCase(),
              ),
            }"
            :disabled="cat.uncategorized || !categoriesCol"
            @click="!cat.uncategorized && toggleCategoryQuickFilter(cat.label)"
          >
            <span>{{ cat.label }}</span>
            <span class="gsheet-cat-count">{{ cat.count }}</span>
          </button>
        </div>
        <span v-else class="faint" style="font-size: 12px">No computers yet</span>
      </div>
    </div>

    <div class="gsheet-shell">
      <!-- Clean Single-Row Sheet Toolbar -->
      <div class="gsheet-toolbar">
        <div class="search-box" style="min-width: 220px; flex: 0 1 320px">
          <Icon name="search" />
          <input v-model="search" class="input" placeholder="Search any column…" />
        </div>

        <button v-if="search || activeFilterChips.length || sortColKey" class="btn btn-sm" @click="clearAllFilters">
          <Icon name="x" :size="13" /> Clear filters
        </button>

        <div style="margin-left: auto" class="inline wrap">
          <span v-if="saveState === 'saving'" class="faint" style="font-size: 11.5px">Saving…</span>
          <span v-else-if="saveState === 'saved'" style="font-size: 11.5px; color: var(--accent-ink); font-weight: 600">Saved ✓</span>

          <span v-if="selectedIds.length" class="badge badge-info" style="font-size: 11.5px">
            {{ selectedIds.length }} selected
          </span>

          <!-- Action Dropdown (Trash / Disposal) right next to Insert Column -->
          <button
            v-if="operator"
            class="btn btn-sm"
            :class="{ 'btn-primary': selectedIds.length > 0 }"
            :title="selectedIds.length ? `Actions for ${selectedIds.length} selected device(s)` : 'Select rows using the checkboxes on the left'"
            @click="toggleActionMenu($event)"
          >
            Action<template v-if="selectedIds.length"> ({{ selectedIds.length }})</template> ▾
          </button>

          <button v-if="operator" class="btn btn-sm btn-primary" @click="openInsertColumn()">
            <Icon name="plus" :size="13" /> Insert Column
          </button>
          <button v-if="operator" class="btn btn-sm" title="Restore the 16 default columns" @click="resetDefaultColumns">
            Reset Columns
          </button>
        </div>
      </div>

      <!-- Active Column Filter Chips (only visible when filters are active!) -->
      <div v-if="activeFilterChips.length" class="gsheet-active-filters">
        <span class="faint">Filtered by:</span>
        <button
          v-for="chip in activeFilterChips"
          :key="chip.colKey"
          class="chip active"
          @click="setColFilter(chip.colKey, '')"
        >
          <span>{{ chip.label }}: {{ chip.value }}</span>
          <Icon name="x" :size="11" />
        </button>
      </div>

      <!-- Clean Spreadsheet Grid -->
      <div ref="sheetWrapRef" class="gsheet-wrap">
        <div v-if="initialLoading" class="loading-page">
          <span class="spinner" style="width: 24px; height: 24px"></span> Loading inventory…
        </div>

        <table v-else class="gsheet-table">
          <thead>
            <tr>
              <th
                v-if="operator"
                class="sticky-col"
                style="width: 36px; min-width: 36px; max-width: 36px; left: 0; text-align: center; padding: 0"
                title="Select all visible rows"
              >
                <input
                  type="checkbox"
                  :checked="allVisibleSelected"
                  :indeterminate="someVisibleSelected"
                  style="cursor: pointer; accent-color: var(--primary)"
                  @change="toggleSelectAll"
                />
              </th>
              <th
                v-for="(col, colIdx) in columns"
                :key="col.id"
                :draggable="operator && !isResizing"
                :class="{
                  'sticky-col': colIdx === 0,
                  'col-dragging': dragColId === col.id,
                  'col-drop-left': dropIndicator?.colId === col.id && dropIndicator.side === 'left',
                  'col-drop-right': dropIndicator?.colId === col.id && dropIndicator.side === 'right',
                }"
                :style="{
                  width: col.width_px + 'px',
                  minWidth: col.width_px + 'px',
                  maxWidth: col.width_px + 'px',
                  left: colIdx === 0 ? (operator ? '36px' : '0') : undefined,
                }"
                @dragstart="onColDragStart(col, $event)"
                @dragover="onColDragOver(col, $event)"
                @drop="onColDrop(col, $event)"
                @dragend="onColDragEnd"
              >
                <div class="gsheet-th-inner" :class="{ draggable: operator }" :title="operator ? `${col.label} — drag to reorder` : col.label">
                  <span v-if="isAgentSynced(col)" class="gsheet-sync-dot" title="Synced automatically from agent"></span>
                  <span class="gsheet-th-title">{{ col.label }}</span>
                  <span v-if="sortColKey === col.col_key" style="font-size: 10px; color: var(--primary-ink)">
                    {{ sortDir === 'asc' ? '▲' : '▼' }}
                  </span>
                  <button
                    class="gsheet-th-menu-btn"
                    :class="{ filtered: Boolean((colFilters[col.col_key] || '').trim()) }"
                    draggable="false"
                    title="Filter, sort, insert, or delete column"
                    @click="openColMenu(col, $event)"
                  >▾</button>
                  <div class="gsheet-resize" draggable="false" @mousedown="startResize(col, $event)"></div>
                </div>
              </th>
            </tr>
          </thead>

          <tbody>
            <tr v-if="!filteredRows.length">
              <td :colspan="Math.max(1, columns.length + (operator ? 1 : 0))">
                <div class="empty">
                  <Icon name="box" />
                  <div style="font-weight: 600; color: var(--text)">
                    {{ computers.length ? 'No computers match your filter' : 'No computers enrolled yet' }}
                  </div>
                  <RouterLink v-if="!computers.length" to="/endpoints" class="btn btn-primary btn-sm mt-sm">Deploy Endpoint</RouterLink>
                </div>
              </td>
            </tr>

            <tr
              v-for="(agent, rowIdx) in filteredRows"
              :key="agent.id"
              :style="selectedIds.includes(agent.id) ? { background: 'color-mix(in srgb, var(--primary) 8%, transparent)' } : undefined"
            >
              <td
                v-if="operator"
                class="sticky-col"
                style="width: 36px; min-width: 36px; max-width: 36px; left: 0; text-align: center; padding: 0; vertical-align: middle"
                @click.stop="toggleSelectRow(agent.id)"
              >
                <input
                  type="checkbox"
                  :checked="selectedIds.includes(agent.id)"
                  style="cursor: pointer; accent-color: var(--primary)"
                  @click.stop
                  @change="toggleSelectRow(agent.id)"
                />
              </td>
              <td
                v-for="(col, colIdx) in columns"
                :key="`${agent.id}-${col.id}`"
                :class="{
                  'sticky-col': colIdx === 0,
                  editing: isEditingCell(agent.id, col.col_key),
                  'col-drop-left': dropIndicator?.colId === col.id && dropIndicator.side === 'left',
                  'col-drop-right': dropIndicator?.colId === col.id && dropIndicator.side === 'right',
                }"
                :style="{
                  width: col.width_px + 'px',
                  maxWidth: col.width_px + 'px',
                  left: colIdx === 0 ? (operator ? '36px' : '0') : undefined,
                }"
                @dragover="onColDragOver(col, $event)"
                @drop="onColDrop(col, $event)"
              >
                <!-- Direct Inline Input (1-click edit, reliable v-focus, zero click-bubble race!) -->
                <input
                  v-if="isEditingCell(agent.id, col.col_key)"
                  v-focus
                  v-model="editDraft"
                  :type="col.col_type === 'date' ? 'date' : 'text'"
                  :list="isCategoryCol(col) ? 'oe-category-options' : undefined"
                  class="gsheet-cell-input"
                  @click.stop
                  @blur="finishEdit()"
                  @keydown.enter.prevent="finishEdit('down')"
                  @keydown.tab.prevent="finishEdit('right')"
                  @keydown.esc.prevent="cancelEdit()"
                />

                <!-- Cell Value -->
                <div
                  v-else
                  class="gsheet-td-cell"
                  :class="{
                    editable: isCellEditable(col),
                    mono: ['auto_no', 'agent.mac_address', 'agent.ram'].includes(col.data_source) || col.col_type === 'currency' || col.col_type === 'date',
                  }"
                  :title="tooltipCellValue(agent, col, rowIdx)"
                  @click="beginEdit(agent, col, rowIdx, colIdx)"
                >
                  <template v-if="col.data_source === 'agent.status'">
                    <span class="badge" :class="agent.disabled ? 'badge-neutral' : agent.online ? 'badge-good' : 'badge-warning'">
                      <span class="status-dot" :class="{ online: agent.online && !agent.disabled }"></span>
                      {{ agent.disabled ? 'Disabled' : agent.online ? 'Online' : 'Offline' }}
                    </span>
                  </template>
                  <template v-else-if="col.data_source === 'agent.hostname'">
                    <RouterLink
                      :to="`/tools/hardware/${agent.id}`"
                      style="color: var(--primary-ink); font-weight: 600; overflow: hidden; text-overflow: ellipsis"
                      @click.stop
                    >
                      {{ displayCellValue(agent, col, rowIdx) }}
                    </RouterLink>
                  </template>
                  <template v-else>
                    <span v-if="displayCellValue(agent, col, rowIdx)" style="overflow: hidden; text-overflow: ellipsis">
                      {{ displayCellValue(agent, col, rowIdx) }}
                    </span>
                    <span v-else-if="isCellEditable(col)" class="faint" style="opacity: 0.35">—</span>
                  </template>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <!-- Clean Bottom Summary Bar -->
      <div class="gsheet-footer">
        <div class="inline wrap" style="gap: 14px">
          <span><strong>{{ filteredRows.length }}</strong> of {{ computers.length }} computers</span>
          <span><strong>{{ columns.length }}</strong> columns</span>
          <span v-if="totalPrice > 0" class="mono">Total Price (USD): <strong style="color: var(--text)">{{ money(totalPrice, INVENTORY_CURRENCY) }}</strong></span>
        </div>
        <div class="inline wrap" style="gap: 12px">
          <span class="inline" style="gap: 5px"><span class="gsheet-sync-dot"></span> Synced from agent</span>
          <span>Prices always in USD ($) · Drag headers to reorder · Click cells to edit</span>
        </div>
      </div>
    </div>
    </template>

    <!-- Disposal Register Tab -->
    <template v-else-if="activeTab === 'disposal'">
      <div class="gsheet-summary">
        <div
          class="gsheet-stat clickable"
          :class="{ active: disposalStatusFilter === 'pending' }"
          @click="disposalStatusFilter = disposalStatusFilter === 'pending' ? 'all' : 'pending'"
        >
          <span class="gsheet-stat-label">Pending Approval</span>
          <div class="gsheet-stat-val">
            <span :style="disposalSummary.pending > 0 ? { color: 'var(--warn)' } : undefined">{{ disposalSummary.pending }}</span>
            <span class="gsheet-stat-sub">awaiting release</span>
          </div>
        </div>
        <div
          class="gsheet-stat clickable"
          :class="{ active: disposalStatusFilter === 'disposed' }"
          @click="disposalStatusFilter = disposalStatusFilter === 'disposed' ? 'all' : 'disposed'"
        >
          <span class="gsheet-stat-label">Disposed</span>
          <div class="gsheet-stat-val"><span>{{ disposalSummary.disposed }}</span><span class="gsheet-stat-sub">released</span></div>
        </div>
        <div
          class="gsheet-stat clickable"
          :class="{ active: disposalFilter === 'donate' }"
          @click="disposalFilter = disposalFilter === 'donate' ? 'all' : 'donate'"
        >
          <span class="gsheet-stat-label">Donated</span>
          <div class="gsheet-stat-val"><span>{{ disposalSummary.donate }}</span><span class="gsheet-stat-sub">given away</span></div>
        </div>
        <div
          class="gsheet-stat clickable"
          :class="{ active: disposalFilter === 'junk_sale' }"
          @click="disposalFilter = disposalFilter === 'junk_sale' ? 'all' : 'junk_sale'"
        >
          <span class="gsheet-stat-label">Sold to Junk Collector</span>
          <div class="gsheet-stat-val">
            <span>{{ disposalSummary.junk_sale }}</span>
            <span v-if="disposalSummary.recovered_total_usd > 0" class="gsheet-stat-sub mono">
              {{ money(disposalSummary.recovered_total_usd, INVENTORY_CURRENCY) }}
            </span>
          </div>
        </div>
        <div
          class="gsheet-stat clickable"
          :class="{ active: disposalFilter === 'trash' }"
          @click="disposalFilter = disposalFilter === 'trash' ? 'all' : 'trash'"
        >
          <span class="gsheet-stat-label">Thrown Away / Recycled</span>
          <div class="gsheet-stat-val"><span>{{ disposalSummary.trash }}</span><span class="gsheet-stat-sub">discarded</span></div>
        </div>
      </div>

      <div class="card flush">
        <div class="card-head" style="padding-bottom: 12px">
          <div class="toolbar" style="width: 100%">
            <div class="search-box" style="max-width: 280px">
              <Icon name="search" />
              <input v-model="disposalSearch" class="input" placeholder="Search device, model, recipient, reason…" />
            </div>
            <div class="range-pills">
              <button class="range-pill" :class="{ active: disposalStatusFilter === 'all' }" @click="disposalStatusFilter = 'all'">All Status</button>
              <button class="range-pill" :class="{ active: disposalStatusFilter === 'pending' }" @click="disposalStatusFilter = 'pending'">Pending ({{ disposalSummary.pending }})</button>
              <button class="range-pill" :class="{ active: disposalStatusFilter === 'disposed' }" @click="disposalStatusFilter = 'disposed'">Disposed ({{ disposalSummary.disposed }})</button>
            </div>
            <div class="range-pills">
              <button class="range-pill" :class="{ active: disposalFilter === 'all' }" @click="disposalFilter = 'all'">All Methods</button>
              <button class="range-pill" :class="{ active: disposalFilter === 'donate' }" @click="disposalFilter = 'donate'">Donate</button>
              <button class="range-pill" :class="{ active: disposalFilter === 'junk_sale' }" @click="disposalFilter = 'junk_sale'">Junk Sale</button>
              <button class="range-pill" :class="{ active: disposalFilter === 'trash' }" @click="disposalFilter = 'trash'">Throw Away</button>
            </div>
            <span class="faint mono" style="font-size: 12px; margin-left: auto">{{ filteredDisposals.length }} records</span>
          </div>
        </div>
        <div class="table-wrap">
          <table class="data">
            <thead>
              <tr>
                <th>Date</th>
                <th>Device &amp; Specs</th>
                <th>Status</th>
                <th>Method</th>
                <th>Recipient / Buyer</th>
                <th class="num">Orig / Salvage (USD)</th>
                <th>Reason &amp; Notes</th>
                <th v-if="operator" class="right">Action</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="!filteredDisposals.length">
                <td :colspan="operator ? 8 : 7">
                  <div class="empty">
                    <Icon name="trash" />
                    <div style="font-weight: 600; color: var(--text)">No disposed devices recorded yet</div>
                    <p style="max-width: 440px; margin: 6px auto 12px">
                      Check one or more devices in <strong>Active Inventory</strong> and choose <strong>Action → Disposal</strong>, or click <strong>Record Disposal</strong> to log hardware awaiting approval or already disposed.
                    </p>
                  </div>
                </td>
              </tr>
              <tr v-for="d in filteredDisposals" :key="d.id">
                <td class="mono" style="font-size: 12px; white-space: nowrap">
                  <div>{{ fmtDateTime(d.disposed_at) }}</div>
                  <div class="cell-sub">by {{ d.disposed_by || 'admin' }}</div>
                </td>
                <td>
                  <div class="cell-main">{{ d.hostname || d.computer_model || 'Retired Asset' }}</div>
                  <div class="cell-sub">
                    <span v-if="d.computer_model && d.computer_model !== d.hostname">{{ d.computer_model }}</span>
                    <span v-if="d.category"> · {{ d.category }}</span>
                    <span v-if="d.serial_number" class="mono"> · S/N {{ d.serial_number }}</span>
                  </div>
                  <div v-if="d.cpu_model || d.ram_detail" class="cell-sub faint">
                    {{ [d.cpu_model, d.ram_detail].filter(Boolean).join(' · ') }}
                  </div>
                </td>
                <td>
                  <template v-if="d.disposal_status === 'pending'">
                    <span class="badge badge-warning">Pending</span>
                    <div class="cell-sub">Awaiting approval</div>
                  </template>
                  <template v-else>
                    <span class="badge badge-good">Disposed</span>
                    <div v-if="d.approved_by" class="cell-sub">
                      approved by {{ d.approved_by }}<template v-if="d.approved_at"> · {{ relative(d.approved_at) }}</template>
                    </div>
                  </template>
                </td>
                <td>
                  <span class="badge" :class="disposalMethodClass(d.disposal_method)">
                    {{ disposalMethodLabel(d.disposal_method) }}
                  </span>
                </td>
                <td>{{ d.recipient || '—' }}</td>
                <td class="num mono" style="font-size: 12px">
                  <div>{{ d.purchase_price_usd != null ? money(d.purchase_price_usd, INVENTORY_CURRENCY) : '—' }}</div>
                  <div v-if="d.disposal_value_usd != null" style="color: var(--accent-ink)">
                    +{{ money(d.disposal_value_usd, INVENTORY_CURRENCY) }}
                  </div>
                </td>
                <td style="max-width: 240px">
                  <div style="font-size: 12.5px">{{ d.reason || '—' }}</div>
                  <div v-if="d.notes" class="cell-sub">{{ d.notes }}</div>
                </td>
                <td v-if="operator" class="right">
                  <div class="cell-actions">
                    <button
                      v-if="d.disposal_status === 'pending'"
                      class="btn btn-sm btn-primary"
                      :disabled="approvingDisposalId === d.id"
                      title="Approve disposal and mark as Disposed"
                      @click="approveDisposalRecord(d)"
                    >
                      <Icon name="check" :size="13" />
                      {{ approvingDisposalId === d.id ? 'Approving…' : 'Approve' }}
                    </button>
                    <button
                      v-if="d.source_agent_id"
                      class="btn btn-sm"
                      :disabled="returningDisposalId === d.id"
                      title="Restore this device back into Active Inventory"
                      @click="returnDisposalToInventory(d)"
                    >
                      <Icon name="refresh" :size="13" />
                      {{ returningDisposalId === d.id ? 'Returning…' : 'Return to Inventory' }}
                    </button>
                    <button
                      v-if="d.disposal_status !== 'pending' && admin"
                      class="btn btn-sm"
                      title="Set back to Pending Approval"
                      @click="reopenDisposalPending(d)"
                    >
                      Reopen
                    </button>
                    <button v-if="admin" class="btn btn-icon btn-sm" title="Remove disposal record" @click="deleteDisposalRecord(d)">
                      <Icon name="trash" :size="13" />
                    </button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </template>

    <!-- Trash Bin Tab (next to Disposal Register in Tool 3) -->
    <template v-else-if="activeTab === 'trash'">
      <div class="card mb" style="padding: 14px 16px">
        <div class="between wrap" style="gap: 12px">
          <div>
            <div style="font-weight: 600; font-size: 13.5px">Auto Self-Destruct Policy</div>
            <div class="faint" style="font-size: 12px">
              Devices staying in Trash past this timer automatically receive a self-destruct signal and permanently uninstall the agent on next contact.
            </div>
          </div>
          <div class="inline" style="gap: 8px">
            <select
              :value="autoDestructDays"
              class="select"
              style="width: 190px"
              :disabled="!admin || savingPolicy"
              @change="saveAutoDestructPolicy(Number(($event.target as HTMLSelectElement).value))"
            >
              <option :value="0">Disabled (Manual only)</option>
              <option :value="1">After 1 day</option>
              <option :value="7">After 7 days</option>
              <option :value="14">After 14 days</option>
              <option :value="30">After 30 days</option>
              <option :value="60">After 60 days</option>
              <option :value="90">After 90 days</option>
            </select>
          </div>
        </div>
      </div>

      <div class="card flush">
        <div class="table-wrap">
          <table class="data">
            <thead>
              <tr>
                <th>Device</th>
                <th>Model / OS</th>
                <th>Moved to Trash</th>
                <th>Reason</th>
                <th>Self-Destruct Status</th>
                <th class="right">Actions</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="loadingTrash">
                <td colspan="6"><div class="empty"><span class="spinner"></span> Loading trash bin…</div></td>
              </tr>
              <tr v-else-if="!trashedAgents.length">
                <td colspan="6">
                  <div class="empty">
                    <Icon name="trash" />
                    <div style="font-weight: 600; color: var(--text)">Trash bin is empty</div>
                    <p style="max-width: 440px; margin: 6px auto 0">
                      Select devices in <strong>Active Inventory</strong> and click <strong>Action → Move to Trash</strong> to retire them safely. From here you can restore them or trigger permanent agent self-destruct.
                    </p>
                  </div>
                </td>
              </tr>
              <tr v-for="a in trashedAgents" :key="a.id">
                <td>
                  <div class="agent-cell">
                    <div class="agent-avatar">{{ initials(a.name) }}</div>
                    <div>
                      <div class="cell-main">{{ a.name }}</div>
                      <div class="cell-sub">{{ a.hostname }} · last seen {{ relative(a.last_seen) }}</div>
                    </div>
                  </div>
                </td>
                <td>
                  <div class="cell-main">{{ a.computer_model || '—' }}</div>
                  <div class="cell-sub" style="text-transform: capitalize">{{ a.os }} · {{ a.arch }}</div>
                </td>
                <td>
                  <div>{{ relative(a.trashed_at) }}</div>
                  <div v-if="a.trashed_by" class="cell-sub">by {{ a.trashed_by }}</div>
                </td>
                <td class="muted">{{ a.trash_reason || '—' }}</td>
                <td>
                  <span
                    class="badge"
                    :class="a.self_destruct_requested_at ? 'badge-critical' : 'badge-warning'"
                  >
                    {{ autoDestructCountdown(a) }}
                  </span>
                  <div v-if="a.self_destruct_requested_at" class="cell-sub">
                    Waiting for agent to uninstall…
                  </div>
                </td>
                <td class="right">
                  <div class="cell-actions">
                    <button
                      v-if="admin && !a.self_destruct_requested_at"
                      class="btn btn-sm"
                      @click="restoreTrashedAgent(a)"
                    >
                      Restore
                    </button>
                    <button
                      v-if="admin"
                      class="btn btn-sm btn-danger"
                      @click="destructTarget = a"
                    >
                      <Icon name="trash" :size="13" />
                      {{ a.self_destruct_requested_at ? 'Force Remove' : 'Delete Forever' }}
                    </button>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
    </template>

    <!-- Move Selected Devices to Trash Modal -->
    <Modal
      :open="showTrashModal"
      :title="selectedAgents.length === 1 ? `Move to Trash · ${selectedAgents[0].hostname || selectedAgents[0].name}` : `Move ${selectedAgents.length} Devices to Trash`"
      @close="showTrashModal = false"
    >
      <form class="form-grid" @submit.prevent="confirmMoveSelectedToTrash">
        <div class="card" style="padding: 10px 12px; background: var(--surface-2); font-size: 12px">
          <div style="font-weight: 600; margin-bottom: 4px">
            {{ selectedAgents.length === 1 ? (selectedAgents[0].hostname || selectedAgents[0].name) : `${selectedAgents.length} selected devices` }}
          </div>
          <div class="faint">
            {{ selectedAgents.slice(0, 6).map((a) => a.hostname || a.name).join(', ') }}<template v-if="selectedAgents.length > 6"> and {{ selectedAgents.length - 6 }} more</template>
          </div>
        </div>
        <p class="faint" style="font-size: 12.5px; margin: 0">
          Trashed devices stop recording metrics and leave Active Inventory. You can restore them anytime from the <strong>Trash</strong> tab or trigger permanent remote self-destruct.
        </p>
        <div class="field">
          <label class="label">Reason (optional)</label>
          <input v-model="trashReason" class="input" placeholder="Retired hardware, employee offboarded, replaced…" />
        </div>
        <div class="inline between mt-sm">
          <button type="button" class="btn" @click="showTrashModal = false">Cancel</button>
          <button type="submit" class="btn btn-danger" :disabled="movingToTrash">
            {{ movingToTrash ? 'Moving…' : 'Move to Trash' }}
          </button>
        </div>
      </form>
    </Modal>

    <!-- Permanent Delete / Remote Agent Self-Destruct Modal -->
    <Modal
      :open="Boolean(destructTarget)"
      :title="destructTarget ? `Delete Forever · ${destructTarget.hostname || destructTarget.name}` : 'Delete Forever'"
      @close="destructTarget = null"
    >
      <div v-if="destructTarget" class="form-grid">
        <p style="margin: 0; font-size: 13px">
          Choose how to permanently remove <strong>{{ destructTarget.hostname || destructTarget.name }}</strong>:
        </p>
        <div class="card" style="padding: 12px; background: var(--surface-2); font-size: 12.5px">
          <strong>Remote Self-Destruct (Recommended)</strong>
          <p class="faint" style="margin: 4px 0 0">
            Arms a self-destruct signal. On next contact, the endpoint agent lifts any firewall isolation, removes its service, wipes config/state, deletes itself, and removes the device record automatically so it never contacts the server again.
          </p>
        </div>
        <div class="inline between wrap mt-sm" style="gap: 8px">
          <button type="button" class="btn" @click="destructTarget = null">Cancel</button>
          <div class="inline" style="gap: 8px">
            <button type="button" class="btn" :disabled="triggeringDestruct" @click="triggerSelfDestruct(true)">
              Force Delete DB Only
            </button>
            <button
              v-if="!destructTarget.self_destruct_requested_at"
              type="button"
              class="btn btn-danger"
              :disabled="triggeringDestruct"
              @click="triggerSelfDestruct(false)"
            >
              {{ triggeringDestruct ? 'Arming…' : 'Arm Self-Destruct' }}
            </button>
          </div>
        </div>
      </div>
    </Modal>

    <!-- Dispose Device / Record Manual Disposal Modal -->
    <Modal
      :open="showDisposeModal"
      :title="disposeTargets.length === 1 ? `Dispose Device · ${disposeTargets[0].hostname || disposeTargets[0].name}` : disposeTargets.length > 1 ? `Dispose ${disposeTargets.length} Selected Devices` : 'Record Disposed Hardware'"
      @close="showDisposeModal = false"
    >
      <form class="form-grid" @submit.prevent="submitDisposal">
        <div v-if="disposeTargets.length" class="card" style="padding: 10px 12px; background: var(--surface-2); font-size: 12px">
          <template v-if="disposeTargets.length === 1">
            <strong>{{ disposeTargets[0].hostname || disposeTargets[0].name }}</strong>
            <span v-if="disposeTargets[0].computer_model"> · {{ disposeTargets[0].computer_model }}</span>
            <div class="faint mt-xs">
              {{ [disposeTargets[0].cpu_model, disposeTargets[0].ram_detail, disposeTargets[0].location].filter(Boolean).join(' · ') || 'Hardware snapshot will be archived permanently in Disposal Register.' }}
            </div>
          </template>
          <template v-else>
            <strong>{{ disposeTargets.length }} devices selected for disposal</strong>
            <div class="faint mt-xs">
              {{ disposeTargets.slice(0, 6).map((a) => a.hostname || a.name).join(', ') }}<template v-if="disposeTargets.length > 6"> and {{ disposeTargets.length - 6 }} more</template>
            </div>
          </template>
        </div>

        <template v-else>
          <div class="form-row">
            <div class="field"><label class="label">Hostname / Asset Name *</label><input v-model="disposeForm.hostname" class="input" placeholder="PC-LAB-04" required /></div>
            <div class="field"><label class="label">Model</label><input v-model="disposeForm.computer_model" class="input" placeholder="Dell OptiPlex 7050" /></div>
          </div>
          <div class="form-row">
            <div class="field"><label class="label">Category</label><input v-model="disposeForm.category" class="input" list="oe-category-options" placeholder="Desktop / Laptop / Monitor" /></div>
            <div class="field"><label class="label">Original Price (USD)</label><input v-model="disposeForm.purchase_price_usd" class="input" type="number" step="0.01" min="0" placeholder="650.00" /></div>
          </div>
        </template>

        <div class="field">
          <label class="label">Disposal Status</label>
          <div class="range-pills">
            <button type="button" class="range-pill" :class="{ active: disposeForm.disposal_status === 'pending' }" @click="setDisposeFormStatus('pending')">
              Pending Approval
            </button>
            <button type="button" class="range-pill" :class="{ active: disposeForm.disposal_status === 'disposed' }" @click="setDisposeFormStatus('disposed')">
              Disposed (Approved)
            </button>
          </div>
          <div class="faint" style="font-size: 11px; margin-top: 3px">
            {{ disposeForm.disposal_status === 'pending' ? 'Holds the device in Disposal Register as Pending until management approves release.' : 'Marks the device as officially released / disposed immediately.' }}
          </div>
        </div>

        <div class="field">
          <label class="label">Disposal Method</label>
          <div class="range-pills">
            <button type="button" class="range-pill" :class="{ active: disposeForm.disposal_method === 'donate' }" @click="disposeForm.disposal_method = 'donate'">
              Donate
            </button>
            <button type="button" class="range-pill" :class="{ active: disposeForm.disposal_method === 'junk_sale' }" @click="disposeForm.disposal_method = 'junk_sale'">
              Sell to Junk Collector
            </button>
            <button type="button" class="range-pill" :class="{ active: disposeForm.disposal_method === 'trash' }" @click="disposeForm.disposal_method = 'trash'">
              Throw Away / Recycle
            </button>
          </div>
        </div>

        <div class="form-row">
          <div class="field">
            <label class="label">{{ disposeForm.disposal_method === 'donate' ? 'Donated To (Recipient / School / Org)' : disposeForm.disposal_method === 'junk_sale' ? 'Buyer / Junk Collector' : 'Disposal Site / E-Waste Vendor' }}</label>
            <input v-model="disposeForm.recipient" class="input" :placeholder="disposeForm.disposal_method === 'donate' ? 'Community school / NGO' : disposeForm.disposal_method === 'junk_sale' ? 'Local scrap / junk buyer' : 'Municipal e-waste drop-off'" />
          </div>
          <div v-if="disposeForm.disposal_method === 'junk_sale'" class="field">
            <label class="label">{{ disposeTargets.length > 1 ? 'Total Salvage Value (USD, split across devices)' : 'Sale / Salvage Value (USD)' }}</label>
            <input v-model="disposeForm.disposal_value_usd" class="input" type="number" step="0.01" min="0" placeholder="25.00" />
          </div>
        </div>

        <div class="field">
          <label class="label">Reason</label>
          <input v-model="disposeForm.reason" class="input" placeholder="Dead motherboard, end of life (7+ years), water damage…" />
        </div>

        <div class="field">
          <label class="label">Notes</label>
          <textarea v-model="disposeForm.notes" class="input" rows="2" placeholder="Optional serial verification, drive wiped before disposal, receipt number…"></textarea>
        </div>

        <div v-if="disposeTargets.length" class="faint" style="font-size: 12px; padding: 8px 10px; border-radius: 8px; background: var(--surface-2); border: 1px solid var(--line)">
          Selected device(s) will immediately move out of <strong>Active Inventory</strong> into the <strong>Disposal Register</strong>. If a mistake is made or a computer goes back into use, click <strong>Return to Inventory</strong> inside Disposal Register anytime.
        </div>

        <div class="inline between mt-sm">
          <button type="button" class="btn" @click="showDisposeModal = false">Cancel</button>
          <button type="submit" class="btn btn-primary" :disabled="savingDisposal">
            {{ savingDisposal ? 'Saving…' : disposeForm.disposal_status === 'pending' ? 'Submit as Pending' : 'Confirm Disposed' }}
          </button>
        </div>
      </form>
    </Modal>

    <!-- Toolbar Action Dropdown Menu (Fixed positioning prevents overflow clipping) -->
    <div
      v-if="actionMenuPos"
      class="gsheet-col-menu"
      :style="{ left: actionMenuPos.x + 'px', top: actionMenuPos.y + 'px', width: '240px' }"
      @click.stop
    >
      <div v-if="!selectedIds.length" class="faint" style="padding: 6px 10px; font-size: 11.5px; line-height: 1.4">
        Check one or more devices on the left to move to Trash or Disposal.
      </div>
      <button
        class="danger"
        style="justify-content: flex-start"
        :disabled="!selectedIds.length || !admin"
        @click="openActionTrash"
      >
        <Icon name="trash" :size="14" />
        <span>Trash</span>
      </button>
      <button
        style="justify-content: flex-start"
        :disabled="!selectedIds.length"
        @click="openActionDispose"
      >
        <Icon name="box" :size="14" />
        <span>Disposal</span>
      </button>
      <template v-if="selectedIds.length">
        <div class="menu-sep"></div>
        <button style="justify-content: flex-start" @click="selectedIds = []; actionMenuPos = null">
          <Icon name="x" :size="14" />
          <span>Clear selection ({{ selectedIds.length }})</span>
        </button>
      </template>
    </div>

    <!-- Google-Sheets-Style Column Dropdown Menu (Filter + Sort + Insert/Move/Delete) -->
    <div
      v-if="menuState"
      class="gsheet-col-menu"
      :style="{ left: menuState.x + 'px', top: menuState.y + 'px' }"
      @click.stop
    >
      <div v-if="menuState.col.data_source !== 'auto_no'" class="gsheet-col-filter-box">
        <input
          :value="colFilters[menuState.col.col_key] || ''"
          :placeholder="`Filter ${menuState.col.label}…`"
          @input="setColFilter(menuState.col.col_key, ($event.target as HTMLInputElement).value)"
          @keydown.enter="closeColMenu"
        />
        <div v-if="uniqueValuesForColumn(menuState.col).length" class="inline wrap" style="gap: 4px">
          <button
            v-for="val in uniqueValuesForColumn(menuState.col)"
            :key="val"
            class="chip"
            style="padding: 2px 7px; font-size: 11px"
            :class="{ active: (colFilters[menuState.col.col_key] || '') === val }"
            @click="setColFilter(menuState.col.col_key, (colFilters[menuState.col.col_key] || '') === val ? '' : val); closeColMenu()"
          >
            {{ val.length > 20 ? val.slice(0, 20) + '…' : val }}
          </button>
        </div>
      </div>
      <div v-if="menuState.col.data_source !== 'auto_no'" class="menu-sep"></div>

      <button @click="sortBy(menuState.col.col_key, 'asc')"><span>Sort A → Z</span><span class="faint">▲</span></button>
      <button @click="sortBy(menuState.col.col_key, 'desc')"><span>Sort Z → A</span><span class="faint">▼</span></button>

      <template v-if="operator">
        <div class="menu-sep"></div>
        <button @click="openInsertColumn(menuState.col.position)"><span>+ Insert column left</span></button>
        <button @click="openInsertColumn(menuState.col.position + 1)"><span>+ Insert column right</span></button>
        <button @click="openEditColumn(menuState.col)"><span>Rename / Data source…</span></button>
        <div class="menu-sep"></div>
        <button :disabled="menuState.col.position === 0" @click="moveColumn(menuState.col, -1)"><span>← Move left</span></button>
        <button :disabled="menuState.col.position >= columns.length - 1" @click="moveColumn(menuState.col, 1)"><span>→ Move right</span></button>
        <div class="menu-sep"></div>
        <button class="danger" @click="removeColumn(menuState.col)"><span>Delete column</span></button>
      </template>
    </div>

    <datalist id="oe-category-options">
      <option v-for="opt in categorySuggestions" :key="opt" :value="opt" />
    </datalist>

    <!-- Insert / Edit Column Modal -->
    <Modal
      :open="showColModal"
      :title="editingCol ? `Edit column · ${editingCol.label}` : 'Insert Column'"
      subtitle="Name the column and pick whether it is manual or automatically synced from the agent."
      width="480px"
      @close="showColModal = false"
    >
      <div class="form-grid">
        <div v-if="!editingCol" class="field">
          <label class="label">Quick insert from agent</label>
          <div class="inline wrap" style="gap: 6px">
            <button
              v-for="src in QUICK_INSERT_SOURCES"
              :key="src"
              type="button"
              class="chip"
              :class="{ active: colForm.data_source === src }"
              @click="applyDataSourcePreset(src)"
            >
              + {{ DATA_SOURCE_OPTIONS.find((o) => o.value === src)?.defaultName }}
            </button>
          </div>
        </div>
        <div class="field">
          <label class="label">Column name</label>
          <input v-model="colForm.label" class="input" placeholder="e.g. GPU, Serial Number, Warranty…" />
        </div>
        <div class="field">
          <label class="label">Data source</label>
          <select :value="colForm.data_source" class="select" @change="applyDataSourcePreset(($event.target as HTMLSelectElement).value)">
            <option v-for="opt in DATA_SOURCE_OPTIONS" :key="opt.value" :value="opt.value">{{ opt.label }}</option>
          </select>
        </div>
        <div class="form-row">
          <div class="field">
            <label class="label">Format</label>
            <select v-model="colForm.col_type" class="select">
              <option value="text">Text</option>
              <option value="date">Date</option>
              <option value="currency">Price / Currency</option>
              <option value="number">Number</option>
            </select>
          </div>
          <div class="field">
            <label class="label">Width (px)</label>
            <input v-model.number="colForm.width_px" type="number" min="56" max="520" class="input mono" />
          </div>
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showColModal = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingCol" @click="saveColumn">
          {{ savingCol ? 'Saving…' : editingCol ? 'Save Column' : 'Insert Column' }}
        </button>
      </template>
    </Modal>

    <!-- Auto-Assign Rules Modal -->
    <Modal
      :open="showRules"
      title="Inventory Auto-Assign Rules"
      subtitle="Automatically populate Organization, Location, and Department when computers enroll or sync."
      width="680px"
      @close="showRules = false"
    >
      <div class="form-grid">
        <div v-if="operator" class="card" style="padding: 14px; background: var(--surface-2)">
          <div class="form-grid" style="gap: 10px">
            <div class="form-row-3">
              <div class="field"><label class="label">Rule name</label><input v-model="ruleForm.name" class="input" placeholder="e.g. Lab 2 PCs" /></div>
              <div class="field">
                <label class="label">Match field</label>
                <select v-model="ruleForm.match_field" class="select">
                  <option value="hostname">Hostname contains</option>
                  <option value="mac">MAC contains</option>
                  <option value="os">OS contains</option>
                  <option value="tag">Tag contains</option>
                </select>
              </div>
              <div class="field"><label class="label">Match text</label><input v-model="ruleForm.match_value" class="input mono" placeholder="e.g. LAB2-" /></div>
            </div>
            <div class="form-row-3">
              <div class="field"><label class="label">Organization</label><input v-model="ruleForm.organization" class="input" placeholder="Acme Corp" /></div>
              <div class="field"><label class="label">Location</label><input v-model="ruleForm.location" class="input" placeholder="Building A" /></div>
              <div class="field"><label class="label">Department</label><input v-model="ruleForm.department" class="input" placeholder="IT" /></div>
            </div>
            <div class="between">
              <span class="faint" style="font-size: 11.5px">Runs automatically without overwriting manual edits.</span>
              <button class="btn btn-sm btn-primary" :disabled="savingRule" @click="createAutoRule"><Icon name="plus" :size="13" /> Add Rule</button>
            </div>
          </div>
        </div>

        <div class="table-wrap" style="border: 1px solid var(--line); border-radius: 9px">
          <table class="data">
            <thead><tr><th>Rule</th><th>Condition</th><th>Assigns</th><th>Status</th><th v-if="operator"></th></tr></thead>
            <tbody>
              <tr v-if="!rules.length"><td :colspan="operator ? 5 : 4"><div class="empty" style="padding: 18px">No rules yet.</div></td></tr>
              <tr v-for="r in rules" :key="r.id">
                <td class="cell-main">{{ r.name }}</td>
                <td class="mono faint">{{ r.match_field }} ~ "{{ r.match_value }}"</td>
                <td>
                  <div class="inline wrap" style="gap: 4px">
                    <span v-if="r.organization" class="badge badge-info">{{ r.organization }}</span>
                    <span v-if="r.location" class="badge badge-neutral">{{ r.location }}</span>
                    <span v-if="r.department" class="badge badge-good">{{ r.department }}</span>
                  </div>
                </td>
                <td><button class="btn btn-sm" :disabled="!operator" @click="toggleAutoRule(r)">{{ r.enabled ? 'Active' : 'Paused' }}</button></td>
                <td v-if="operator" class="right"><button class="btn btn-icon btn-sm btn-danger" @click="deleteAutoRule(r)"><Icon name="trash" :size="13" /></button></td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>
      <template #footer>
        <button v-if="operator && rules.length" class="btn" :disabled="applyingRules" @click="applyAutoRulesNow">
          {{ applyingRules ? 'Applying…' : 'Run Rules Now' }}
        </button>
        <button class="btn btn-primary" @click="showRules = false">Done</button>
      </template>
    </Modal>
  </div>
</template>
