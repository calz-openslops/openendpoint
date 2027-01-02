import { reactive } from 'vue'

export type ConfirmTone = 'primary' | 'warning' | 'danger'

export interface ConfirmOptions {
  title: string
  message: string
  confirmText?: string
  cancelText?: string
  tone?: ConfirmTone
}

interface ConfirmState {
  open: boolean
  title: string
  message: string
  confirmText: string
  cancelText: string
  tone: ConfirmTone
  resolve: ((value: boolean) => void) | null
}

export const confirmState = reactive<ConfirmState>({
  open: false,
  title: '',
  message: '',
  confirmText: 'Confirm',
  cancelText: 'Cancel',
  tone: 'warning',
  resolve: null,
})

export function confirmDialog(opts: ConfirmOptions): Promise<boolean> {
  // Resolve any lingering dialog as cancelled before opening the next
  if (confirmState.resolve) {
    confirmState.resolve(false)
    confirmState.resolve = null
  }
  confirmState.title = opts.title
  confirmState.message = opts.message
  confirmState.confirmText = opts.confirmText || 'Confirm'
  confirmState.cancelText = opts.cancelText || 'Cancel'
  confirmState.tone = opts.tone || 'warning'
  confirmState.open = true

  return new Promise<boolean>((resolve) => {
    confirmState.resolve = resolve
  })
}

export function resolveConfirm(result: boolean) {
  const fn = confirmState.resolve
  confirmState.open = false
  confirmState.resolve = null
  if (fn) fn(result)
}
