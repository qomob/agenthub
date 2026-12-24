import { beforeEach, describe, expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
  openUrl: vi.fn(async () => {}),
  openPath: vi.fn(async () => {}),
  open: vi.fn(async () => null),
}))

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, invoke: vi.fn() }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: mocks.open }))
vi.mock('@tauri-apps/plugin-opener', () => ({
  openUrl: mocks.openUrl,
  openPath: mocks.openPath,
}))

import { openExternal, revealPath } from '../dialogs'

describe('dialogs external URL guard', () => {
  beforeEach(() => {
    mocks.openUrl.mockClear()
    mocks.openPath.mockClear()
  })

  it('opens https URLs', async () => {
    await openExternal('https://example.com/docs')
    expect(mocks.openUrl).toHaveBeenCalledWith('https://example.com/docs')
  })

  it('rejects non-https schemes and malformed URLs', async () => {
    for (const url of [
      'http://example.com',
      'file:///etc/passwd',
      'javascript:alert(1)',
      'mailto:user@example.com',
      'not a url',
    ]) {
      await expect(openExternal(url)).rejects.toThrow()
    }
    expect(mocks.openUrl).not.toHaveBeenCalled()
  })

  it('still reveals local paths', async () => {
    await revealPath('/tmp/example')
    expect(mocks.openPath).toHaveBeenCalledWith('/tmp/example')
  })
})
