// 窗口能力门面：窗口控制（最小化/最大化/关闭/全屏/焦点）、窗口尺寸、电源锁、缓存清理。
import { bridgeInvoke, bridgeSend } from '@renderer/core/adapter/bridge'
import { WIN_MAIN_RENDERER_EVENT_NAME } from '@common/ipcNames'

export const quitApp = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.quit)
}

/**
 * 关闭窗口
 */

export const closeWindow = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.close)
}

/**
 * 最小化窗口
 */

export const minWindow = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.min)
}

/**
 * 最大化窗口
 */

export const maxWindow = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.max)
}

/**
 * 最小化、最大化窗口切换
 */

export const minMaxWindowToggle = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.min_toggle)
}
/**
 * 显示、隐藏窗口切换
 */

export const showHideWindowToggle = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.hide_toggle)
}
/**
 * 聚焦窗口
 */

export const focusWindow = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.focus)
}
/**
 * 是否启用电源锁
 */

export const setFullScreen = async(isFullscreen: boolean): Promise<boolean> => {
  return bridgeInvoke<boolean, boolean>(WIN_MAIN_RENDERER_EVENT_NAME.fullscreen, isFullscreen)
}

/**
 * 打开开发者工具
 * @returns
 */

export const openDevTools = () => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.open_dev_tools)
}

/**
 * 接收同步事件
 * @param listener
 * @returns
 */

export const setWindowSize = (width: number, height: number) => {
  const params: Partial<Electron.Rectangle> = {
    width,
    height,
  }
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.set_window_size, params)
}

export const setIgnoreMouseEvents = (ignore: boolean) => {
  bridgeSend(WIN_MAIN_RENDERER_EVENT_NAME.set_ignore_mouse_events, ignore)
}

export const getCacheSize = async() => {
  return bridgeInvoke<number>(WIN_MAIN_RENDERER_EVENT_NAME.get_cache_size)
}

/**
 * 清除缓存
 */

export const clearCache = async() => {
  await bridgeInvoke(WIN_MAIN_RENDERER_EVENT_NAME.clear_cache)
}

/**
 * 设置窗口大小
 * @param {*} width
 * @param {*} height
 */
