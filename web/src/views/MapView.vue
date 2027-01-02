<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { RouterLink } from 'vue-router'
import L from 'leaflet'
import 'leaflet/dist/leaflet.css'
import Icon from '../components/Icon.vue'
import Modal from '../components/Modal.vue'
import { api } from '../api'
import { onLive } from '../live'
import { canOperate } from '../session'
import { theme } from '../theme'
import { copyText, toast } from '../toast'
import { confirmDialog } from '../confirm'
import { relative } from '../utils'
import type { MapDevice, MapHistoryPoint } from '../types'

const operator = computed(() => canOperate())
const devices = ref<MapDevice[]>([])
const loading = ref(true)
const search = ref('')
const filter = ref<'all' | 'online' | 'offline' | 'missing' | 'gps'>('all')
const tileStyle = ref<'osm' | 'clean'>('osm')

const selectedId = ref<string | null>(null)
const showTrail = ref(false)
const historyPoints = ref<MapHistoryPoint[]>([])
const loadingHistory = ref(false)
const pickingPin = ref(false)
const locatingIp = ref(false)

// Missing Watch Modal
const showMissingModal = ref(false)
const missingNote = ref('')
const savingMissing = ref(false)

// Manual Coordinates / Exact Pin Modal (ideal for stationary Linux desktops & servers without GPS)
const showCoordModal = ref(false)
const coordInput = ref('')
const coordLabel = ref('')
const savingCoord = ref(false)
const pinningBrowser = ref(false)

const mapEl = ref<HTMLElement | null>(null)
let map: L.Map | null = null
let tileLayer: L.TileLayer | null = null
let markersLayer: L.LayerGroup | null = null
let overlayLayer: L.LayerGroup | null = null
let hasAutoFitted = false
let offLive: (() => void) | undefined
let refreshTimer: number | undefined

const filteredDevices = computed(() => {
  const q = search.value.trim().toLowerCase()
  return devices.value.filter((d) => {
    if (filter.value === 'online' && !d.online) return false
    if (filter.value === 'offline' && d.online) return false
    if (filter.value === 'missing' && !d.is_missing) return false
    if (filter.value === 'gps' && d.location_source !== 'gps') return false
    if (q) {
      const hay = `${d.name} ${d.hostname} ${d.location_label} ${d.location} ${d.category} ${d.assigned_user} ${d.last_ip}`.toLowerCase()
      if (!hay.includes(q)) return false
    }
    return true
  })
})

const selectedDevice = computed(() => devices.value.find((d) => d.id === selectedId.value) || null)

const stats = computed(() => ({
  total: devices.value.length,
  located: devices.value.filter((d) => d.last_lat !== null && d.last_lng !== null).length,
  online: devices.value.filter((d) => d.online).length,
  offline: devices.value.filter((d) => !d.online).length,
  missing: devices.value.filter((d) => d.is_missing).length,
}))

function sourceLabel(src: string): string {
  if (src === 'gps' || src === 'os_location' || src === 'wifi') return 'GPS / OS'
  if (src === 'ip') return 'IP Estimate'
  if (src === 'manual') return 'Manual Pin'
  return 'No location'
}

function fmtAccuracy(m: number | null): string {
  if (m === null || m === undefined) return ''
  if (m < 1000) return `±${Math.round(m)} m`
  return `±${(m / 1000).toFixed(1)} km`
}

function osmLink(d: MapDevice): string {
  if (d.last_lat === null || d.last_lng === null) return 'https://www.openstreetmap.org'
  return `https://www.openstreetmap.org/?mlat=${d.last_lat}&mlon=${d.last_lng}#map=15/${d.last_lat}/${d.last_lng}`
}

function applyTiles() {
  if (!map) return
  if (tileLayer) {
    map.removeLayer(tileLayer)
    tileLayer = null
  }
  // 100% free open map tiles — zero Google Maps / zero API keys
  if (tileStyle.value === 'osm') {
    tileLayer = L.tileLayer('https://{s}.tile.openstreetmap.org/{z}/{x}/{y}.png', {
      maxZoom: 19,
      attribution: '&copy; OpenStreetMap contributors',
    })
  } else if (theme.mode === 'dark') {
    tileLayer = L.tileLayer('https://{s}.basemaps.cartocdn.com/dark_all/{z}/{x}/{y}{r}.png', {
      maxZoom: 19,
      attribution: '&copy; OpenStreetMap &copy; CARTO',
    })
  } else {
    tileLayer = L.tileLayer('https://{s}.basemaps.cartocdn.com/light_all/{z}/{x}/{y}{r}.png', {
      maxZoom: 19,
      attribution: '&copy; OpenStreetMap &copy; CARTO',
    })
  }
  tileLayer.addTo(map)
}

