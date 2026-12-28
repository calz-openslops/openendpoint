import { reactive } from 'vue'
import { session } from './session'

export const live = reactive<{ connected: boolean; last: any; at: number }>({
  connected: false,
  last: null,
  at: 0,
})

let socket: WebSocket | null = null
let retry = 0
let timer: number | undefined
let wanted = false

export function startLive() {
  wanted = true
  connect()
}

function connect() {
  if (!wanted || !session.token) return
  if (socket && (socket.readyState === WebSocket.OPEN || socket.readyState === WebSocket.CONNECTING)) return
  const proto = location.protocol === 'https:' ? 'wss' : 'ws'
  const url = `${proto}://${location.host}/api/ws?token=${encodeURIComponent(session.token)}`
  try {
    socket = new WebSocket(url)
  } catch {
    schedule()
    return
  }
  socket.onopen = () => {
    live.connected = true
    retry = 0
    socket?.send('ping')
  }
  socket.onmessage = (event) => {
    try {
      const data = JSON.parse(event.data)
      if (data.type === 'pong') return
      live.last = data
      live.at = Date.now()
      window.dispatchEvent(new CustomEvent('openendpoint:event', { detail: data }))
    } catch {
      /* ignore malformed frames */
    }
  }
  socket.onclose = () => {
    live.connected = false
    socket = null
    schedule()
  }
  socket.onerror = () => {
    socket?.close()
  }
}

function schedule() {
  if (!wanted) return
  clearTimeout(timer)
  const delay = Math.min(15000, 1000 * 2 ** retry)
  retry = Math.min(retry + 1, 4)
  timer = window.setTimeout(connect, delay)
}

export function stopLive() {
  wanted = false
  clearTimeout(timer)
  socket?.close()
  socket = null
  live.connected = false
}

export function onLive(handler: (event: any) => void): () => void {
  const wrapped = (e: Event) => handler((e as CustomEvent).detail)
  window.addEventListener('openendpoint:event', wrapped)
  return () => window.removeEventListener('openendpoint:event', wrapped)
}
