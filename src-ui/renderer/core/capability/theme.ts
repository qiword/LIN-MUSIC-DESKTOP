// 主题能力门面：主题读写与主题变更事件。
import { bridgeInvoke, bridgeOn, bridgeOff } from '@renderer/core/adapter/bridge'
import { WIN_MAIN_RENDERER_EVENT_NAME, CMMON_EVENT_NAME } from '@common/ipcNames'
import type { RemoveListener } from '@renderer/core/adapter/bridge'

export const onThemeChange = (listener: LX.IpcRendererEventListenerParams<LX.ThemeSetting>): RemoveListener => {
  bridgeOn(CMMON_EVENT_NAME.theme_change, listener)
  return () => {
    bridgeOff(CMMON_EVENT_NAME.theme_change, listener)
  }
}

/**
 * 选择路径
 */

export const saveTheme = async(theme: LX.Theme) => {
  return bridgeInvoke<LX.Theme>(WIN_MAIN_RENDERER_EVENT_NAME.save_theme, theme)
}

export const removeTheme = async(id: string) => {
  return bridgeInvoke<string>(WIN_MAIN_RENDERER_EVENT_NAME.remove_theme, id)
}

export const getThemes = async() => {
  return bridgeInvoke<{ themes: LX.Theme[], userThemes: LX.Theme[], dataPath: string }>(WIN_MAIN_RENDERER_EVENT_NAME.get_themes)
}

/**
 * 从缓存获取歌曲URL
 * @param musicInfo 歌曲信息
 * @param type URL音质
 * @returns
 */