function renderMarkers(fitBounds = false) {
  if (!map || !markersLayer) return
  markersLayer.clearLayers()

  const bounds: L.LatLngExpression[] = []
  for (const d of filteredDevices.value) {
    if (d.last_lat === null || d.last_lng === null) continue
    const cls = d.is_missing ? 'missing' : d.online ? 'online' : 'offline'
    const icon = L.divIcon({
      className: 'oe-pin-wrap',
      html: `<div class="oe-pin ${cls}"></div>`,
      iconSize: [18, 18],
      iconAnchor: [9, 9],
    })
    const marker = L.marker([d.last_lat, d.last_lng], { icon })
    const statusText = d.is_missing ? 'MISSING' : d.online ? 'Online' : 'Offline'
    marker.bindTooltip(
      `<strong>${escapeHtml(d.name)}</strong> · ${statusText}${d.location_label ? `<br>${escapeHtml(d.location_label)}` : ''}`,
      { direction: 'top', offset: [0, -10] },
    )
    marker.on('click', () => selectDevice(d, false))
    marker.addTo(markersLayer)
    bounds.push([d.last_lat, d.last_lng])
  }

  if (fitBounds && bounds.length) {
    if (bounds.length === 1) {
      map.setView(bounds[0], 13)
    } else {
      map.fitBounds(L.latLngBounds(bounds), { padding: [48, 48], maxZoom: 14 })
    }
  }
}

function renderOverlay() {
  if (!map || !overlayLayer) return
  overlayLayer.clearLayers()
  const d = selectedDevice.value
  if (!d || d.last_lat === null || d.last_lng === null) return

  // Accuracy circle
  if (d.location_accuracy_m && d.location_accuracy_m > 0) {
    const color = d.is_missing ? '#dc2626' : d.online ? '#16a34a' : '#d97706'
    L.circle([d.last_lat, d.last_lng], {
      radius: Math.min(d.location_accuracy_m, 25000),
      color,
      weight: 1.5,
      fillColor: color,
      fillOpacity: 0.12,
    }).addTo(overlayLayer)
  }

  // Movement history trail
  if (showTrail.value && historyPoints.value.length > 1) {
    const ordered = [...historyPoints.value].reverse()
    const coords = ordered.map((p) => [p.lat, p.lng] as L.LatLngExpression)
    L.polyline(coords, {
      color: d.is_missing ? '#dc2626' : '#0ea5e9',
      weight: 3,
      dashArray: '6 6',
      opacity: 0.85,
    }).addTo(overlayLayer)

    for (const p of ordered) {
      const dot = L.circleMarker([p.lat, p.lng], {
        radius: 5,
        color: '#ffffff',
        weight: 2,
        fillColor: d.is_missing ? '#dc2626' : '#0ea5e9',
        fillOpacity: 0.9,
      })
      dot.bindTooltip(
        `${new Date(p.ts).toLocaleString()}<br>${escapeHtml(p.label || `${p.lat.toFixed(4)}, ${p.lng.toFixed(4)}`)}${p.ip ? `<br>IP: ${escapeHtml(p.ip)}` : ''}`,
      )
      dot.addTo(overlayLayer)
    }
  }
}

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
}

async function selectDevice(d: MapDevice, fly = true) {
  selectedId.value = d.id
  pickingPin.value = false
  historyPoints.value = []
  if (fly && map && d.last_lat !== null && d.last_lng !== null) {
    const zoom = d.location_source === 'gps' || d.location_source === 'manual' ? 15 : 12
    map.flyTo([d.last_lat, d.last_lng], Math.max(map.getZoom(), zoom), { duration: 0.55 })
  }
  if (showTrail.value) {
    await loadHistory(d.id)
  } else {
    renderOverlay()
  }
}

async function loadHistory(agentId: string) {
  loadingHistory.value = true
  try {
    const res = await api<{ points: MapHistoryPoint[] }>(`/map/devices/${agentId}/history`)
    historyPoints.value = res.points
    renderOverlay()
  } catch {
    /* ignore */
  } finally {
    loadingHistory.value = false
  }
}

