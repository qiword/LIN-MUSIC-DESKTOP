// 设置能力门面：读写应用设置、监听设置变更、获取系统字体。
import { bridgeInvoke, bridgeOn, bridgeOff } from '@renderer/core/adapter/bridge'
import { WIN_MAIN_RENDERER_EVENT_NAME, CMMON_EVENT_NAME } from '@common/ipcNames'
import type { RemoveListener } from '@renderer/core/adapter/bridge'

export const getSetting = async() => {
  return bridgeInvoke<LX.AppSetting>(CMMON_EVENT_NAME.get_app_setting)
}

export const updateSetting = async(setting: Partial<LX.AppSetting>) => {
  await bridgeInvoke(CMMON_EVENT_NAME.set_app_setting, setting)
}

export const onSettingChanged = (listener: LX.IpcRendererEventListenerParams<Partial<LX.AppSetting>>): RemoveListener => {
  bridgeOn(WIN_MAIN_RENDERER_EVENT_NAME.on_config_change, listener)
  return () => {
    bridgeOff(WIN_MAIN_RENDERER_EVENT_NAME.on_config_change, listener)
  }
}

export const getSystemFonts = async() => {
  return bridgeInvoke<string[]>(CMMON_EVENT_NAME.get_system_fonts).catch(() => {
    return []
  })
}
