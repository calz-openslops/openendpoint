import { clearSession, session } from './session'

export class ApiError extends Error {
  status: number
  constructor(message: string, status: number) {
    super(message)
    this.status = status
  }
}

type Options = Omit<RequestInit, 'body'> & { raw?: boolean; body?: any }

export async function api<T = any>(path: string, init: Options = {}): Promise<T> {
  const headers = new Headers(init.headers || {})
  if (session.token) headers.set('Authorization', `Bearer ${session.token}`)
  let body = init.body
  if (body && !(body instanceof FormData) && typeof body !== 'string') {
    headers.set('content-type', 'application/json')
    body = JSON.stringify(body)
  }
  const res = await fetch(`/api${path}`, { ...init, headers, body })
  if (res.status === 401 && !path.startsWith('/auth/login') && !path.startsWith('/auth/setup')) {
    clearSession()
    if (!location.pathname.startsWith('/login')) location.assign('/login')
    throw new ApiError('Session expired', 401)
  }
  if (init.raw) {
    if (!res.ok) throw new ApiError(await res.text(), res.status)
    return res as unknown as T
  }
  const text = await res.text()
  let data: any = null
  if (text) {
    try {
      data = JSON.parse(text)
    } catch {
      data = text
    }
  }
  if (!res.ok) {
    const error = typeof data === 'object' && data?.error ? data.error : `Request failed (${res.status})`
    throw new ApiError(error, res.status)
  }
  return data as T
}

export async function apiUpload<T = any>(path: string, form: FormData): Promise<T> {
  return api<T>(path, { method: 'POST', body: form })
}

export async function apiBlob(path: string): Promise<Blob> {
  const headers = new Headers()
  if (session.token) headers.set('Authorization', `Bearer ${session.token}`)
  const res = await fetch(`/api${path}`, { headers })
  if (!res.ok) throw new ApiError(await res.text(), res.status)
  return res.blob()
}

export function downloadBlob(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  document.body.appendChild(a)
  a.click()
  a.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}