async function toggleTrail() {
  showTrail.value = !showTrail.value
  if (showTrail.value && selectedDevice.value) {
    await loadHistory(selectedDevice.value.id)
  } else {
    renderOverlay()
  }
}

async function load(quiet = false) {
  if (!quiet) loading.value = true
  try {
    const res = await api<{ devices: MapDevice[] }>('/map/devices')
    devices.value = res.devices
    if (!selectedId.value && devices.value.length) {
      const firstLocated = devices.value.find((d) => d.last_lat !== null && d.last_lng !== null)
      selectedId.value = (firstLocated || devices.value[0]).id
    }
    renderMarkers(!hasAutoFitted)
    if (devices.value.some((d) => d.last_lat !== null)) hasAutoFitted = true
    renderOverlay()
  } catch (e: any) {
    toast(e?.message || 'Failed to load device map', 'error')
  } finally {
    loading.value = false
  }
}

function openMissingDialog() {
  if (!selectedDevice.value) return
  missingNote.value = selectedDevice.value.missing_note || ''
  showMissingModal.value = true
}

async function saveMissing(isMissing: boolean) {
  const d = selectedDevice.value
  if (!d) return
  savingMissing.value = true
  try {
    await api(`/map/devices/${d.id}/missing`, {
      method: 'PATCH',
      body: { is_missing: isMissing, note: isMissing ? missingNote.value.trim() : '' },
    })
    toast(
      isMissing
        ? `Marked "${d.name}" as Missing — you will be alerted immediately if it comes online`
        : `Cleared Missing flag on "${d.name}"`,
    )
    showMissingModal.value = false
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to update status', 'error')
  } finally {
    savingMissing.value = false
  }
}

async function locateViaIp() {
  const d = selectedDevice.value
  if (!d) return
  locatingIp.value = true
  try {
    const res = await api<{ lat: number; lng: number; label: string }>(`/map/devices/${d.id}/locate-ip`, {
      method: 'POST',
    })
    toast(`Located via free IP Geo: ${res.label || `${res.lat.toFixed(4)}, ${res.lng.toFixed(4)}`}`)
    await load(true)
    if (map) map.flyTo([res.lat, res.lng], 12, { duration: 0.6 })
  } catch (e: any) {
    toast(e?.message || 'IP geolocation unavailable', 'error')
  } finally {
    locatingIp.value = false
  }
}

function startPickPin() {
  if (!selectedDevice.value) return
  pickingPin.value = !pickingPin.value
}

function openCoordModal() {
  const d = selectedDevice.value
  if (!d) return
  coordInput.value = d.last_lat !== null && d.last_lng !== null ? `${d.last_lat.toFixed(6)}, ${d.last_lng.toFixed(6)}` : ''
  coordLabel.value = d.location_source === 'manual' ? d.location_label : (d.location || '')
  showCoordModal.value = true
}

async function saveManualCoords() {
  const d = selectedDevice.value
  if (!d) return
  const parts = coordInput.value.split(/[,\s]+/).map((s) => s.trim()).filter(Boolean)
  const lat = Number(parts[0])
  const lng = Number(parts[1])
  if (!Number.isFinite(lat) || !Number.isFinite(lng) || lat < -90 || lat > 90 || lng < -180 || lng > 180) {
    toast('Enter valid coordinates like: 11.5861, 104.9102', 'error')
    return
  }
  savingCoord.value = true
  try {
    await api(`/map/devices/${d.id}/location`, {
      method: 'PATCH',
      body: { lat: Number(lat.toFixed(6)), lng: Number(lng.toFixed(6)), label: coordLabel.value.trim() },
    })
    toast(`Locked exact location pin for "${d.name}"`)
    showCoordModal.value = false
    await load(true)
    if (map) map.flyTo([lat, lng], 15, { duration: 0.6 })
  } catch (e: any) {
    toast(e?.message || 'Failed to save coordinates', 'error')
  } finally {
    savingCoord.value = false
  }
}

