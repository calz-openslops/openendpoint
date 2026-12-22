import { reactive } from 'vue'

interface ToastItem {
  id: number
  type: 'success' | 'error' | 'info'
  message: string
}

export const toasts = reactive<ToastItem[]>([])
let seq = 1

export function toast(message: string, type: ToastItem['type'] = 'success', timeout = 4200) {
  const id = seq++
  toasts.push({ id, type, message })
  if (timeout > 0) {
    setTimeout(() => {
      const index = toasts.findIndex((t) => t.id === id)
      if (index >= 0) toasts.splice(index, 1)
    }, timeout)
  }
}

export function dismissToast(id: number) {
  const index = toasts.findIndex((t) => t.id === id)
  if (index >= 0) toasts.splice(index, 1)
}

export function copyText(text: string) {
  navigator.clipboard
    .writeText(text)
    .then(() => toast('Copied to clipboard'))
    .catch(() => toast('Could not copy', 'error'))
}