function pinUsingBrowserLocation() {
  const d = selectedDevice.value
  if (!d) return
  if (!('geolocation' in navigator)) {
    toast('Browser geolocation is unavailable — use Pin on Map or Enter Coords instead', 'error')
    return
  }
  pinningBrowser.value = true
  navigator.geolocation.getCurrentPosition(
    async (pos) => {
      try {
        const lat = Number(pos.coords.latitude.toFixed(6))
        const lng = Number(pos.coords.longitude.toFixed(6))
        await api(`/map/devices/${d.id}/location`, {
          method: 'PATCH',
          body: { lat, lng, label: '' },
        })
        toast(`Locked "${d.name}" to your current location`)
        await load(true)
        if (map) map.flyTo([lat, lng], 15, { duration: 0.6 })
      } catch (e: any) {
        toast(e?.message || 'Failed to save pin', 'error')
      } finally {
        pinningBrowser.value = false
      }
    },
    (err) => {
      pinningBrowser.value = false
      toast(
        err.code === 1
          ? 'Location permission denied (browser GPS requires HTTPS or localhost) — use Pin on Map or Enter Coords.'
          : 'Could not get browser GPS — use Pin on Map or Enter Coords instead.',
        'error',
      )
    },
    { enableHighAccuracy: true, timeout: 10_000 },
  )
}

async function clearPin() {
  const d = selectedDevice.value
  if (!d) return
  const ok = await confirmDialog({
    title: 'Clear Map Pin',
    message: `Clear saved map location for "${d.name}"?`,
    confirmText: 'Clear Location',
    tone: 'warning',
  })
  if (!ok) return
  try {
    await api(`/map/devices/${d.id}/location`, { method: 'PATCH', body: { lat: null, lng: null, label: '' } })
    toast('Location pin cleared')
    await load(true)
  } catch (e: any) {
    toast(e?.message || 'Failed to clear pin', 'error')
  }
}

watch([filteredDevices], () => renderMarkers(false))
watch([tileStyle, () => theme.mode], () => applyTiles())

onMounted(() => {
  if (mapEl.value) {
    map = L.map(mapEl.value, {
      center: [20, 15],
      zoom: 2,
      zoomControl: true,
    })
    applyTiles()
    markersLayer = L.layerGroup().addTo(map)
    overlayLayer = L.layerGroup().addTo(map)

    map.on('click', async (ev: L.LeafletMouseEvent) => {
      if (!pickingPin.value || !selectedDevice.value) return
      const d = selectedDevice.value
      pickingPin.value = false
      try {
        await api(`/map/devices/${d.id}/location`, {
          method: 'PATCH',
          body: {
            lat: Number(ev.latlng.lat.toFixed(6)),
            lng: Number(ev.latlng.lng.toFixed(6)),
            label: d.location || d.organization || 'Manual Pin',
          },
        })
        toast(`Saved map pin for "${d.name}"`)
        await load(true)
      } catch (e: any) {
        toast(e?.message || 'Failed to save pin', 'error')
      }
    })
  }

  load(false)
  offLive = onLive((event) => {
    if (event.type === 'agent_seen' && event.agent_id) {
      const target = devices.value.find((d) => d.id === event.agent_id)
      if (target) {
        target.online = !target.disabled
        target.last_seen = Date.now()
        return
      }
    }
    if (['map_updated', 'agent_enrolled', 'agent_deleted'].includes(event.type)) {
      clearTimeout(refreshTimer)
      refreshTimer = window.setTimeout(() => load(true), 1500)
    }
  })
})

onBeforeUnmount(() => {
  offLive?.()
  clearTimeout(refreshTimer)
  map?.remove()
  map = null
})
</script>

<template>
  <div>
    <div class="page-head">
      <div>
        <h1 class="page-title">Device Map</h1>
        <p class="page-sub">100% free OpenStreetMap last-known device locations (OS GPS / Wi-Fi + free IP geolocation) and missing-device tracking.</p>
      </div>
      <div class="page-actions">
        <div class="range-pills">
          <button class="range-pill" :class="{ active: tileStyle === 'osm' }" @click="tileStyle = 'osm'">Street (OSM)</button>
          <button class="range-pill" :class="{ active: tileStyle === 'clean' }" @click="tileStyle = 'clean'">Clean</button>
        </div>
        <button class="btn" @click="load(true)"><Icon name="refresh" :size="15" /> Refresh</button>
      </div>
    </div>

    <!-- Clean Summary Strip -->
    <div class="gsheet-summary">
      <div class="gsheet-stat clickable" :class="{ active: filter === 'all' }" @click="filter = 'all'">
        <span class="gsheet-stat-label"><Icon name="servers" :size="13" /> Total Devices</span>
        <div class="gsheet-stat-val">
          <span>{{ stats.total }}</span>
          <span class="gsheet-stat-sub">{{ stats.located }} on map</span>
        </div>
      </div>

      <div class="gsheet-stat clickable" :class="{ active: filter === 'online' }" @click="filter = filter === 'online' ? 'all' : 'online'">
        <span class="gsheet-stat-label"><span class="status-dot online"></span> Online</span>
        <div class="gsheet-stat-val"><span>{{ stats.online }}</span></div>
      </div>

      <div class="gsheet-stat clickable" :class="{ active: filter === 'offline' }" @click="filter = filter === 'offline' ? 'all' : 'offline'">
        <span class="gsheet-stat-label"><Icon name="clock" :size="13" /> Offline</span>
        <div class="gsheet-stat-val">
          <span>{{ stats.offline }}</span>
          <span class="gsheet-stat-sub">last known</span>
        </div>
      </div>

      <div
        class="gsheet-stat clickable"
        :class="{ active: filter === 'missing' }"
        :style="stats.missing > 0 ? { borderColor: 'var(--crit)' } : undefined"
        @click="filter = filter === 'missing' ? 'all' : 'missing'"
      >
        <span class="gsheet-stat-label" :style="stats.missing > 0 ? { color: 'var(--crit)' } : undefined">
          <Icon name="alert" :size="13" /> Missing Watch
        </span>
        <div class="gsheet-stat-val" :style="stats.missing > 0 ? { color: 'var(--crit)' } : undefined">
          <span>{{ stats.missing }}</span>
          <span class="gsheet-stat-sub">alert on online</span>
        </div>
      </div>
    </div>

    <!-- Clean Split Map Workspace -->
    <div class="map-layout">
      <!-- Left Device List -->
      <div class="map-sidebar">
        <div class="map-sidebar-head">
          <div class="search-box" style="width: 100%">
            <Icon name="search" />
            <input v-model="search" class="input" placeholder="Search device, city, user, IP…" />
          </div>
          <div class="inline wrap" style="gap: 4px">
            <button class="chip" :class="{ active: filter === 'all' }" @click="filter = 'all'">All</button>
            <button class="chip" :class="{ active: filter === 'online' }" @click="filter = 'online'">Online</button>
            <button class="chip" :class="{ active: filter === 'offline' }" @click="filter = 'offline'">Offline</button>
            <button class="chip" :class="{ active: filter === 'missing' }" @click="filter = 'missing'">Missing</button>
            <button class="chip" :class="{ active: filter === 'gps' }" @click="filter = 'gps'">GPS</button>
          </div>
        </div>

        <div class="map-device-list">
          <div v-if="loading" class="empty"><span class="spinner"></span> Loading…</div>
          <div v-else-if="!filteredDevices.length" class="empty" style="padding: 24px">
            <Icon name="mapPin" />
            <div>No devices match this filter</div>
          </div>

          <button
            v-for="d in filteredDevices"
            :key="d.id"
            class="map-device-item"
            :class="{ active: selectedId === d.id, missing: d.is_missing }"
            @click="selectDevice(d, true)"
          >
            <div class="between" style="width: 100%; gap: 6px">
              <div class="inline" style="gap: 7px; min-width: 0">
                <span
                  class="status-dot"
                  :class="{ online: d.online && !d.is_missing }"
                  :style="d.is_missing ? { background: 'var(--crit)' } : !d.online ? { background: '#d97706' } : undefined"
                ></span>
                <strong style="font-size: 13px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap">{{ d.name }}</strong>
              </div>
              <span v-if="d.is_missing" class="badge badge-critical" style="font-size: 10px">MISSING</span>
              <span v-else-if="d.category" class="badge badge-neutral" style="font-size: 10px">{{ d.category }}</span>
            </div>

            <div class="between faint" style="width: 100%; font-size: 11.5px; gap: 6px">
              <span style="overflow: hidden; text-overflow: ellipsis; white-space: nowrap">
                {{ d.last_lat !== null ? (d.location_label || `${d.last_lat.toFixed(4)}, ${d.last_lng?.toFixed(4)}`) : 'Location not reported yet' }}
              </span>
              <span class="nowrap">{{ relative(d.last_seen) }}</span>
            </div>

            <div class="inline wrap" style="gap: 5px; font-size: 10.5px">
              <span
                class="badge"
                :class="d.location_source === 'gps' ? 'badge-good' : d.last_lat !== null ? 'badge-info' : 'badge-neutral'"
                style="font-size: 10px; padding: 1px 6px"
              >
                {{ sourceLabel(d.location_source) }}
              </span>
              <span v-if="d.connected_via" class="badge badge-neutral" style="font-size: 10px; padding: 1px 6px">
                {{ d.connected_via.toUpperCase() }}
              </span>
              <span v-if="d.battery_pct !== null" class="faint mono">{{ Math.round(d.battery_pct) }}% bat</span>
            </div>
          </button>
        </div>
      </div>

      <!-- Right Free Leaflet Map -->
      <div class="map-canvas-shell">
        <div v-if="pickingPin && selectedDevice" class="map-pick-banner">
          <span>Click anywhere on the map to set pin for "{{ selectedDevice.name }}"</span>
          <button class="btn btn-sm" @click="pickingPin = false">Cancel</button>
        </div>

        <div ref="mapEl" class="map-canvas" :class="{ picking: pickingPin }"></div>

        <!-- Floating Selected Device Card -->
        <div v-if="selectedDevice" class="map-detail-card">
          <div class="between" style="gap: 10px; margin-bottom: 8px">
            <div class="inline wrap" style="gap: 8px">
              <strong style="font-size: 14.5px">{{ selectedDevice.name }}</strong>
              <span
                class="badge"
                :class="selectedDevice.is_missing ? 'badge-critical' : selectedDevice.online ? 'badge-good' : 'badge-warning'"
              >
                {{ selectedDevice.is_missing ? 'MISSING WATCH' : selectedDevice.online ? 'Online' : 'Offline · Last Known' }}
              </span>
              <span v-if="selectedDevice.category" class="badge badge-neutral">{{ selectedDevice.category }}</span>
            </div>
            <RouterLink :to="`/tools/hardware/${selectedDevice.id}`" class="btn btn-sm">Inspect →</RouterLink>
          </div>

          <div v-if="selectedDevice.is_missing && selectedDevice.missing_note" class="mb" style="font-size: 12px; color: var(--crit)">
            <strong>Note:</strong> {{ selectedDevice.missing_note }}
          </div>

          <div class="grid cols-2" style="gap: 6px 14px; font-size: 12px; margin-bottom: 10px">
            <div>
              <span class="faint">Last location: </span>
              <strong>
                {{ selectedDevice.last_lat !== null
                  ? (selectedDevice.location_label || `${selectedDevice.last_lat.toFixed(5)}, ${selectedDevice.last_lng?.toFixed(5)}`)
                  : 'Not yet located' }}
              </strong>
            </div>
            <div>
              <span class="faint">Source: </span>
              <span>{{ sourceLabel(selectedDevice.location_source) }} {{ fmtAccuracy(selectedDevice.location_accuracy_m) }}</span>
            </div>
            <div>
              <span class="faint">Last seen: </span>
              <span>{{ selectedDevice.last_seen ? `${relative(selectedDevice.last_seen)} (${new Date(selectedDevice.last_seen).toLocaleString()})` : 'Never' }}</span>
            </div>
            <div>
              <span class="faint">Network: </span>
              <span class="mono">{{ selectedDevice.last_ip || '—' }}</span>
              <span v-if="selectedDevice.location_isp" class="faint"> · {{ selectedDevice.location_isp }}</span>
            </div>
          </div>

          <div v-if="selectedDevice.last_lat === null" class="faint" style="font-size: 11.5px; margin-bottom: 10px">
            Tip: Laptops with Windows Location Services enabled report GPS/Wi-Fi automatically. Stationary desktops/servers without GPS can be locked permanently using <strong>Pin on Map</strong> or <strong>Enter Coords</strong>.
          </div>
          <div v-else-if="selectedDevice.location_source === 'ip'" class="faint" style="font-size: 11.5px; margin-bottom: 10px">
            ISP city-level estimate (±5 km — desktop/server has no GPS hardware). Click <strong>Pin on Map</strong> or <strong>Enter Coords</strong> to lock its exact permanent location.
          </div>

          <div class="inline wrap" style="gap: 6px">
            <button
              v-if="selectedDevice.last_lat !== null"
              class="btn btn-sm"
              :class="{ 'btn-primary': showTrail }"
              :disabled="loadingHistory"
              @click="toggleTrail"
            >
              <Icon name="activity" :size="13" />
              {{ showTrail ? `Trail (${historyPoints.length})` : 'Movement Trail' }}
            </button>

            <button
              v-if="operator"
              class="btn btn-sm"
              :class="selectedDevice.is_missing ? '' : 'btn-danger'"
              @click="selectedDevice.is_missing ? saveMissing(false) : openMissingDialog()"
            >
              <Icon name="alert" :size="13" />
              {{ selectedDevice.is_missing ? 'Mark Found' : 'Mark Missing' }}
            </button>

            <button v-if="operator" class="btn btn-sm" :disabled="locatingIp" @click="locateViaIp">
              <Icon name="refresh" :size="13" /> {{ locatingIp ? 'Locating…' : 'Locate via IP' }}
            </button>

            <button v-if="operator" class="btn btn-sm" @click="startPickPin">
              <Icon name="mapPin" :size="13" /> {{ pickingPin ? 'Cancel Pin' : 'Pin on Map' }}
            </button>

            <button v-if="operator" class="btn btn-sm" @click="openCoordModal">
              <Icon name="edit" :size="13" /> Enter Coords
            </button>

            <button v-if="operator" class="btn btn-sm" :disabled="pinningBrowser" @click="pinUsingBrowserLocation">
              <Icon name="mapPin" :size="13" /> {{ pinningBrowser ? 'Locating…' : 'Use My Location' }}
            </button>

            <button
              v-if="selectedDevice.last_lat !== null && selectedDevice.last_lng !== null"
              class="btn btn-sm"
              @click="copyText(`${selectedDevice.last_lat}, ${selectedDevice.last_lng}`)"
            >
              <Icon name="copy" :size="13" /> Copy Coords
            </button>

            <a
              v-if="selectedDevice.last_lat !== null"
              :href="osmLink(selectedDevice)"
              target="_blank"
              rel="noopener"
              class="btn btn-sm"
            >
              <Icon name="external" :size="13" /> OpenStreetMap
            </a>

            <button
              v-if="operator && selectedDevice.location_source === 'manual'"
              class="btn btn-sm"
              @click="clearPin"
            >
              Clear Pin
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Missing Watch Modal -->
    <Modal
      :open="showMissingModal"
      :title="`Mark ${selectedDevice?.name || 'device'} as Missing`"
      subtitle="The moment this device connects to your HTTPS server from anywhere, openendpoint will immediately fire an emergency alert (and Telegram notification if enabled) with its new GPS/IP location."
      width="480px"
      @close="showMissingModal = false"
    >
      <div class="field">
        <label class="label">Reason / Case Note (optional)</label>
        <textarea
          v-model="missingNote"
          class="input"
          rows="3"
          placeholder="e.g. Unreturned laptop after resignation, reported stolen on 2026-12-30…"
        ></textarea>
      </div>
      <template #footer>
        <button class="btn" @click="showMissingModal = false">Cancel</button>
        <button class="btn btn-danger" :disabled="savingMissing" @click="saveMissing(true)">
          {{ savingMissing ? 'Saving…' : 'Activate Missing Watch' }}
        </button>
      </template>
    </Modal>

    <!-- Exact Coordinates Modal -->
    <Modal
      :open="showCoordModal"
      :title="`Set Exact Location · ${selectedDevice?.name || ''}`"
      subtitle="Lock a stationary desktop or homeserver to its exact coordinates (never overwritten by IP estimates)."
      width="460px"
      @close="showCoordModal = false"
    >
      <div class="form-grid">
        <div class="field">
          <label class="label">Latitude, Longitude (paste directly from Google Maps / OpenStreetMap)</label>
          <input
            v-model="coordInput"
            class="input mono"
            placeholder="11.586100, 104.910200"
            @keyup.enter="saveManualCoords"
          />
        </div>
        <div class="field">
          <label class="label">Place label (optional — auto-detected from OpenStreetMap if blank)</label>
          <input v-model="coordLabel" class="input" placeholder="e.g. Home Server Rack, Phnom Penh" />
        </div>
      </div>
      <template #footer>
        <button class="btn" @click="showCoordModal = false">Cancel</button>
        <button class="btn btn-primary" :disabled="savingCoord" @click="saveManualCoords">
          {{ savingCoord ? 'Saving…' : 'Save Exact Pin' }}
        </button>
      </template>
    </Modal>
  </div>
</template>
